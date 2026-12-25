//! 화면 만들기: 상단 상자, 본문, 활동 줄, 입력창, 명령 목록, 상태줄을 줄 문자열로 만들고 바뀐 줄만 터미널에 쓴다(0.x `render()`, 775~847행).
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use docent_core::conversations::{answer_meta_in, card_display, conversation_list_in, source_label_in};
use docent_core::i18n::t;
use docent_core::js::JsValue;

use super::util::{clip_line, date_label, stage_text, strip_sequences, text_of, truthy_text};
use super::{AskView, MouseLayout, NoticeKind, Panel, Purpose, Ui};
use crate::mouse::{highlight_row, row_range};
use crate::select::{Hit, SelectorView, render_selector, with_caret};
use crate::status::{Ask, Metrics, SessionInfo, StatusView, Symbols, render_status_row, status_metrics, status_segments};
use crate::text::{layout_draft, terminal_safe_text, wrap_terminal_text};
use crate::width::{truncate_to_width, visible_width};
use crate::{language, tr, trf};

const MARKDOWN_CACHE_MAX: usize = 400;
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

type MdKey = (usize, String);

#[derive(Default)]
struct MdCache {
    lines: HashMap<MdKey, Rc<Vec<String>>>,
    order: VecDeque<MdKey>,
}

/// 같은 글을 같은 너비로 다시 그리는 일이 많다(입력할 때마다, 설명 중 스피너마다). 결과를 (너비, 글)별로 기억한다. 가득 차면 먼저 들어온 것부터 버린다.
pub(super) struct Md {
    md: crate::markdown::Markdown,
    cache: RefCell<MdCache>,
}

impl Md {
    pub fn new(md: crate::markdown::Markdown) -> Self {
        Self { md, cache: RefCell::default() }
    }

    pub fn lines(&self, text: &str, columns: usize) -> Rc<Vec<String>> {
        let key = (columns, text.to_string());
        if let Some(lines) = self.cache.borrow().lines.get(&key) {
            return lines.clone();
        }
        let lines = Rc::new(self.md.render(text, columns));
        let mut cache = self.cache.borrow_mut();
        cache.lines.insert(key.clone(), lines.clone());
        cache.order.push_back(key);
        if cache.order.len() > MARKDOWN_CACHE_MAX
            && let Some(old) = cache.order.pop_front()
        {
            cache.lines.remove(&old);
        }
        lines
    }
}

/// 본문 한 줄. `rich` 면 이미 색이 입혀진 줄이다.
#[derive(Clone)]
pub(super) struct Item {
    pub text: String,
    pub role: &'static str,
    pub selected: bool,
    pub rich: bool,
}

impl Item {
    pub fn plain(text: impl Into<String>, role: &'static str) -> Self {
        Self { text: text.into(), role, selected: false, rich: false }
    }

    pub fn rich(text: impl Into<String>) -> Self {
        Self { text: text.into(), role: "text", selected: false, rich: true }
    }
}

pub(super) struct Composer {
    pub rows: Vec<Item>,
    pub caret_row: usize,
    pub caret_col: usize,
    pub lines: Vec<Vec<String>>,
    pub starts: Vec<usize>,
    pub start: usize,
    pub shown: usize,
    pub empty: bool,
}

/// 작업 폴더 이름. 워크트리처럼 저장소 이름과 다르면 "저장소/폴더" 로 보여 준다.
pub(super) fn place_of(session: &JsValue) -> String {
    let (repo, project) = (text_of(session.get("repo")), text_of(session.get("project")));
    if !repo.is_empty() && !project.is_empty() && repo != project {
        return format!("{repo}/{project}");
    }
    truthy_text(session.get("project")).or_else(|| truthy_text(session.get("repo"))).unwrap_or_default()
}

pub(super) fn profile_name(profile: &JsValue) -> String {
    truthy_text(profile.get("name")).or_else(|| truthy_text(profile.get("id"))).unwrap_or_else(|| tr("tui.profile.default_name").to_string())
}

pub(super) fn category(sub: &str) -> Option<&'static str> {
    match sub {
        "question" => Some(tr("tui.category.question")),
        "result" => Some(tr("tui.category.result")),
        "plan" => Some(tr("tui.category.plan")),
        "secret" => Some(tr("tui.category.secret")),
        "delete" => Some(tr("tui.category.delete")),
        _ => None,
    }
}

/// 문답 하나를 고르는 키(같은 시각, 같은 질문이면 같은 문답).
pub(super) fn answer_key(row: &JsValue) -> String {
    format!("{}\0{}", text_of(row.get("ts")), text_of(row.get("question")))
}

impl Ui {
    pub(super) fn wrap(&self, text: &str, columns: usize) -> Vec<String> {
        wrap_terminal_text(text, columns)
    }

    /// 글을 칸에 맞게 접어 본문 줄로 더한다. 앞의 공백은 접힌 줄에도 이어진다.
    pub(super) fn add(&self, items: &mut Vec<Item>, text: &str, role: &'static str) {
        let pad: String = text.chars().take_while(|c| *c == ' ').collect();
        for line in self.wrap(text.trim_start(), self.width().saturating_sub(pad.chars().count()).max(1)) {
            items.push(Item::plain(format!("{pad}{line}"), role));
        }
    }

    pub(super) fn divider(items: &mut Vec<Item>) {
        items.push(Item::plain("", "text"));
    }

    pub(super) fn add_markdown(&self, items: &mut Vec<Item>, text: &str, role: &'static str) {
        for line in self.md.lines(text, self.width()).iter() {
            items.push(Item { text: line.clone(), role, selected: false, rich: true });
        }
    }

    pub(super) fn is_answer_selected(&self, row: &JsValue) -> bool {
        self.selected_answer.as_ref().is_some_and(|(ts, question)| text_of(row.get("ts")) == *ts && text_of(row.get("question")) == *question)
    }

    pub(super) fn displayed_history(&self) -> Vec<&JsValue> {
        docent_core::conversations::thread_rows(&self.history, &JsValue::str(&self.thread))
    }

    fn add_user_message(&self, items: &mut Vec<Item>, text: &str, steers: &[String], selected: bool, meta: &str) {
        if !meta.is_empty() {
            let line = self.theme.span(if selected { "title" } else { "dim" }, &format!(" {}{meta}", if selected { "→ " } else { "" }));
            items.push(Item { text: line, role: "text", selected, rich: true });
        }
        items.push(Item { text: String::new(), role: "user", selected: selected && meta.is_empty(), rich: false });
        self.add_markdown(items, text, "user");
        for message in steers {
            self.add_markdown(items, &trf("tui.view.steer_line", &[("message", message)]), "user");
        }
        items.push(Item::plain("", "user"));
    }

    fn add_record(&self, items: &mut Vec<Item>, row: &JsValue, selected: bool) {
        let auto = row.get("auto").truthy();
        let ts = text_of(row.get("ts"));
        let meta = if selected || auto { format!("{}{}{}", date_label(&ts), if auto { tr("tui.answer.prefetch_mark") } else { "" }, if selected { tr("tui.view.selected_mark") } else { "" }) } else { String::new() };
        Self::divider(items);
        let display = truthy_text(row.get("display")).or_else(|| truthy_text(row.get("question"))).unwrap_or_else(|| tr("tui.answer.no_question").to_string());
        let steers: Vec<String> = row.get("steers").as_array().map(|list| list.iter().map(text_of).collect()).unwrap_or_default();
        self.add_user_message(items, &display, &steers, selected, &meta);
        Self::divider(items);
        let answer = row.get("answer");
        if !matches!(answer, JsValue::Object(_)) {
            self.add(items, tr("tui.view.no_answer"), "muted");
            return;
        }
        if let Some(headline) = truthy_text(answer.get("headline")) {
            self.add_markdown(items, &headline, "title");
        }
        if let Some(explain) = truthy_text(answer.get("explain")) {
            self.add_markdown(items, &explain, "text");
        }
        if truthy_text(answer.get("recordId")).is_some() && answer.get("details").as_array().is_none_or(Vec::is_empty) {
            items.push(Item::rich(self.theme.span("label", tr("tui.view.details_closed"))));
        }
        let details: Vec<String> = answer.get("details").as_array().map(|list| list.iter().filter(|d| d.truthy()).map(text_of).collect()).unwrap_or_default();
        if !details.is_empty() {
            let open = self.expanded_answers.contains(&answer_key(row));
            items.push(Item::rich(self.theme.span("label", tr(if open { "tui.view.details_open" } else { "tui.view.details_closed" }))));
            if open {
                for detail in &details {
                    self.add_markdown(items, detail, "text");
                }
            }
        }
        let meta_text = answer_meta_in(answer, language());
        if !meta_text.is_empty() {
            self.add(items, &meta_text, "muted");
        }
        for citation in answer.get("citations").as_array().into_iter().flatten() {
            if citation.get("id").truthy() && citation.get("sessionId").truthy() {
                self.add(items, &trf("tui.view.citation", &[("source", &source_label_in(citation, language()))]), "muted");
            }
        }
    }

    fn add_ask_block(&self, items: &mut Vec<Item>, ask: &AskView) {
        Self::divider(items);
        let display = ask.job.display.clone().filter(|d| !d.is_empty()).unwrap_or_else(|| ask.job.question.clone());
        self.add_user_message(items, &display, &ask.st.steers, false, "");
        Self::divider(items);
        let text = ask.st.text.to_utf8_lossy();
        if !text.is_empty() {
            self.add_markdown(items, &text, "text");
        }
    }

    /// 대기 질문: 지금 설명이 끝나면 순서대로 보낸다. `/대기` 로 마지막 질문을 입력창에 되돌린다.
    fn add_queue(&self, items: &mut Vec<Item>) {
        let queue = self.client.queue();
        if queue.is_empty() {
            return;
        }
        Self::divider(items);
        for (index, job) in queue.iter().enumerate() {
            let line = self.theme.span("muted", &trf("tui.view.queued", &[("n", &(index + 1).to_string()), ("question", &clip_line(&job.question, self.width().saturating_sub(14)))]));
            items.push(Item::rich(line));
        }
        items.push(Item::rich(self.theme.span("dim", tr("tui.view.queue_note"))));
    }

    fn add_evidence_entry(&self, items: &mut Vec<Item>, title: &str, entry: &JsValue, selected: bool) {
        if !entry.truthy() {
            return;
        }
        items.push(Item { text: self.theme.span(if selected { "title" } else { "label" }, &format!(" {title}")), role: "text", selected, rich: true });
        self.add(items, &source_label_in(entry, language()), "muted");
        let body = truthy_text(entry.get("text")).or_else(|| truthy_text(entry.get("excerpt"))).unwrap_or_else(|| tr("tui.evidence.empty").to_string());
        if text_of(entry.get("role")) == "tool" {
            self.add(items, &body, "text");
        } else {
            self.add_markdown(items, &body, "text");
        }
        Self::divider(items);
    }

    fn panel_body(&self) -> Vec<Item> {
        let mut items = Vec::new();
        if let Some(Panel::Term(entry)) = &self.panel {
            items.push(Item::rich(self.theme.span("title", &trf("tui.view.term", &[("term", &text_of(entry.get("term")))]))));
            self.add(&mut items, &text_of(entry.get("gloss")), "muted");
            Self::divider(&mut items);
            for context in entry.get("contexts").as_array().into_iter().flatten() {
                let question = truthy_text(context.get("question")).unwrap_or_else(|| tr("tui.answer.no_question").to_string());
                self.add(&mut items, &format!("{}  {question}", date_label(&text_of(context.get("ts")))), "label");
                if let Some(headline) = truthy_text(context.get("headline")) {
                    self.add(&mut items, &headline, "text");
                }
                if context.get("code").truthy() {
                    let lang = truthy_text(context.get("code").get("lang")).map(|l| format!("({l})")).unwrap_or_default();
                    self.add(&mut items, &trf("tui.view.code", &[("lang", &lang)]), "dim");
                }
                Self::divider(&mut items);
            }
            self.add(&mut items, tr("tui.view.back_to_terms"), "dim");
            return items;
        }
        let Some(evidence) = &self.evidence else { return items };
        items.push(Item::rich(self.theme.span("title", tr("tui.evidence.title"))));
        if evidence.loading {
            self.add(&mut items, tr("tui.evidence.checking"), "muted");
            self.add_evidence_entry(&mut items, tr("tui.evidence.answer_excerpt"), &evidence.citation, false);
            return items;
        }
        if let Some(error) = &evidence.error {
            self.add(&mut items, &trf("tui.evidence.failed", &[("error", error)]), "error");
            self.add_evidence_entry(&mut items, tr("tui.evidence.answer_excerpt"), &evidence.citation, false);
            return items;
        }
        let null = JsValue::Null;
        let result = evidence.result.as_ref().unwrap_or(&null);
        let available = result.get("available").truthy();
        self.add(&mut items, tr(if available { "tui.evidence.available" } else { "tui.evidence.unavailable" }), "muted");
        if let Some(message) = truthy_text(result.get("message")) {
            self.add(&mut items, &message, "dim");
        }
        if available {
            for entry in result.get("before").as_array().into_iter().flatten() {
                self.add_evidence_entry(&mut items, tr("tui.evidence.before"), entry, false);
            }
            self.add_evidence_entry(&mut items, tr("tui.evidence.selected"), result.get("selected"), true);
            for entry in result.get("after").as_array().into_iter().flatten() {
                self.add_evidence_entry(&mut items, tr("tui.evidence.after"), entry, false);
            }
        } else {
            let selected = if result.get("selected").truthy() { result.get("selected") } else { &evidence.citation };
            self.add_evidence_entry(&mut items, tr("tui.evidence.kept_excerpt"), selected, true);
        }
        self.add_evidence_entry(&mut items, tr("tui.evidence.answer_excerpt"), &evidence.citation, false);
        self.add(&mut items, tr("tui.view.back_to_conversation"), "dim");
        items
    }

    /// 대화 고르기: 세션 전체 대화, 사건 카드(웹처럼 새것이 위), 카드가 목록에 없는 저장 대화.
    pub(super) fn conversation_options(&self) -> Vec<JsValue> {
        let list = conversation_list_in(&self.history, &self.cards, language());
        let kind = |option: &JsValue| text_of(option.get("kind"));
        let mut out: Vec<JsValue> = list.iter().filter(|o| kind(o) == "all").cloned().collect();
        out.extend(list.iter().filter(|o| kind(o) == "card").rev().cloned());
        out.extend(list.iter().filter(|o| kind(o) == "saved").cloned());
        out
    }

    /// 열려 있는 대화의 제목 줄: 어느 대화인지, 즐겨찾기인지, 목록으로 돌아가는 키.
    fn thread_heading(&self) -> String {
        let options = self.conversation_options();
        let option = options.iter().find(|entry| text_of(entry.get("thread")) == self.thread);
        let card = option.map(|o| o.get("card")).filter(|c| c.truthy());
        let sub = card.map(|c| text_of(c.get("sub"))).unwrap_or_default();
        let badge = if self.thread.is_empty() { tr("tui.badge.all") } else if card.is_some() { category(&sub).unwrap_or(tr("tui.badge.work")) } else { tr("tui.badge.saved") };
        let title = if self.thread.is_empty() {
            t(language(), "conv.all").to_string()
        } else if let (Some(option), Some(_)) = (option, card) {
            card_display(option.get("answer"), &text_of(option.get("label"))).title
        } else {
            self.focus.as_ref().map(|f| f.label.to_utf8_lossy()).filter(|l| !l.is_empty()).or_else(|| option.and_then(|o| truthy_text(o.get("label")))).unwrap_or_else(|| tr("tui.view.chosen_conversation").to_string())
        };
        let star = if self.is_favorite(&self.thread) { format!(" {}", self.theme.span("label", self.marks().star)) } else { String::new() };
        let hint = tr(if self.width() >= 70 { "tui.view.heading_keys" } else { "tui.view.heading_keys_short" });
        format!("{} {}{star}{}", self.theme.span("label", &format!(" [{badge}]")), self.theme.span("title", &clip_line(&title, self.width().saturating_sub(40).max(10))), self.theme.span("dim", hint))
    }

    pub(super) fn is_favorite(&self, thread: &str) -> bool {
        self.favorites.as_ref().is_some_and(|list| list.iter().any(|entry| text_of(entry.get("thread")) == thread))
    }

    fn conversation_body(&self) -> Vec<Item> {
        if self.panel.is_some() || self.evidence.is_some() {
            return self.panel_body();
        }
        let mut items = Vec::new();
        if self.session.is_none() {
            Self::divider(&mut items);
            self.add(&mut items, tr("tui.view.pick_session"), "title");
            self.add(&mut items, tr("tui.view.pick_session_hint"), "muted");
            return items;
        }
        let rows = self.displayed_history();
        items.push(Item::rich(self.thread_heading()));
        if let Some(focus) = self.focus.as_ref().filter(|f| !f.text.is_empty()) {
            items.push(Item::plain("", "custom"));
            items.push(Item { text: self.theme.span("label", tr("tui.view.ai_output")), role: "custom", selected: false, rich: true });
            self.add_markdown(&mut items, &focus.text.to_utf8_lossy(), "custom");
            items.push(Item::plain("", "custom"));
            Self::divider(&mut items);
        }
        let asks: Vec<&AskView> = [self.settling.as_ref(), self.active.as_ref()].into_iter().flatten().collect();
        if rows.is_empty() && asks.is_empty() {
            self.add(&mut items, tr("tui.view.ask_prompt"), "title");
            self.add(&mut items, tr("tui.view.ask_hint"), "muted");
        }
        for row in rows {
            let selected = self.is_answer_selected(row);
            self.add_record(&mut items, row, selected);
        }
        for ask in asks {
            self.add_ask_block(&mut items, ask);
        }
        self.add_queue(&mut items);
        items
    }

    /// 입력창: 위아래 가로선, 한 칸 들여 쓴 줄(최대 8줄), 테두리와 이름표 없음. 커서 칸은 반전 칸으로 그리고 진짜 터미널 커서도 같은 자리에 둔다.
    fn composer_frame(&self) -> Composer {
        let is_steer = self.purpose == Purpose::Steer;
        let draft = self.draft();
        let (width, height) = (self.width(), self.height());
        let placeholder = if is_steer {
            tr("tui.composer.steer")
        } else if width >= 70 {
            tr("tui.composer.ask_keys")
        } else {
            tr("tui.composer.ask")
        };
        let layout = layout_draft(&draft.text, draft.cursor, width.saturating_sub(2).max(1));
        let max_lines = height.saturating_sub(8).clamp(1, 8) as i64;
        let start = (layout.caret.line as i64 - max_lines + 1).min(layout.lines.len() as i64 - max_lines).max(0) as usize;
        let border_role = if is_steer { "warning" } else { "borderAccent" };
        let top = if start > 0 {
            let hidden = trf("tui.composer.hidden", &[("n", &start.to_string())]);
            let hidden_width = visible_width(&hidden) as i64;
            let left = ((width as i64 - hidden_width) / 2).max(0);
            format!("{}{hidden}{}", "─".repeat(left as usize), "─".repeat((width as i64 - left - hidden_width).max(0) as usize))
        } else {
            "─".repeat(width)
        };
        let mut rows = vec![Item::plain(top, border_role)];
        let theme = &*self.theme;
        if draft.text.is_empty() {
            rows.push(Item { text: format!(" {}{}", with_caret::<&str>(theme, &[], 0), theme.span("dim", &terminal_safe_text(placeholder))), role: "composer", selected: false, rich: true });
        } else {
            for i in start..layout.lines.len().min(start + max_lines as usize) {
                let parts: Vec<String> = layout.lines[i].iter().map(|part| terminal_safe_text(part)).collect();
                let text = if i == layout.caret.line { with_caret(theme, &parts, layout.caret.index) } else { parts.concat() };
                rows.push(Item { text: format!(" {text}"), role: "composer", selected: false, rich: true });
            }
        }
        rows.push(Item::plain("─".repeat(width), border_role));
        let (caret_row, caret_col) = if draft.text.is_empty() { (1, 1) } else { (1 + layout.caret.line - start, 1 + layout.caret.col) };
        let shown = (layout.lines.len() - start).min(max_lines as usize);
        Composer { rows, caret_row, caret_col, lines: layout.lines, starts: layout.starts, start, shown, empty: draft.text.is_empty() }
    }

    /// 입력창 바로 위 한 줄: 진행 중이면 스피너와 단계, 아니면 알림. 할 말이 없으면 빈 줄이다(그리지 않는다).
    fn activity_line(&self) -> String {
        if let Some(ask) = &self.active {
            if ask.st.disconnected {
                return self.theme.span("warning", tr("tui.activity.disconnected"));
            }
            if ask.st.cancelling {
                return self.theme.span("warning", tr("tui.activity.stopping"));
            }
            return format!("{}{}{}", self.theme.span("title", &format!(" {} ", SPINNER[self.spinner_frame % SPINNER.len()])), self.theme.span("muted", stage_text(ask.st.stage.as_deref())), self.theme.span("dim", tr("tui.activity.commands")));
        }
        if !self.notice.is_empty() {
            let role = match self.notice_kind {
                NoticeKind::Error => "error",
                NoticeKind::Success => "success",
                NoticeKind::Info => "muted",
            };
            return self.theme.span(role, &format!(" {}", self.notice));
        }
        if !self.live_notice.is_empty() {
            return self.theme.span("warning", &format!(" {}", self.live_notice));
        }
        String::new()
    }

    /// 맨 위 고정 영역: 테두리 상자 안에 제목, 단축키, 열려 있는 세션 요약. 낮은 화면에서는 한 줄로 줄인다.
    fn header_lines(&self) -> Vec<String> {
        let columns = self.width();
        let keys: &[(&str, &str)] = if columns >= 100 {
            &[("/", "tui.keys.commands"), ("@", "tui.keys.sessions"), ("#", "tui.keys.conversations"), ("$", "tui.keys.settings"), ("Esc", "tui.keys.list"), ("Enter", "tui.keys.send"), ("Ctrl+J", "tui.keys.newline"), ("Ctrl+C", "tui.keys.stop")]
        } else {
            &[("/", "tui.keys.commands"), ("@", "tui.keys.sessions"), ("#", "tui.keys.conversations"), ("$", "tui.keys.settings")]
        };
        let note = if self.mouse.copied.is_empty() { self.theme.span("dim", tr("tui.header.note")) } else { self.theme.span("success", &self.mouse.copied) };
        let title = format!("{}  {note}", self.theme.span("title", tr("app.name")));
        if self.height() < 14 {
            return vec![format!(" {title}")];
        }
        let (tl, tr, bl, br, h, v) = if self.symbols == Symbols::Ascii { ("+", "+", "+", "+", "-", "|") } else { ("╭", "╮", "╰", "╯", "─", "│") };
        let edge = |text: &str| self.theme.span("borderAccent", text);
        let inner = columns.saturating_sub(4).max(1);
        let row = |content: &str| {
            let fitted = truncate_to_width(content, inner, "…", false);
            format!("{} {fitted}{} {}", edge(v), " ".repeat(inner.saturating_sub(visible_width(&fitted))), edge(v))
        };
        let head = truncate_to_width(&format!(" {title} "), columns.saturating_sub(2).max(1), "…", false);
        let top = format!("{}{head}{}{}", edge(tl), edge(&h.repeat(columns.saturating_sub(2 + visible_width(&head)))), edge(tr));
        let key_row = keys.iter().map(|(key, label)| format!("{} {}", self.theme.span("title", key), self.theme.span("muted", crate::tr(label)))).collect::<Vec<_>>().join(&self.theme.span("dim", "  "));
        let mut lines = vec![top, row(&key_row)];
        if self.height() >= 20
            && let Some(session) = &self.session
        {
            let where_ = [place_of(session), text_of(session.get("branch"))].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
            let label = if where_.is_empty() { truthy_text(session.get("provider")).unwrap_or_else(|| crate::tr("tui.header.session").to_string()) } else { where_.clone() };
            let title = truthy_text(session.get("title")).unwrap_or_else(|| text_of(session.get("id")));
            let room = inner.saturating_sub(visible_width(&where_) + 2).max(8);
            lines.push(row(&format!("{} {}", self.theme.span("label", &label), self.theme.span("text", &clip_line(&title, room)))));
        }
        lines.push(format!("{}{}{}", edge(bl), edge(&h.repeat(columns.saturating_sub(2))), edge(br)));
        lines
    }

    /// 상태줄 두 줄(`STATUS_RULES`, ADR 0040).
    fn footer_lines(&self, scroll: &str) -> Vec<String> {
        let width = self.width();
        let third = (width / 3).max(8);
        let selector = truthy_text(self.profile.get("model"));
        let model = selector.as_ref().and_then(|selector| self.models.as_ref()?.list.iter().find(|entry| text_of(entry.get("selector")) == *selector));
        let session_model_name = self.session_model.as_ref().map(|info| info.get("model").get("name")).filter(|name| !name.is_nullish());
        let model_name = match (&selector, model) {
            (Some(selector), Some(model)) => truthy_text(model.get("name")).unwrap_or_else(|| selector.clone()),
            (Some(selector), None) => selector.clone(),
            (None, _) => match session_model_name {
                Some(name) => text_of(name),
                None if self.session.is_some() && self.session_model.is_some() => t(language(), "meta.model.default").to_string(),
                None => tr("tui.status.session_model").to_string(),
            },
        };
        let session = self.session.as_ref().map(|session| SessionInfo {
            title: clip_line(&truthy_text(session.get("title")).unwrap_or_else(|| text_of(session.get("id"))), third),
            id: text_of(session.get("id")),
            project: clip_line(&Some(place_of(session)).filter(|p| !p.is_empty()).or_else(|| truthy_text(session.get("provider"))).unwrap_or_default(), third * 3 / 4),
            provider: text_of(session.get("provider")),
        });
        let history: Vec<crate::status::HistoryRow> = self
            .history
            .iter()
            .map(|row| crate::status::HistoryRow { thread: text_of(row.get("thread")), auto: row.get("auto").truthy(), ms: super::util::number_of(row.get("answer").get("ms")) })
            .collect();
        let favorites: Option<Vec<String>> = self.favorites.as_ref().map(|list| list.iter().map(|entry| text_of(entry.get("thread"))).collect());
        let metrics: Metrics = status_metrics(&history, &self.thread, favorites.as_deref());
        let conversation = clip_line(&if self.thread.is_empty() { t(language(), "conv.all").to_string() } else { self.focus.as_ref().map(|f| f.label.to_utf8_lossy()).filter(|l| !l.is_empty()).unwrap_or_else(|| tr("tui.view.chosen_conversation").to_string()) }, third);
        let view = StatusView {
            ask: self.active.as_ref().map(|ask| Ask { disconnected: ask.st.disconnected, cancelling: ask.st.cancelling, started_at: Some(ask.st.started_at as f64) }),
            spinner_frame: self.spinner_frame,
            session,
            conversation,
            scroll: scroll.to_string(),
            model_name: clip_line(&model_name, 28),
            depth: truthy_text(self.profile.get("defaultDifficulty")).unwrap_or_else(|| "NORMAL".to_string()),
            profile_name: clip_line(&profile_name(&self.profile), 14),
            metrics,
        };
        let segments = status_segments(&view, self.symbols, (self.now_ms)() as f64);
        [1u8, 2].iter().map(|row| render_status_row(&segments.iter().filter(|s| s.row == *row).cloned().collect::<Vec<_>>(), width, &self.theme)).collect()
    }

    /// 선택창 한 화면. 열 때의 기본 항목을 따라가고, 고른 항목이 보이게 시작점을 정한다.
    fn selector_view(&mut self, lines: usize) -> crate::select::Selector {
        let Some(picker) = self.picker.clone() else { unreachable!("선택창이 열려 있을 때만 부른다") };
        let width = self.width();
        let spec = super::items::spec(picker.kind);
        let list = self.pick_items(picker.kind);
        let shown = list.visible(&picker.query.text);
        let items: Vec<&crate::select::SelectItem> = shown.iter().map(|&i| &list.select[i]).collect();
        let index = self.resolved_picker_index(&picker, &list, &shown);
        let shown_thread = shown.get(index).and_then(|&i| list.meta[i].option.as_ref()).map(|o| text_of(o.get("thread")));
        let hint = if width < 72 { tr("tui.picker.hint_short").to_string() } else { trf("tui.picker.hint", &[("keys", spec.keys)]) };
        let detail = self.picker_detail(picker.kind);
        let view = render_selector(&SelectorView { theme: &self.theme, width, lines, title: spec.title, detail: &detail, query: &picker.query, placeholder: spec.placeholder, items: &items, total: list.select.len(), index, start: picker.start, hint: &hint, empty: spec.empty });
        if let Some(open) = self.picker.as_mut() {
            open.index = index;
            open.start = view.start;
            open.page = view.visible;
            open.shown_thread = shown_thread;
        }
        view
    }

    pub(super) fn sync_spinner(&mut self) {
        let active = self.active.as_ref().is_some_and(|ask| !ask.st.disconnected && !ask.st.cancelling);
        if active && self.spinner_at.is_none() {
            self.spinner_at = Some(tokio::time::Instant::now() + super::SPINNER_TICK);
        } else if !active {
            self.spinner_at = None;
        }
    }

    pub(super) fn render(&mut self) {
        if !self.running {
            return;
        }
        self.sync_spinner();
        self.sync_herdr();
        self.dims = (self.size)();
        let (columns, rows) = (self.width(), self.height());
        let picker_open = self.picker.is_some();
        let composer = if picker_open { None } else { Some(self.composer_frame()) };
        let activity = self.activity_line();
        let completion_rows = if picker_open { Vec::new() } else { self.completion_rows() };
        let header = self.header_lines();
        let show_footer = completion_rows.is_empty() || rows >= 20;
        let composer_rows = composer.as_ref().map_or(0, |c| c.rows.len());
        let activity_rows = usize::from(!activity.is_empty());
        let body_height = rows.saturating_sub(header.len() + activity_rows + composer_rows + completion_rows.len() + if show_footer { 2 } else { 0 }).max(1);
        let fill = |text: &str| {
            let fitted = truncate_to_width(text, columns, "…", false);
            format!("{fitted}{}", " ".repeat(columns.saturating_sub(visible_width(&fitted))))
        };
        let theme = self.theme.clone();
        let paint = |item: &Item| if item.rich { theme.line(item.role, &fill(&item.text)) } else { theme.paint(item.role, &fill(&terminal_safe_text(&item.text))) };
        let (mut visible, scroll, caret_row, caret_col);
        let mouse_layout;
        if picker_open {
            // 선택창은 입력창 자리까지 쓰고, 진짜 커서는 검색창 안에 둔다.
            let view = self.selector_view(body_height);
            visible = view.rows.iter().map(|row| Item { text: row.text.clone(), role: row.role, selected: false, rich: row.rich }).collect::<Vec<_>>();
            scroll = String::new();
            caret_row = header.len() + view.caret_row;
            caret_col = view.caret_col;
            mouse_layout = MouseLayout { picker: view.hits.iter().map(|hit| Hit { index: hit.index, top: header.len() + hit.top, height: hit.height }).collect(), composer: None };
        } else {
            let composer = composer.as_ref().expect("선택창이 없으면 입력창이 있다");
            let body = self.conversation_body();
            let selected_line = body.iter().position(|item| item.selected);
            let mut selected_end = selected_line;
            while let Some(end) = selected_end
                && body.get(end + 1).is_some_and(|item| item.selected)
            {
                selected_end = Some(end + 1);
            }
            let max_scroll = body.len().saturating_sub(body_height);
            self.last_max_scroll = max_scroll;
            if self.follow_bottom {
                self.body_scroll = max_scroll as i64;
            } else if self.follow_selection
                && let (Some(line), Some(end)) = (selected_line, selected_end)
            {
                if (line as i64) < self.body_scroll {
                    self.body_scroll = line as i64;
                } else if end as i64 >= self.body_scroll + body_height as i64 {
                    self.body_scroll = (line as i64).min(end as i64 - body_height as i64 + 1);
                }
            }
            self.body_scroll = self.body_scroll.clamp(0, max_scroll as i64);
            let top = self.body_scroll as usize;
            visible = body.iter().skip(top).take(body_height).cloned().collect();
            scroll = if body.len() > body_height { format!("{}%", (((top + body_height) as f64 / body.len() as f64) * 100.0).round()) } else { String::new() };
            let text_top = header.len() + body_height + activity_rows + 1;
            caret_row = header.len() + body_height + activity_rows + composer.caret_row;
            caret_col = composer.caret_col;
            mouse_layout = MouseLayout { picker: Vec::new(), composer: Some(super::ComposerLayout { text_top, lines: composer.lines.clone(), starts: composer.starts.clone(), start: composer.start, shown: composer.shown, empty: composer.empty }) };
        }
        while visible.len() < body_height {
            visible.push(Item::plain("", "text"));
        }
        let mut output: Vec<String> = Vec::with_capacity(rows);
        output.extend(header.iter().map(|line| self.theme.line("text", &truncate_to_width(line, columns, "…", false))));
        output.extend(visible.iter().map(paint));
        if !activity.is_empty() {
            output.push(self.theme.line("text", &truncate_to_width(&activity, columns, "…", false)));
        }
        if let Some(composer) = &composer {
            output.extend(composer.rows.iter().map(paint));
        }
        output.extend(completion_rows.iter().map(paint));
        if show_footer {
            output.extend(self.footer_lines(&scroll).iter().map(|line| self.theme.line("text", &truncate_to_width(line, columns, "…", false))));
        }
        let plain: Vec<String> = output.iter().map(|row| strip_sequences(row)).collect();
        // 고른 글자는 반전해서 보인다. 고른 줄은 색을 잃고 평문으로 그려진다.
        let shown: Vec<String> = match &self.mouse.selection {
            Some(selection) => output.iter().enumerate().map(|(i, row)| row_range(selection, i, columns).map_or_else(|| row.clone(), |range| highlight_row(&plain[i], range))).collect(),
            None => output,
        };
        self.screen_text = plain;
        self.mouse_layout = mouse_layout;
        // 진짜 커서는 프레임을 쓰는 동안 숨기고 마지막에 입력 위치로 옮겨 보인다. 그래야 한글 조합 글자가 그 자리에 붙고 깜빡이지 않는다.
        let cursor = format!("\x1b[{};{}H\x1b[?25{}", caret_row.min(rows - 1) + 1, caret_col.min(columns - 1) + 1, if self.hardware_cursor { "h" } else { "l" });
        // 바뀐 줄만 다시 쓴다. 화면 크기나 줄 수가 바뀌면 전체를 다시 그린다.
        let size = (columns, rows);
        let frame = if self.painted_size != size || self.painted_rows.len() != shown.len() {
            Some(format!("\x1b[?2026h\x1b[?25l\x1b[2J\x1b[H{}{cursor}\x1b[?2026l", shown.join("\r\n")))
        } else {
            let patch: String = shown.iter().enumerate().filter(|(i, row)| **row != self.painted_rows[*i]).map(|(i, row)| format!("\x1b[{};1H\x1b[0m\x1b[2K{row}", i + 1)).collect();
            (!patch.is_empty() || cursor != self.painted_cursor).then(|| format!("\x1b[?2026h\x1b[?25l{patch}{cursor}\x1b[?2026l"))
        };
        if let Some(frame) = frame {
            self.write(&frame);
        }
        self.painted_size = size;
        self.painted_rows = shown;
        self.painted_cursor = cursor;
        self.mark_input_painted();
    }
}
