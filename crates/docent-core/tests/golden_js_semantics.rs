mod common;

use std::cmp::Ordering;

use sha2::Digest;

use common::*;
use docent_core::evidence::{MarkOpts, SourceWriter, source_hash};
use docent_core::js::*;

fn sign(o: Ordering) -> JsValue {
    JsValue::Number(o as i32 as f64)
}

fn special(name: &str) -> f64 {
    match name {
        "-0" => -0.0,
        "NaN" => f64::NAN,
        "Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        other => panic!("unknown special number: {other}"),
    }
}

fn number_input(spec: &JsValue) -> f64 {
    match text(get(spec, "kind")).as_str() {
        "json" => num(&parse(&text(get(spec, "raw"))).unwrap()),
        "special" => special(&text(get(spec, "value"))),
        "expr" if text(get(spec, "expr")) == "0.1 + 0.2" => 0.1 + 0.2,
        _ => panic!("unknown number input: {spec:?}"),
    }
}

fn code_units(spec: &JsValue) -> JsStr {
    JsStr::from_units(list(spec, "units").iter().map(|u| num(u) as u16).collect())
}

fn coercion_input(spec: &JsValue) -> JsValue {
    match text(get(spec, "kind")).as_str() {
        "undefined" => JsValue::Undefined,
        "special" => JsValue::Number(special(&text(get(spec, "value")))),
        "array_with_undefined" => JsValue::Array(vec![JsValue::Null, JsValue::Undefined, s("a")]),
        "value" => get(spec, "value").clone(),
        _ => panic!("unknown coercion input: {spec:?}"),
    }
}

fn json_input(spec: &JsValue) -> JsValue {
    match text(get(spec, "kind")).as_str() {
        "code_units" => JsValue::String(code_units(spec)),
        "value" => get(spec, "value").clone(),
        "object_with_undefined" => {
            let arr = JsValue::Array(vec![
                JsValue::Number(1.0),
                JsValue::Undefined,
                JsValue::Null,
                s("x"),
            ]);
            JsValue::object([
                ("keep", JsValue::Number(1.0)),
                ("drop", JsValue::Undefined),
                ("arr", arr),
            ])
        }
        "deep_array" => {
            (0..num(get(spec, "depth")) as usize).fold(s("leaf"), |v, _| JsValue::Array(vec![v]))
        }
        "deep_object" => (0..num(get(spec, "depth")) as usize)
            .fold(JsValue::object([("leaf", JsValue::Bool(true))]), |v, _| {
                JsValue::object([("n", v)])
            }),
        _ => panic!("unknown json input: {spec:?}"),
    }
}

/// `<!-- docent-source {json} -->\n…` 의 json.
fn header_json(block: &str) -> &str {
    block
        .strip_prefix("<!-- docent-source ")
        .and_then(|b| b.split_once(" -->\n"))
        .expect("docent-source header")
        .0
}

fn key_order(input: &JsValue) -> Vec<JsValue> {
    list(input, "cases")
        .iter()
        .map(|c| {
            let obj = parse(&text(get(c, "rawJson"))).unwrap();
            let o = obj.as_object().unwrap();
            let first = o
                .iter()
                .map(|(_, v)| v)
                .find(|v| v.as_str().is_some())
                .cloned()
                .unwrap_or(JsValue::Null);
            JsValue::object([
                ("id", get(c, "id").clone()),
                (
                    "keys",
                    JsValue::Array(o.iter().map(|(k, _)| JsValue::String(k.clone())).collect()),
                ),
                ("json", s(&stringify(&obj).unwrap())),
                ("firstStringValue", first),
            ])
        })
        .collect()
}

fn number_to_string_cases(input: &JsValue) -> Vec<JsValue> {
    list(input, "cases")
        .iter()
        .map(|c| {
            let x = number_input(get(c, "input"));
            JsValue::object([
                ("id", get(c, "id").clone()),
                ("string", s(&number_to_string(x))),
                ("json", s(&stringify(&JsValue::Number(x)).unwrap())),
            ])
        })
        .collect()
}

fn json_stringify(input: &JsValue) -> Vec<JsValue> {
    list(input, "cases")
        .iter()
        .map(|c| {
            let v = json_input(get(c, "input"));
            let json = stringify(&v).unwrap();
            let mut out = JsObject::new();
            out.set("id", get(c, "id").clone());
            out.set("json", s(&json));
            if get_opt(c, "withMetaEscape") {
                let agent = text(&v);
                let mut mark = SourceWriter::new("golden:meta", Some(&agent));
                let original = JsValue::object([("id", s("m1"))]);
                let opts = MarkOpts {
                    role: Some("user"),
                    original: Some(&original),
                    ..Default::default()
                };
                let block = mark.mark(&JsValue::object([("id", s("m1"))]), "body", opts);
                out.set("sourceWriterMetaJson", s(header_json(&block)));
            }
            if get_opt(c, "withHash") {
                out.set("sha256", s(&source_hash(&json)));
            }
            JsValue::Object(out)
        })
        .collect()
}

fn get_opt(c: &JsValue, key: &str) -> bool {
    matches!(c.get(key), JsValue::Bool(true))
}

fn utf16_slice(input: &JsValue) -> JsValue {
    let slices = list(input, "slices").iter().map(|c| {
        let full = JsStr::from(text(get(c, "text")).as_str());
        let end = match c.get("end") {
            JsValue::Number(e) => Some(*e as i64),
            _ => None,
        };
        let raw = full.slice(num(get(c, "start")) as i64, end);
        let utf8 = raw.to_utf8_lossy();
        // Node 가 JS 문자열을 그대로 UTF-8 로 해시할 때와 같게, 코드 단위를 직접 바이트로 바꾼다(짝 없는 서로게이트는 EF BF BD).
        let mut raw_bytes = Vec::new();
        for r in char::decode_utf16(raw.units().iter().copied()) {
            match r {
                Ok(c) => raw_bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
                Err(_) => raw_bytes.extend_from_slice(&[0xEF, 0xBF, 0xBD]),
            }
        }
        let hex = |bytes: &[u8]| -> String {
            sha2::Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        };
        let (raw_hash, utf8_hash) = (hex(&raw_bytes), source_hash(&utf8));
        JsValue::object([
            ("id", get(c, "id").clone()),
            ("inputUtf16Length", n(full.len())),
            ("sliceUtf16Length", n(raw.len())),
            ("utf8", s(&utf8)),
            ("utf8Utf16Length", n(utf16_len(&utf8))),
            ("rawSha256", s(&raw_hash)),
            ("utf8Sha256", s(&utf8_hash)),
            ("hashesMatch", JsValue::Bool(raw_hash == utf8_hash)),
        ])
    });
    let clips = list(input, "clips").iter().map(|c| {
        let full = JsStr::from(text(get(c, "text")).as_str());
        let max = num(get(c, "max")) as i64;
        let mut raw = full.clone();
        if full.len() as i64 > max {
            raw = full.slice(0, Some(max));
            raw.push_str("\n…(잘림)");
        }
        let utf8 = raw.to_utf8_lossy();
        let id = text(get(c, "id"));
        let entry = JsValue::object([("id", s(&id)), ("timestamp", s("2026-03-01T00:00:00.000Z"))]);
        let original = JsValue::object([("id", s(&id))]);
        let block = SourceWriter::new("golden:utf16", None).mark(
            &entry,
            &utf8,
            MarkOpts {
                role: Some("user"),
                original: Some(&original),
                ..Default::default()
            },
        );
        let meta = parse(header_json(&block)).unwrap();
        JsValue::object([
            ("id", s(&id)),
            ("clippedUtf16Length", n(raw.len())),
            ("utf8", s(&utf8)),
            ("metaLength", meta.get("length").clone()),
            ("metaHash", meta.get("hash").clone()),
            ("utf8Sha256", s(&source_hash(&utf8))),
        ])
    });
    JsValue::object([
        ("slices", JsValue::Array(slices.collect())),
        ("clips", JsValue::Array(clips.collect())),
    ])
}

fn string_coercion(input: &JsValue) -> Vec<JsValue> {
    list(input, "cases")
        .iter()
        .map(|c| {
            JsValue::object([
                ("id", get(c, "id").clone()),
                (
                    "result",
                    JsValue::String(to_js_string(&coercion_input(get(c, "input")))),
                ),
            ])
        })
        .collect()
}

fn whitespace_trim(input: &JsValue) -> JsValue {
    let chars = list(input, "chars").iter().map(|c| {
        let cp = num(get(c, "codePoint")) as u32;
        let ch = char::from_u32(cp).unwrap();
        JsValue::object([
            ("id", get(c, "id").clone()),
            ("codePoint", n(cp as usize)),
            (
                "isJsWhitespace",
                JsValue::Bool(u16::try_from(cp).is_ok_and(is_js_space)),
            ),
            (
                "trimmedEmpty",
                JsValue::Bool(trim(&ch.to_string()).is_empty()),
            ),
        ])
    });
    let strings = list(input, "strings").iter().map(|c| {
        let t = text(get(c, "text"));
        JsValue::object([
            ("id", get(c, "id").clone()),
            ("trim", s(trim(&t))),
            ("trimStart", s(trim_start(&t))),
            ("trimEnd", s(trim_end(&t))),
            ("collapse", s(&collapse_whitespace(&t))),
        ])
    });
    JsValue::object([
        ("chars", JsValue::Array(chars.collect())),
        ("strings", JsValue::Array(strings.collect())),
    ])
}

fn texts(v: &JsValue, key: &str) -> Vec<String> {
    list(v, key).iter().map(text).collect()
}

fn pairs(v: &JsValue, cmp: fn(&str, &str) -> Ordering) -> JsValue {
    JsValue::Array(
        list(v, "pairs")
            .iter()
            .map(|p| {
                let (a, b) = (
                    text(&p.as_array().unwrap()[0]),
                    text(&p.as_array().unwrap()[1]),
                );
                JsValue::object([("a", s(&a)), ("b", s(&b)), ("sign", sign(cmp(&a, &b)))])
            })
            .collect(),
    )
}

fn sorted(mut items: Vec<String>, cmp: fn(&str, &str) -> Ordering) -> JsValue {
    items.sort_by(|a, b| cmp(a, b));
    strings(items)
}

fn locale_compare_ko_cases(input: &JsValue) -> JsValue {
    JsValue::object([
        ("sorted", sorted(texts(input, "items"), locale_compare_ko)),
        ("pairs", pairs(input, locale_compare_ko)),
    ])
}

fn locale_compare_root_cases(input: &JsValue) -> JsValue {
    JsValue::object([
        (
            "sortedTimestamps",
            sorted(texts(input, "timestamps"), locale_compare_root),
        ),
        (
            "sortedHexIds",
            sorted(texts(input, "hexIds"), locale_compare_root),
        ),
        (
            "sortedAlnum",
            sorted(texts(input, "alnum"), locale_compare_root),
        ),
        ("pairs", pairs(input, locale_compare_root)),
    ])
}

fn default_sort(input: &JsValue) -> JsValue {
    let by_string = sorted(texts(input, "strings"), cmp_utf16);
    let mut numbers: Vec<f64> = list(input, "numbers").iter().map(num).collect();
    numbers.sort_by(|a, b| cmp_utf16(&number_to_string(*a), &number_to_string(*b)));
    JsValue::object([
        ("sortedStrings", by_string.clone()),
        (
            "sortedNumbersAsDefault",
            JsValue::Array(numbers.into_iter().map(JsValue::Number).collect()),
        ),
        ("sortedByLessThan", by_string),
    ])
}

fn mtime_iso(input: &JsValue) -> JsValue {
    let ms = list(input, "mtimeMs").iter().map(|c| {
        let rounded = js_round(num(get(c, "ms")));
        JsValue::object([
            ("id", get(c, "id").clone()),
            (
                "roundedMs",
                JsValue::Number(if rounded == 0.0 { 0.0 } else { rounded }),
            ),
            ("iso", s(&to_iso_string(rounded).unwrap())),
        ])
    });
    let antigravity = list(input, "antigravityTimes").iter().map(|c| {
        // String(value ?? "").replace(" ", "T")
        let value = get(c, "value");
        let t = if value.is_nullish() {
            String::new()
        } else {
            text(&JsValue::String(to_js_string(value)))
        };
        JsValue::object([
            ("id", get(c, "id").clone()),
            ("iso", s(&iso_or_epoch(&t.replacen(' ', "T", 1)))),
        ])
    });
    JsValue::object([
        ("mtimeMs", JsValue::Array(ms.collect())),
        ("antigravityIso", JsValue::Array(antigravity.collect())),
    ])
}

#[test]
fn every_js_semantics_golden_matches() {
    let mut files = 0;
    let mut cases = 0;
    for path in json_files(&golden_dir("js-semantics")) {
        let doc = load(&path);
        let input = get(&doc, "input");
        let expected = get(&doc, "expected");
        let op = text(get(&doc, "operation"));
        let actual = match op.as_str() {
            "key-order" => JsValue::Array(key_order(input)),
            "number-to-string" => JsValue::Array(number_to_string_cases(input)),
            "json-stringify" => JsValue::Array(json_stringify(input)),
            "utf16-slice" => utf16_slice(input),
            "string-coercion" => JsValue::Array(string_coercion(input)),
            "whitespace-trim" => whitespace_trim(input),
            "locale-compare-ko" => locale_compare_ko_cases(input),
            "locale-compare-root" => locale_compare_root_cases(input),
            "default-sort" => default_sort(input),
            "mtime-iso" => mtime_iso(input),
            other => panic!("{}: 모르는 operation `{other}`", path.display()),
        };
        assert_same(&actual, expected, &op);
        files += 1;
        cases += count_cases(expected);
    }
    assert_eq!(files, 10, "js-semantics 골든 파일 수");
    eprintln!("js-semantics: {files} files, {cases} case entries matched");
}

/// 최상위 배열 항목 수, 객체면 안쪽 배열 항목 수의 합.
fn count_cases(expected: &JsValue) -> usize {
    match expected {
        JsValue::Array(a) => a.len(),
        JsValue::Object(o) => o
            .iter()
            .map(|(_, v)| v.as_array().map_or(0, Vec::len))
            .sum(),
        _ => 0,
    }
}
