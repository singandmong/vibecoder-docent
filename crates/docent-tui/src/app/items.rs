//! 선택창 항목과 `/` 명령 목록 (0.x `app/terminal-ui.mjs` 233~419, 471~496, 591~601, 856~919, 1049~1255행).
//! 항목은 `SelectItem`(그리는 쪽이 아는 글)과 `ItemMeta`(고르면 무엇을 하는가)를 나란히 둔다. 고르는 동작은 `Action` 값이고 `Ui::run_action` 이 한다.

use docent_core::conversations::{card_display, source_label_in, summary_sentences};
use docent_core::i18n::{Lang, tn};
use docent_core::js::JsValue;
use docent_core::session_view::{agent_label, auto_label, is_auto};

use super::util::{ago_label, clip_line, date_label, text_of, truthy_text};
use super::view::{Item, Md, category, profile_name};
use super::{Picker, PickerKind, Purpose, Symbols, Ui};
use crate::select::{RowContext, SelectItem, filter_items};
use crate::theme::Theme;
use crate::width::{truncate_to_width, visible_width};
use crate::{language, tr, trf};

const ENDED_AFTER_MS: f64 = 3.0 * 24.0 * 60.0 * 60.0 * 1000.0;
/// 언어 항목. 이름은 그 언어 자신의 이름이라 어느 화면 언어에서도 같다(웹 설정창과 같은 글).
const LANGUAGES: [(Lang, &str); 3] = [(Lang::Ko, "한국어"), (Lang::En, "English"), (Lang::ZhCn, "简体中文")];
const DEPTHS: [(&str, &str); 3] = [("EASY", "tui.depth.easy"), ("NORMAL", "tui.depth.normal"), ("HARD", "tui.depth.hard")];

pub(super) struct Spec {
    pub title: &'static str,
    pub placeholder: &'static str,
    pub empty: &'static str,
    pub keys: &'static str,
}

pub(super) fn spec(kind: PickerKind) -> Spec {
    let name = match kind {
        PickerKind::Sessions => ["tui.picker.sessions.title", "tui.picker.sessions.placeholder", "tui.picker.sessions.empty", "tui.picker.sessions.keys"],
        PickerKind::Conversations => ["tui.picker.conversations.title", "tui.picker.conversations.placeholder", "tui.picker.conversations.empty", "tui.picker.conversations.keys"],
        PickerKind::Answers => ["tui.picker.answers.title", "tui.picker.answers.placeholder", "tui.picker.answers.empty", "tui.picker.answers.keys"],
        PickerKind::Evidence => ["tui.picker.evidence.title", "tui.picker.evidence.placeholder", "tui.picker.evidence.empty", "tui.picker.evidence.keys"],
        PickerKind::Review => ["tui.picker.review.title", "tui.picker.review.placeholder", "tui.picker.review.empty", "tui.picker.review.keys"],
        PickerKind::Profiles => ["tui.picker.profiles.title", "tui.picker.profiles.placeholder", "tui.picker.profiles.empty", "tui.picker.profiles.keys"],
        PickerKind::Settings => ["tui.picker.settings.title", "tui.picker.settings.placeholder", "tui.picker.settings.empty", "tui.picker.settings.keys"],
        PickerKind::ModelScope => ["tui.picker.model_scope.title", "tui.picker.model_scope.placeholder", "tui.picker.model_scope.empty", "tui.picker.model_scope.keys"],
    };
    let [title, placeholder, empty, keys] = name.map(tr);
    Spec { title, placeholder, empty, keys }
}

/// 항목을 고르면 하는 일.
pub(super) enum Action {
    /// 아무것도 하지 않는다(불러오는 중 같은 안내 항목).
    Noop,
    OpenSession(JsValue),
    ToggleEnded,
    OpenThread(JsValue),
    OpenAnswer(JsValue),
    ChooseProfile(JsValue),
    LoadEvidence(JsValue),
    ExtractWiki,
    ShowGlossary(JsValue),
    Patch(JsValue, String),
    OpenPicker(PickerKind),
    ToggleScope(String),
    SaveScope,
    SetLanguage(Lang),
}

pub(super) struct ItemMeta {
    pub keep_open: bool,
    pub action: Action,
    /// 세션 항목의 작업 폴더(기본 항목을 고를 때).
    pub cwd: Option<String>,
    /// 대화 항목의 대화 정보(`conversation_list` 의 한 항목).
    pub option: Option<JsValue>,
}

impl ItemMeta {
    fn run(action: Action) -> Self {
        Self { keep_open: false, action, cwd: None, option: None }
    }

    fn keep(action: Action) -> Self {
        Self { keep_open: true, ..Self::run(action) }
    }
}

/// 선택창의 항목 전체(거르기 전). `select[i]` 와 `meta[i]` 가 한 항목이다.
pub(super) struct PickList {
    pub select: Vec<SelectItem>,
    pub meta: Vec<ItemMeta>,
}

impl PickList {
    fn new() -> Self {
        Self { select: Vec::new(), meta: Vec::new() }
    }

    fn push(&mut self, item: SelectItem, meta: ItemMeta) {
        self.select.push(item);
        self.meta.push(meta);
    }

    /// 검색어로 거른 항목의 순번(보이는 차례대로).
    pub fn visible(&self, query: &str) -> Vec<usize> {
        filter_items(&self.select, query).into_iter().map(|found| self.select.iter().position(|item| std::ptr::eq(item, found)).expect("거른 항목은 목록에 있다")).collect()
    }
}

pub(super) struct Marks {
    pub busy: &'static str,
    pub wait: &'static str,
    pub done: &'static str,
    pub star: &'static str,
}

struct Icons {
    repo: &'static str,
    folder: &'static str,
    branch: &'static str,
    worktree: &'static str,
    recent: &'static str,
    current: &'static str,
    workspace: &'static str,
}

const UNICODE_ICONS: Icons = Icons { repo: "📦", folder: "📁", branch: "🌿", worktree: "🌳", recent: "🕘", current: "✓", workspace: "🔖" };
const ASCII_ICONS: Icons = Icons { repo: "[R]", folder: "[D]", branch: "br:", worktree: "wt:", recent: ">", current: "*", workspace: "ws:" };

/// 왼쪽 글을 줄임표로 자르고 흐린 정보를 오른쪽 끝에 붙여 한 줄로 만든다.
fn with_meta(head: &str, meta: &str, columns: usize) -> String {
    if meta.is_empty() {
        return truncate_to_width(head, columns, "…", false);
    }
    let meta_width = visible_width(meta) as i64;
    let left = truncate_to_width(head, (columns as i64 - meta_width - 3).max(10) as usize, "…", false);
    let gap = columns as i64 - visible_width(&left) as i64 - meta_width - 1;
    if gap >= 1 { format!("{left}{}{meta}", " ".repeat(gap as usize)) } else { left }
}

/// 줄이 많으면 앞쪽만 남기고 마지막 줄에 이어 읽는 방법을 적는다.
fn clip_lines(theme: &Theme, lines: Vec<String>, max: usize, more: &str) -> Vec<String> {
    if lines.len() <= max {
        return lines;
    }
    let mut out: Vec<String> = lines.into_iter().take(max.saturating_sub(1)).collect();
    out.push(theme.span("dim", &format!(" … {more}")));
    out
}

/// 세션 카드: 어디(저장소, 브랜치, 워크트리)와 언제, 제목, 최근 작업 한 줄(ADR 0045).
fn session_card(theme: &Theme, symbols: Symbols, columns: usize, now: f64, session: &JsValue, selected: bool, current: bool) -> Vec<String> {
    let icons = if symbols == Symbols::Ascii { ASCII_ICONS } else { UNICODE_ICONS };
    let herdr = session.get("herdr");
    let mut place = Vec::new();
    if let Some(repo) = truthy_text(session.get("repo")) {
        place.push(theme.span("title", &format!("{} {}", icons.repo, clip_line(&repo, 28))));
    } else {
        place.push(theme.span("path", &format!("{} {}", icons.folder, clip_line(&truthy_text(session.get("project")).unwrap_or_else(|| tr("tui.session.no_folder").to_string()), 28))));
    }
    if herdr.truthy() {
        let label = truthy_text(herdr.get("label")).unwrap_or_else(|| trf("herdr.workspace", &[("number", &text_of(herdr.get("number")))]));
        place.push(theme.span("label", &format!("{} {}", icons.workspace, clip_line(&label, 24))));
    }
    if let Some(branch) = truthy_text(session.get("branch")) {
        place.push(theme.span("success", &format!("{} {}{}", icons.branch, clip_line(&branch, 32), if session.get("detached").truthy() { tr("tui.session.detached") } else { "" })));
    }
    if let Some(worktree) = truthy_text(session.get("worktree")) {
        place.push(theme.span("label", &format!("{} {}", icons.worktree, clip_line(&worktree, 24))));
    }
    if current {
        place.push(theme.span("success", icons.current));
    }
    let head = format!("{}{}", if selected { theme.span("title", " → ") } else { "   ".to_string() }, place.join("  "));
    let auto = text_of(session.get("auto"));
    let provider = agent_label(session.get("provider"));
    let metas = [
        Some(if provider.is_empty() { tr("tui.session.no_provider").to_string() } else { provider }),
        auto_label(&auto, language()).map(str::to_string),
        truthy_text(session.get("host")),
        Some(ago_label(&text_of(session.get("updated")), now)),
    ];
    let meta = theme.span("dim", &metas.into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" • "));
    let title = truthy_text(session.get("title")).unwrap_or_else(|| tr("tui.session.untitled").to_string());
    let mut lines = vec![
        if visible_width(&head) + visible_width(&meta) + 2 <= columns { format!("{head}  {meta}") } else { truncate_to_width(&head, columns, "…", false) },
        format!("     {}", theme.span(if selected { "title" } else { "text" }, &clip_line(&title, columns.saturating_sub(6)))),
    ];
    if let Some(recent) = truthy_text(session.get("recent")) {
        lines.push(format!("     {}", theme.span("muted", &format!("{} {}", icons.recent, clip_line(&recent, columns.saturating_sub(9))))));
    }
    lines
}

fn session_preview(theme: &Theme, session: &JsValue, columns: usize, max: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut field = |name: &str, value: Option<String>| {
        if let Some(value) = value {
            lines.push(format!("{}{}", theme.span("dim", &format!(" {name}  ")), theme.span("muted", &clip_line(&value, columns.saturating_sub(16)))));
        }
    };
    field(tr("tui.session.field.folder"), truthy_text(session.get("cwd")));
    field(tr("tui.session.field.record"), Some(trf("tui.session.span", &[("started", &date_label(&text_of(session.get("started")))), ("updated", &date_label(&text_of(session.get("updated"))))])));
    field("SSH", truthy_text(session.get("ssh")));
    field(tr("tui.session.field.first"), truthy_text(session.get("first")));
    field(tr("tui.session.field.recent"), truthy_text(session.get("recent")));
    lines.truncate(max);
    lines
}

fn answer_text(answer: &JsValue) -> String {
    if !matches!(answer, JsValue::Object(_)) {
        return String::new();
    }
    let mut parts = vec![answer.get("headline").clone(), answer.get("explain").clone()];
    parts.extend(answer.get("details").as_array().cloned().unwrap_or_default());
    parts.iter().filter(|part| part.truthy()).map(text_of).collect::<Vec<_>>().join("\n\n")
}

struct Title {
    title: String,
    summary: String,
}

/// 대화 선택창의 미리 보기에 필요한 값.
struct Preview {
    option: JsValue,
    title: String,
    badge: String,
}

fn conversation_preview(theme: &Theme, md: &Md, history: &[JsValue], preview: &Preview, columns: usize, max: usize) -> Vec<String> {
    let Preview { option, title, badge } = preview;
    let rows = docent_core::conversations::thread_rows(history, option.get("thread"));
    let head = vec![format!("{} {}", theme.span("label", &format!(" {badge}")), theme.span("title", &clip_line(title, columns.saturating_sub(10))))];
    let mut foot = Vec::new();
    if let Some(last) = rows.last() {
        let question = truthy_text(last.get("display")).or_else(|| truthy_text(last.get("question"))).unwrap_or_default();
        let question = clip_line(&question, columns.saturating_sub(30).max(10));
        foot.push(theme.span("muted", &format!(" {}", tn(language(), "tui.conv.saved_last", rows.len() as u64, &[("question", &question)]))));
        let answer = last.get("answer");
        if matches!(answer, JsValue::Object(_))
            && let Some(headline) = truthy_text(answer.get("headline"))
        {
            foot.push(theme.span("muted", &format!(" {}", clip_line(&headline, columns.saturating_sub(4)))));
        }
    } else {
        foot.push(theme.span("dim", tr("tui.conv.preview_empty")));
    }
    let focus_text = option.get("focus").get("text");
    let body: Vec<String> = if focus_text.truthy() {
        md.lines(&text_of(focus_text), columns).to_vec()
    } else if text_of(option.get("kind")) == "all" {
        let skip = rows.len().saturating_sub(4);
        rows.iter().skip(skip).map(|row| theme.span("text", &format!(" • {}", clip_line(&truthy_text(row.get("display")).or_else(|| truthy_text(row.get("question"))).unwrap_or_default(), columns.saturating_sub(5))))).collect()
    } else {
        Vec::new()
    };
    let room = max.saturating_sub(head.len() + foot.len()).max(1);
    let mut out = head;
    out.extend(clip_lines(theme, body, room, tr("tui.more.read_all")));
    out.extend(foot);
    out
}

/// 명령. 한글과 영문 이름을 함께 보여 주고 둘 다로 고를 수 있다. 예: "/종료 (exit)", "/exit".
pub(super) struct Command {
    pub label: String,
    pub names: [&'static str; 2],
    pub aliases: &'static str,
    pub description: String,
    pub run: Cmd,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Cmd {
    Picker(PickerKind),
    /// 세션이 있어야 하는 선택창.
    SessionPicker(PickerKind),
    Details,
    Evidence,
    Review,
    Favorite,
    Refresh,
    Update,
    Restart,
    Mouse,
    Steer,
    Stop,
    Queue,
    Exit,
}

pub(super) struct ActiveCompletion {
    pub items: Vec<Command>,
    pub empty: &'static str,
}

impl Ui {
    pub(super) fn marks(&self) -> Marks {
        if self.symbols == Symbols::Ascii { Marks { busy: "*", wait: "~", done: "+", star: "*" } } else { Marks { busy: "●", wait: "◌", done: "✓", star: "★" } }
    }

    /// 이만큼 지난 세션은 "종료된 세션"으로 따로 본다. Herdr 에 열려 있거나 지금 보는 세션은 늘 진행 중으로 친다.
    fn is_ended(&self, session: &JsValue) -> bool {
        if text_of(session.get("id")) == self.session_id() && self.session.is_some() || session.get("herdr").truthy() {
            return false;
        }
        docent_core::js::date_parse(&text_of(session.get("updated"))).is_some_and(|time| time.is_finite() && (self.now_ms)() as f64 - time > ENDED_AFTER_MS)
    }

    /// 기본 목록과 개수에서 자동 실행 세션은 뺀다(ADR 0085). 지금 보는 세션은 남고, 검색하면 모두 찾는다.
    pub(super) fn listed_sessions(&self) -> Vec<&JsValue> {
        self.sessions.iter().filter(|session| !is_auto(session) || (self.session.is_some() && text_of(session.get("id")) == self.session_id())).collect()
    }

    fn session_items(&self) -> PickList {
        let searching = self.picker.as_ref().is_some_and(|p| p.kind == PickerKind::Sessions && !p.query.text.is_empty());
        let listed = self.listed_sessions();
        let ended = listed.iter().filter(|s| self.is_ended(s)).count();
        let shown: Vec<&JsValue> = if searching { self.sessions.iter().collect() } else { listed.iter().copied().filter(|s| self.ended_view == self.is_ended(s)).collect() };
        let mut list = PickList::new();
        let current_id = self.session.as_ref().map(|_| self.session_id());
        let now = (self.now_ms)() as f64;
        for session in shown {
            let current = current_id.as_deref() == Some(text_of(session.get("id")).as_str());
            let auto = text_of(session.get("auto"));
            let search = [
                truthy_text(session.get("repo")),
                truthy_text(session.get("project")),
                truthy_text(session.get("worktree")),
                truthy_text(session.get("branch")),
                truthy_text(session.get("provider")),
                Some(agent_label(session.get("provider"))),
                auto_label(&auto, language()).map(str::to_string),
                truthy_text(session.get("host")),
                truthy_text(session.get("herdr").get("label")),
                truthy_text(session.get("recent")),
                truthy_text(session.get("cwd")),
                truthy_text(session.get("first")),
            ]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
            let (theme, symbols, card_session, preview_session) = (self.theme.clone(), self.symbols, session.clone(), session.clone());
            let preview_theme = self.theme.clone();
            list.push(
                SelectItem {
                    label: truthy_text(session.get("title")).unwrap_or_else(|| tr("tui.session.untitled").to_string()),
                    search: Some(search),
                    current,
                    rows: Some(Box::new(move |selected, ctx: &RowContext| {
                        let mut lines = session_card(&theme, symbols, ctx.width, now, &card_session, selected, current);
                        lines.push(String::new());
                        lines
                    })),
                    preview_height: Some(5),
                    preview: Some(Box::new(move |columns, max| session_preview(&preview_theme, &preview_session, columns, max))),
                    ..SelectItem::default()
                },
                ItemMeta { keep_open: false, action: Action::OpenSession(session.clone()), cwd: truthy_text(session.get("cwd")), option: None },
            );
        }
        list.push(
            SelectItem {
                label: if self.ended_view { tr("tui.session.back_to_active").to_string() } else { tn(language(), "tui.session.show_ended", ended as u64, &[]) },
                tag: Some(tr(if self.ended_view { "tui.session.tag.active" } else { "tui.session.tag.ended" }).to_string()),
                search: Some(tr("tui.session.ended_search").to_string()),
                description: Some(tr(if self.ended_view { "tui.session.active_note" } else { "tui.session.ended_note" }).to_string()),
                ..SelectItem::default()
            },
            ItemMeta::keep(Action::ToggleEnded),
        );
        list
    }

    fn conversation_items(&self) -> PickList {
        let newest = self.cards.iter().rev().find(|card| !card.get("past").truthy()).map(|card| text_of(card.get("thread")));
        let sep = self.theme.span("dim", " • ");
        let marks = self.marks();
        let now = (self.now_ms)() as f64;
        let active_thread = self.active.as_ref().map(|ask| ask.job.thread.clone());
        let mut list = PickList::new();
        for option in self.conversation_options() {
            let card = Some(option.get("card")).filter(|c| c.truthy());
            let kind = text_of(option.get("kind"));
            let thread = text_of(option.get("thread"));
            let label = text_of(option.get("label"));
            let display = match card {
                Some(_) => {
                    let shown = card_display(option.get("answer"), &label);
                    Title { title: shown.title, summary: shown.summary }
                }
                None => Title { title: label.clone(), summary: String::new() },
            };
            let badge = if kind == "all" { tr("tui.badge.all") } else if let Some(card) = card { category(&text_of(card.get("sub"))).unwrap_or(tr("tui.badge.work")) } else { tr("tui.badge.saved") }.to_string();
            let auto = card.filter(|c| c.get("ask").truthy()).and_then(|c| self.auto_state(&text_of(c.get("ask").get("requestId"))));
            let count = option.get("count").clone();
            let status: Option<(&str, String)> = if active_thread.as_deref() == Some(thread.as_str()) {
                Some(("warning", format!("{} {}", marks.busy, tr("tui.conv.explaining"))))
            } else if let Some((stage, false)) = &auto {
                Some(("warning", format!("{} {}", marks.wait, tr(if stage.as_deref() == Some("queued") { "tui.conv.waiting" } else { "tui.conv.prefetching" }))))
            } else if count.truthy() {
                Some(("success", format!("{} {}", marks.done, trf("tui.conv.qa_count", &[("count", &text_of(&count))]))))
            } else if card.is_some_and(|c| text_of(c.get("autoState")) == "limited") {
                Some(("warning", tr("tui.conv.auto_limited").to_string()))
            } else {
                None
            };
            let when = match card {
                Some(card) => truthy_text(card.get("ts")).or_else(|| truthy_text(card.get("at"))),
                None => truthy_text(option.get("lastTs")),
            };
            let meta = [
                self.is_favorite(&thread).then(|| self.theme.span("label", marks.star)),
                card.filter(|_| newest.as_deref() == Some(thread.as_str())).map(|_| self.theme.span("success", "NEW")),
                status.map(|(role, text)| self.theme.span(role, &text)),
                when.map(|when| self.theme.span("dim", &ago_label(&when, now))),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(&sep);
            // 답이 없는 카드는 AI 가 한 말의 앞부분(제목 줄은 빼고)이나 선택지로 고르는 데 도움을 준다.
            let choices: Vec<String> = card.map(|c| c.get("options").as_array().map(|list| list.iter().filter_map(|entry| truthy_text(entry.get("label"))).collect()).unwrap_or_default()).unwrap_or_default();
            let preface = if card.is_some() { summary_sentences(&text_of(option.get("focus").get("text")).split('\n').skip(1).collect::<Vec<_>>().join("\n"), 2) } else { String::new() };
            let summary = if kind == "all" {
                tr("tui.conv.all_summary").to_string()
            } else if card.is_some() {
                Some(display.summary.clone()).filter(|s| !s.is_empty()).or_else(|| Some(if choices.is_empty() { preface.clone() } else { trf("tui.conv.choices", &[("choices", &choices.join(" / "))]) }).filter(|s| !s.is_empty())).unwrap_or_else(|| tr("tui.conv.open_source").to_string())
            } else {
                trf("tui.conv.saved_count", &[("count", &text_of(&count))])
            };
            let current = thread == self.thread;
            let (theme, history, md) = (self.theme.clone(), self.history.clone(), self.md.clone());
            let (rows_theme, rows_title, rows_summary, rows_badge, rows_meta) = (self.theme.clone(), display.title.clone(), summary.clone(), badge.clone(), meta);
            let preview = Preview { option: option.clone(), title: display.title.clone(), badge: badge.clone() };
            let done_mark = marks.done;
            list.push(
                SelectItem {
                    label: display.title.clone(),
                    search: Some(format!("{badge} {summary}")),
                    current,
                    rows: Some(Box::new(move |selected, ctx: &RowContext| {
                        let theme = &rows_theme;
                        let lead = if selected { theme.span("title", " → ") } else if current { theme.span("success", &format!(" {done_mark} ")) } else { "   ".to_string() };
                        let head = format!("{lead}{} {}", theme.span("label", &format!("[{rows_badge}]")), theme.span(if selected { "title" } else { "text" }, &clip_line(&rows_title, 200)));
                        vec![with_meta(&head, &rows_meta, ctx.width), format!("     {}", theme.span("muted", &clip_line(&rows_summary, ctx.width.saturating_sub(6)))), String::new()]
                    })),
                    preview: Some(Box::new(move |columns, max| conversation_preview(&theme, &md, &history, &preview, columns, max))),
                    ..SelectItem::default()
                },
                ItemMeta { keep_open: false, action: Action::OpenThread(option.clone()), cwd: None, option: Some(option) },
            );
        }
        list
    }

    fn answer_items(&self) -> PickList {
        let mut list = PickList::new();
        for row in self.displayed_history() {
            let answer = row.get("answer");
            let object = matches!(answer, JsValue::Object(_));
            let text = answer_text(answer);
            let (theme, md) = (self.theme.clone(), self.md.clone());
            let description = format!("{}{} • {}", date_label(&text_of(row.get("ts"))), if row.get("auto").truthy() { tr("tui.answer.prefetch_mark") } else { "" }, if object { truthy_text(answer.get("headline")).unwrap_or_else(|| tr("tui.answer.no_body").to_string()) } else { tr("tui.answer.none_saved").to_string() });
            let preview_text = text.clone();
            list.push(
                SelectItem {
                    label: truthy_text(row.get("display")).or_else(|| truthy_text(row.get("question"))).unwrap_or_else(|| tr("tui.answer.no_question").to_string()),
                    description: Some(description),
                    search: Some(text),
                    current: self.is_answer_selected(row),
                    preview: Some(Box::new(move |columns, max| {
                        let body = if preview_text.is_empty() { vec![theme.span("muted", tr("tui.answer.preview_empty"))] } else { md.lines(&preview_text, columns).to_vec() };
                        clip_lines(&theme, body, max, tr("tui.more.go_answer"))
                    })),
                    ..SelectItem::default()
                },
                ItemMeta::run(Action::OpenAnswer(row.clone())),
            );
        }
        list
    }

    fn profile_items(&self) -> PickList {
        let mut list = PickList::new();
        for profile in &self.profiles {
            let id = text_of(profile.get("id"));
            list.push(
                SelectItem {
                    label: format!("{}{}", profile_name(profile), if id == "default" { tr("tui.profile.default_mark") } else { "" }),
                    description: Some(format!("{} • {}", truthy_text(profile.get("defaultDifficulty")).unwrap_or_else(|| "NORMAL".to_string()), truthy_text(profile.get("model")).unwrap_or_else(|| tr("tui.profile.default_model").to_string()))),
                    current: id == text_of(self.profile.get("id")),
                    ..SelectItem::default()
                },
                ItemMeta::run(Action::ChooseProfile(profile.clone())),
            );
        }
        list
    }

    fn review_items(&self) -> PickList {
        let mut list = PickList::new();
        let Some(data) = self.wiki.as_ref().filter(|wiki| !wiki.loading) else {
            list.push(SelectItem { label: tr("tui.review.loading").to_string(), pinned: true, description: Some(tr("tui.review.wait").to_string()), ..SelectItem::default() }, ItemMeta::keep(Action::Noop));
            return list;
        };
        if data.pending > 0 {
            list.push(
                SelectItem { label: tn(language(), "tui.review.extract", data.pending as u64, &[]), pinned: true, search: Some(tr("tui.review.extract_search").to_string()), description: Some(tr("tui.review.extract_note").to_string()), ..SelectItem::default() },
                ItemMeta::keep(Action::ExtractWiki),
            );
        }
        let width = self.width();
        for entry in &data.entries {
            let (term, gloss) = (text_of(entry.get("term")), text_of(entry.get("gloss")));
            let theme = self.theme.clone();
            let shown = entry.clone();
            list.push(
                SelectItem {
                    label: term.clone(),
                    search: Some(format!("{term} {gloss}")),
                    description: Some(trf("tui.review.entry", &[("count", &text_of(entry.get("count"))), ("gloss", &gloss)])),
                    preview: Some(Box::new(move |_columns, max| {
                        let mut lines = vec![theme.span("title", &format!(" {}", text_of(shown.get("term")))), theme.span("muted", &format!(" {}", text_of(shown.get("gloss")))), String::new()];
                        for context in shown.get("contexts").as_array().into_iter().flatten().take(max.saturating_sub(3).max(1)) {
                            let headline = truthy_text(context.get("headline")).or_else(|| truthy_text(context.get("question"))).unwrap_or_default();
                            lines.push(theme.span("dim", &format!(" {}  {}", date_label(&text_of(context.get("ts"))), clip_line(&headline, width.saturating_sub(4)))));
                        }
                        clip_lines(&theme, lines, max, tr("tui.more.related"))
                    })),
                    ..SelectItem::default()
                },
                ItemMeta::run(Action::ShowGlossary(entry.clone())),
            );
        }
        list
    }

    /// 현재 보는 답: 고른 답, 없으면 이 대화의 마지막 답.
    pub(super) fn current_answer_row(&self) -> Option<&JsValue> {
        let rows = self.displayed_history();
        rows.iter().copied().find(|row| self.selected_answer.is_some() && self.is_answer_selected(row)).or_else(|| rows.last().copied())
    }

    fn evidence_items(&self) -> PickList {
        let mut list = PickList::new();
        let width = self.width();
        let citations: Vec<JsValue> = self.current_answer_row().map(|row| row.get("answer").get("citations").as_array().cloned().unwrap_or_default()).unwrap_or_default();
        for citation in citations.into_iter().filter(|c| c.get("id").truthy() && c.get("sessionId").truthy()) {
            let label = source_label_in(&citation, language());
            let excerpt = text_of(citation.get("excerpt"));
            let (theme, md, preview_label, preview_excerpt) = (self.theme.clone(), self.md.clone(), label.clone(), excerpt.clone());
            list.push(
                SelectItem {
                    search: Some(format!("{label} {excerpt}")),
                    description: Some(if excerpt.is_empty() { tr("tui.evidence.saved_excerpt").to_string() } else { excerpt }),
                    preview: Some(Box::new(move |_columns, max| {
                        let mut lines = vec![theme.span("title", &format!(" {preview_label}")), String::new()];
                        lines.extend(md.lines(if preview_excerpt.is_empty() { tr("tui.evidence.no_excerpt") } else { &preview_excerpt }, width).iter().cloned());
                        clip_lines(&theme, lines, max, tr("tui.more.check_source"))
                    })),
                    label,
                    ..SelectItem::default()
                },
                ItemMeta::run(Action::LoadEvidence(citation)),
            );
        }
        list
    }

    /// 모델을 고르지 않았을 때 설명에 쓰이는 이 세션의 모델 한 줄.
    fn session_model_text(&self) -> String {
        if self.session.is_none() {
            return tr("tui.model.pick_session").to_string();
        }
        let Some(info) = &self.session_model else { return tr("tui.model.checking").to_string() };
        let (raw, model) = (info.get("raw"), info.get("model"));
        if model.truthy() {
            return trf("tui.model.session_is", &[("name", &text_of(model.get("name"))), ("selector", &text_of(model.get("selector")))]);
        }
        if raw.truthy() { trf("tui.model.not_in_catalog", &[("model", &text_of(raw))]) } else { tr("tui.model.no_record").to_string() }
    }

    fn patch(patch: JsValue, message: &str) -> ItemMeta {
        ItemMeta::keep(Action::Patch(patch, message.to_string()))
    }

    /// 설정 선택창 항목. 깊이, 미리 설명, 모델은 고른 뒤에도 창이 남아 이어서 바꿀 수 있다.
    fn settings_items(&self) -> PickList {
        let profile = &self.profile;
        let mut list = PickList::new();
        let current_depth = truthy_text(profile.get("defaultDifficulty")).unwrap_or_else(|| "NORMAL".to_string());
        for (depth, description) in DEPTHS {
            list.push(
                SelectItem { tag: Some(tr("tui.settings.tag.depth").to_string()), label: depth.to_string(), search: Some(tr("tui.settings.search.depth").to_string()), description: Some(tr(description).to_string()), current: current_depth == depth, ..SelectItem::default() },
                Self::patch(JsValue::object([("defaultDifficulty", JsValue::str(depth))]), &trf("tui.settings.depth_done", &[("depth", depth)])),
            );
        }
        let auto = *profile.get("autoExplain") != JsValue::Bool(false);
        list.push(
            SelectItem {
                tag: Some(tr("tui.settings.tag.auto").to_string()),
                label: tr(if auto { "tui.settings.turn_off" } else { "tui.settings.turn_on" }).to_string(),
                search: Some(tr("tui.settings.search.auto").to_string()),
                description: Some(tr(if auto { "tui.settings.auto_on_note" } else { "tui.settings.auto_off_note" }).to_string()),
                ..SelectItem::default()
            },
            Self::patch(JsValue::object([("autoExplain", JsValue::Bool(!auto))]), tr(if auto { "tui.settings.auto_off_done" } else { "tui.settings.auto_on_done" })),
        );
        let selected = truthy_text(profile.get("model"));
        list.push(
            SelectItem { tag: Some(tr("tui.settings.tag.model").to_string()), label: tr("tui.settings.session_model").to_string(), search: Some(tr("tui.settings.search.model_default").to_string()), description: Some(self.session_model_text()), current: selected.is_none(), ..SelectItem::default() },
            Self::patch(JsValue::object([("model", JsValue::Null)]), tr("tui.settings.session_model_done")),
        );
        let scope: Option<Vec<String>> = profile.get("modelScope").as_array().filter(|list| !list.is_empty()).map(|list| list.iter().map(text_of).collect());
        for model in self.models.iter().flat_map(|models| models.list.iter()) {
            let model_selector = text_of(model.get("selector"));
            if scope.as_ref().is_some_and(|scope| !scope.contains(&model_selector) && selected.as_deref() != Some(model_selector.as_str())) {
                continue; // 범위 밖 모델은 숨기되 지금 고른 모델은 둔다
            }
            let name = truthy_text(model.get("name")).unwrap_or_else(|| model_selector.clone());
            list.push(
                SelectItem { tag: Some(tr("tui.settings.tag.model").to_string()), label: name.clone(), search: Some(trf("tui.settings.search.model", &[("provider", &text_of(model.get("provider")))])), description: Some(model_selector.clone()), current: selected.as_deref() == Some(model_selector.as_str()), ..SelectItem::default() },
                Self::patch(JsValue::object([("model", JsValue::str(&model_selector))]), &trf("tui.settings.model_done", &[("name", &name)])),
            );
        }
        list.push(
            SelectItem {
                tag: Some(tr("tui.settings.tag.scope").to_string()),
                label: match &scope {
                    Some(scope) => tn(language(), "tui.settings.scope_edit", scope.len() as u64, &[]),
                    None => tr("tui.settings.scope_set").to_string(),
                },
                search: Some(tr("tui.settings.search.scope").to_string()),
                description: Some(tr(if scope.is_some() { "tui.settings.scope_edit_note" } else { "tui.settings.scope_set_note" }).to_string()),
                ..SelectItem::default()
            },
            ItemMeta::run(Action::OpenPicker(PickerKind::ModelScope)),
        );
        if scope.is_some() {
            list.push(
                SelectItem { tag: Some(tr("tui.settings.tag.scope").to_string()), label: tr("tui.settings.scope_clear").to_string(), search: Some(tr("tui.settings.search.scope_clear").to_string()), description: Some(tr("tui.settings.scope_clear_note").to_string()), ..SelectItem::default() },
                Self::patch(JsValue::object([("modelScope", JsValue::Null)]), tr("tui.settings.scope_cleared")),
            );
        }
        let current_profile = text_of(profile.get("id"));
        for entry in &self.profiles {
            list.push(
                SelectItem {
                    tag: Some(tr("tui.settings.tag.profile").to_string()),
                    label: profile_name(entry),
                    search: Some(tr("tui.settings.search.profile").to_string()),
                    description: Some(tr(if text_of(entry.get("id")) == "default" { "tui.settings.profile_default" } else { "tui.settings.profile_other" }).to_string()),
                    current: text_of(entry.get("id")) == current_profile,
                    ..SelectItem::default()
                },
                ItemMeta::run(Action::ChooseProfile(entry.clone())),
            );
        }
        for (lang, name) in LANGUAGES {
            list.push(
                SelectItem { tag: Some(tr("tui.settings.tag.language").to_string()), label: name.to_string(), search: Some(format!("language {} {name}", lang.tag())), description: Some(tr("tui.settings.language_note").to_string()), current: language() == lang, ..SelectItem::default() },
                ItemMeta::keep(Action::SetLanguage(lang)),
            );
        }
        list
    }

    /// 모델 범위 선택창 항목: 맨 위 저장 항목(검색해도 남음)과 모델별 체크. Enter 로 담고 뺀다.
    fn model_scope_items(&self) -> PickList {
        let draft = &self.scope_draft;
        let mut list = PickList::new();
        list.push(
            SelectItem {
                tag: Some(tr("tui.settings.tag.save").to_string()),
                label: tn(language(), "tui.scope.save", draft.len() as u64, &[]),
                pinned: true,
                search: Some(tr("tui.scope.search.save").to_string()),
                description: Some(tr(if draft.is_empty() { "tui.scope.save_empty_note" } else { "tui.scope.save_note" }).to_string()),
                ..SelectItem::default()
            },
            ItemMeta::run(Action::SaveScope),
        );
        for model in self.models.iter().flat_map(|models| models.list.iter()) {
            let selector = text_of(model.get("selector"));
            list.push(
                SelectItem { tag: truthy_text(model.get("provider")), label: truthy_text(model.get("name")).unwrap_or_else(|| selector.clone()), search: Some(selector.clone()), description: Some(selector.clone()), current: draft.contains(&selector), ..SelectItem::default() },
                ItemMeta::keep(Action::ToggleScope(selector)),
            );
        }
        list
    }

    pub(super) fn pick_items(&self, kind: PickerKind) -> PickList {
        match kind {
            PickerKind::Sessions => self.session_items(),
            PickerKind::Conversations => self.conversation_items(),
            PickerKind::Answers => self.answer_items(),
            PickerKind::Evidence => self.evidence_items(),
            PickerKind::Review => self.review_items(),
            PickerKind::Profiles => self.profile_items(),
            PickerKind::ModelScope => self.model_scope_items(),
            PickerKind::Settings => self.settings_items(),
        }
    }

    pub(super) fn picker_detail(&self, kind: PickerKind) -> String {
        match kind {
            PickerKind::Sessions if self.ended_view => tr("tui.detail.ended").to_string(),
            PickerKind::Sessions => tn(language(), "tui.detail.sessions", self.listed_sessions().iter().filter(|s| !self.is_ended(s)).count() as u64, &[]),
            PickerKind::Conversations => trf("tui.detail.conversations", &[("cards", &self.cards.len().to_string()), ("saved", &self.conversation_options().iter().filter(|o| text_of(o.get("kind")) == "saved").count().to_string())]),
            PickerKind::Answers => tr("tui.detail.answers").to_string(),
            PickerKind::Evidence => tn(language(), "tui.detail.evidence", self.evidence_items().select.len() as u64, &[]),
            PickerKind::Review => match &self.wiki {
                Some(wiki) if wiki.error.is_some() => trf("tui.detail.review_failed", &[("error", wiki.error.as_deref().unwrap_or(""))]),
                wiki => format!(
                    "{}{}",
                    tn(language(), "tui.detail.terms", wiki.as_ref().map_or(0, |w| w.entries.len()) as u64, &[]),
                    wiki.as_ref().filter(|w| w.pending > 0).map(|w| tn(language(), "tui.detail.pending", w.pending as u64, &[])).unwrap_or_default()
                ),
            },
            PickerKind::Profiles => tr("tui.detail.profiles").to_string(),
            PickerKind::ModelScope => tn(language(), "tui.detail.scope", self.scope_draft.len() as u64, &[]),
            PickerKind::Settings => match &self.models {
                Some(models) if models.loading => tr("tui.detail.models_loading").to_string(),
                Some(models) if models.error.is_some() => trf("tui.detail.models_failed", &[("error", models.error.as_deref().unwrap_or(""))]),
                _ => trf("tui.detail.profile", &[("name", &profile_name(&self.profile))]),
            },
        }
    }

    /// 열 때와 새 카드가 올 때 고를 항목. 현재 세션, 지금 폴더의 세션, 설명 중이거나 가장 새 카드, 지금 쓰는 값 순이다.
    pub(super) fn default_index(&self, picker: &Picker, list: &PickList, shown: &[usize]) -> usize {
        let found = |test: &dyn Fn(usize) -> bool| shown.iter().position(|&i| test(i)).unwrap_or(0);
        let current = |i: usize| list.select[i].current;
        match picker.kind {
            PickerKind::Sessions => {
                if let Some(at) = shown.iter().position(|&i| current(i)) {
                    return at;
                }
                let here = self.cwd.replace('\\', "/");
                found(&|i| {
                    let folder = list.meta[i].cwd.as_deref().unwrap_or("").replace('\\', "/");
                    !folder.is_empty() && (here == folder || here.starts_with(&format!("{folder}/")))
                })
            }
            PickerKind::Conversations => {
                if !picker.auto {
                    return found(&current);
                }
                if let Some(ask) = &self.active
                    && let Some(at) = shown.iter().position(|&i| list.meta[i].option.as_ref().is_some_and(|o| text_of(o.get("thread")) == ask.job.thread))
                {
                    return at;
                }
                found(&|i| list.meta[i].option.as_ref().is_some_and(|o| text_of(o.get("kind")) == "card"))
            }
            PickerKind::Answers => shown.iter().position(|&i| current(i)).unwrap_or_else(|| shown.len().saturating_sub(1)),
            PickerKind::ModelScope => 0,
            _ => found(&current),
        }
    }

    /// 열려 있는 선택창의 현재 순번. 아직 사용자가 움직이지 않았으면 첫 그리기 전이어도 기본 항목 순번을 쓴다.
    pub(super) fn resolved_picker_index(&self, picker: &super::Picker, list: &PickList, shown: &[usize]) -> usize {
        let index = if picker.touched { picker.index } else { self.default_index(picker, list, shown) };
        index.min(shown.len().saturating_sub(1))
    }

    /// 대화 선택창을 열거나 검색을 비워 `touched=false` 가 된 시점의 기본 항목 순번과 스레드를 보존한다.
    pub(super) fn sync_picker_default_thread(&mut self) {
        let Some(picker) = self.picker.clone().filter(|p| p.kind == PickerKind::Conversations && !p.touched) else { return };
        let list = self.pick_items(PickerKind::Conversations);
        let shown = list.visible(&picker.query.text);
        let index = self.default_index(&picker, &list, &shown);
        let thread = shown.get(index).and_then(|&i| list.meta[i].option.as_ref()).map(|o| text_of(o.get("thread")));
        if let Some(open) = self.picker.as_mut() {
            open.index = index;
            open.shown_thread = thread;
        }
    }

    /// 선택창에서 Ctrl+F 가 즐겨찾기할 대화 항목.
    /// 사용자가 직접 선택하기 전(`touched=false`)에는 열 때의 기본 대상이나 마지막으로 실제 그린 대화를 유지해
    /// 새 카드 도착과 다시 그리기 사이에 아직 안 보이는 카드의 즐겨찾기가 바뀌지 않게 한다.
    pub(super) fn picker_favorite_option(&self, picker: &super::Picker) -> Option<JsValue> {
        let list = self.pick_items(picker.kind);
        let shown = list.visible(&picker.query.text);
        if !picker.touched
            && let Some(thread) = &picker.shown_thread
            && let Some(&at) = shown.iter().find(|&&i| list.meta[i].option.as_ref().is_some_and(|o| text_of(o.get("thread")) == *thread))
        {
            return list.meta[at].option.clone();
        }
        let index = self.resolved_picker_index(picker, &list, &shown);
        shown.get(index).and_then(|&i| list.meta[i].option.clone())
    }

    /// 대화 선택창이 열려 있고 사용자가 고른 항목이 있으면 그 스레드 id 를 기억한다.
    pub(super) fn selected_conversation_thread(&self) -> Option<String> {
        let picker = self.picker.as_ref().filter(|p| p.kind == PickerKind::Conversations && p.touched)?;
        let list = self.pick_items(PickerKind::Conversations);
        let shown = list.visible(&picker.query.text);
        let &at = shown.get(picker.index.min(shown.len().saturating_sub(1)))?;
        list.meta[at].option.as_ref().map(|o| text_of(o.get("thread")))
    }

    /// 기록이나 카드가 바뀌어 대화 목록 순서가 달라져도 사용자가 가리키던 대화를 계속 가리키게 한다.
    pub(super) fn restore_conversation_selection(&mut self, thread: Option<String>) {
        let Some(thread) = thread else { return };
        let Some(picker) = self.picker.as_ref().filter(|p| p.kind == PickerKind::Conversations && p.touched) else { return };
        let list = self.pick_items(PickerKind::Conversations);
        let shown = list.visible(&picker.query.text);
        if let Some(pos) = shown.iter().position(|&i| list.meta[i].option.as_ref().is_some_and(|o| text_of(o.get("thread")) == thread))
            && let Some(open) = self.picker.as_mut()
        {
            open.index = pos;
        }
    }

    // --- 명령 목록 ---
    /// 한글 이름은 모든 언어에서 받고, 이름표에는 ko 일 때만 함께 보인다.
    fn command(ko: &'static str, en: &'static str, aliases: &'static str, description: impl Into<String>, run: Cmd) -> Command {
        let label = if language() == Lang::Ko { format!("/{ko} ({en})") } else { format!("/{en}") };
        Command { label, names: [ko, en], aliases, description: description.into(), run }
    }

    pub(super) fn command_items(&self) -> Vec<Command> {
        let restart = match &self.server_version {
            Some(version) if version != super::CLIENT_VERSION => trf("tui.cmd.restart_new", &[("version", version)]),
            _ => tr("tui.cmd.restart").to_string(),
        };
        let mut items = vec![
            Self::command("세션", "session", "", tr("tui.cmd.session"), Cmd::Picker(PickerKind::Sessions)),
            Self::command("대화", "thread", "conversation card", tr("tui.cmd.thread"), Cmd::SessionPicker(PickerKind::Conversations)),
            Self::command("답변", "answers", "history", tr("tui.cmd.answers"), Cmd::SessionPicker(PickerKind::Answers)),
            Self::command("자세히", "details", "expand more", tr("tui.cmd.details"), Cmd::Details),
            Self::command("근거", "evidence", "source citation 원문", tr("tui.cmd.evidence"), Cmd::Evidence),
            Self::command("사전", "review", "glossary terms 복습 배운 내용 용어", tr("tui.cmd.review"), Cmd::Review),
            Self::command("즐겨찾기", "favorite", "star bookmark", tr("tui.cmd.favorite"), Cmd::Favorite),
            Self::command("설정", "settings", "config model depth profile language", tr("tui.cmd.settings"), Cmd::Picker(PickerKind::Settings)),
            Self::command("새로고침", "refresh", "reload", tr("tui.cmd.refresh"), Cmd::Refresh),
            Self::command("업데이트", "update", "upgrade version 버전", tr("tui.cmd.update"), Cmd::Update),
            Self::command("재시작", "restart", "relaunch 다시", restart, Cmd::Restart),
            Self::command("마우스", "mouse", "wheel click select", tr(if self.mouse.enabled { "tui.cmd.mouse_off" } else { "tui.cmd.mouse_on" }), Cmd::Mouse),
        ];
        if self.active.is_some() {
            items.push(Self::command("바로잡기", "steer", "", tr("tui.cmd.steer"), Cmd::Steer));
            items.push(Self::command("중단", "stop", "cancel", tr("tui.cmd.stop"), Cmd::Stop));
        }
        if !self.client.queue().is_empty() {
            items.push(Self::command("대기", "queue", "edit unqueue", tr("tui.cmd.queue"), Cmd::Queue));
        }
        items.push(Self::command("종료", "exit", "quit", tr("tui.cmd.exit"), Cmd::Exit));
        items
    }

    /// 입력창 전체가 `/` 와 거르기 글자일 때만 열린다. Esc 는 글자를 그대로 둔다.
    pub(super) fn active_completion(&mut self) -> Option<ActiveCompletion> {
        if self.picker.is_some() || self.purpose == Purpose::Steer {
            return None;
        }
        let text = self.draft().text;
        let query = text.strip_prefix('/').filter(|rest| !rest.contains('\n'))?;
        if self.completion.dismissed.as_deref() == Some(text.as_str()) {
            return None;
        }
        let lowered = query.to_lowercase();
        let terms: Vec<&str> = lowered.split(crate::text::is_ws).filter(|term| !term.is_empty()).collect();
        let mut items: Vec<Command> = self
            .command_items()
            .into_iter()
            .filter(|item| {
                let haystack = format!("{} {} {} {}", item.label, item.names.join(" "), item.aliases, item.description).to_lowercase();
                terms.iter().all(|term| haystack.contains(term))
            })
            .collect();
        // 이름이 입력한 글자로 시작하는 명령을 먼저 둔다. "/s" 는 설명에 s 가 든 명령보다 session, settings, stop 이 앞선다.
        if let Some(first) = terms.first() {
            let (mut starts, rest): (Vec<Command>, Vec<Command>) = items.into_iter().partition(|item| item.names.iter().any(|name| name.to_lowercase().starts_with(first)));
            starts.extend(rest);
            items = starts;
        }
        if self.completion.key != text {
            self.completion.key = text;
            self.completion.index = 0;
        }
        self.completion.index = self.completion.index.min(items.len().saturating_sub(1));
        Some(ActiveCompletion { items, empty: tr("tui.cmd.none") })
    }

    /// 입력창 아래의 명령 목록: `→` 가 고른 항목이고 설명은 흐리게.
    pub(super) fn completion_rows(&mut self) -> Vec<Item> {
        let Some(completion) = self.active_completion() else { return Vec::new() };
        let (width, height) = (self.width(), self.height());
        let theme = self.theme.clone();
        let total = completion.items.len();
        let max = height.saturating_sub(14).clamp(2, 8);
        let index = self.completion.index;
        let start = (index as i64 - (max / 2) as i64).min(total as i64 - max as i64).max(0) as usize;
        let visible: Vec<&Command> = completion.items.iter().skip(start).take(max).collect();
        let label_width = (width * 45 / 100).min(visible.iter().map(|item| visible_width(&item.label)).fold(8, usize::max));
        let mut rows = vec![format!("{}{}", theme.span("title", tr("tui.cmd.title")), theme.span("dim", tr("tui.cmd.keys")))];
        if total == 0 {
            rows.push(theme.span("dim", &format!("   {}", completion.empty)));
        }
        for (offset, item) in visible.iter().enumerate() {
            let selected = start + offset == index;
            let label = clip_line(&item.label, label_width);
            let padded = format!("{label}{}", " ".repeat(label_width.saturating_sub(visible_width(&label))));
            let room = width as i64 - label_width as i64 - 8;
            let description = if room > 6 && !item.description.is_empty() { theme.span("muted", &clip_line(&item.description, room as usize)) } else { String::new() };
            rows.push(format!("{}{}   {description}", if selected { theme.span("title", " → ") } else { "   ".to_string() }, theme.span(if selected { "title" } else { "text" }, &padded)));
        }
        if total > max {
            rows.push(theme.span("dim", &format!("   ({}/{total})", index + 1)));
        }
        rows.into_iter().map(Item::rich).collect()
    }
}
