//! 호스트 어댑터(S2): omp, pi, claude, codex, gemini 세션 파일 → 전사 markdown, 목록 메타, 사건 카드 후보.
//! 0.x 의 `scripts/transcript-*.mjs` 와 바이트 단위로 같은 결과를 낸다. 글을 만지는 곳은 `docent_core::js` 만 쓴다.
pub mod acp;
pub mod alerts;
pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod event_text;
pub mod gemini;
pub mod jsonl;
pub mod omp;
pub mod paths;
pub mod redact;
pub mod source;
pub mod val;
pub mod work_facts;

use docent_core::js::JsValue;
use docent_core::work_map::WorkFacts;
pub use val::{R, Thrown};

/// 파일 하나로 전사를 찍는 호스트. Antigravity 는 DB 라서 `antigravity` 모듈이 따로 맡는다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    Omp,
    Pi,
    Claude,
    Codex,
    Gemini,
}

impl Host {
    pub const ALL: [Host; 5] = [Host::Omp, Host::Pi, Host::Claude, Host::Codex, Host::Gemini];

    pub fn parse(name: &str) -> Option<Host> {
        Self::ALL.into_iter().find(|h| h.id() == name)
    }

    pub fn id(self) -> &'static str {
        match self {
            Host::Omp => "omp",
            Host::Pi => "pi",
            Host::Claude => "claude",
            Host::Codex => "codex",
            Host::Gemini => "gemini",
        }
    }

    /// 전사 markdown. `path` 는 머리말의 원본 표시이자 서브에이전트·`.project_root` 를 찾는 기준.
    pub fn transcript(self, text: &str, path: &str) -> R<String> {
        match self {
            Host::Omp => omp::transcript(omp::OMP, text, path),
            Host::Pi => omp::transcript(omp::PI, text, path),
            Host::Claude => claude::transcript(text, path),
            Host::Codex => codex::transcript(text, path),
            Host::Gemini => gemini::transcript(text, path),
        }
    }

    /// 전사와 어댑터 층 사실(ADR 0094). 전사는 `transcript` 와 바이트까지 같다. 어댑터 층이 없는 호스트(Gemini)는 None.
    pub fn transcript_and_facts(self, text: &str, path: &str) -> R<(String, Option<WorkFacts>)> {
        let some = |(t, f): (String, WorkFacts)| (t, Some(f));
        Ok(match self {
            Host::Omp => some(omp::transcript_and_facts(omp::OMP, text, path)?),
            Host::Pi => some(omp::transcript_and_facts(omp::PI, text, path)?),
            Host::Claude => some(claude::transcript_and_facts(text, path)?),
            Host::Codex => some(codex::transcript_and_facts(text, path)?),
            Host::Gemini => (gemini::transcript(text, path)?, None),
        })
    }

    /// 목록 메타 `{title, cwd, started, first}`. 숨길 세션이면 `null`. `head_full` 은 omp 계열만 쓴다.
    pub fn meta(self, head: &str, path: &str, head_full: bool) -> R<JsValue> {
        match self {
            Host::Omp => omp::meta(omp::OMP, head, head_full),
            Host::Pi => omp::meta(omp::PI, head, head_full),
            Host::Claude => claude::meta(head),
            Host::Codex => codex::meta(head),
            Host::Gemini => Ok(gemini::meta(head, path)),
        }
    }

    /// 새로 끝난 줄들에서 사건 카드 후보.
    pub fn events(self, chunk: &str) -> R<Vec<JsValue>> {
        match self {
            Host::Omp => omp::events(omp::OMP, chunk),
            Host::Pi => omp::events(omp::PI, chunk),
            Host::Claude => claude::events(chunk),
            Host::Codex => codex::events(chunk),
            Host::Gemini => gemini::events(chunk),
        }
    }
}
