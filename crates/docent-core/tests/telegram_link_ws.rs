// 링크 주소 정규식은 JS 의 \s 를 쓴다: U+FEFF 는 공백이라 링크가 안 되고, U+0085 는 공백이 아니라 링크가 된다(node 결과).
use docent_core::telegram_format::answer_messages;

#[test]
fn link_url_uses_js_whitespace() {
    let feff = answer_messages("✅ 결론 [a](https://x\u{FEFF}y) 끝", 3800).join("");
    assert!(!feff.contains("<a href"), "{feff}");
    let nel = answer_messages("✅ 결론 [a](https://x\u{85}y) 끝", 3800).join("");
    assert!(nel.contains("<a href"), "{nel}");
}
