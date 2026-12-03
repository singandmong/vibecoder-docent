//! Node 는 100만 단계 중첩도 읽고 쓴다. 8MB 스택 스레드에서 parse → stringify → drop 이 스택을 넘치지 않아야 한다.
use docent_core::js::{parse, stringify};

const DEPTH: usize = 1_000_000;

fn on_8mb_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn million_level_arrays_round_trip() {
    on_8mb_stack(|| {
        let text = format!("{}1{}", "[".repeat(DEPTH), "]".repeat(DEPTH));
        let value = parse(&text).unwrap();
        assert!(stringify(&value).unwrap() == text);
    });
}

#[test]
fn million_level_objects_round_trip() {
    on_8mb_stack(|| {
        let text = format!("{}1{}", "{\"a\":".repeat(DEPTH), "}".repeat(DEPTH));
        let value = parse(&text).unwrap();
        assert!(stringify(&value).unwrap() == text);
    });
}

#[test]
fn mixed_nesting_keeps_order_and_skips_undefined_like_json_stringify() {
    let value = parse(r#"{"b":[{"2":1,"0":[]},null],"a":{}}"#).unwrap();
    assert_eq!(
        stringify(&value).unwrap(),
        r#"{"b":[{"0":[],"2":1},null],"a":{}}"#
    );
}
