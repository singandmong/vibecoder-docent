/// ECMAScript `Number::toString(x)` (10진). `String(n)` 과 `JSON.stringify(n)` 의 숫자 부분.
/// 가장 짧은 자릿수가 둘일 때 짝수 쪽을 고르는 규칙까지 `ryu-js` 가 지킨다.
pub fn number_to_string(x: f64) -> String {
    ryu_js::Buffer::new().format(x).to_owned()
}
