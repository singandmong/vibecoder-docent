//! 실제 터미널 쪽 (0.x `runTerminal` 의 원시 모드, stdin, SIGWINCH, SIGTERM, SIGHUP). `Options` 에 넣을 입력 채널, 크기 함수,
//! 신호 채널을 만든다. crossterm 은 원시 모드와 크기만 쓰고 이벤트는 읽지 않는다(계약 2).
//!
//! stdin 은 따로 도는 스레드가 읽는다. Unix 는 `poll` 로 50ms 마다 멈춤 표시를 보므로 `Tty` 를 버리면 스레드가 끝난다.
//! 재시작할 때 자식이 같은 터미널을 물려받는데 부모의 읽기가 남아 있으면 키를 가로채기 때문이다.
use std::io::{self, IsTerminal};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::app::Signal;

const POLL: Duration = Duration::from_millis(50);

/// 표준 입력과 출력이 모두 터미널인가.
pub fn is_interactive() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// 지금 터미널 크기 `(열, 행)`. 알 수 없으면 `(0, 0)`.
pub fn size() -> (usize, usize) {
    crossterm::terminal::size().map_or((0, 0), |(columns, rows)| (usize::from(columns), usize::from(rows)))
}

/// 원시 모드로 바꾸고 입력과 신호를 받는 동안 쥐고 있는 값. 버리면 모드와 시그널 처리를 되돌린다.
pub struct Tty {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

#[cfg(unix)]
mod signals {
    use std::sync::atomic::{AtomicBool, Ordering};

    pub static WINCH: AtomicBool = AtomicBool::new(false);
    pub static TERM: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_signal(signal: libc::c_int) {
        if signal == libc::SIGWINCH { &WINCH } else { &TERM }.store(true, Ordering::SeqCst);
    }

    pub fn install() {
        // SAFETY: 핸들러는 원자 값 하나만 쓴다(신호 안에서 안전하다).
        unsafe {
            for signal in [libc::SIGWINCH, libc::SIGTERM, libc::SIGHUP] {
                libc::signal(signal, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
            }
        }
    }

    pub fn restore() {
        // SAFETY: 기본 처리로 되돌릴 뿐이다.
        unsafe {
            for signal in [libc::SIGWINCH, libc::SIGTERM, libc::SIGHUP] {
                libc::signal(signal, libc::SIG_DFL);
            }
        }
    }
}

/// 0.x `stdin.setEncoding("utf8")` 와 `data` 이벤트 자리: 읽은 바이트 조각을 채널로 보낸다. 입력이 끝나면 채널을 닫는다.
fn read_stdin(tx: tokio::sync::mpsc::UnboundedSender<Vec<u8>>, stop: &AtomicBool) {
    let mut buffer = [0u8; 4096];
    #[cfg(unix)]
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let mut fd = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        // SAFETY: `fd` 는 이 스택의 값 하나를 가리키고 개수는 1 이다.
        let ready = unsafe { libc::poll(&raw mut fd, 1, POLL.as_millis() as libc::c_int) };
        if ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return;
        }
        if ready <= 0 {
            continue;
        }
        // SAFETY: 버퍼는 4096 바이트이고 그 안에서만 읽는다.
        let count = unsafe { libc::read(0, buffer.as_mut_ptr().cast(), buffer.len()) };
        if count == 0 || (count < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted) {
            return;
        }
        if count > 0 && tx.send(buffer[..count as usize].to_vec()).is_err() {
            return;
        }
    }
    #[cfg(not(unix))]
    {
        use std::io::Read;
        let _ = stop;
        let mut stdin = io::stdin().lock();
        loop {
            match stdin.read(&mut buffer) {
                Ok(0) | Err(_) => return,
                Ok(count) => {
                    if tx.send(buffer[..count].to_vec()).is_err() {
                        return;
                    }
                }
            }
        }
    }
}

impl Tty {
    /// 원시 모드를 켜고 입력, 크기 변경, 종료 신호를 받기 시작한다. 받는 쪽 둘은 `Options` 에 넣는다.
    pub fn open() -> io::Result<(Self, UnboundedReceiver<Vec<u8>>, UnboundedReceiver<Signal>)> {
        crossterm::terminal::enable_raw_mode()?;
        let stop = Arc::new(AtomicBool::new(false));
        let (input_tx, input) = unbounded_channel();
        let (signal_tx, signals) = unbounded_channel();
        #[cfg(unix)]
        signals::install();
        let reader = {
            let stop = stop.clone();
            std::thread::spawn(move || read_stdin(input_tx, &stop))
        };
        let watcher = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut last = size();
                while !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(POLL);
                    #[cfg(unix)]
                    {
                        if signals::TERM.swap(false, Ordering::SeqCst) {
                            let _ = signal_tx.send(Signal::Terminate);
                        }
                        if signals::WINCH.swap(false, Ordering::SeqCst) {
                            let _ = signal_tx.send(Signal::Resize);
                        }
                    }
                    // Windows 에는 SIGWINCH 가 없어 크기를 주기적으로 본다. 그 밖에서는 놓친 신호를 메운다.
                    let now = size();
                    if now != last {
                        last = now;
                        let _ = signal_tx.send(Signal::Resize);
                    }
                }
            })
        };
        Ok((Self { stop, threads: vec![reader, watcher] }, input, signals))
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Unix 의 읽기 스레드는 50ms 안에 끝난다. Windows 의 읽기는 막혀 있을 수 있어 기다리지 않는다.
        for thread in self.threads.drain(..) {
            if cfg!(unix) || thread.is_finished() {
                let _ = thread.join();
            }
        }
        #[cfg(unix)]
        signals::restore();
        let _ = crossterm::terminal::disable_raw_mode();
    }
}
