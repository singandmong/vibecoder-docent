mod common;

use std::collections::BTreeMap;

use common::*;
use docent_core::js::JsValue;
use docent_core::questions::{Question, ask_question_lines, questions_of};

fn card(q: &Question) -> JsValue {
    JsValue::object([
        ("header", JsValue::String(q.header.clone())),
        ("question", JsValue::String(q.question.clone())),
        (
            "options",
            JsValue::Array(
                q.options
                    .iter()
                    .map(|o| {
                        JsValue::object([
                            ("label", JsValue::String(o.label.clone())),
                            ("description", JsValue::String(o.description.clone())),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("multi", JsValue::Bool(q.multi)),
        ("recommended", JsValue::Number(q.recommended as f64)),
    ])
}

#[test]
fn every_question_golden_matches() {
    let mut per_host: BTreeMap<String, usize> = BTreeMap::new();
    for path in json_files(&golden_dir("questions")) {
        let doc = load(&path);
        let input = get(&doc, "input");
        let (host, tool) = (text(get(input, "host")), text(get(input, "tool")));
        assert_eq!(
            path.parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap(),
            host,
            "{}: 폴더와 host 가 달라요",
            path.display()
        );
        let result = questions_of(&host, &tool, get(input, "args"));
        let actual = JsValue::object([
            (
                "questions",
                JsValue::Array(result.questions.iter().map(card).collect()),
            ),
            ("unrecognized", JsValue::Bool(result.unrecognized)),
            ("lines", strings(ask_question_lines(&result.questions))),
        ]);
        assert_same(&actual, get(&doc, "expected"), &path.display().to_string());
        *per_host.entry(host).or_default() += 1;
    }
    let total: usize = per_host.values().sum();
    assert_eq!(total, 34, "questions 골든 파일 수");
    eprintln!("questions: {total} cases passed {per_host:?}");
}
