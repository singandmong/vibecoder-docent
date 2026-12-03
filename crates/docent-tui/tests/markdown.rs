//! 터미널 Markdown 중 골든으로 만들 수 없는 것: 색과 SGR 모양, 여백, 캐시 (0.x `terminal-markdown.test.mjs` 37, 129).
use docent_tui::env::Env;
use docent_tui::markdown::Markdown;
use docent_tui::theme::Theme;
use docent_tui::width::visible_width;

const RICH: &str = "# 제목\n\n**굵게**와 `코드` 그리고 [링크](https://example.com)가 섞인 문단입니다.\n\n> 인용문입니다.\n\n```js\nconst answer = 42;\n```\n\n| 이름 | 값 |\n| --- | --- |\n| 가 | 1 |";

fn colored() -> Theme {
    Theme::new(&Env::from_pairs([("COLORTERM", "truecolor"), ("TERM", "xterm-256color")]))
}

fn find<'a>(rows: &'a [String], needle: &str) -> &'a str {
    rows.iter().find(|row| row.contains(needle)).unwrap_or_else(|| panic!("{needle} 줄이 없다: {rows:?}"))
}

#[test]
fn rows_carry_omp_colors_attributes_and_the_single_column_margin() {
    let rows = Markdown::new(colored()).render(RICH, 60);
    let heading = find(&rows, "제목");
    assert!(heading.contains("\x1b[38;2;0;180;255m") && heading.contains("\x1b[1m") && heading.contains("\x1b[4m"), "{heading:?}");
    assert!(find(&rows, "코드").contains("\x1b[38;2;0;255;136m"), "인라인 코드는 초록");
    assert!(find(&rows, "인용문").contains("\x1b[3m"), "인용은 기울임");
    assert!(find(&rows, "const answer").contains("\x1b[38;2;156;163;176m"), "코드 블록은 흐린 색");
    assert!(find(&rows, "이름").contains("\x1b[1m"), "표 머리는 굵게");
    assert_eq!(visible_width(find(&rows, "굵게")), 60, "본문 줄은 폭까지 채운다");
    assert!(rows.iter().all(|row| visible_width(row) <= 60 && row.starts_with(' ')));
}

#[test]
fn the_cache_returns_the_same_rows_and_stays_bounded() {
    let markdown = Markdown::with_cache_size(colored(), 2);
    let first = markdown.render(RICH, 60);
    assert_eq!(markdown.render(RICH, 60), first);
    for i in 0..5 {
        let rows = markdown.render(&format!("고유한 단락 {i} 내용"), 40);
        assert!(rows.concat().contains(&format!("고유한 단락 {i}")));
    }
    assert_eq!(markdown.render(RICH, 60), first, "밀려난 글도 같은 줄로 다시 그려진다");
    assert!(markdown.render(RICH, 30).len() >= first.len());
}
