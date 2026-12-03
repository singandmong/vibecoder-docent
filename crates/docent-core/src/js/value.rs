use super::number::number_to_string;
use super::string::JsStr;

/// JS 값. 객체는 JS 키 순서(정수 꼴 키 오름차순, 그다음 넣은 순서)를 지킨다.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum JsValue {
    #[default]
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(JsStr),
    Array(Vec<JsValue>),
    Object(JsObject),
}

/// 키 순서가 JS 와 같은 객체.
// ponytail: 찾기는 선형이다. 키가 수천 개인 객체를 자주 찾게 되면 해시 색인을 붙인다.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct JsObject {
    entries: Vec<(JsStr, JsValue)>,
}

/// 배열 인덱스 꼴 키: 앞자리 0 없는 10진수이고 0..=2^32-2.
fn array_index(key: &JsStr) -> Option<u32> {
    let u = key.units();
    if u.is_empty()
        || u.len() > 10
        || (u.len() > 1 && u[0] == b'0' as u16)
        || !u.iter().all(|&c| (b'0' as u16..=b'9' as u16).contains(&c))
    {
        return None;
    }
    let n = u
        .iter()
        .fold(0u64, |n, &c| n * 10 + u64::from(c - b'0' as u16));
    u32::try_from(n).ok().filter(|&n| n != u32::MAX)
}

impl JsObject {
    pub fn new() -> Self {
        Self::default()
    }
    /// `obj[key] = value`. 있는 키는 제자리에서 값만 바꾼다.
    pub fn insert(&mut self, key: JsStr, value: JsValue) {
        if let Some(slot) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = value;
            return;
        }
        let at = match array_index(&key) {
            Some(n) => self
                .entries
                .iter()
                .position(|(k, _)| array_index(k).is_none_or(|m| m > n))
                .unwrap_or(self.entries.len()),
            None => self.entries.len(),
        };
        self.entries.insert(at, (key, value));
    }
    /// `insert` 의 &str 판.
    pub fn set(&mut self, key: &str, value: JsValue) {
        self.insert(JsStr::from(key), value);
    }
    pub fn get(&self, key: &str) -> Option<&JsValue> {
        self.entries
            .iter()
            .find(|(k, _)| k.eq_str(key))
            .map(|(_, v)| v)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut JsValue> {
        self.entries
            .iter_mut()
            .find(|(k, _)| k.eq_str(key))
            .map(|(_, v)| v)
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&JsStr, &mut JsValue)> {
        self.entries.iter_mut().map(|(k, v)| (&*k, v))
    }
    /// `delete obj[key]`. 지운 값을 돌려준다.
    pub fn remove(&mut self, key: &str) -> Option<JsValue> {
        let at = self.entries.iter().position(|(k, _)| k.eq_str(key))?;
        Some(self.entries.remove(at).1)
    }
    /// `{...v}` 를 이 객체 뒤에 펼친다. 객체는 키 그대로, 배열과 글은 인덱스를 키로 한다. 그 밖의 값은 아무것도 더하지 않는다.
    pub fn spread(&mut self, v: &JsValue) {
        match v {
            JsValue::Object(o) => {
                for (k, val) in o.iter() {
                    self.insert(k.clone(), val.clone());
                }
            }
            JsValue::Array(items) => {
                for (i, val) in items.iter().enumerate() {
                    self.set(&i.to_string(), val.clone());
                }
            }
            JsValue::String(s) => {
                for (i, &unit) in s.units().iter().enumerate() {
                    self.set(&i.to_string(), JsValue::String(JsStr::from_units(vec![unit])));
                }
            }
            _ => {}
        }
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&JsStr, &JsValue)> {
        self.entries.iter().map(|(k, v)| (k, v))
    }
    pub fn entries(&self) -> &[(JsStr, JsValue)] {
        &self.entries
    }
}

/// 아주 깊이 중첩된 값을 지울 때 스택이 넘치지 않게 자식을 힙 스택으로 옮겨 가며 지운다.
impl Drop for JsValue {
    fn drop(&mut self) {
        fn take_children(v: &mut JsValue, stack: &mut Vec<JsValue>) {
            match v {
                JsValue::Array(items) => stack.append(items),
                JsValue::Object(o) => stack.extend(o.entries.drain(..).map(|(_, v)| v)),
                _ => {}
            }
        }
        let mut stack = Vec::new();
        take_children(self, &mut stack);
        while let Some(mut v) = stack.pop() {
            take_children(&mut v, &mut stack);
        }
    }
}

impl FromIterator<(String, JsValue)> for JsObject {
    fn from_iter<I: IntoIterator<Item = (String, JsValue)>>(iter: I) -> Self {
        let mut o = JsObject::new();
        for (k, v) in iter {
            o.set(&k, v);
        }
        o
    }
}

impl JsValue {
    pub fn str(s: &str) -> JsValue {
        JsValue::String(JsStr::from(s))
    }
    pub fn object<const N: usize>(pairs: [(&str, JsValue); N]) -> JsValue {
        let mut o = JsObject::new();
        for (k, v) in pairs {
            o.set(k, v);
        }
        JsValue::Object(o)
    }
    /// `value[key]`. 객체가 아니면 `undefined`(JS 는 null/undefined 에서 던지지만 여기서는 없는 값으로 둔다).
    pub fn get(&self, key: &str) -> &JsValue {
        static UNDEFINED: JsValue = JsValue::Undefined;
        match self {
            JsValue::Object(o) => o.get(key).unwrap_or(&UNDEFINED),
            _ => &UNDEFINED,
        }
    }
    pub fn as_str(&self) -> Option<&JsStr> {
        match self {
            JsValue::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_object(&self) -> Option<&JsObject> {
        match self {
            JsValue::Object(o) => Some(o),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&Vec<JsValue>> {
        match self {
            JsValue::Array(a) => Some(a),
            _ => None,
        }
    }
    pub fn as_object_mut(&mut self) -> Option<&mut JsObject> {
        match self {
            JsValue::Object(o) => Some(o),
            _ => None,
        }
    }
    pub fn as_array_mut(&mut self) -> Option<&mut Vec<JsValue>> {
        match self {
            JsValue::Array(a) => Some(a),
            _ => None,
        }
    }
    /// 객체의 키에 해당하는 값을 고칠 수 있게 준다. 객체가 아니거나 키가 없으면 None.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut JsValue> {
        self.as_object_mut()?.get_mut(key)
    }
    pub fn is_nullish(&self) -> bool {
        matches!(self, JsValue::Undefined | JsValue::Null)
    }
    /// JS 참/거짓.
    pub fn truthy(&self) -> bool {
        match self {
            JsValue::Undefined | JsValue::Null => false,
            JsValue::Bool(b) => *b,
            JsValue::Number(n) => !(*n == 0.0 || n.is_nan()),
            JsValue::String(s) => !s.is_empty(),
            JsValue::Array(_) | JsValue::Object(_) => true,
        }
    }
    /// `a ?? b`.
    pub fn or<'a>(&'a self, other: &'a JsValue) -> &'a JsValue {
        if self.is_nullish() { other } else { self }
    }
}

/// `String(v)`. `undefined` 는 "undefined", 배열은 쉼표로 이어 붙이고(null/undefined 는 빈 글), 객체는 "[object Object]".
pub fn to_js_string(v: &JsValue) -> JsStr {
    match v {
        JsValue::Undefined => "undefined".into(),
        JsValue::Null => "null".into(),
        JsValue::Bool(b) => if *b { "true" } else { "false" }.into(),
        JsValue::Number(n) => number_to_string(*n).as_str().into(),
        JsValue::String(s) => s.clone(),
        JsValue::Array(items) => {
            let mut out = JsStr::default();
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(",");
                }
                if !item.is_nullish() {
                    out.extend(&to_js_string(item));
                }
            }
            out
        }
        JsValue::Object(_) => "[object Object]".into(),
    }
}

/// `{...}[name]` 이 Object.prototype 의 멤버를 만나 문자열이 될 때 V8 이 찍는 글. 이름 표를 JS 객체로 둔 0.x 코드의 특이 동작이다.
pub fn object_prototype_member(name: &str) -> Option<String> {
    match name {
        "__proto__" => Some("[object Object]".into()),
        "constructor" => Some("function Object() { [native code] }".into()),
        "hasOwnProperty"
        | "isPrototypeOf"
        | "propertyIsEnumerable"
        | "toLocaleString"
        | "toString"
        | "valueOf"
        | "__defineGetter__"
        | "__defineSetter__"
        | "__lookupGetter__"
        | "__lookupSetter__" => Some(format!("function {name}() {{ [native code] }}")),
        _ => None,
    }
}
