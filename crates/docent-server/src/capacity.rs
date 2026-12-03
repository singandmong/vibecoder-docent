//! 동시에 돌릴 수 있는 일의 수 제한(`app/capacity.mjs`, ADR 0075). 넘으면 순서대로 기다리고, 기다리다 중단되면 그 자리를 건너뛴다.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::sync::oneshot;

use crate::error::{Error, Result};
use crate::runner::Signal;

#[derive(Default)]
struct State {
    active: usize,
    waiting: VecDeque<(u64, oneshot::Sender<()>)>,
    next: u64,
}

#[derive(Clone)]
pub struct Capacity {
    max: usize,
    st: Arc<Mutex<State>>,
}

/// 얻은 자리. 놓으면 다음 차례에 넘긴다.
pub struct Slot(Arc<Mutex<State>>);

impl Drop for Slot {
    fn drop(&mut self) {
        let mut st = self.0.lock().expect("capacity");
        // 기다리는 쪽이 있으면 자리를 그대로 넘긴다(active 는 그대로).
        while let Some((_, waiter)) = st.waiting.pop_front() {
            if waiter.send(()).is_ok() {
                return;
            }
        }
        st.active -= 1;
    }
}

impl Capacity {
    pub fn new(max: usize) -> Self {
        Self { max, st: Arc::default() }
    }

    /// 자리를 얻는다. 기다리는 동안 `signal` 이 중단되면 `CancelledError`.
    pub async fn acquire(&self, signal: Option<&Signal>) -> Result<Slot> {
        if signal.is_some_and(Signal::aborted) {
            return Err(Error::cancelled());
        }
        let (id, rx) = {
            let mut st = self.st.lock().expect("capacity");
            if st.active < self.max {
                st.active += 1;
                return Ok(Slot(self.st.clone()));
            }
            let (tx, rx) = oneshot::channel();
            st.next += 1;
            let id = st.next;
            st.waiting.push_back((id, tx));
            (id, rx)
        };
        let granted = || Ok(Slot(self.st.clone()));
        let Some(signal) = signal else {
            let _ = rx.await;
            return granted();
        };
        tokio::select! {
            _ = rx => granted(),
            () = signal.wait() => {
                let mut st = self.st.lock().expect("capacity");
                match st.waiting.iter().position(|(w, _)| *w == id) {
                    Some(at) => {
                        st.waiting.remove(at);
                        Err(Error::cancelled())
                    }
                    // 중단과 동시에 자리를 받았으면 받은 것으로 본다.
                    None => {
                        drop(st);
                        granted()
                    }
                }
            }
        }
    }

    pub fn active(&self) -> usize {
        self.st.lock().expect("capacity").active
    }

    pub fn waiting(&self) -> usize {
        self.st.lock().expect("capacity").waiting.len()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::runner::Abort;

    async fn tick() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    #[tokio::test]
    async fn work_over_the_limit_waits_in_order() {
        let gate = Capacity::new(2);
        let first = gate.acquire(None).await.unwrap();
        let second = gate.acquire(None).await.unwrap();
        let waiter = gate.clone();
        let third = tokio::spawn(async move { waiter.acquire(None).await.unwrap() });
        tick().await;
        assert!(!third.is_finished());
        assert_eq!((gate.active(), gate.waiting()), (2, 1));
        drop(first);
        let third = third.await.unwrap();
        drop(second);
        drop(third);
        assert_eq!(gate.active(), 0);
    }

    #[tokio::test]
    async fn aborting_while_waiting_leaves_the_queue_with_an_error() {
        let gate = Capacity::new(1);
        let held = gate.acquire(None).await.unwrap();
        let (abort, signal) = Abort::new();
        let waiter = gate.clone();
        let waiting = tokio::spawn(async move { waiter.acquire(Some(&signal)).await.map(|_| ()) });
        tick().await;
        abort.abort();
        assert!(waiting.await.unwrap().unwrap_err().cancelled);
        assert_eq!(gate.waiting(), 0);
        drop(held);
        assert_eq!(gate.active(), 0);
    }

    #[tokio::test]
    async fn an_already_aborted_signal_never_starts() {
        let gate = Capacity::new(1);
        let (abort, signal) = Abort::new();
        abort.abort();
        assert!(gate.acquire(Some(&signal)).await.is_err());
        assert_eq!(gate.active(), 0);
    }
}
