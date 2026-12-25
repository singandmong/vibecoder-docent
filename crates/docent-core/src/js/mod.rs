//! JS 의미론 (계획 §3.1). 전사 글을 만지는 모든 코드가 이 모듈만 쓴다.
//! 어댑터가 `str::trim`, `serde_json::to_string`, 정규식 `\s` 를 직접 부르지 않는다.
//!
//! 문자열 모델: `&str`/`String` 은 UTF-8(짝 없는 서로게이트 없음), `JsStr` 은 UTF-16 코드 단위 그대로(짝 없는 서로게이트 보존).
//! 짝 없는 서로게이트를 UTF-8 로 내리면 U+FFFD 한 글자(길이 1 유지)가 된다. Node 의 UTF-8 인코딩과 같다.
mod collate;
mod date;
mod json;
mod number;
mod string;
mod value;

pub use collate::{locale_compare_ko, locale_compare_root};
pub use date::local_offset_at;
pub use date::{
    date_parse, iso_or_epoch, js_round, local_fields, local_offset_min, parse_iso_date,
    to_iso_string,
};
pub use json::{JsonError, parse, quote, stringify, stringify_indent};
pub use number::number_to_string;
pub use string::{
    JS_WS_CLASS, JsStr, ci, cmp_utf16, collapse_whitespace, is_js_space, prefix16, slice16, trim,
    trim_end, trim_start, utf16_len,
};
pub use value::{JsObject, JsValue, object_prototype_member, to_js_string};
