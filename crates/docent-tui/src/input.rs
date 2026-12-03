//! 터미널 입력 해석기 (0.x `app/terminal-input.mjs` 의 `TerminalInput`, `decodeMouse`). 바이트를 넣으면 이벤트를 돌려준다.
//! 시계는 호출자가 쥔다: `waiting()` 이 참이 되면 `ESCAPE_WAIT` 뒤에 `flush_timeout()` 을 부른다(0.x 의 80ms 타이머 자리).
//! 타이머를 지우는 자리와 켜는 자리는 0.x 와 같다(알 수 없는 CSI 를 버릴 때는 지우지 않는 것까지).
use std::time::Duration;

use crate::text::terminal_safe_text;

const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";
const CSI_KEYS: [(&str, Key); 20] = [
    ("\x1b[A", Key::Up),
    ("\x1b[B", Key::Down),
    ("\x1b[C", Key::Right),
    ("\x1b[D", Key::Left),
    ("\x1b[H", Key::Home),
    ("\x1b[F", Key::End),
    ("\x1b[1~", Key::Home),
    ("\x1b[4~", Key::End),
    ("\x1b[7~", Key::Home),
    ("\x1b[8~", Key::End),
    ("\x1b[3~", Key::Delete),
    ("\x1b[5~", Key::PageUp),
    ("\x1b[6~", Key::PageDown),
    ("\x1b[Z", Key::ShiftTab),
    // 응용 커서 모드(SS3): Herdr, tmux 와 일부 터미널이 보낸다.
    ("\x1bOA", Key::Up),
    ("\x1bOB", Key::Down),
    ("\x1bOC", Key::Right),
    ("\x1bOD", Key::Left),
    ("\x1bOH", Key::Home),
    ("\x1bOF", Key::End),
];
/// 붙여넣기 최대 길이. JS 문자열 길이(UTF-16 코드 단위)로 잰다.
const MAX_PASTE_UNITS: usize = 32_000;
/// 혼자 있는 ESC 를 키로 확정하기까지 기다리는 시간.
pub const ESCAPE_WAIT: Duration = Duration::from_millis(80);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Delete,
    PageUp,
    PageDown,
    ShiftTab,
    Escape,
    Enter,
    Newline,
    Interrupt,
    Eof,
    Backspace,
    Tab,
    Clear,
    DeleteWord,
    CtrlG,
    CtrlO,
    CtrlP,
    CtrlR,
    CtrlS,
    CtrlT,
    CtrlF,
}

impl Key {
    /// 0.x 가 쓰던 키 이름(골든과 같다).
    pub fn name(self) -> &'static str {
        match self {
            Key::Up => "up",
            Key::Down => "down",
            Key::Left => "left",
            Key::Right => "right",
            Key::Home => "home",
            Key::End => "end",
            Key::Delete => "delete",
            Key::PageUp => "pageup",
            Key::PageDown => "pagedown",
            Key::ShiftTab => "shift-tab",
            Key::Escape => "escape",
            Key::Enter => "enter",
            Key::Newline => "newline",
            Key::Interrupt => "interrupt",
            Key::Eof => "eof",
            Key::Backspace => "backspace",
            Key::Tab => "tab",
            Key::Clear => "clear",
            Key::DeleteWord => "delete-word",
            Key::CtrlG => "ctrl-g",
            Key::CtrlO => "ctrl-o",
            Key::CtrlP => "ctrl-p",
            Key::CtrlR => "ctrl-r",
            Key::CtrlS => "ctrl-s",
            Key::CtrlT => "ctrl-t",
            Key::CtrlF => "ctrl-f",
        }
    }

    pub fn from_name(name: &str) -> Option<Key> {
        const ALL: [Key; 26] = [
            Key::Up,
            Key::Down,
            Key::Left,
            Key::Right,
            Key::Home,
            Key::End,
            Key::Delete,
            Key::PageUp,
            Key::PageDown,
            Key::ShiftTab,
            Key::Escape,
            Key::Enter,
            Key::Newline,
            Key::Interrupt,
            Key::Eof,
            Key::Backspace,
            Key::Tab,
            Key::Clear,
            Key::DeleteWord,
            Key::CtrlG,
            Key::CtrlO,
            Key::CtrlP,
            Key::CtrlR,
            Key::CtrlS,
            Key::CtrlT,
            Key::CtrlF,
        ];
        ALL.into_iter().find(|key| key.name() == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Drag,
    Wheel,
}

impl MouseAction {
    pub fn name(self) -> &'static str {
        match self {
            MouseAction::Press => "press",
            MouseAction::Release => "release",
            MouseAction::Drag => "drag",
            MouseAction::Wheel => "wheel",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

impl MouseButton {
    pub fn name(self) -> &'static str {
        match self {
            MouseButton::Left => "left",
            MouseButton::Middle => "middle",
            MouseButton::Right => "right",
        }
    }
}

/// SGR 마우스 보고. 좌표는 0부터, 휠의 `delta` 는 위 -1, 아래 +1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mouse {
    pub action: MouseAction,
    pub button: Option<MouseButton>,
    pub x: usize,
    pub y: usize,
    pub delta: i32,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Text(String),
    Paste { text: String, too_large: bool },
    Key(Key),
    Mouse(Mouse),
}

/// 마우스 보고를 화면 이벤트로. 가로 휠과 버튼 없는 움직임은 버린다 (0.x `decodeMouse`).
pub fn decode_mouse(code: u64, column: u64, row: u64, final_byte: char) -> Option<Mouse> {
    let bits = code as u32; // JS `&` 는 32비트 정수로 바꾼 값에 한다
    let base = Mouse {
        action: MouseAction::Press,
        button: None,
        x: column.saturating_sub(1) as usize,
        y: row.saturating_sub(1) as usize,
        delta: 0,
        shift: bits & 4 != 0,
        alt: bits & 8 != 0,
        ctrl: bits & 16 != 0,
    };
    if bits & 64 != 0 {
        if bits & 2 != 0 {
            return None;
        }
        return Some(Mouse { action: MouseAction::Wheel, delta: if bits & 1 != 0 { 1 } else { -1 }, ..base });
    }
    let button = [Some(MouseButton::Left), Some(MouseButton::Middle), Some(MouseButton::Right), None][(bits & 3) as usize];
    if final_byte == 'm' {
        return Some(Mouse { action: MouseAction::Release, button, ..base });
    }
    let action = if bits & 32 != 0 { MouseAction::Drag } else { MouseAction::Press };
    button.map(|button| Mouse { action, button: Some(button), ..base })
}

/// `^\x1b\[<(\d+);(\d+);(\d+)([Mm])` 한 번 읽기. (코드, 열, 줄, 끝 글자, 길이)
fn parse_sgr_mouse(buffer: &str) -> Option<(u64, u64, u64, char, usize)> {
    let rest = buffer.strip_prefix("\x1b[<")?;
    let bytes = rest.as_bytes();
    let mut at = 0;
    let mut numbers = [0u64; 3];
    for (n, number) in numbers.iter_mut().enumerate() {
        let start = at;
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        if at == start {
            return None;
        }
        *number = rest[start..at].parse().unwrap_or(u64::MAX);
        if n < 2 {
            if bytes.get(at) != Some(&b';') {
                return None;
            }
            at += 1;
        }
    }
    let last = *bytes.get(at)?;
    matches!(last, b'M' | b'm').then(|| (numbers[0], numbers[1], numbers[2], last as char, 3 + at + 1))
}

#[derive(Debug, Default)]
pub struct TerminalInput {
    buffer: String,
    /// UTF-8 한 글자가 읽기 사이에 잘린 앞부분(Node 의 StringDecoder 자리).
    carry: Vec<u8>,
    pasting: bool,
    paste: String,
    paste_units: usize,
    paste_too_large: bool,
    waiting: bool,
}

impl TerminalInput {
    pub fn new() -> Self {
        Self::default()
    }

    /// 이미 UTF-8 로 풀린 글을 넣는다.
    pub fn feed(&mut self, chunk: &str) -> Vec<Event> {
        self.buffer.push_str(chunk);
        let mut out = Vec::new();
        self.drain(&mut out);
        out
    }

    /// 읽은 바이트를 넣는다. 읽기 사이에 잘린 UTF-8 글자는 이어 붙이고, 깨진 바이트는 U+FFFD 가 된다.
    pub fn feed_bytes(&mut self, bytes: &[u8]) -> Vec<Event> {
        self.carry.extend_from_slice(bytes);
        let mut data = std::mem::take(&mut self.carry);
        let mut text = String::new();
        let mut at = 0;
        loop {
            match std::str::from_utf8(&data[at..]) {
                Ok(valid) => {
                    text.push_str(valid);
                    break;
                }
                Err(error) => {
                    let (good, bad) = data[at..].split_at(error.valid_up_to());
                    text.push_str(std::str::from_utf8(good).expect("valid_up_to 까지는 유효"));
                    match error.error_len() {
                        Some(len) => {
                            text.push('\u{fffd}');
                            at += error.valid_up_to() + len;
                        }
                        None => {
                            self.carry = bad.to_vec();
                            break;
                        }
                    }
                }
            }
        }
        data.clear();
        self.feed(&text)
    }

    /// ESC 로 시작한 조각을 기다리는 중이면 참. 참이 되면 `ESCAPE_WAIT` 뒤에 `flush_timeout` 을 부른다.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// 타이머가 끝난 자리. 혼자 있는 ESC 는 `escape` 키가 되고, 끝나지 않은 제어열은 글자로 넣지 않고 버린다.
    pub fn flush_timeout(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        if !self.waiting {
            return out;
        }
        self.waiting = false;
        if self.buffer == "\x1b" {
            self.buffer.clear();
            out.push(Event::Key(Key::Escape));
        } else if self.buffer.starts_with('\x1b') {
            self.buffer.clear();
        }
        self.drain(&mut out);
        out
    }

    pub fn close(&mut self) {
        self.waiting = false;
    }

    fn add_paste(&mut self, piece: &str) {
        let units = piece.encode_utf16().count();
        if self.paste_units + units <= MAX_PASTE_UNITS {
            self.paste.push_str(piece);
            self.paste_units += units;
        } else {
            self.paste_too_large = true;
        }
    }

    fn drain(&mut self, out: &mut Vec<Event>) {
        loop {
            if self.pasting {
                let Some(end) = self.buffer.find(PASTE_END) else {
                    let bytes = self.buffer.as_bytes();
                    let keep = (1..PASTE_END.len().min(bytes.len() + 1)).rev().find(|&n| PASTE_END.as_bytes().starts_with(&bytes[bytes.len() - n..])).unwrap_or(0);
                    let piece = self.buffer[..self.buffer.len() - keep].to_string();
                    self.add_paste(&piece);
                    self.buffer.drain(..self.buffer.len() - keep);
                    return;
                };
                let piece = self.buffer[..end].to_string();
                self.add_paste(&piece);
                self.buffer.drain(..end + PASTE_END.len());
                self.pasting = false;
                let text = if self.paste_too_large { String::new() } else { clean_paste(&self.paste) };
                out.push(Event::Paste { text, too_large: self.paste_too_large });
                self.paste.clear();
                self.paste_units = 0;
                self.paste_too_large = false;
                continue;
            }
            if self.buffer.is_empty() {
                return;
            }
            if self.buffer.starts_with(PASTE_START) {
                self.waiting = false;
                self.buffer.drain(..PASTE_START.len());
                self.pasting = true;
                self.paste.clear();
                self.paste_units = 0;
                self.paste_too_large = false;
                continue;
            }
            if self.buffer.starts_with('\x1b') {
                if let Some((sequence, key)) = CSI_KEYS.iter().find(|(sequence, _)| self.buffer.starts_with(sequence)) {
                    self.waiting = false;
                    self.buffer.drain(..sequence.len());
                    out.push(Event::Key(*key));
                    continue;
                }
                if CSI_KEYS.iter().map(|(sequence, _)| *sequence).chain([PASTE_START]).any(|sequence| sequence.starts_with(self.buffer.as_str())) {
                    self.waiting = true;
                    return;
                }
                if self.buffer.starts_with("\x1b]") {
                    let find = |needle: &str| self.buffer[2..].find(needle).map(|at| at + 2);
                    let (bel, st) = (find("\x07"), find("\x1b\\"));
                    let end = match (bel, st) {
                        (None, st) => st,
                        (bel, None) => bel,
                        (Some(bel), Some(st)) => Some(bel.min(st)),
                    };
                    let Some(end) = end else {
                        self.waiting = true;
                        return;
                    };
                    self.buffer.drain(..end + if Some(end) == bel { 1 } else { 2 });
                    continue;
                }
                if self.buffer.starts_with("\x1b[<") {
                    if let Some((code, column, row, final_byte, len)) = parse_sgr_mouse(&self.buffer) {
                        self.waiting = false;
                        self.buffer.drain(..len);
                        if let Some(mouse) = decode_mouse(code, column, row, final_byte) {
                            out.push(Event::Mouse(mouse));
                        }
                        continue;
                    }
                    if self.buffer[3..].bytes().all(|b| b.is_ascii_digit() || b == b';') {
                        self.waiting = true;
                        return;
                    }
                }
                if self.buffer.starts_with("\x1b[") {
                    let Some(final_at) = self.buffer.as_bytes()[2..].iter().position(|b| (0x40..=0x7e).contains(b)) else {
                        self.waiting = true;
                        return;
                    };
                    self.buffer.drain(..final_at + 3);
                    continue;
                }
                self.waiting = false;
                self.buffer.drain(..1);
                out.push(Event::Key(Key::Escape));
                continue;
            }
            let c = self.buffer.chars().next().expect("버퍼가 비어 있지 않다");
            self.buffer.drain(..c.len_utf8());
            let key = match c {
                '\r' => Some(Key::Enter),
                '\n' | '\u{b}' => Some(Key::Newline),
                '\u{3}' => Some(Key::Interrupt),
                '\u{4}' => Some(Key::Eof),
                '\u{8}' | '\u{7f}' => Some(Key::Backspace),
                '\t' => Some(Key::Tab),
                '\u{1}' => Some(Key::Home),
                '\u{5}' => Some(Key::End),
                '\u{15}' => Some(Key::Clear),
                '\u{17}' => Some(Key::DeleteWord),
                '\u{7}' => Some(Key::CtrlG),
                '\u{f}' => Some(Key::CtrlO),
                '\u{10}' => Some(Key::CtrlP),
                '\u{12}' => Some(Key::CtrlR),
                '\u{13}' => Some(Key::CtrlS),
                '\u{14}' => Some(Key::CtrlT),
                '\u{6}' => Some(Key::CtrlF),
                _ => None,
            };
            if let Some(key) = key {
                out.push(Event::Key(key));
            } else if c as u32 >= 0x20 && !(0x7f..=0x9f).contains(&(c as u32)) {
                out.push(Event::Text(c.to_string()));
            }
        }
    }
}

fn clean_paste(value: &str) -> String {
    let mut unified = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            unified.push('\n');
        } else {
            unified.push(c);
        }
    }
    terminal_safe_text(&unified)
}
