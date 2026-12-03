mod common;

use common::*;
use docent_core::ask_request::{fingerprint, parse_ask, request_key, request_signature};
use docent_core::evidence::{
    MarkOpts, Prepared, Source, SourceWriter, extract_citations, frames, prepare_evidence,
    resolve_evidence, retain_evidence, source_hash, source_identity, source_key, source_version,
    utf16_offset,
};
use docent_core::js::{JsValue, parse, stringify, to_js_string, utf16_len};

/// 이 단계(S1)에서 건너뛰는 사례. 이유와 함께 적는다. 비어 있으면 모두 시험한다.
const SKIPPED: &[(&str, &str, &str)] = &[];

fn is_skipped(file: &str, case: &str) -> bool {
    SKIPPED.iter().any(|(f, c, _)| *f == file && *c == case)
}

fn header_meta(block: &str) -> JsValue {
    let json = block
        .strip_prefix("<!-- docent-source ")
        .and_then(|b| b.split_once(" -->\n"))
        .expect("docent-source header")
        .0;
    parse(json).unwrap()
}

fn source_hash_and_keys(input: &JsValue) -> JsValue {
    let hashes = list(input, "hashes").iter().map(|c| {
        let t = text(get(c, "text"));
        JsValue::object([
            ("id", get(c, "id").clone()),
            ("sha256", s(&source_hash(&t))),
            ("utf16Length", n(utf16_len(&t))),
        ])
    });
    let streams = list(input, "streams").iter().map(|stream| {
        let namespace = text(get(stream, "namespace"));
        let agent = stream.get("agent").as_str().map(|a| a.to_utf8_lossy());
        let session_id = text(get(stream, "sessionId"));
        let mut mark = SourceWriter::new(&namespace, agent.as_deref());
        let records = list(stream, "calls").iter().map(|call| {
            let id = get(call, "id").clone();
            let entry = match call.get("rawEntryJson") {
                JsValue::Undefined => get(call, "entry").clone(),
                raw => parse(&text(raw)).unwrap(),
            };
            let original = match (call.get("rawOriginalJson"), call.get("original")) {
                (JsValue::Undefined, JsValue::Undefined) => None,
                (JsValue::Undefined, v) => Some(v.clone()),
                (raw, _) => Some(parse(&text(raw)).unwrap()),
            };
            let role = call.get("role").as_str().map(|r| r.to_utf8_lossy());
            let part = call.get("part").as_str().map(|r| r.to_utf8_lossy());
            let timestamp = match call.get("timestamp") {
                JsValue::Undefined => None,
                t => Some(t.clone()),
            };
            let body = text(get(call, "body"));
            let opts = MarkOpts {
                role: role.as_deref(),
                part: part.as_deref(),
                original: original.as_ref(),
                timestamp: timestamp.as_ref(),
            };
            let Some(block) = mark.mark_parts(&entry, &body, opts) else {
                return JsValue::object([
                    ("id", id),
                    ("skipped", JsValue::Bool(true)),
                    ("block", s("")),
                ]);
            };
            // 중간값을 따로 다시 계산해 meta.key 와 맞는지 단언한다.
            let message = entry.get("message");
            let default_original = message.or(&entry);
            let version = source_version(original.as_ref().unwrap_or(default_original));
            assert_eq!(version, block.version);
            let message_id = entry.get("uuid").or(entry.get("id")).or(message.get("id"));
            let identity_id = if message_id.is_nullish() {
                s(&version)
            } else {
                message_id.clone()
            };
            let identity = source_identity(
                &namespace,
                agent.as_deref(),
                &identity_id,
                part.as_deref().unwrap_or("message"),
            );
            assert_eq!(identity, block.identity);
            let meta = header_meta(&block.block);
            assert_eq!(
                &JsValue::str(&source_key(&identity, &version, block.occurrence)),
                meta.get("key"),
                "meta.key mismatch"
            );
            let prepared = prepare_evidence(&block.block, &session_id).unwrap();
            assert_eq!(prepared.sources.len(), 1, "expected 1 prepared source");
            JsValue::object([
                ("id", id),
                ("skipped", JsValue::Bool(false)),
                ("version", s(&version)),
                ("identity", s(&identity)),
                ("occurrence", n(block.occurrence as usize)),
                ("key", meta.get("key").clone()),
                ("hash", meta.get("hash").clone()),
                ("length", meta.get("length").clone()),
                ("refId", s(&prepared.sources[0].id)),
                ("meta", meta),
                ("block", s(&block.block)),
            ])
        });
        JsValue::object([
            ("id", get(stream, "id").clone()),
            ("records", JsValue::Array(records.collect())),
        ])
    });
    JsValue::object([
        ("hashes", JsValue::Array(hashes.collect())),
        ("streams", JsValue::Array(streams.collect())),
    ])
}

fn source_ids(p: &Prepared) -> JsValue {
    strings(p.sources.iter().map(|s| s.id.as_str()))
}

fn sources_js(sources: &[Source]) -> JsValue {
    JsValue::Array(sources.iter().map(Source::to_js).collect())
}

/// `{{refN}}` 를 N 번째 근거 id 로(없으면 0 이 40개).
fn expand_refs(template: &str, ids: &[&str]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(at) = rest.find("{{ref") {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 5..];
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        match (digits > 0)
            .then(|| tail[digits..].strip_prefix("}}"))
            .flatten()
        {
            Some(after) => {
                let index: usize = tail[..digits].parse().unwrap();
                out.push_str(
                    ids.get(index)
                        .copied()
                        .unwrap_or(&format!("s_{}", "0".repeat(40))),
                );
                rest = after;
            }
            None => {
                out.push_str("{{ref");
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

fn ref_id_and_frames(input: &JsValue) -> JsValue {
    let (session_id, marked) = (
        text(get(input, "sessionId")),
        text(get(input, "markedMarkdown")),
    );
    let (legacy_session, legacy_md) = (
        text(get(input, "legacySessionId")),
        text(get(input, "legacyMarkdown")),
    );
    let prepared = prepare_evidence(&marked, &session_id).unwrap();
    let parsed_frames = frames(&prepared.transcript).into_iter().map(|f| {
        let mut o = docent_core::js::JsObject::new();
        if let Some(r) = f.reference {
            o.set("ref", s(r));
        }
        o.set("start", n(utf16_offset(&prepared.transcript, f.start)));
        o.set("end", n(utf16_offset(&prepared.transcript, f.end)));
        o.set("meta", f.meta.clone());
        o.set("textLength", n(utf16_len(f.text)));
        JsValue::Object(o)
    });
    let legacy = prepare_evidence(&legacy_md, &legacy_session).unwrap();
    let last = prepared.sources.last().unwrap();
    let retained = retain_evidence(
        &prepared,
        &format!(
            "{}{}\n",
            text(get(input, "retainedSlicePrefix")),
            last.block
        ),
    );
    let ids: Vec<&str> = prepared.sources.iter().map(|s| s.id.as_str()).collect();
    let citation_cases = list(input, "citationCases").iter().map(|c| {
        let extracted =
            extract_citations(&expand_refs(&text(get(c, "rawTemplate")), &ids), &prepared);
        let result = JsValue::object([
            ("raw", s(&extracted.raw)),
            (
                "citations",
                JsValue::Array(
                    extracted
                        .citations
                        .iter()
                        .map(|c| c.citation_js())
                        .collect(),
                ),
            ),
        ]);
        JsValue::object([("id", get(c, "id").clone()), ("result", result)])
    });
    let missing = format!("s_{}", "f".repeat(40));
    let resolve = |id: &str, reference: &str, md: &str, sid: &str| {
        JsValue::object([
            ("id", s(id)),
            ("ref", s(reference)),
            ("result", resolve_evidence(md, sid, reference).unwrap()),
        ])
    };
    let resolve_cases = [
        resolve("first-source", ids[0], &marked, &session_id),
        resolve("middle-source-with-neighbors", ids[2], &marked, &session_id),
        resolve("long-selected-truncated", ids[3], &marked, &session_id),
        resolve(
            "legacy-source",
            &legacy.sources[0].id,
            &legacy_md,
            &legacy_session,
        ),
        resolve("missing-valid-format", &missing, &marked, &session_id),
        resolve("invalid-format", "not-a-ref", &marked, &session_id),
    ];
    JsValue::object([
        (
            "marked",
            JsValue::object([
                ("transcript", s(&prepared.transcript)),
                ("sourceIds", source_ids(&prepared)),
                ("sources", sources_js(&prepared.sources)),
                ("frames", JsValue::Array(parsed_frames.collect())),
            ]),
        ),
        (
            "legacy",
            JsValue::object([
                ("transcript", s(&legacy.transcript)),
                ("sourceIds", source_ids(&legacy)),
                ("sources", sources_js(&legacy.sources)),
            ]),
        ),
        ("retainedSourceIds", source_ids(&retained)),
        ("citationCases", JsValue::Array(citation_cases.collect())),
        ("resolveCases", JsValue::Array(resolve_cases.into())),
    ])
}

fn request_signature_cases(input: &JsValue) -> JsValue {
    let signatures = list(input, "signatures").iter().map(|c| {
        let payload = match c.get("rawJson") {
            JsValue::Undefined => get(c, "payload").clone(),
            raw => parse(&text(raw)).unwrap(),
        };
        JsValue::object([
            ("id", get(c, "id").clone()),
            ("serialized", s(&stringify(&payload).unwrap())),
            ("signature", s(&request_signature(&payload))),
        ])
    });
    let ask_open = list(input, "askOpenCases").iter().map(|c| {
        let req = parse_ask(get(c, "rawRequest")).unwrap();
        let focus = req.focus.as_ref().map_or(JsValue::Null, |f| {
            JsValue::object([
                ("label", JsValue::String(f.label.clone())),
                ("text", JsValue::String(f.text.clone())),
            ])
        });
        let meta = JsValue::object([
            ("sessionId", JsValue::String(req.id.clone())),
            ("question", JsValue::String(req.question.clone())),
            ("focus", focus),
            ("auto", JsValue::Bool(req.auto)),
            (
                "difficulty",
                req.difficulty.as_deref().map_or(JsValue::Null, s),
            ),
            ("style", req.style.as_deref().map_or(JsValue::Null, s)),
        ]);
        JsValue::object([
            ("id", get(c, "id").clone()),
            ("signature", s(&req.signature())),
            ("normalizedMeta", meta),
        ])
    });
    let keys = list(input, "requestKeys").iter().map(|c| {
        let key = request_key(&text(get(c, "profileId")), get(c, "requestId")).unwrap();
        JsValue::object([("id", get(c, "id").clone()), ("key", s(&key))])
    });
    let prints = list(input, "fingerprints").iter().map(|c| {
        JsValue::object([
            ("id", get(c, "id").clone()),
            ("sha256", s(&fingerprint(&text(get(c, "text"))))),
        ])
    });
    JsValue::object([
        ("signatures", JsValue::Array(signatures.collect())),
        ("askOpenCases", JsValue::Array(ask_open.collect())),
        ("requestKeys", JsValue::Array(keys.collect())),
        ("fingerprints", JsValue::Array(prints.collect())),
    ])
}

#[test]
fn every_evidence_golden_matches() {
    let mut files = 0;
    for path in json_files(&golden_dir("evidence")) {
        let doc = load(&path);
        let file = path.file_name().unwrap().to_str().unwrap().to_string();
        assert!(!is_skipped(&file, "*"), "파일 전체 건너뛰기는 쓰지 않아요");
        let input = get(&doc, "input");
        let op = text(get(&doc, "operation"));
        let actual = match op.as_str() {
            "source-hash-and-keys" => source_hash_and_keys(input),
            "ref-id-and-frames" => ref_id_and_frames(input),
            "request-signature" => request_signature_cases(input),
            other => panic!("{file}: 모르는 operation `{other}`"),
        };
        assert_same(&actual, get(&doc, "expected"), &op);
        files += 1;
    }
    assert_eq!(files, 3, "evidence 골든 파일 수");
    assert!(
        SKIPPED.is_empty(),
        "건너뛴 사례가 있으면 이유와 함께 보고해야 해요"
    );
    // to_js_string 은 정규식 검사에도 쓰이므로 여기서 한 번 더 고정한다.
    assert_eq!(
        to_js_string(&JsValue::Undefined).to_utf8_lossy(),
        "undefined"
    );
    eprintln!("evidence: {files} files matched");
}
