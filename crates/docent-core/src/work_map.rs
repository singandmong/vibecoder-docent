//! 작업 지도(ADR 0094 1절)의 사실 구조와 이음.
//! 어댑터 층(`docent-transcripts`)이 사실마다 그 사실이 나온 틀의 `key` 를 싣고,
//! 코어가 `[ref:ID]` 가 붙은 정규화 전사(`Prepared::transcript`)의 틀에서 같은 `key` 를 찾아 ref 와 턴을 붙인다.
//! 지도 렌더, 결정 고르기, 넘침 처리는 이 모듈의 S1 몫이다.
use std::collections::HashMap;

use crate::evidence::frames;
use crate::trim::split_turns;

/// 편집마다 캐시하는 닻 후보 줄 수(2절).
pub const ANCHOR_LINES: usize = 3;
/// 닻 후보 줄의 최소 길이(공백을 뺀 글자 수).
pub const ANCHOR_MIN_CHARS: usize = 12;
/// 닻이 없을 때 쓰는 대체 조각의 최대 바이트(UTF-8).
pub const SNIPPET_MAX_BYTES: usize = 1024;

/// 어댑터 층과 전사 층이 모은 사실. 렌더 전 구조이고 `join` 으로 ref 와 턴이 붙는다.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkFacts {
    /// 고친 파일의 편집 한 번씩(등장 순서).
    pub edits: Vec<EditFact>,
    /// 읽기만 한 파일 경로(중복 없이). 지도에는 고친 파일을 뺀 개수만 쓴다.
    pub reads: Vec<String>,
    /// 명령 실행(등장 순서). 같은 명령의 마지막 결과만 남기는 일은 S1 이 한다.
    pub runs: Vec<RunFact>,
    /// 할 일, 계획 도구의 상태 하나씩(등장 순서). `open` 은 마지막 상태를 본다.
    pub todos: Vec<TodoFact>,
    /// 결정 후보. 어댑터는 규칙 3, 5, 전사 층(S1)은 규칙 1, 2, 4 를 넣는다.
    pub decisions: Vec<DecisionFact>,
}

/// 파일 편집 한 번.
#[derive(Debug, Clone, PartialEq)]
pub struct EditFact {
    /// 편집 호출 틀의 `key`.
    pub key: String,
    /// 원본 기록의 시각 글(가공 전).
    pub ts: Option<String>,
    /// 서브에이전트 이름. 본 에이전트면 None.
    pub agent: Option<String>,
    /// 도구가 쓴 경로. 어댑터가 도구의 작업 폴더를 알면 절대 경로로 풀어 둔다. 작업 폴더 기준 상대화와 표시(flag)는 S1 이 한다.
    pub path: String,
    pub change: Change,
    /// 새 글에서 공백을 뺀 길이가 `ANCHOR_MIN_CHARS` 이상인 줄, 앞에서부터 최대 `ANCHOR_LINES` 개.
    pub anchors: Vec<String>,
    /// 새 글의 앞쪽 `SNIPPET_MAX_BYTES` 이하(글자 경계에서 자름). 편집 전문은 두지 않는다.
    pub snippet: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Create,
    Modify,
    Delete,
}

/// 명령 실행 한 번. 결과(ok, 에러, 없음)는 전사 층이 `result_key` 틀의 글에서 읽는다.
#[derive(Debug, Clone, PartialEq)]
pub struct RunFact {
    /// 호출 틀(`→`)의 `key`.
    pub call_key: String,
    /// 결과 틀(`⇒`)의 `key`. 결과가 없으면 None.
    pub result_key: Option<String>,
    pub ts: Option<String>,
    pub agent: Option<String>,
    /// 가린 명령 글(가리기는 어댑터, 100자 자르기는 렌더). 어댑터 층이 없으면 도구 이름.
    pub cmd: String,
}

impl RunFact {
    /// 지도 줄 ref 로 먼저 볼 key: 결과가 있으면 `result_key`, 없으면 `call_key`.
    pub fn ref_key(&self) -> &str {
        self.result_key.as_deref().unwrap_or(&self.call_key)
    }
}

/// 할 일 목록이나 계획 한 번(그 시점의 전체 상태).
#[derive(Debug, Clone, PartialEq)]
pub struct TodoFact {
    pub key: String,
    pub ts: Option<String>,
    pub agent: Option<String>,
    pub items: Vec<TodoItem>,
    /// 항목 없이 글로 낸 계획(예: 계획 확정 도구의 본문).
    pub plan: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TodoItem {
    pub text: String,
    pub status: TodoStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoStatus {
    Pending,
    InProgress,
    Done,
}

/// 결정 후보 하나. 턴, 시각, ref 는 `key` 틀에서 붙는다.
#[derive(Debug, Clone, PartialEq)]
pub struct DecisionFact {
    /// 결정 글이 든 틀의 `key`(규칙 1, 2 는 사용자 답 틀).
    pub key: String,
    pub rule: Rule,
    pub by: By,
    pub agent: Option<String>,
    /// 160자 자르기와 한 줄 누르기는 렌더가 한다.
    pub what: String,
    pub why: Option<String>,
}

/// ADR 0094 "결정 고르기" 규칙 번호. 한 턴에 하나만 남길 때 이 순서로 고른다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    /// 1. 질문 도구와 그 답.
    Ask = 1,
    /// 2. 짧은 사용자 승인.
    Approval = 2,
    /// 3. 바꾸는 도구 바로 앞의 에이전트 글.
    BeforeChange = 3,
    /// 4. 이유 표지가 있는 에이전트 글.
    Reason = 4,
    /// 5. 계획, 할 일 목록.
    Plan = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    User,
    Agent,
}

/// 전사 틀 하나의 자리. 글과 ref 는 색인을 만든 전사를 빌린다.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed<'a> {
    pub reference: &'a str,
    /// `split_turns` 의 턴 번호. 1부터 세고, 첫 `## user` 앞 머리의 틀은 0. 전사 알림 "앞 N턴"은 1..=N 이다.
    pub turn: usize,
    pub text: &'a str,
    pub role: String,
    pub agent: Option<String>,
    pub ts: Option<String>,
}

/// `key` 로 틀을 찾는 색인. 입력은 `[ref:ID]` 가 붙은 `Prepared::transcript` 다.
pub struct FrameIndex<'a> {
    /// 문서 순서의 틀(ref 없는 틀은 뺀다). 전사 층 수집이 이것을 차례로 읽는다.
    pub frames: Vec<Placed<'a>>,
    /// key → `frames` 자리. 같은 key 가 두 번 나오면 어느 쪽인지 몰라 None.
    by_key: HashMap<String, Option<usize>>,
    /// `## user` 로 시작하는 턴 수.
    pub turns: usize,
}

impl<'a> FrameIndex<'a> {
    pub fn new(md: &'a str) -> Self {
        let turns = split_turns(md).turns;
        // 각 턴 첫 줄의 바이트 위치(턴 줄은 `md` 를 빌린 조각이다).
        let starts: Vec<usize> = turns
            .iter()
            .map(|t| t[0].as_ptr() as usize - md.as_ptr() as usize)
            .collect();
        let mut frames_out = Vec::new();
        let mut by_key: HashMap<String, Option<usize>> = HashMap::new();
        for frame in frames(md) {
            let Some(reference) = frame.reference else { continue };
            let text = |k: &str| frame.meta.get(k).as_str().map(|s| s.to_utf8_lossy());
            let Some(key) = text("key") else { continue };
            let i = frames_out.len();
            by_key
                .entry(key)
                .and_modify(|slot| *slot = None)
                .or_insert(Some(i));
            frames_out.push(Placed {
                reference,
                turn: starts.partition_point(|&s| s <= frame.start),
                text: frame.text,
                role: text("role").unwrap_or_default(),
                agent: text("agent").filter(|a| !a.is_empty()),
                ts: text("timestamp").filter(|t| !t.is_empty()),
            });
        }
        Self { frames: frames_out, by_key, turns: turns.len() }
    }

    /// 전사에 하나뿐인 틀이면 그 자리. 빠졌거나(정규화가 잘라 냄) 겹치면 None.
    pub fn place(&self, key: &str) -> Option<&Placed<'a>> {
        self.by_key.get(key).copied().flatten().map(|i| &self.frames[i])
    }
}

/// ref 와 턴이 붙은 사실.
#[derive(Debug, Default)]
pub struct Joined<'a> {
    /// 틀이 없어도 그대로 남는다.
    pub edits: Vec<EditFact>,
    pub reads: Vec<String>,
    pub runs: Vec<JoinedRun<'a>>,
    pub todos: Vec<(TodoFact, Option<&'a Placed<'a>>)>,
    /// 틀을 찾은 결정만 남는다(근거로 열 수 없는 결정은 싣지 않는다).
    pub decisions: Vec<(DecisionFact, &'a Placed<'a>)>,
}

#[derive(Debug)]
pub struct JoinedRun<'a> {
    pub fact: RunFact,
    /// 지도 줄의 ref 와 턴: `result_key` 틀, 없으면 `call_key` 틀. 둘 다 없으면 None(ref 없이 남김).
    pub at: Option<&'a Placed<'a>>,
    /// 결과 틀. ok, 에러, 결과 없음은 이 글로 정한다.
    pub result: Option<&'a Placed<'a>>,
}

/// 사실에 ref 와 턴을 붙인다. `frames()` 에 없는 key 는 files 는 그대로, runs 는 ref 없이, decisions 는 뺀다.
pub fn join<'a>(facts: WorkFacts, index: &'a FrameIndex<'a>) -> Joined<'a> {
    let runs = facts
        .runs
        .into_iter()
        .map(|fact| {
            let result = fact.result_key.as_deref().and_then(|k| index.place(k));
            let at = result.or_else(|| index.place(&fact.call_key));
            JoinedRun { fact, at, result }
        })
        .collect();
    Joined {
        edits: facts.edits,
        reads: facts.reads,
        runs,
        todos: facts
            .todos
            .into_iter()
            .map(|t| {
                let at = index.place(&t.key);
                (t, at)
            })
            .collect(),
        decisions: facts
            .decisions
            .into_iter()
            .filter_map(|d| index.place(&d.key).map(|at| (d, at)))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{MarkOpts, SourceWriter, prepare_evidence};
    use crate::js::parse;

    /// 틀 하나를 만들고 (블록, key).
    fn block(w: &mut SourceWriter, id: &str, role: &str, body: &str) -> (String, String) {
        let entry = parse(&format!(r#"{{"uuid":"{id}","timestamp":"2026-03-01T00:00:{id}Z"}}"#)).unwrap();
        let b = w
            .mark_parts(&entry, body, MarkOpts { role: Some(role), ..Default::default() })
            .unwrap();
        let key = b.meta.get("key").as_str().unwrap().to_utf8_lossy();
        (b.block, key)
    }

    fn run(call: &str, result: Option<&str>) -> RunFact {
        RunFact {
            call_key: call.into(),
            result_key: result.map(Into::into),
            ts: None,
            agent: None,
            cmd: "npm test".into(),
        }
    }

    fn decision(key: &str) -> DecisionFact {
        DecisionFact {
            key: key.into(),
            rule: Rule::BeforeChange,
            by: By::Agent,
            agent: None,
            what: "쿠키로 바꾼다".into(),
            why: None,
        }
    }

    /// 머리 틀 하나, 턴 둘. 두 번째 턴에 호출과 결과, 같은 글이 두 번(등장 횟수로 key 가 다름).
    fn fixture() -> (String, [String; 6]) {
        let mut w = SourceWriter::new("t", None);
        let (h, kh) = block(&mut w, "00", "system", "세션 정보");
        let (u1, k1) = block(&mut w, "01", "user", "로그인 바꿔 줘");
        let (a1, ka) = block(&mut w, "02", "assistant", "→ bash");
        let (u2, k2) = block(&mut w, "03", "user", "## user\n테스트 돌려 줘");
        let (r1, kr) = block(&mut w, "04", "tool", "⇒ bash ok, 3줄");
        let (r2, kr2) = block(&mut w, "04", "tool", "⇒ bash ok, 3줄");
        let md = format!(
            "# 세션\n\n{h}\n\n## user\n\n{u1}\n\n## assistant\n\n{a1}\n\n## user\n\n{u2}\n\n## assistant\n\n{r1}\n\n{r2}\n"
        );
        let prepared = prepare_evidence(&md, "sess").unwrap();
        (prepared.transcript, [kh, k1, ka, k2, kr, kr2])
    }

    #[test]
    fn work_map_places_keys_on_turns() {
        let (md, [kh, k1, ka, k2, kr, kr2]) = fixture();
        let index = FrameIndex::new(&md);
        // 틀 안의 `## user` 줄은 턴을 나누지 않는다.
        assert_eq!(index.turns, 2);
        let turn = |k: &str| index.place(k).unwrap().turn;
        assert_eq!(
            [turn(&kh), turn(&k1), turn(&ka), turn(&k2), turn(&kr), turn(&kr2)],
            [0, 1, 1, 2, 2, 2]
        );
        let p = index.place(&k1).unwrap();
        assert_eq!(p.text, "로그인 바꿔 줘");
        assert_eq!(p.role, "user");
        assert_eq!(p.ts.as_deref(), Some("2026-03-01T00:00:01Z"));
        assert!(crate::evidence::is_ref_id(p.reference));
        assert_ne!(index.place(&kr).unwrap().reference, index.place(&kr2).unwrap().reference);
    }

    #[test]
    fn work_map_join_uses_result_key_then_call_key() {
        let (md, [_, _, ka, _, kr, _]) = fixture();
        let index = FrameIndex::new(&md);
        let facts = WorkFacts {
            runs: vec![run(&ka, Some(&kr)), run(&ka, None), run(&ka, Some("gone")), run("gone", Some("gone"))],
            ..Default::default()
        };
        let j = join(facts, &index);
        let at: Vec<_> = j.runs.iter().map(|r| r.at.map(|p| p.reference)).collect();
        let call = index.place(&ka).unwrap().reference;
        let result = index.place(&kr).unwrap().reference;
        assert_eq!(at, [Some(result), Some(call), Some(call), None]);
        assert_eq!(j.runs[0].result.unwrap().text, "⇒ bash ok, 3줄");
        assert!(j.runs[2].result.is_none());
        assert_eq!(j.runs[3].fact.cmd, "npm test");
        assert_eq!(j.runs[0].fact.ref_key(), kr);
        assert_eq!(j.runs[1].fact.ref_key(), ka);
    }

    #[test]
    fn work_map_join_missing_keys_keep_files_drop_decisions() {
        let (md, [_, k1, ..]) = fixture();
        let index = FrameIndex::new(&md);
        let edit = EditFact {
            key: "gone".into(),
            ts: None,
            agent: Some("sub".into()),
            path: "/w/src/a.rs".into(),
            change: Change::Modify,
            anchors: vec![],
            snippet: String::new(),
        };
        let todo = TodoFact { key: "gone".into(), ts: None, agent: None, items: vec![], plan: Some("계획".into()) };
        let facts = WorkFacts {
            edits: vec![edit.clone()],
            reads: vec!["/w/b.rs".into()],
            todos: vec![todo],
            decisions: vec![decision(&k1), decision("gone")],
            ..Default::default()
        };
        let j = join(facts, &index);
        assert_eq!(j.edits, [edit]);
        assert_eq!(j.reads, ["/w/b.rs"]);
        assert!(j.todos[0].1.is_none());
        assert_eq!(j.decisions.len(), 1);
        assert_eq!(j.decisions[0].0.key, k1);
        assert_eq!(j.decisions[0].1.turn, 1);
    }

    #[test]
    fn work_map_duplicate_key_is_unplaced() {
        let (md, [_, k1, ..]) = fixture();
        // 바깥 생산자가 틀을 되풀이하면 같은 key 가 둘이라 어느 쪽인지 모른다.
        let close = "<!-- /docent-source -->";
        let user1 = md
            .match_indices("<!-- docent-source {")
            .map(|(i, _)| &md[i..])
            .find(|s| s[..s.find('\n').unwrap()].contains(k1.as_str()))
            .map(|s| &s[..s.find(close).unwrap() + close.len()])
            .unwrap();
        let index = FrameIndex::new(&md);
        let doubled = format!("{md}\n{user1}\n");
        assert!(index.place(&k1).is_some());
        assert!(FrameIndex::new(&doubled).place(&k1).is_none());
    }

    #[test]
    fn work_map_untrimmed_header_only_transcript() {
        // `## user` 가 없으면 모든 틀이 머리(턴 0)다.
        let mut w = SourceWriter::new("t", None);
        let (b, k) = block(&mut w, "09", "assistant", "혼자 말");
        let md = prepare_evidence(&format!("# 세션\n\n{b}\n"), "sess").unwrap().transcript;
        let index = FrameIndex::new(&md);
        assert_eq!(index.turns, 0);
        assert_eq!(index.place(&k).unwrap().turn, 0);
    }
}
