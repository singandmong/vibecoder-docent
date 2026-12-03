//! 입력 해석기 중 골든으로 만들 수 없는 것: 시계 주입(ESC 대기), 바이트 읽기, UTF-16 길이 한도.
use docent_tui::input::{ESCAPE_WAIT, Event, Key, TerminalInput};

fn paste(chunks: &[&str]) -> Vec<Event> {
    let mut input = TerminalInput::new();
    chunks.iter().flat_map(|chunk| input.feed(chunk)).collect()
}

#[test]
fn a_lone_escape_becomes_a_key_only_after_the_wait_and_the_caller_owns_the_clock() {
    let mut input = TerminalInput::new();
    assert!(input.feed("\u{1b}").is_empty());
    assert!(input.waiting(), "호출자는 {ESCAPE_WAIT:?} 뒤에 flush_timeout 을 부른다");
    assert_eq!(input.flush_timeout(), [Event::Key(Key::Escape)]);
    assert!(!input.waiting());
    assert!(input.flush_timeout().is_empty(), "기다리지 않을 때 시간이 지나도 아무 일도 없다");
}

#[test]
fn the_rest_of_a_sequence_arriving_in_time_cancels_the_wait() {
    let mut input = TerminalInput::new();
    input.feed("\u{1b}");
    assert_eq!(input.feed("[A"), [Event::Key(Key::Up)]);
    assert!(!input.waiting());
    assert!(input.flush_timeout().is_empty());
}

#[test]
fn an_unfinished_control_sequence_is_dropped_at_the_timeout_not_typed() {
    let mut input = TerminalInput::new();
    input.feed("\u{1b}[1;");
    assert!(input.waiting());
    assert!(input.flush_timeout().is_empty());
    assert_eq!(input.feed("a"), [Event::Text("a".into())]);
}

#[test]
fn raw_bytes_split_inside_a_utf8_character_are_joined_and_broken_bytes_become_replacement_characters() {
    let mut input = TerminalInput::new();
    let bytes = "한".as_bytes();
    assert!(input.feed_bytes(&bytes[..2]).is_empty());
    assert_eq!(input.feed_bytes(&bytes[2..]), [Event::Text("한".into())]);
    assert_eq!(input.feed_bytes(&[b'a', 0xff, b'b']), [Event::Text("a".into()), Event::Text("\u{fffd}".into()), Event::Text("b".into())]);
    assert_eq!(input.feed_bytes(b"\x1b[B"), [Event::Key(Key::Down)]);
}

#[test]
fn the_paste_limit_counts_utf16_units_like_the_0x_parser() {
    let emoji = "\u{1f600}";
    let ok = paste(&["\u{1b}[200~", &emoji.repeat(16_000), "\u{1b}[201~"]);
    assert!(matches!(&ok[..], [Event::Paste { too_large: false, text }] if text.chars().count() == 16_000));
    let big = paste(&["\u{1b}[200~", &emoji.repeat(16_001), "\u{1b}[201~"]);
    assert_eq!(big, [Event::Paste { text: String::new(), too_large: true }]);
}
