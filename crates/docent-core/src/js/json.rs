use std::fmt;

use super::number::number_to_string;
use super::string::JsStr;
use super::value::{JsObject, JsValue};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError(pub String);

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "JSON 읽기 오류: {}", self.0)
    }
}
impl std::error::Error for JsonError {}

fn push_unit_escaped(out: &mut String, unit: u16) {
    match unit {
        0x22 => out.push_str("\\\""),
        0x5C => out.push_str("\\\\"),
        0x08 => out.push_str("\\b"),
        0x0C => out.push_str("\\f"),
        0x0A => out.push_str("\\n"),
        0x0D => out.push_str("\\r"),
        0x09 => out.push_str("\\t"),
        u if u < 0x20 || (0xD800..=0xDFFF).contains(&u) => {
            out.push_str(&format!("\\u{u:04x}"));
        }
        u => out.push(char::from_u32(u32::from(u)).expect("non-surrogate BMP unit")),
    }
}

fn needs_escape(c: char) -> bool {
    (c as u32) < 0x20 || c == '"' || c == '\\'
}

fn quote_units(units: &[u16], out: &mut String) {
    out.push('"');
    for r in char::decode_utf16(units.iter().copied()) {
        match r {
            Ok(c) if !needs_escape(c) => out.push(c),
            Ok(c) => push_unit_escaped(out, c as u32 as u16),
            Err(e) => push_unit_escaped(out, e.unpaired_surrogate()),
        }
    }
    out.push('"');
}

/// `JSON.stringify(str)`.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if needs_escape(c) {
            push_unit_escaped(&mut out, c as u32 as u16);
        } else {
            out.push(c);
        }
    }
    out.push('"');
    out
}

/// 열린 배열이나 객체 하나의 진행 상태. 깊이는 힙 위의 스택으로 센다(스택 오버플로 없음, Node 처럼 제한 없음).
enum Open<'a> {
    Array(std::slice::Iter<'a, JsValue>, bool),
    Object(std::slice::Iter<'a, (JsStr, JsValue)>, bool),
}

/// `undefined` 가 아닌 값을 쓴다. 배열과 객체는 여는 괄호만 쓰고 스택에 올린다.
fn write_start<'a>(v: &'a JsValue, out: &mut String, stack: &mut Vec<Open<'a>>) {
    match v {
        JsValue::Undefined | JsValue::Null => out.push_str("null"),
        JsValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JsValue::Number(n) if n.is_finite() => out.push_str(&number_to_string(*n)),
        JsValue::Number(_) => out.push_str("null"),
        JsValue::String(s) => quote_units(s.units(), out),
        JsValue::Array(items) => {
            out.push('[');
            stack.push(Open::Array(items.iter(), true));
        }
        JsValue::Object(o) => {
            out.push('{');
            stack.push(Open::Object(o.entries().iter(), true));
        }
    }
}

/// `JSON.stringify(v)`. 최상위가 `undefined` 면 None. 깊이 제한은 두지 않는다.
pub fn stringify(v: &JsValue) -> Option<String> {
    stringify_with(v, "")
}

/// `JSON.stringify(v, null, gap)`. `gap` 은 들여쓰기 한 단계의 글(`"  "`).
pub fn stringify_indent(v: &JsValue, gap: &str) -> Option<String> {
    stringify_with(v, gap)
}

fn stringify_with(v: &JsValue, gap: &str) -> Option<String> {
    if matches!(v, JsValue::Undefined) {
        return None;
    }
    let newline = |out: &mut String, depth: usize| {
        if !gap.is_empty() {
            out.push('\n');
            for _ in 0..depth {
                out.push_str(gap);
            }
        }
    };
    let mut out = String::new();
    let mut stack = Vec::new();
    write_start(v, &mut out, &mut stack);
    while let Some(depth) = stack.len().checked_sub(1) {
        let Some(top) = stack.last_mut() else { break };
        match top {
            Open::Array(iter, first) => match iter.next() {
                Some(item) => {
                    if !*first {
                        out.push(',');
                    }
                    *first = false;
                    newline(&mut out, depth + 1);
                    write_start(item, &mut out, &mut stack);
                }
                None => {
                    if !*first {
                        newline(&mut out, depth);
                    }
                    out.push(']');
                    stack.pop();
                }
            },
            Open::Object(iter, first) => {
                // 값이 undefined 인 키는 건너뛴다.
                let Some((k, item)) = iter
                    .find(|(_, item)| !matches!(item, JsValue::Undefined))
                    .map(|(k, v)| (k, v))
                else {
                    if !*first {
                        newline(&mut out, depth);
                    }
                    out.push('}');
                    stack.pop();
                    continue;
                };
                if !*first {
                    out.push(',');
                }
                *first = false;
                newline(&mut out, depth + 1);
                quote_units(k.units(), &mut out);
                out.push(':');
                if !gap.is_empty() {
                    out.push(' ');
                }
                write_start(item, &mut out, &mut stack);
            }
        }
    }
    Some(out)
}

struct Parser<'a> {
    s: &'a str,
    i: usize,
}

type R<T> = Result<T, JsonError>;

/// 읽는 중인 배열이나 객체. 객체는 방금 읽은 키를 들고 값을 기다린다.
enum Frame {
    Array(Vec<JsValue>),
    Object(JsObject, JsStr),
}

impl Parser<'_> {
    fn err<T>(&self, what: &str) -> R<T> {
        Err(JsonError(format!("{what} (위치 {})", self.i)))
    }
    fn peek(&self) -> Option<u8> {
        self.s.as_bytes().get(self.i).copied()
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }
    fn lit(&mut self, word: &str, v: JsValue) -> R<JsValue> {
        if self.s[self.i..].starts_with(word) {
            self.i += word.len();
            Ok(v)
        } else {
            self.err("알 수 없는 값")
        }
    }
    fn digits(&mut self) -> usize {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        self.i - start
    }
    fn number(&mut self) -> R<JsValue> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        match self.peek() {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return self.err("숫자가 필요해요"),
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            if self.digits() == 0 {
                return self.err("소수점 뒤 숫자가 필요해요");
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if self.digits() == 0 {
                return self.err("지수가 필요해요");
            }
        }
        Ok(JsValue::Number(
            self.s[start..self.i]
                .parse()
                .expect("validated number grammar"),
        ))
    }
    fn hex4(&mut self) -> R<u16> {
        let h = self
            .s
            .get(self.i..self.i + 4)
            .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
        match h {
            Some(h) => {
                self.i += 4;
                Ok(u16::from_str_radix(h, 16).expect("four hex digits"))
            }
            None => self.err("\\u 뒤에 16진수 4자리가 필요해요"),
        }
    }
    fn string(&mut self) -> R<JsStr> {
        self.i += 1;
        let mut units: Vec<u16> = Vec::new();
        loop {
            let Some(c) = self.s[self.i..].chars().next() else {
                return self.err("닫히지 않은 문자열");
            };
            self.i += c.len_utf8();
            match c {
                '"' => return Ok(JsStr::from_units(units)),
                '\\' => {
                    let Some(e) = self.peek() else {
                        return self.err("닫히지 않은 문자열");
                    };
                    self.i += 1;
                    units.push(match e {
                        b'"' => 0x22,
                        b'\\' => 0x5C,
                        b'/' => 0x2F,
                        b'b' => 0x08,
                        b'f' => 0x0C,
                        b'n' => 0x0A,
                        b'r' => 0x0D,
                        b't' => 0x09,
                        b'u' => self.hex4()?,
                        _ => return self.err("알 수 없는 이스케이프"),
                    });
                }
                c if (c as u32) < 0x20 => return self.err("문자열 안의 제어 문자"),
                c => units.extend_from_slice(c.encode_utf16(&mut [0; 2])),
            }
        }
    }
    /// `"키" :` 까지 읽는다.
    fn key(&mut self) -> R<JsStr> {
        self.ws();
        if self.peek() != Some(b'"') {
            return self.err("키는 문자열이어야 해요");
        }
        let key = self.string()?;
        self.ws();
        if self.peek() != Some(b':') {
            return self.err("':' 가 필요해요");
        }
        self.i += 1;
        Ok(key)
    }
    /// 값 하나. 배열과 객체는 명시적 스택으로 읽어 깊이에 제한이 없다.
    fn value(&mut self) -> R<JsValue> {
        let mut stack: Vec<Frame> = Vec::new();
        loop {
            // 값 하나의 시작. 열린 괄호면 스택에 올리고 첫 값을 읽으러 되돌아간다.
            self.ws();
            let mut done = match self.peek() {
                Some(b'[') => {
                    self.i += 1;
                    self.ws();
                    if self.peek() == Some(b']') {
                        self.i += 1;
                        JsValue::Array(Vec::new())
                    } else {
                        stack.push(Frame::Array(Vec::new()));
                        continue;
                    }
                }
                Some(b'{') => {
                    self.i += 1;
                    self.ws();
                    if self.peek() == Some(b'}') {
                        self.i += 1;
                        JsValue::Object(JsObject::new())
                    } else {
                        let key = self.key()?;
                        stack.push(Frame::Object(JsObject::new(), key));
                        continue;
                    }
                }
                Some(b'"') => JsValue::String(self.string()?),
                Some(b't') => self.lit("true", JsValue::Bool(true))?,
                Some(b'f') => self.lit("false", JsValue::Bool(false))?,
                Some(b'n') => self.lit("null", JsValue::Null)?,
                Some(b'-' | b'0'..=b'9') => self.number()?,
                _ => return self.err("값이 필요해요"),
            };
            // 다 읽은 값을 바깥 배열이나 객체에 붙이고, 닫히면 한 겹씩 올라간다.
            loop {
                match stack.last_mut() {
                    None => return Ok(done),
                    Some(Frame::Array(items)) => {
                        items.push(done);
                        self.ws();
                        match self.peek() {
                            Some(b',') => {
                                self.i += 1;
                                break;
                            }
                            Some(b']') => {
                                self.i += 1;
                                let Some(Frame::Array(items)) = stack.pop() else {
                                    unreachable!()
                                };
                                done = JsValue::Array(items);
                            }
                            _ => return self.err("',' 나 ']' 가 필요해요"),
                        }
                    }
                    Some(Frame::Object(obj, key)) => {
                        obj.insert(std::mem::take(key), done);
                        self.ws();
                        match self.peek() {
                            Some(b',') => {
                                self.i += 1;
                                *key = self.key()?;
                                break;
                            }
                            Some(b'}') => {
                                self.i += 1;
                                let Some(Frame::Object(obj, _)) = stack.pop() else {
                                    unreachable!()
                                };
                                done = JsValue::Object(obj);
                            }
                            _ => return self.err("',' 나 '}' 가 필요해요"),
                        }
                    }
                }
            }
        }
    }
}

/// `JSON.parse(text)`. 짝 없는 서로게이트 이스케이프를 받고, 객체는 JS 키 순서로 만든다(중복 키는 첫 자리에 마지막 값).
/// 깊이 제한이 없다.
pub fn parse(text: &str) -> Result<JsValue, JsonError> {
    let mut p = Parser { s: text, i: 0 };
    let v = p.value()?;
    p.ws();
    if p.i != text.len() {
        p.err("끝에 남은 글자")
    } else {
        Ok(v)
    }
}
