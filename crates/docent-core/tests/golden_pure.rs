//! 순수 로직 골든(S4): trim, session-view, session-place, conversations, slots, telegram-format, live.
//! 골든은 명세다: 모르는 종류는 건너뛰지 않고 실패하고, 파일마다 종류 하나가 모두 시험된다.
mod common;

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use common::*;
use docent_core::conversations::*;
use docent_core::errors::HttpError;
use docent_core::js::{JsObject, JsValue, utf16_len};
use docent_core::live::turn_ends;
use docent_core::session_place::*;
use docent_core::session_view::*;
use docent_core::slots::parse_answer;
use docent_core::telegram_format::*;
use docent_core::trim::{MAX_CHARS, trim_transcript};
use docent_core::watch::{SessionWatch, Sender, Stop, Subscription, WatchProvider, WatchRegistry};

type Eval = fn(&JsValue) -> JsValue;

/// 영역 폴더의 모든 파일을 `kinds` 로 평가해 `expected` 와 견준다. (파일 수, 사례 수).
fn run(area: &str, kinds: &[(&str, Eval)]) -> (usize, usize) {
    let (mut files, mut cases) = (0, 0);
    let mut seen = BTreeSet::new();
    for path in json_files(&golden_dir(area)) {
        let doc = load(&path);
        let operation = text(get(&doc, "operation"));
        let eval = kinds
            .iter()
            .find(|(k, _)| *k == operation)
            .unwrap_or_else(|| panic!("모르는 종류 `{operation}`: {}", path.display()))
            .1;
        let actual = eval(get(&doc, "input"));
        let expected = get(&doc, "expected");
        let what = path.display().to_string();
        match (actual.get("cases").as_array(), expected.get("cases").as_array()) {
            (Some(a), Some(e)) => {
                assert_cases(a, e, &what);
                cases += a.len();
            }
            _ => {
                assert_same(&actual, expected, &what);
                cases += 1;
            }
        }
        files += 1;
        seen.insert(operation);
    }
    let all: BTreeSet<String> = kinds.iter().map(|(k, _)| (*k).to_string()).collect();
    assert_eq!(seen, all, "{area}: 시험하지 않은 종류");
    eprintln!("golden {area}: {files} files, {cases} cases");
    (files, cases)
}

fn cases_of(input: &JsValue, f: impl Fn(&JsValue) -> JsValue) -> JsValue {
    let cases = list(input, "cases")
        .iter()
        .map(|c| JsValue::object([("id", get(c, "id").clone()), ("result", f(c))]))
        .collect();
    JsValue::object([("cases", JsValue::Array(cases))])
}

fn strs(items: &[String]) -> JsValue {
    strings(items)
}

fn pairs(items: &[(&str, &str)]) -> JsValue {
    let mut o = JsObject::new();
    for (k, v) in items {
        o.set(k, s(v));
    }
    JsValue::Object(o)
}

fn refs(items: &[JsValue]) -> Vec<&JsValue> {
    items.iter().collect()
}

fn opt_num(v: &JsValue) -> Option<f64> {
    match v {
        JsValue::Number(n) => Some(*n),
        _ => None,
    }
}

fn arr(items: impl IntoIterator<Item = JsValue>) -> JsValue {
    JsValue::Array(items.into_iter().collect())
}

// ───────── trim ─────────

fn trim_case(c: &JsValue) -> JsValue {
    let md = text(get(c, "markdown"));
    let max = opt_num(c.get("max")).map_or(MAX_CHARS, |m| m as usize);
    let out = trim_transcript(&md, max);
    JsValue::object([
        ("inputLength", n(utf16_len(&md))),
        ("outputLength", n(utf16_len(&out))),
        ("trimmed", JsValue::Bool(*out != md)),
        ("sha256", s(&docent_core::evidence::source_hash(&out))),
        ("markdown", s(&out)),
    ])
}

fn trim_batch(input: &JsValue) -> JsValue {
    let cases = list(input, "cases")
        .iter()
        .map(|c| {
            let mut o = JsObject::new();
            o.set("id", get(c, "id").clone());
            for (k, v) in trim_case(c).as_object().expect("object").iter() {
                o.insert(k.clone(), v.clone());
            }
            JsValue::Object(o)
        })
        .collect();
    JsValue::object([("cases", JsValue::Array(cases))])
}

#[test]
fn golden_trim() {
    let (files, _) = run("trim", &[("trim-single", trim_case), ("trim-batch", trim_batch)]);
    assert_eq!(files, 3);
}

// ───────── slots ─────────

#[test]
fn golden_slots() {
    run("slots", &[("parse-answer", |i| cases_of(i, |c| parse_answer(&text(get(c, "raw"))).to_js()))]);
}

// ───────── session-view ─────────

fn level_of(c: &JsValue) -> Level {
    Level::parse(&text(get(c, "level"))).expect("level")
}

fn view_labels(input: &JsValue) -> JsValue {
    let level_pairs = |p: &[(&str, &str)]| pairs(p);
    let rows = |key: &str, f: &dyn Fn(&JsValue) -> JsValue| -> JsValue { arr(list(input, key).iter().map(f)) };
    let keys = list(input, "keys");
    JsValue::object([
        ("LEVELS", strings(LEVELS)),
        ("LEVEL_LABEL", level_pairs(&LEVEL_LABEL)),
        ("AUTO_LABEL", level_pairs(&AUTO_LABEL)),
        ("AUTO_KINDS", strings(AUTO_KINDS)),
        ("AGENT_ORDER", strings(AGENT_ORDER)),
        ("WORKING_MS", JsValue::Number(WORKING_MS)),
        ("LOCAL_HOST_LABEL", s(LOCAL_HOST_LABEL)),
        ("NO_PROJECT_LABEL", s(NO_PROJECT_LABEL)),
        ("agentLabels", rows("agentIds", &|id| JsValue::object([("id", id.clone()), ("label", s(&agent_label(id)))]))),
        ("hostLabels", arr(keys.iter().map(|k| JsValue::object([("key", k.clone()), ("label", s(&host_label(&text(k))))])))),
        ("projectLabels", arr(keys.iter().map(|k| JsValue::object([("key", k.clone()), ("label", s(&project_label(&text(k))))])))),
        (
            "levelValueLabels",
            arr(Level::ALL.iter().flat_map(|level| {
                keys.iter().map(move |k| {
                    JsValue::object([
                        ("level", s(level.name())),
                        ("key", k.clone()),
                        ("label", s(&level_value_label(*level, &text(k)))),
                    ])
                })
            })),
        ),
        (
            "sessionKeys",
            rows("sessions", &|c| {
                let session = c.get("session");
                JsValue::object([
                    ("id", get(c, "id").clone()),
                    ("auto", JsValue::Bool(is_auto(session))),
                    ("host", s(&host_key(session))),
                    ("agent", s(&agent_key(session))),
                    ("project", s(&project_key(session))),
                    ("levelKeys", arr(Level::ALL.iter().map(|l| s(&level_key(*l, session))))),
                ])
            }),
        ),
        (
            "hasOtherHosts",
            rows("lists", &|c| {
                JsValue::object([
                    ("id", get(c, "id").clone()),
                    ("result", JsValue::Bool(has_other_hosts(&refs(list(c, "sessions"))))),
                ])
            }),
        ),
    ])
}

#[test]
fn golden_session_view() {
    let kinds: [(&str, Eval); 6] = [
        ("is-working", |i| cases_of(i, |c| JsValue::Bool(is_working(c.get("session"), opt_num(c.get("now")).expect("now"))))),
        ("choices-at", |i| {
            cases_of(i, |c| {
                let now = opt_num(c.get("now")).expect("now");
                arr(choices_at(level_of(c), &refs(list(c, "sessions")), now).iter().map(Choice::to_js))
            })
        }),
        ("drill", |i| {
            cases_of(i, |c| {
                let now = opt_num(c.get("now")).expect("now");
                drill(list(c, "sessions"), c.get("scope"), c.get("enabled"), now).to_js()
            })
        }),
        ("short-path", |i| cases_of(i, |c| s(&short_path(c.get("session"))))),
        ("session-place-parts", |i| {
            cases_of(i, |c| {
                let show = match c.get("options").get("showHost") {
                    JsValue::Undefined => true,
                    v => v.truthy(),
                };
                strs(&session_place(c.get("session"), show))
            })
        }),
        ("labels", view_labels),
    ];
    run("session-view", &kinds);
}

// ───────── session-place ─────────

fn place_constants(_: &JsValue) -> JsValue {
    JsValue::object([
        (
            "PROBE_MAX_BYTES",
            JsValue::object([
                ("default", JsValue::Number(PROBE_MAX_BYTES_DEFAULT)),
                ("codex", JsValue::Number(PROBE_MAX_BYTES_CODEX)),
            ]),
        ),
        ("PROBE_IDLE_MS", JsValue::Number(PROBE_IDLE_MS)),
    ])
}

#[test]
fn golden_session_place() {
    let kinds: [(&str, Eval); 3] = [
        ("auto-kind", |i| {
            cases_of(i, |c| {
                let o = get(c, "options");
                let rules = o.get("rules").as_array().map_or(&[][..], Vec::as_slice);
                let kind = auto_kind_of(
                    get(c, "session"),
                    &text(get(o, "home")),
                    rules,
                    opt_num(get(o, "now")).expect("now"),
                    &text(get(o, "platform")),
                );
                kind.map_or(JsValue::Null, |k| s(&k))
            })
        }),
        ("clean-rules", |i| {
            let cases = list(i, "cases").iter().map(|c| {
                let mut logs = Vec::new();
                let rules = clean_session_rules(c.get("value"), |l| logs.push(l.to_string()));
                JsValue::object([("id", get(c, "id").clone()), ("result", arr(rules)), ("logs", strs(&logs))])
            });
            JsValue::object([("cases", arr(cases))])
        }),
        ("constants", place_constants),
    ];
    run("session-place", &kinds);
}

// ───────── conversations ─────────

fn conv_constants(input: &JsValue) -> JsValue {
    let action = |a: &ExplainAction| {
        JsValue::object([
            ("label", s(a.label)),
            ("name", strings(a.name)),
            ("prompt", s(a.prompt)),
            ("difficulty", s(a.difficulty)),
        ])
    };
    JsValue::object([
        ("FOCUS_MAX", n(FOCUS_MAX)),
        ("DOMAINS", pairs(&DOMAINS)),
        ("EXPLAIN_ACTIONS", arr(EXPLAIN_ACTIONS.iter().map(action))),
        (
            "FOLLOWUP_ACTIONS",
            arr(FOLLOWUP_ACTIONS.iter().map(|a| {
                JsValue::object([("name", s(a.name)), ("prompt", s(a.prompt)), ("difficulty", s(a.difficulty))])
            })),
        ),
        (
            "explainStyles",
            arr(list(input, "ids").iter().map(|id| {
                let found = explain_style(&text(id)).map_or(JsValue::Null, action);
                JsValue::object([("id", id.clone()), ("action", found)])
            })),
        ),
    ])
}

fn text_of(v: &JsValue) -> String {
    if v.is_nullish() { String::new() } else { docent_core::js::to_js_string(v).to_utf8_lossy() }
}

#[test]
fn golden_conversations() {
    let kinds: [(&str, Eval); 12] = [
        ("block-title", |i| cases_of(i, |c| s(&block_title(&text_of(c.get("text")))))),
        ("summary-sentences", |i| {
            cases_of(i, |c| {
                let max = opt_num(c.get("max")).map_or(3, |m| m as usize);
                s(&summary_sentences(&text_of(c.get("text")), max))
            })
        }),
        ("card-display", |i| cases_of(i, |c| card_display(c.get("answer"), &text_of(c.get("label"))).to_js())),
        ("excerpt", |i| {
            cases_of(i, |c| {
                let max = opt_num(c.get("max")).map_or(FOCUS_MAX as i64, |m| m as i64);
                let out = excerpt(&text_of(c.get("text")), max);
                JsValue::object([("length", n(utf16_len(&out))), ("text", s(&out))])
            })
        }),
        ("answer-focus", |i| {
            cases_of(i, |c| {
                let (label, body) = answer_focus(c.get("answer"));
                JsValue::object([("label", s(&label)), ("length", n(utf16_len(&body))), ("text", s(&body))])
            })
        }),
        ("in-thread", |i| cases_of(i, |c| JsValue::Bool(in_thread(c.get("row"), c.get("thread"))))),
        ("thread-rows", |i| cases_of(i, |c| arr(thread_rows(list(c, "rows"), c.get("thread")).into_iter().cloned()))),
        ("conversation-list", |i| cases_of(i, |c| arr(conversation_list(list(c, "rows"), list(c, "cards"))))),
        ("cards-payload", |i| cases_of(i, |c| arr(cards_payload(list(c, "cards"))))),
        ("source-label", |i| cases_of(i, |c| s(&source_label(c.get("entry"))))),
        ("answer-meta", |i| cases_of(i, |c| s(&answer_meta(c.get("record"))))),
        ("constants", conv_constants),
    ];
    run("conversations", &kinds);
}

// ───────── telegram-format ─────────

fn measured(messages: Vec<String>) -> JsValue {
    JsValue::object([("lengths", arr(messages.iter().map(|m| n(utf16_len(m))))), ("messages", strs(&messages))])
}

#[test]
fn golden_telegram_format() {
    let kinds: [(&str, Eval); 6] = [
        ("escape-html", |i| cases_of(i, |c| s(&escape_html(&text_of(c.get("text")))))),
        ("answer-messages", |i| {
            cases_of(i, |c| {
                let max = opt_num(c.get("max")).map_or(MAX_DEFAULT, |m| m as usize);
                measured(answer_messages(&text(get(c, "raw")), max))
            })
        }),
        ("focus-summary", |i| cases_of(i, |c| strs(&focus_summary(c.get("focus"), c.get("sub"))))),
        ("answer-summary", |i| cases_of(i, |c| strs(&answer_summary(c.get("answer"))))),
        ("card-text", |i| {
            cases_of(i, |c| {
                let lines: Option<Vec<String>> = c.get("lines").as_array().map(|l| l.iter().map(text_of).collect());
                let show = c.get("options").get("showHost").truthy();
                s(&card_text(c.get("card"), lines.as_deref(), c.get("session"), show))
            })
        }),
        ("source-text", |i| {
            cases_of(i, |c| {
                let max = opt_num(c.get("max")).map_or(MAX_DEFAULT, |m| m as usize);
                measured(source_text(&text_of(c.get("text")), max))
            })
        }),
    ];
    run("telegram-format", &kinds);
}

// ───────── live ─────────

struct Fake {
    started: Arc<Mutex<Vec<String>>>,
    stopped: Arc<Mutex<Vec<String>>>,
    senders: Arc<Mutex<HashMap<String, Sender>>>,
}

impl WatchProvider for Fake {
    fn host(&self) -> Option<&str> {
        None
    }
    fn owns(&self, id: &str) -> bool {
        id.starts_with("fake:")
    }
    fn check(&self, id: &str) -> Result<(), HttpError> {
        if id.contains("bad") { Err(HttpError::new(400, "bad id")) } else { Ok(()) }
    }
    fn watch(&self, id: &str, send: Sender) -> Stop {
        self.started.lock().unwrap().push(id.to_string());
        self.senders.lock().unwrap().insert(id.to_string(), send);
        let (stopped, senders, id) = (self.stopped.clone(), self.senders.clone(), id.to_string());
        Box::new(move || {
            stopped.lock().unwrap().push(id.clone());
            senders.lock().unwrap().remove(&id);
        })
    }
}

/// 구독 장부를 세우고 단계를 적용하는 시험 상태.
struct World {
    registry: WatchRegistry,
    received: Vec<(String, Arc<Mutex<Vec<JsValue>>>)>,
    stops: HashMap<String, Subscription>,
    errors: Vec<JsValue>,
}

impl World {
    fn subscribe(&mut self, step: usize, session: &str, name: &str) {
        let inbox: Arc<Mutex<Vec<JsValue>>> = Arc::default();
        self.received.retain(|(k, _)| k != name);
        self.received.push((name.to_string(), inbox.clone()));
        let send: Sender = Arc::new(move |ev| inbox.lock().unwrap().push(ev.clone()));
        match self.registry.watch(session, send) {
            Ok(sub) => {
                self.stops.insert(name.to_string(), sub);
            }
            Err(e) => self.errors.push(JsValue::object([
                ("step", n(step)),
                ("name", s(name)),
                ("status", JsValue::Number(f64::from(e.status))),
                ("message", s(&e.message)),
            ])),
        }
    }
}

fn watch_scenario(steps: &[JsValue]) -> JsValue {
    let started: Arc<Mutex<Vec<String>>> = Arc::default();
    let stopped: Arc<Mutex<Vec<String>>> = Arc::default();
    let senders: Arc<Mutex<HashMap<String, Sender>>> = Arc::default();
    let fake = Fake { started: started.clone(), stopped: stopped.clone(), senders: senders.clone() };
    let mut world = World {
        registry: WatchRegistry::new(vec![Arc::new(fake)], || "2026-12-02T00:00:00.000Z".to_string()),
        received: Vec::new(),
        stops: HashMap::new(),
        errors: Vec::new(),
    };
    for (step, st) in steps.iter().enumerate() {
        match text(get(st, "op")).as_str() {
            "subscribe" => world.subscribe(step, &text(get(st, "session")), &text(get(st, "name"))),
            "subscribe-many" => {
                let count = opt_num(get(st, "count")).expect("count") as usize;
                for i in 0..count {
                    world.subscribe(step, &text(get(st, "session")), &format!("{}{i}", text(get(st, "prefix"))));
                }
            }
            // 없는 이름이나 이미 멈춘 구독은 아무 일도 하지 않는다(`stops.get(name)?.()`).
            "unsubscribe" => {
                if let Some(sub) = world.stops.get(&text(get(st, "name"))) {
                    sub.stop();
                }
            }
            "emit" => {
                let send = senders.lock().unwrap().get(&text(get(st, "session"))).cloned().expect("감시 중인 세션");
                send(get(st, "event"));
            }
            other => panic!("모르는 단계 `{other}`"),
        }
    }
    let mut inboxes = JsObject::new();
    for (name, inbox) in &world.received {
        inboxes.set(name, arr(inbox.lock().unwrap().iter().cloned()));
    }
    let names = |v: &Arc<Mutex<Vec<String>>>| strs(&v.lock().unwrap());
    JsValue::object([
        ("received", JsValue::Object(inboxes)),
        ("errors", arr(world.errors.clone())),
        ("started", names(&started)),
        ("stopped", names(&stopped)),
    ])
}

fn watch_history(input: &JsValue) -> JsValue {
    let scenarios = list(input, "scenarios")
        .iter()
        .map(|sc| JsValue::object([("id", get(sc, "id").clone()), ("result", watch_scenario(list(sc, "steps")))]));
    JsValue::object([("scenarios", arr(scenarios))])
}

#[test]
fn golden_live() {
    let kinds: [(&str, Eval); 2] = [
        ("turn-ends", |i| cases_of(i, |c| arr(turn_ends(list(c, "events"))))),
        ("watch-history", watch_history),
    ];
    run("live", &kinds);
}
