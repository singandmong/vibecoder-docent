//! Herdr 보고기 (0.x `tests/terminal-herdr.test.mjs` 4건). 골든으로 만들 수 없는 직렬화와 release 순서는 가짜 실행기로 본다.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use docent_tui::env::Env;
use docent_tui::herdr::{HerdrReporter, HerdrRun, ProcessRun, RunFuture, resume_command};
use tokio::sync::oneshot;
use tokio::task::yield_now;

#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<(String, Vec<String>)>>,
    waiting: Mutex<VecDeque<oneshot::Sender<()>>>,
}

impl HerdrRun for Recorder {
    fn run(&self, bin: &str, args: Vec<String>) -> RunFuture {
        self.calls.lock().unwrap().push((bin.to_string(), args));
        let (done, wait) = oneshot::channel();
        self.waiting.lock().unwrap().push_back(done);
        Box::pin(async move {
            let _ = wait.await;
        })
    }
}

impl Recorder {
    fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls.lock().unwrap().clone()
    }

    async fn finish_all(&self) {
        while let Some(done) = self.waiting.lock().unwrap().pop_front() {
            let _ = done.send(());
        }
        for _ in 0..5 {
            yield_now().await;
        }
    }
}

fn flag<'a>(args: &'a [String], name: &str) -> &'a str {
    &args[args.iter().position(|a| a == name).expect("옵션") + 1]
}

fn inside() -> Env {
    Env::from_pairs([("HERDR_ENV", "1"), ("HERDR_PANE_ID", "w1:p2"), ("HERDR_BIN_PATH", "/bin/herdr")])
}

fn reporter(env: &Env, recorder: &Arc<Recorder>, clock: Arc<AtomicU64>) -> HerdrReporter {
    HerdrReporter::new(env, None, recorder.clone(), move || clock.load(Ordering::SeqCst))
}

#[tokio::test]
async fn outside_herdr_the_reporter_never_runs_the_cli() {
    let recorder = Arc::new(Recorder::default());
    let outside = [
        Env::default(),
        Env::from_pairs([("HERDR_ENV", "1")]),
        Env::from_pairs([("HERDR_ENV", "0"), ("HERDR_PANE_ID", "w1:p2"), ("HERDR_BIN_PATH", "/bin/herdr")]),
        Env::from_pairs([("HERDR_ENV", "1"), ("HERDR_PANE_ID", ""), ("HERDR_BIN_PATH", "/bin/herdr")]),
    ];
    for env in &outside {
        let herdr = reporter(env, &recorder, Arc::new(AtomicU64::new(0)));
        assert!(!herdr.enabled());
        herdr.update("working", "설명");
        herdr.release().await;
    }
    assert!(recorder.calls().is_empty());
}

#[tokio::test]
async fn state_reports_skip_repeats_send_only_the_latest_pending_and_keep_sequence_increasing() {
    let recorder = Arc::new(Recorder::default());
    let herdr = reporter(&inside(), &recorder, Arc::new(AtomicU64::new(1000)));
    herdr.update("idle", "");
    herdr.update("idle", "");
    herdr.update("working", "질문을 살펴보는 중이에요");
    herdr.update("working", "설명을 쓰는 중이에요");
    assert_eq!(recorder.calls().len(), 1, "한 번에 하나만 보낸다");
    recorder.finish_all().await;
    recorder.finish_all().await;
    let calls = recorder.calls();
    let summary: Vec<(&str, &str)> = calls.iter().map(|(_, args)| (flag(args, "--state"), if args.contains(&"--message".to_string()) { flag(args, "--message") } else { "" })).collect();
    assert_eq!(summary, [("idle", ""), ("working", "설명을 쓰는 중이에요")]);
    let (bin, first) = &calls[0];
    assert_eq!(bin, "/bin/herdr");
    assert_eq!(first[..3], ["pane", "report-agent", "w1:p2"]);
    assert_eq!(flag(first, "--source"), "vibecoder-docent");
    assert_eq!(flag(first, "--agent"), "docent");
    assert_eq!(first[first.iter().position(|a| a == "--").unwrap() + 1..], ["docent-tui"]);
    let seqs: Vec<u64> = calls.iter().map(|(_, args)| flag(args, "--seq").parse().unwrap()).collect();
    assert!(seqs[1] > seqs[0], "시계가 멈춰도 나중 보고가 이긴다: {seqs:?}");
    assert_eq!(seqs[0], 1000);
}

#[tokio::test]
async fn release_clears_the_pane_after_the_in_flight_report_and_ignores_later_updates() {
    let recorder = Arc::new(Recorder::default());
    let herdr = Arc::new(reporter(&inside(), &recorder, Arc::new(AtomicU64::new(0))));
    herdr.update("working", "설명을 쓰는 중이에요");
    let released = tokio::spawn({
        let herdr = herdr.clone();
        async move { herdr.release().await }
    });
    yield_now().await; // release 가 시작되어 닫힘 표시를 한다
    herdr.update("idle", "");
    assert_eq!(recorder.calls().len(), 1, "보내는 중인 보고가 끝나기 전에는 release 를 보내지 않는다");
    recorder.finish_all().await;
    recorder.finish_all().await;
    released.await.unwrap();
    let calls = recorder.calls();
    assert_eq!(calls.iter().map(|(_, args)| args[1].as_str()).collect::<Vec<_>>(), ["report-agent", "release-agent"]);
    assert!(flag(&calls[1].1, "--seq").parse::<u64>().unwrap() > flag(&calls[0].1, "--seq").parse::<u64>().unwrap());
}

#[test]
fn the_resume_command_reconnects_to_a_non_default_server_and_rejects_unsafe_urls() {
    assert_eq!(resume_command(Some("http://127.0.0.1:4747")), ["docent-tui"]);
    assert_eq!(resume_command(Some("https://mini.example.ts.net")), ["docent-tui", "--url", "https://mini.example.ts.net"]);
    assert_eq!(resume_command(Some("http://x/'oops")), ["docent-tui"]);
    assert_eq!(resume_command(None), ["docent-tui"]);
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_that_outlives_the_limit_is_given_up_on() {
    let run = ProcessRun { timeout: Duration::from_millis(100) };
    let started = Instant::now();
    run.run("sleep", vec!["5".to_string()]).await;
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    run.run("true", Vec::new()).await;
    run.run("/nonexistent/herdr", Vec::new()).await; // 실행 못 해도 조용히 끝난다
}
