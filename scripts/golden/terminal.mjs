#!/usr/bin/env node
// terminal 골든 생성기 (계획 §6 터미널, P4-A): 0.x 터미널의 순수 함수(폭, 입력 해석기, 글 편집, 마우스, 선택창, 상태줄, 테마, Herdr 재개 명령).
// 기대값은 app/terminal-*.mjs 와 pi-tui 의 실제 0.x 호출 결과다. 폭의 정본은 pi-tui visibleWidth/truncateToWidth 다(계약 3).
// 입력 해석기의 ESC 80ms 는 생성기가 setTimeout 을 가짜로 바꿔 chunk `{"timeout": true}` 에서 대기 함수를 직접 부른다(0.x 코드는 그대로).
// CLI: node scripts/golden/terminal.mjs [--check | --rust-tables]
//   --rust-tables: crates/docent-tui/src/width_tables.rs (폭 계산이 쓰는 유니코드 표)를 이 Node 의 ICU 로 다시 만든다.
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { eastAsianWidth } from "get-east-asian-width";
import { truncateToWidth, visibleWidth } from "@earendil-works/pi-tui";
import { TerminalInput, editLine, layoutDraft, terminalSafeText, wrapTerminalText } from "../../app/terminal-input.mjs";
import { highlightRow, indexAtColumn, orderedSelection, rowRange, selectedText, wordRange } from "../../app/terminal-mouse.mjs";
import { defaultRows, filterItems, renderSelector, scrollStart, withCaret } from "../../app/terminal-select.mjs";
import { formatDuration, renderStatusRow, statusMetrics, statusSegments, statusSymbols } from "../../app/terminal-status.mjs";
import { createTerminalTheme } from "../../app/terminal-theme.mjs";
import { resumeCommand } from "../../app/terminal-herdr.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/terminal");
const TABLES_PATH = join(ROOT, "crates/docent-tui/src/width_tables.rs");

const plain = (value) => JSON.parse(JSON.stringify(value ?? null));
const batch = (fn) => (input) => plain({ cases: input.cases.map((c) => ({ id: c.id, result: fn(c) })) });
const hex = (n) => n.toString(16);

// ---------- 폭 훑기: 코드 포인트 하나(+접미사)의 pi-tui 폭을 같은 값끼리 묶는다. 짝 없는 서로게이트는 Rust 문자열에 없으므로 뺀다.
function widthRuns(suffix) {
	const runs = [];
	let start = 0, width = -1;
	for (let cp = 0; cp <= 0x10ffff; cp++) {
		if (cp >= 0xd800 && cp <= 0xdfff) {
			if (width >= 0) runs.push(`${hex(start)}-${hex(0xd7ff)}:${width}`);
			width = -1;
			cp = 0xdfff;
			continue;
		}
		const w = visibleWidth(String.fromCodePoint(cp) + suffix);
		if (w !== width) {
			if (width >= 0) runs.push(`${hex(start)}-${hex(cp - 1)}:${width}`);
			start = cp;
			width = w;
		}
	}
	runs.push(`${hex(start)}-10ffff:${width}`);
	return runs;
}

// ---------- RGI 이모지 후보: 단일, +FE0F, +피부색, 국기, 열쇠 글자, 태그 깃발, ZWJ 두 요소. Node 정규식(RGI_Emoji)이 가려낸다.
const RGI = /^\p{RGI_Emoji}$/v;
function emojiLists() {
	const isEmoji = /^\p{Emoji}$/u, isMod = /^\p{Emoji_Modifier}$/u, isBase = /^\p{Emoji_Modifier_Base}$/u;
	const emoji = [];
	for (let cp = 0xa0; cp <= 0x1faff; cp++) {
		const ch = String.fromCodePoint(cp);
		if (isEmoji.test(ch) && !(cp >= 0x1f1e6 && cp <= 0x1f1ff)) emoji.push(ch);
	}
	const rgi = [];
	for (const ch of emoji) {
		for (const text of [ch, `${ch}\uFE0F`]) if (RGI.test(text)) rgi.push(text);
		if (isBase.test(ch)) for (let m = 0x1f3fb; m <= 0x1f3ff; m++) if (RGI.test(ch + String.fromCodePoint(m))) rgi.push(ch + String.fromCodePoint(m));
	}
	for (const key of "0123456789#*") rgi.push(`${key}\uFE0F\u20E3`);
	for (let a = 0x1f1e6; a <= 0x1f1ff; a++) for (let b = 0x1f1e6; b <= 0x1f1ff; b++) {
		const flag = String.fromCodePoint(a, b);
		if (RGI.test(flag)) rgi.push(flag);
	}
	for (const tag of ["gbeng", "gbsct", "gbwls"]) rgi.push(String.fromCodePoint(0x1f3f4, ...[...tag].map((c) => 0xe0000 + c.charCodeAt(0)), 0xe007f));
	// ZWJ 두 요소: 요소는 이모지(+FE0F)이고, 피부색 요소는 따로 넣지 않는다(표본 목록에서 따로 시험한다).
	const elements = [];
	for (const ch of emoji) {
		if (isMod.test(ch) || /^[0-9#*]$/.test(ch)) continue;
		elements.push(ch);
		if (!RGI.test(ch)) elements.push(`${ch}\uFE0F`);
	}
	// 글자 모양이 기본인(Emoji_Presentation 이 아닌) 글자 중 RGI ZWJ 조합에 끼는 것은 21개뿐이다(Rust `ZWJ_TEXT_BASES`).
	// 그 밖의 글자가 첫 요소인 비 RGI 조합만 표본으로 쓴다(표본의 폭은 pi-tui 가 정한다).
	const zwjRgi = [], textFirst = [], participants = new Set();
	const base = (part) => String.fromCodePoint(part.codePointAt(0));
	const isPresentation = (part) => /^\p{Emoji_Presentation}$/u.test(base(part));
	for (const a of elements) for (const b of elements) {
		const seq = `${a}\u200d${b}`;
		if (RGI.test(seq)) {
			zwjRgi.push(seq);
			for (const part of [a, b]) if (!isPresentation(part)) participants.add(part.codePointAt(0));
		} else if (!isPresentation(a)) textFirst.push([a, seq]);
	}
	const zwjNot = textFirst.filter(([a]) => !participants.has(a.codePointAt(0))).filter((_, i) => i % 400 === 0).map(([, seq]) => seq);
	return { single: rgi, zwj: zwjRgi, not: zwjNot };
}

const LONG_RGI = [
	"👨‍👩‍👧", "👨‍👩‍👧‍👦", "👩‍❤️‍👨", "👩‍❤️‍💋‍👨", "🧑🏽‍🤝‍🧑🏻", "🏳️‍🌈", "🏳️‍⚧️", "🏴‍☠️", "👁️‍🗨️", "❤️‍🔥", "❤️‍🩹", "🧑🏻‍💻", "🕵️‍♀️", "👩🏿‍🦳", "🙂‍↔️",
];

// ---------- 입력 해석기: 조각마다 나온 이벤트 목록.
function withFakeTimers(run) {
	const real = { set: globalThis.setTimeout, clear: globalThis.clearTimeout };
	let pending = null;
	globalThis.setTimeout = (callback) => { pending = { callback }; return pending; };
	globalThis.clearTimeout = (timer) => { if (timer && timer === pending) pending = null; };
	try {
		return run(() => { const timer = pending; pending = null; if (timer) timer.callback(); });
	} finally {
		globalThis.setTimeout = real.set;
		globalThis.clearTimeout = real.clear;
	}
}

function expandChunk(chunk) {
	return typeof chunk === "string" ? chunk : chunk.repeat.repeat(chunk.count);
}

// 한도 시험의 큰 붙여넣기 글은 길이만 남긴다: 앞 열 코드 단위 + `…[UTF-16 길이]`. 200 코드 단위 이하는 그대로.
const brief = (event) => (typeof event.text === "string" && event.text.length > 200 ? { ...event, text: `${event.text.slice(0, 10)}…[${event.text.length}]` } : event);

function inputSteps(chunks) {
	return withFakeTimers((fire) => {
		let current = [];
		const input = new TerminalInput((event) => current.push(event));
		const steps = [];
		for (const chunk of chunks) {
			current = [];
			if (chunk.timeout) fire();
			else input.feed(expandChunk(chunk));
			steps.push(current.map(brief));
		}
		input.close();
		return steps;
	});
}

function withNow(now, run) {
	const real = Date.now;
	Date.now = () => now;
	try { return run(); } finally { Date.now = real; }
}

const T = { timeout: true };
const envOf = (c) => c.env ?? {};

// 선택창 항목: JSON 에는 함수를 못 쓰므로 `preview`(줄 목록), `rows`(줄 목록)를 항상 같은 줄을 돌려주는 함수로 바꾼다.
function selectItem(item) {
	const { preview, rows, ...rest } = item;
	return { ...rest, ...(preview ? { preview: () => preview } : {}), ...(rows ? { rows: () => rows } : {}) };
}

function statusView(view) {
	return { ...view, ask: view.ask ?? null, session: view.session ?? null };
}

export const EVALUATORS = {
	width: batch((c) => visibleWidth(c.text)),
	"width-sweep": batch((c) => widthRuns(c.suffix)),
	"width-list": (input) => plain({ widths: input.texts.map((text) => String(visibleWidth(text))).join("") }),
	truncate: batch((c) => truncateToWidth(c.text, c.width, c.ellipsis, c.pad)),
	input: batch((c) => inputSteps(c.chunks)),
	"safe-text": batch((c) => terminalSafeText(c.text)),
	"edit-line": batch((c) => {
		const line = { ...c.line };
		const handled = c.events.map((event) => editLine(line, event, c.limit));
		return { handled, line };
	}),
	"layout-draft": batch((c) => layoutDraft(c.text, c.cursor, c.columns)),
	"wrap-text": batch((c) => wrapTerminalText(c.text, c.width)),
	"mouse-ordered": batch((c) => orderedSelection(c.selection)),
	"mouse-row-range": batch((c) => rowRange(c.selection, c.row, c.columns)),
	"mouse-selected-text": batch((c) => selectedText(c.rows, c.selection)),
	"mouse-word-range": batch((c) => wordRange(c.plain, c.column)),
	"mouse-highlight": batch((c) => highlightRow(c.plain, c.range)),
	"mouse-index-at-column": batch((c) => indexAtColumn(c.parts, c.column)),
	"select-filter": batch((c) => filterItems(c.items, c.query).map((item) => item.label)),
	"select-scroll-start": batch((c) => scrollStart((i) => c.heights[i], c.heights.length, c.index, c.start, c.lines)),
	"select-with-caret": batch((c) => withCaret(createTerminalTheme(envOf(c)), c.parts, c.index)),
	"select-default-rows": batch((c) => defaultRows(createTerminalTheme(envOf(c)), c.item, c.selected, { width: c.width, column: c.column })),
	"select-render": batch((c) => renderSelector({ ...c.view, theme: createTerminalTheme(envOf(c)), items: c.view.items.map(selectItem) })),
	"status-symbols": batch((c) => statusSymbols(c.env)),
	"status-duration": batch((c) => formatDuration(c.ms)),
	"status-metrics": batch((c) => statusMetrics(c.history, c.thread, c.favorites)),
	"status-segments": batch((c) => withNow(c.now, () => statusSegments(statusView(c.view), c.symbols))),
	"status-row": batch((c) => withNow(c.now, () => {
		const segments = statusSegments(statusView(c.view), c.symbols).filter((segment) => !c.row || segment.row === c.row);
		return renderStatusRow(segments, c.width, createTerminalTheme(envOf(c)));
	})),
	theme: batch((c) => {
		const theme = createTerminalTheme(c.env);
		const per = (method) => Object.fromEntries(c.roles.map((role) => [role, theme[method](role, method === "line" ? c.ansi : c.text)]));
		return { enabled: theme.enabled, paint: per("paint"), span: per("span"), line: per("line") };
	}),
	"herdr-resume": batch((c) => resumeCommand(c.baseUrl)),
};

const ROLES = ["text", "title", "muted", "dim", "border", "borderAccent", "selected", "user", "composer", "status", "error", "success", "warning", "custom", "label", "model", "path", "nope"];
const lines = (...rows) => rows.join("\n");
const cases = (rows, shape) => ({ cases: rows.map((row, i) => shape(row, i)) });
const named = (rows) => ({ cases: rows.map(([id, rest]) => ({ id, ...rest })) });

function buildSpecs() {
	const specs = [];
	const add = (file, operation, input) => specs.push({ file: `${file}.json`, name: `terminal/${file}`, operation, input });

	// ---- 폭 ----
	const widthSamples = [
		["ascii", "hello world"], ["empty", ""], ["tab", "\t"], ["tab-between", "a\tb"], ["hangul", "가나다"], ["hangul-mixed", "abc한글def"],
		["hangul-nfd", "\u1100\u1161"], ["hangul-nfd-batchim", "\u1112\u1161\u11ab"], ["jamo-vowel-alone", "\u1161"], ["jamo-final-alone", "\u11a8"], ["jamo-initial-alone", "\u1100"],
		["jamo-compat", "ㄱㅏ"], ["emoji-rgi", "😀"], ["emoji-zwj-family", "👨‍👩‍👧"], ["emoji-vs16", "⚠️"], ["emoji-text-default", "⚠"], ["emoji-non-rgi", "🌡"], ["emoji-non-rgi-vs16", "🌡️"],
		["emoji-skin-tone", "👍🏽"], ["emoji-keycap", "1️⃣"], ["emoji-flag-kr", "🇰🇷"], ["regional-indicator-alone", "🇰"], ["regional-indicators-three", "🇰🇷🇺"],
		["emoji-tag-flag", "🏴󠁧󠁢󠁥󠁮󠁧󠁿"], ["emoji-rainbow-flag", "🏳️‍🌈"], ["emoji-copyright-vs16", "©️"], ["emoji-heart-vs16", "❤️"],
		["combining-acute", "e\u0301"], ["combining-alone", "\u0301"], ["combining-after-hangul", "가\u0301"], ["zwsp-alone", "\u200b"], ["zwsp-between", "a\u200bb"], ["shy-alone", "\u00ad"], ["zwnj-alone", "\u200c"], ["zwj-alone", "\u200d"],
		["bom-alone", "\ufeff"], ["vs16-alone", "\ufe0f"], ["newline", "a\nb"], ["crlf", "\r\n"], ["control-nul", "\u0000"], ["del", "\u007f"], ["c1", "\u0085"],
		["eaw-n-2e80-range", "\u2e80"], ["eaw-n-2e9a", "\u2e9a"], ["eaw-n-a4c6", "\ua4c6"], ["cjk-ideograph", "漢字"], ["ideographic-space", "\u3000"], ["fullwidth-latin", "ＡＢ"], ["halfwidth-katakana", "ｱｲ"],
		["thai-am", "กำ"], ["devanagari-conjunct", "क्षि"], ["devanagari-visarga", "ह\u0903"], ["arabic-spacing-065f", "ب\u065f"], ["ambiguous-eaw-a", "±"], ["box-drawing", "─│"],
		["status-folder", "📁"], ["status-session", "🆔"], ["status-conversation", "📄"], ["status-scroll", "↕"], ["status-model", "⬢"], ["status-depth", "🎯"], ["status-answers", "💬"], ["status-learning", "⏱"],
		["status-saved", "💾"], ["status-favorites", "📌"], ["status-profile", "👤"], ["status-disconnected", "⚠"], ["status-cancelling", "⏹"], ["status-low", "◔"], ["status-med", "◑"], ["status-high", "◒"],
		["status-session-hist", "🕘"], ["status-bookmark", "🔖"], ["status-box", "📦"], ["marks-arrow", "→"], ["marks-check", "✓"], ["marks-star", "★"], ["marks-bar", "▏"], ["marks-ellipsis", "…"], ["marks-bullet", " • "],
		["spinner-braille", "⠋⠙⠹"], ["ansi-sgr", "\u001b[31m가나\u001b[0m"], ["ansi-cursor-keeps-text", "\u001b[2K한\u001b[1;1H"], ["ansi-csi-other-final", "\u001b[2Jx\u001b[3Cy"], ["ansi-unterminated", "a\u001b[31"], ["ansi-lone-esc", "\u001b"],
		["osc8-link", "\u001b]8;;https://example.invalid\u0007링크\u001b]8;;\u0007"], ["osc-st", "\u001b]0;제목\u001b\\본문"], ["osc-unterminated", "a\u001b]0;제목"], ["apc", "\u001b_x\u0007y"],
		["mix-status-line", " 📁 shop-app • 🆔 결제 화면 만들기 • 📄 결제 수단 계획"],
	];
	add("width", "width", cases(widthSamples, ([id, text]) => ({ id, text })));
	add("width-sweep", "width-sweep", cases([["plain", ""], ["vs16", "\uFE0F"], ["acute", "\u0301"]], ([id, suffix]) => ({ id, suffix })));
	const lists = emojiLists();
	add("width-emoji", "width-list", { texts: [...lists.single, ...lists.zwj, ...LONG_RGI, ...lists.not] });

	// ---- 자르기 ----
	const truncateCases = [
		["ascii-fits", "hello", 10], ["ascii-exact", "hello", 5], ["ascii-overflow-default", "hello world", 8], ["ascii-overflow-ellipsis", "hello world", 8, "…"], ["ascii-empty-ellipsis", "hello world", 5, ""],
		["max-zero", "hello", 0, "…"], ["max-negative", "hello", -3], ["empty-text", "", 4], ["empty-text-pad", "", 4, "…", true], ["ascii-pad-short", "hi", 6, "…", true], ["ascii-pad-overflow", "hello world", 6, "…", true],
		["ellipsis-wider-than-max", "hello world", 2], ["ellipsis-equals-max-fits", "ab", 3], ["ellipsis-equals-max-clip", "hello", 3], ["ellipsis-wider-than-max-pad", "hello", 2, "...", true],
		["wide-ellipsis-boundary", "가나다", 5, "…"], ["wide-boundary-odd-room", "가나다라", 6, "…"], ["wide-fits-exactly", "가나다", 6, "…"], ["wide-one-column-room", "가나", 2, "…"], ["wide-ellipsis-wide", "가나다라마", 7, "가"],
		["korean-mixed", "abc한글def", 6, "…"], ["korean-pad", "한글", 7, "…", true], ["emoji-boundary", "a😀b😀c", 4, "…"], ["emoji-zwj-boundary", "👨‍👩‍👧가", 3, "…"],
		["ansi-keeps-style", "\u001b[31m가나다라\u001b[0m", 6, "…"], ["ansi-fits", "\u001b[1mhi\u001b[22m", 5, "…"], ["ansi-prefix-only", "\u001b[31mabcdefgh\u001b[0m", 4, "…"], ["ansi-pad", "\u001b[31m가\u001b[0m", 5, "…", true],
		["ansi-drops-trailing-codes", "ab\u001b[31mcdef\u001b[0m", 4, "…"], ["tab-fits", "a\tb", 5, "…"], ["tab-overflow", "a\tbcd", 4, "…"], ["tab-first", "\tabc", 4, "…"],
		["osc8-open-closed-after-clip", "\u001b]8;;https://example.invalid\u0007링크 입니다 여기\u001b]8;;\u0007", 8, "…"], ["osc8-st-terminator", "\u001b]8;;https://example.invalid\u001b\\링크 입니다 여기", 8, "…"],
		["status-style-line", "\u001b[38;2;232;236;244m 📁 shop-app\u001b[39m\u001b[38;2;42;48;56m • \u001b[39m🆔 결제 화면 만들기", 20, "…"], ["combining-keeps", "e\u0301e\u0301e\u0301", 3, "…"], ["control-zero-width", "a\u0001b\u0001cdef", 4, "…"],
	];
	add("truncate", "truncate", cases(truncateCases, ([id, text, width, ellipsis, pad]) => ({ id, text, width, ...(ellipsis === undefined ? {} : { ellipsis }), ...(pad === undefined ? {} : { pad }) })));

	// ---- 입력 해석기 ----
	const big = (count) => ({ repeat: "가", count });
	const inputCases = [
		["text-ascii", ["abc"]], ["text-hangul-then-enter", ["한글 질문\r"]], ["text-emoji-each-code-point", ["😀👨‍👩‍👧"]], ["text-split-chunks", ["한", "글", "!"]],
		["controls-all-keys", ["\r\n\u0003\u0004\u0008\u007f\t\u0001\u0005\u000b\u0015\u0017\u0007\u000f\u0010\u0012\u0013\u0014\u0006"]],
		["controls-ignored", ["a\u0000b\u0002c\u001ad\u001ce\u001fz"]], ["c1-ignored", ["a\u0085b\u009fc\u0080d"]], ["del-is-backspace", ["\u007f"]],
		["csi-keys-all", ["\u001b[A\u001b[B\u001b[C\u001b[D\u001b[H\u001b[F\u001b[1~\u001b[4~\u001b[7~\u001b[8~\u001b[3~\u001b[5~\u001b[6~\u001b[Z"]],
		["ss3-keys-all", ["\u001bOA\u001bOB\u001bOC\u001bOD\u001bOH\u001bOF"]], ["ss3-split", ["\u001bO", "A"]], ["ss3-split-after-esc", ["\u001b", "OB", "\u001b", "OA"]], ["ss3-arrows-split-trailing-esc", ["\u001bOB\u001b", "OA"]],
		["csi-split-three", ["\u001b", "[", "A"]], ["csi-tilde-split", ["\u001b[5", "~", "\u001b[6~"]], ["csi-keys-then-text", ["\u001b[A가\u001b[B나"]],
		["esc-alone-after-timeout", ["\u001b", T]], ["esc-then-text-no-timeout", ["\u001b", "x"]], ["esc-then-esc", ["\u001b\u001b", T]], ["esc-followed-by-enter", ["\u001b\r"]],
		["esc-key-then-keys", ["\u001b", T, "a"]], ["esc-timeout-with-nothing-pending", [T, "a", T]], ["esc-and-arrow-in-one-chunk", ["\u001b\u001b[A"]],
		["csi-unknown-final-dropped", ["a\u001b[99zb"]], ["csi-modified-arrow-dropped", ["\u001b[1;5C가"]], ["csi-incomplete-timeout-dropped", ["\u001b[1;", T, "a"]], ["csi-incomplete-then-finished", ["\u001b[1", ";5C", "z"]],
		["csi-lone-open-then-timeout", ["\u001b[", T, "b"]], ["csi-nonascii-in-params", ["\u001b[한A", "x"]], ["csi-timer-stays-armed-after-unknown", ["\u001b[", "12", "q", "\u001b", T, "k"]],
		["osc-bel-skipped", ["a\u001b]0;title\u0007한"]], ["osc-st-skipped", ["a\u001b]52;c;abc\u001b\\x"]], ["osc-split", ["\u001b]0;ti", "tle\u0007a"]], ["osc-unterminated-timeout", ["a\u001b]0;title", T, "b"]],
		["osc-bel-before-st", ["\u001b]0;a\u0007b\u001b\\c"]],
		["mouse-sequence", ["\u001b[<0;5;3M", "\u001b[<32;6;3M\u001b[<0;6;3m", "\u001b[<6", "4;1;1M\u001b[<65;1;1M", "\u001b[<2;1;1M\u001b[<35;9;9M\u001b[<66;1;1M"]],
		["mouse-no-leak", ["가\u001b[<0;1;1M나\r"]], ["mouse-modifiers", ["\u001b[<4;2;2M\u001b[<8;2;2M\u001b[<16;2;2M\u001b[<28;2;2M"]], ["mouse-buttons", ["\u001b[<0;1;1M\u001b[<1;1;1M\u001b[<2;1;1M\u001b[<3;1;1M"]],
		["mouse-release-buttons", ["\u001b[<0;3;4m\u001b[<1;3;4m\u001b[<2;3;4m\u001b[<3;3;4m"]], ["mouse-drag-middle-right", ["\u001b[<33;1;1M\u001b[<34;1;1M\u001b[<35;1;1M"]], ["mouse-wheel-modifiers", ["\u001b[<68;1;1M\u001b[<69;1;1M"]],
		["mouse-wide-coordinates", ["\u001b[<0;120;45M"]], ["mouse-zero-coordinates", ["\u001b[<0;0;0M"]], ["mouse-partial-then-timeout", ["\u001b[<0;5", T, "a"]],
		["mouse-garbage-falls-to-csi", ["\u001b[<abc"]], ["mouse-split-everywhere", ["\u001b", "[", "<", "0", ";", "5", ";", "3", "M"]],
		["paste-simple", ["\u001b[200~hello\u001b[201~"]], ["paste-korean-multiline-split", ["\u001b[200~첫 줄\r\n둘째 줄\u001b[31m\u001b[20", "1~"]], ["paste-start-split", ["\u001b[20", "0~hello\u001b[201~"]],
		["paste-end-split-many", ["\u001b[200~ab\u001b[", "2", "0", "1", "~c"]], ["paste-false-end-prefix", ["\u001b[200~a\u001b[20b\u001b[201~"]], ["paste-empty", ["\u001b[200~\u001b[201~"]],
		["paste-controls-stripped", ["\u001b[200~a\u0000b\u0007c\u202ed\u2028e\u001b]52;c;x\u0007f\u001b[201~"]], ["paste-cr-forms", ["\u001b[200~a\rb\r\nc\n\rd\u001b[201~"]],
		["paste-then-text-and-paste", ["\u001b[200~a\u001b[201~b\u001b[200~c\u001b[201~"]], ["paste-unterminated-no-timeout-effect", ["\u001b[200~abc", T, "def"]],
		["paste-escape-bytes-inside", ["\u001b[200~\u001b[A\u001b[201~"]], ["paste-at-limit", ["\u001b[200~", { repeat: "a", count: 32000 }, "\u001b[201~"]],
		["paste-over-limit", ["\u001b[200~", { repeat: "a", count: 32001 }, "\u001b[201~", "z"]], ["paste-over-limit-split", ["\u001b[200~", big(16000), big(16001), "\u001b[201~", "k"]], ["paste-at-limit-hangul-split", ["\u001b[200~", big(16000), big(16000), "\u001b[201~"]],
		["paste-over-limit-then-normal", ["\u001b[200~", { repeat: "a", count: 40000 }, "\u001b[201~\u001b[200~ok\u001b[201~"]],
	];
	add("input", "input", cases(inputCases, ([id, chunks]) => ({ id, chunks })));

	// ---- 글 정리와 편집 ----
	const safeCases = [
		["plain", "한국어 text"], ["cursor-controls", "한국어\u001b[2J\u001b]52;clipboard\u0007\u202e화면"], ["line-separators", "a\u2028b\u2029c"], ["keeps-newline-and-tab", "a\nb\tc"], ["strips-c0-except-tab-newline", "\u0000\u0001\u0008\u000b\u000c\u000d\u001f"],
		["strips-del-and-c1", "a\u007fb\u0080c\u009fd"], ["strips-bidi", "\u202a\u202b\u202c\u202d\u202e\u2066\u2067\u2068\u2069x"], ["keeps-zwj-and-vs", "👨\u200d👩\uFE0F"], ["keeps-near-bidi", "\u2065\u206a\u202f"], ["empty", ""],
	];
	add("safe-text", "safe-text", cases(safeCases, ([id, text]) => ({ id, text })));

	const key = (name) => ({ type: "key", key: name });
	const text = (value) => ({ type: "text", text: value });
	const paste = (value) => ({ type: "paste", text: value });
	add("edit-line", "edit-line", named([
		["type-hangul-and-edit", { line: { text: "", cursor: 0 }, events: [text("한"), text("글"), key("left"), text("-"), key("backspace"), key("backspace")] }],
		["paste-joins-lines", { line: { text: "글", cursor: 0 }, events: [paste("첫 줄\n둘째 줄")] }],
		["paste-newline-runs", { line: { text: "", cursor: 0 }, events: [paste("a \n \n b\n\nc\t\nd")] }],
		["paste-without-newline-keeps-spaces", { line: { text: "", cursor: 0 }, events: [paste("a   b\tc")] }],
		["clear", { line: { text: "abc", cursor: 2 }, events: [key("clear")] }],
		["left-right-home-end", { line: { text: "abcd", cursor: 2 }, events: [key("left"), key("left"), key("left"), key("right"), key("end"), key("right"), key("home"), key("left")] }],
		["delete-forward", { line: { text: "가나다", cursor: 1 }, events: [key("delete"), key("delete"), key("delete")] }],
		["backspace-at-start", { line: { text: "ab", cursor: 0 }, events: [key("backspace")] }],
		["delete-word", { line: { text: "foo bar  baz", cursor: 12 }, events: [key("delete-word"), key("delete-word"), key("delete-word"), key("delete-word")] }],
		["delete-word-middle", { line: { text: "foo bar baz", cursor: 7 }, events: [key("delete-word")] }],
		["delete-word-trailing-spaces", { line: { text: "foo   ", cursor: 6 }, events: [key("delete-word")] }],
		["unowned-keys-not-handled", { line: { text: "x", cursor: 1 }, events: [key("enter"), key("up"), key("tab"), key("escape"), { type: "mouse" }] }],
		["limit-drops-input", { line: { text: "", cursor: 0 }, events: [text("가".repeat(5))], limit: 3 }],
		["limit-exact-fits", { line: { text: "", cursor: 0 }, events: [text("가나다"), text("라")], limit: 3 }],
		["limit-counts-graphemes", { line: { text: "👨‍👩‍👧", cursor: 1 }, events: [text("e\u0301")], limit: 2 }],
		["cursor-clamped", { line: { text: "ab", cursor: 99 }, events: [text("c"), key("left")] }],
		["cursor-negative-clamped", { line: { text: "ab", cursor: -4 }, events: [text("c")] }],
		["grapheme-backspace", { line: { text: "e\u0301👨‍👩‍👧", cursor: 2 }, events: [key("backspace"), key("backspace")] }],
		["empty-text-event-ignored", { line: { text: "ab", cursor: 1 }, events: [text(""), paste("")] }],
		["js-whitespace-delete-word", { line: { text: "a\u3000b\u00a0", cursor: 4 }, events: [key("delete-word")] }],
	]));

	// 폭이 0.x 자체 표와 pi-tui 가 다른 글자(README 터미널 절)는 아래 세 연산에 넣지 않는다.
	add("layout-draft", "layout-draft", named([
		["hangul-wrap-caret-inside", { text: "한글한글한", cursor: 3, columns: 4 }],
		["caret-end-of-full-row", { text: "한글", cursor: 2, columns: 4 }],
		["newline-and-tab", { text: "a\n\tb", cursor: 3, columns: 20 }],
		["trailing-newline-caret", { text: "a\n", cursor: 2, columns: 20 }],
		["empty", { text: "", cursor: 0, columns: 10 }], ["cursor-beyond-end", { text: "abc", cursor: 99, columns: 10 }], ["cursor-negative", { text: "abc", cursor: -3, columns: 10 }],
		["cursor-start", { text: "abc", cursor: 0, columns: 10 }], ["columns-one", { text: "abc", cursor: 2, columns: 1 }], ["columns-one-wide", { text: "한a", cursor: 1, columns: 1 }],
		["columns-zero-clamped", { text: "ab", cursor: 1, columns: 0 }], ["columns-fractional", { text: "abcd", cursor: 4, columns: 2.9 }],
		["wrap-ascii", { text: "abcdefghij", cursor: 7, columns: 4 }], ["wrap-exact-boundary", { text: "abcd", cursor: 4, columns: 4 }], ["wrap-exact-then-more", { text: "abcde", cursor: 5, columns: 4 }],
		["blank-lines", { text: "\n\n", cursor: 1, columns: 5 }], ["newline-caret-before", { text: "ab\ncd", cursor: 2, columns: 5 }], ["newline-caret-after", { text: "ab\ncd", cursor: 3, columns: 5 }],
		["emoji-rgi-wide", { text: "a😀b😀", cursor: 3, columns: 3 }], ["family-zwj-one-grapheme", { text: "👨‍👩‍👧가", cursor: 1, columns: 3 }], ["combining-one-grapheme", { text: "e\u0301e\u0301", cursor: 1, columns: 1 }],
		["tab-wider-than-columns", { text: "\tab", cursor: 1, columns: 3 }], ["tab-mid-row", { text: "ab\tcd", cursor: 3, columns: 5 }], ["flag-two-columns", { text: "🇰🇷🇰🇷", cursor: 1, columns: 2 }],
		["mixed-korean-ascii", { text: "한글abc한글", cursor: 5, columns: 6 }],
	]));
	add("wrap-text", "wrap-text", named([
		["ascii", { text: "abcdefghij", width: 4 }], ["hangul", { text: "한글한글한", width: 4 }], ["hangul-odd-width", { text: "한글한글", width: 5 }], ["newlines", { text: "a\n\nb", width: 10 }],
		["tab-is-four-spaces", { text: "a\tb", width: 20 }], ["tab-wraps", { text: "\t\t", width: 5 }], ["empty", { text: "", width: 5 }], ["only-newline", { text: "\n", width: 5 }],
		["width-one-wide", { text: "가나", width: 1 }], ["width-zero-clamped", { text: "ab", width: 0 }], ["width-fractional", { text: "abcd", width: 2.9 }],
		["controls-stripped", { text: "a\u001b[2Jb\u0000c", width: 10 }], ["line-separator-breaks", { text: "a\u2028b", width: 10 }], ["emoji-rgi", { text: "a😀b😀c", width: 3 }],
		["family-zwj", { text: "👨‍👩‍👧👨‍👩‍👧", width: 2 }], ["combining", { text: "e\u0301e\u0301e\u0301", width: 2 }], ["flags", { text: "🇰🇷🇰🇷🇰🇷", width: 4 }], ["crlf-is-controls", { text: "a\r\nb", width: 10 }],
		["exact-fit", { text: "abcd", width: 4 }], ["korean-sentence", { text: "이 화면은 한글과 English 를 섞어서 접어요", width: 12 }],
	]));

	// ---- 마우스 ----
	const sel = (ar, ac, fr, fc) => ({ anchor: { row: ar, col: ac }, focus: { row: fr, col: fc } });
	add("mouse-ordered", "mouse-ordered", named([["forward", { selection: sel(0, 1, 2, 3) }], ["backward", { selection: sel(2, 3, 0, 1) }], ["same-row-forward", { selection: sel(1, 2, 1, 5) }], ["same-row-backward", { selection: sel(1, 5, 1, 2) }], ["same-cell", { selection: sel(3, 4, 3, 4) }]]));
	add("mouse-row-range", "mouse-row-range", named([
		["first-row", { selection: sel(1, 3, 3, 5), row: 1, columns: 80 }], ["middle-row", { selection: sel(1, 3, 3, 5), row: 2, columns: 80 }], ["last-row", { selection: sel(1, 3, 3, 5), row: 3, columns: 80 }],
		["above", { selection: sel(1, 3, 3, 5), row: 0, columns: 80 }], ["below", { selection: sel(1, 3, 3, 5), row: 4, columns: 80 }], ["single-row", { selection: sel(2, 4, 2, 9), row: 2, columns: 80 }], ["backward-drag", { selection: sel(3, 5, 1, 3), row: 2, columns: 40 }],
	]));
	const rows = ["가나다라   ", "abc def  ", "마바사"];
	add("mouse-selected-text", "mouse-selected-text", named([
		["wide-edges", { rows, selection: sel(0, 1, 0, 3) }], ["multi-row", { rows, selection: sel(0, 4, 2, 1) }], ["backward", { rows, selection: sel(2, 3, 0, 2) }], ["trailing-spaces-trimmed", { rows, selection: sel(0, 0, 0, 10) }],
		["row-out-of-range", { rows, selection: sel(1, 0, 5, 2) }], ["single-cell", { rows, selection: sel(1, 4, 1, 4) }], ["emoji", { rows: ["a😀b😀c"], selection: sel(0, 1, 0, 2) }], ["empty-rows", { rows: ["", "", ""], selection: sel(0, 0, 2, 3) }],
		["whole-trailing-blank-lines", { rows: ["abc", "   ", "   "], selection: sel(0, 0, 2, 5) }], ["combining", { rows: ["e\u0301xe\u0301"], selection: sel(0, 0, 0, 1) }], ["family-zwj", { rows: ["가👨‍👩‍👧나"], selection: sel(0, 2, 0, 3) }],
	]));
	add("mouse-word-range", "mouse-word-range", named([
		["path", { plain: " see src/app-ui.mjs now", column: 8 }], ["hangul-word", { plain: "한글 단어", column: 1 }], ["space-selects-itself", { plain: "a  b", column: 1 }], ["outside-text", { plain: "abc", column: 9 }],
		["second-cell-of-wide", { plain: "한글 단어", column: 3 }], ["at-first", { plain: "abc def", column: 0 }], ["kebab-and-tilde", { plain: "cd ~/my-dir/file_name.txt!", column: 10 }], ["at-sign-and-digits", { plain: "x user@host 42", column: 6 }],
		["punctuation-alone", { plain: "a,b", column: 1 }], ["empty-line", { plain: "", column: 0 }], ["mixed-ascii-hangul", { plain: "abc한글 def", column: 4 }], ["emoji-is-not-word", { plain: "a😀b", column: 1 }], ["combining-letter", { plain: "e\u0301x y", column: 0 }],
		["digits-only", { plain: "x 123 y", column: 3 }], ["underscore", { plain: "a_b c", column: 0 }], ["last-cell", { plain: "ab", column: 1 }],
	]));
	add("mouse-highlight", "mouse-highlight", named([
		["wide-middle", { plain: "가나다", range: { start: 2, end: 4 } }], ["half-syllable-takes-whole", { plain: "가나다", range: { start: 3, end: 4 } }], ["past-text", { plain: "abc", range: { start: 5, end: 9 } }],
		["whole-line", { plain: "abc", range: { start: 0, end: 3 } }], ["from-start", { plain: "abc", range: { start: 0, end: 1 } }], ["until-end", { plain: "abc", range: { start: 2, end: 99 } }], ["empty-range", { plain: "abc", range: { start: 1, end: 1 } }],
		["empty-plain", { plain: "", range: { start: 0, end: 5 } }], ["emoji", { plain: "a😀b", range: { start: 2, end: 3 } }], ["combining", { plain: "e\u0301xy", range: { start: 0, end: 1 } }],
	]));
	add("mouse-index-at-column", "mouse-index-at-column", named([
		["hangul-0", { parts: ["가", "나", "다"], column: 0 }], ["hangul-3", { parts: ["가", "나", "다"], column: 3 }], ["hangul-4", { parts: ["가", "나", "다"], column: 4 }], ["past-end", { parts: ["가", "나", "다"], column: 40 }],
		["tab-as-four-spaces", { parts: ["a", "    ", "b"], column: 3 }], ["empty-parts", { parts: [], column: 2 }], ["ascii-exact", { parts: ["a", "b", "c"], column: 2 }], ["negative", { parts: ["a"], column: -1 }], ["zero-width-part", { parts: ["a", "\u200b", "b"], column: 1 }],
		["emoji", { parts: ["a", "😀", "b"], column: 2 }],
	]));

	// ---- 선택창 ----
	const items = [{ label: "알파 세션", search: "저장소 beta" }, { label: "베타 작업", search: "" }, { label: "감마", search: "beta 저장소" }, { label: "델타", description: "베타 설명" }];
	add("select-filter", "select-filter", named([
		["term-in-label-first", { items, query: "베타" }], ["ties-keep-order", { items, query: "beta 저장소" }], ["blank-keeps-all", { items, query: "  " }], ["no-match", { items, query: "없는말" }], ["undefined-query", { items }],
		["case-insensitive", { items: [{ label: "Alpha" }, { label: "bETA" }], query: "ALPHA beta" }], ["case-insensitive-one", { items: [{ label: "Alpha" }, { label: "bETA" }], query: "BETA" }],
		["label-prefix-beats-inside", { items: [{ label: "x beta" }, { label: "beta y" }, { label: "z", search: "beta" }], query: "beta" }],
		["tag-and-description-searched", { items: [{ label: "a", tag: "PRO" }, { label: "b", description: "pro tips" }, { label: "c" }], query: "pro" }],
		["pinned-always-first", { items: [{ label: "범위 저장", pinned: true }, { label: "알파" }, { label: "베타" }], query: "베타" }], ["pinned-survives-no-match", { items: [{ label: "범위 저장", pinned: true }, { label: "알파" }], query: "없는말" }],
		["pinned-in-middle-moves-first", { items: [{ label: "a1" }, { label: "저장", pinned: true }, { label: "a2" }], query: "a" }],
		["multi-term-score-sum", { items: [{ label: "foo bar" }, { label: "bar foo" }, { label: "xfoo xbar" }, { label: "q", search: "foo bar" }], query: "foo bar" }],
		["term-score-prefix-0-inside-1-search-3", { items: [{ label: "ab", search: "cd" }, { label: "xab", search: "cd" }, { label: "zz", search: "ab cd" }], query: "ab" }],
		["js-whitespace-split", { items: [{ label: "foo bar" }], query: "foo\u3000bar" }], ["undefined-fields", { items: [{ label: "a" }, { label: "ab", search: undefined, description: undefined, tag: undefined }], query: "a" }],
		["hangul-search-text", { items: [{ label: "세션", search: "한글 폴더" }, { label: "다른" }], query: "폴더" }],
	]));
	add("select-scroll-start", "select-scroll-start", named([
		["visible-no-jump", { heights: [3, 3, 3, 3, 3, 3], index: 1, start: 0, lines: 9 }], ["scroll-just-enough", { heights: [3, 3, 3, 3, 3, 3], index: 3, start: 0, lines: 9 }], ["end-fills-screen", { heights: [3, 3, 3, 3, 3, 3], index: 5, start: 4, lines: 9 }],
		["above-window", { heights: [3, 3, 3, 3, 3, 3], index: 2, start: 5, lines: 9 }], ["uneven-heights", { heights: [1, 5, 1], index: 2, start: 0, lines: 5 }], ["empty", { heights: [], index: 0, start: 3, lines: 5 }],
		["index-beyond-clamped", { heights: [1, 1, 1], index: 99, start: 0, lines: 2 }], ["negative-index", { heights: [1, 1, 1], index: -5, start: 2, lines: 2 }], ["start-beyond", { heights: [1, 1, 1, 1], index: 1, start: 9, lines: 2 }],
		["single-tall-item", { heights: [8, 1], index: 0, start: 0, lines: 3 }], ["tail-fill-uneven", { heights: [2, 1, 1, 4, 1], index: 4, start: 0, lines: 5 }], ["lines-one", { heights: [1, 1, 1], index: 2, start: 0, lines: 1 }],
		["lines-zero", { heights: [1, 1, 1], index: 2, start: 0, lines: 0 }], ["many-items", { heights: Array.from({ length: 40 }, (_, i) => 1 + (i % 3)), index: 31, start: 5, lines: 13 }],
	]));
	const envs = { truecolor: { COLORTERM: "truecolor" }, plain: { NO_COLOR: "" }, dumb: { TERM: "dumb" }, c256: { TERM: "xterm-256color" }, ansi: {} };
	add("select-with-caret", "select-with-caret", named(Object.entries(envs).flatMap(([name, env]) => [
		[`${name}-middle`, { env, parts: ["한", "글", "a"], index: 1 }], [`${name}-end`, { env, parts: ["한", "글"], index: 2 }], [`${name}-empty`, { env, parts: [], index: 0 }], [`${name}-beyond`, { env, parts: ["a"], index: 5 }],
	])));
	const rowItems = [
		["plain", { label: "베타 작업" }], ["tag", { label: "세션", tag: "claude" }], ["current", { label: "현재", current: true }], ["description", { label: "이름", description: "이름 옆 설명이에요" }],
		["all", { label: "긴 이름의 세션입니다", tag: "codex", current: true, description: "설명이 아주 길어서 잘려야 하는 글이에요 여기까지" }], ["multiline-label-whitespace", { label: "a\n  b\tc", description: "x\n y  z" }],
		["controls", { label: "a\u001b[2Jb", description: "c\u0007d\u202e" }], ["empty-label", { label: "" }], ["tag-wide", { label: "이름", tag: "한글태그" }],
	];
	add("select-default-rows", "select-default-rows", named(rowItems.flatMap(([name, item]) => [
		[`${name}-selected-wide-true`, { env: envs.truecolor, item, selected: true, width: 60, column: 24 }], [`${name}-unselected-wide-plain`, { env: envs.plain, item, selected: false, width: 60, column: 24 }],
		[`${name}-selected-narrow-ansi`, { env: envs.ansi, item, selected: true, width: 24, column: 10 }],
	]).concat([["room-exactly-eight", { env: envs.plain, item: { label: "ab", description: "123456789" }, selected: false, width: 20, column: 6 }], ["column-wider-than-width", { env: envs.plain, item: { label: "긴 이름이에요", description: "d" }, selected: false, width: 14, column: 40 }]])));

	const base = (over = {}) => ({
		width: 44, lines: 14, title: "세션", detail: "", query: { text: "", cursor: 0 }, placeholder: "검색어를 입력하세요", total: 4, index: 1, hint: "↑↓ 이동 · Enter 선택 · Esc 닫기", empty: "맞는 항목이 없어요",
		items: [{ label: "알파 세션", description: "저장소 beta" }, { label: "베타 작업", current: true }, { label: "감마", tag: "codex" }, { label: "델타" }], ...over,
	});
	const many = Array.from({ length: 30 }, (_, i) => ({ label: `항목 ${String(i).padStart(2, "0")}`, description: i % 3 ? "" : "설명" }));
	const previewItems = [{ label: "첫 세션", preview: ["첫 줄이에요", "둘째 줄이에요", "셋째 줄"], previewHeight: 4 }, { label: "둘째 세션", preview: ["미리 보기 하나", "미리 보기 둘", "하나 더", "둘 더", "셋 더", "넷 더", "다섯 더", "여섯 더"] }, { label: "셋째" }];
	const renderCases = [
		["basic", base()], ["detail", base({ detail: "4개 보임" })], ["query-filtered", base({ query: { text: "한글", cursor: 1 }, total: 9, index: 0 })], ["query-cursor-end", base({ query: { text: "베타", cursor: 2 }, total: 4 })], ["query-cursor-beyond", base({ query: { text: "ab", cursor: 9 } })],
		["empty-items", base({ items: [], total: 3, index: 0 })], ["empty-items-total-zero", base({ items: [], total: 0, index: 0 })],
		["many-scrolled", base({ items: many, total: 30, index: 15, start: 10, lines: 16 })], ["many-last", base({ items: many, total: 30, index: 29, start: 0, lines: 12 })], ["many-first-after-wrap", base({ items: many, total: 30, index: 0, start: 20, lines: 12 })],
		["preview-with-height", base({ items: previewItems, total: 3, index: 0, lines: 24 })], ["preview-computed", base({ items: previewItems.map((item, i) => (i === 1 ? item : { ...item, previewHeight: undefined })), total: 3, index: 1, lines: 24 })],
		["preview-too-short-hidden", base({ items: previewItems, total: 3, index: 1, lines: 14 })], ["preview-many-items", base({ items: [...previewItems.slice(1, 2), ...many], total: 31, index: 0, lines: 26 })], ["preview-height-capped", base({ items: [{ label: "x", preview: ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"], previewHeight: 30 }], total: 1, index: 0, lines: 20 })],
		["custom-rows", base({ items: [{ label: "카드", rows: [" 첫 줄", " 둘째 줄", " 셋째 줄"] }, { label: "다음", rows: [" 하나"] }, { label: "마지막" }], total: 3, index: 0, lines: 12 })],
		["custom-rows-clipped", base({ items: [{ label: "카드", rows: ["a", "b", "c", "d", "e", "f"] }, { label: "다음" }], total: 2, index: 1, lines: 10 })],
		["no-gap-nine-lines", base({ lines: 9 })], ["tiny-six-lines", base({ lines: 6 })], ["minimum-five-lines", base({ lines: 5 })], ["lines-below-fixed", base({ lines: 3 })],
		["narrow-hint-truncated", base({ width: 20, lines: 12 })], ["narrow-hint-fits-barely", base({ width: 48, hint: "↑↓ 이동", lines: 12 })], ["wide-labels-column", base({ width: 80, items: [{ label: "아주아주 긴 이름의 세션이에요 정말로 길어요", tag: "claude", description: "설명" }, { label: "짧음" }], total: 2, index: 0 })],
		["controls-in-text", base({ title: "제목\u001b[2J", detail: "상세\u0007", placeholder: "안내\u202e", query: { text: "a\u001b", cursor: 1 }, empty: "없음\u0000" })], ["hangul-title-wide-search-caret", base({ query: { text: "한글 검색", cursor: 3 } })],
		["list-count-filtered", base({ total: 12, index: 2 })], ["index-beyond-items", base({ index: 9 })], ["hint-empty", base({ hint: "" })],
	];
	add("select-render", "select-render", cases(renderCases.flatMap(([id, view]) => [[`${id}/truecolor`, envs.truecolor, view], [`${id}/plain`, envs.plain, view]]).concat([["basic/c256", envs.c256, base()], ["query-filtered/ansi", envs.ansi, base({ query: { text: "한글", cursor: 1 }, total: 9 })], ["preview-with-height/dumb", envs.dumb, base({ items: previewItems, total: 3, index: 0, lines: 24 })]]), ([id, env, view]) => ({ id, env, view })));

	// ---- 상태줄 ----
	add("status-symbols", "status-symbols", named([
		["dumb", { env: { TERM: "dumb" } }], ["ascii-override", { env: { TERM: "xterm-256color", DOCENT_SYMBOLS: "ascii" } }], ["unicode-override-on-dumb", { env: { TERM: "dumb", DOCENT_SYMBOLS: "unicode" } }], ["ghostty-no-color", { env: { TERM: "xterm-ghostty", NO_COLOR: "" } }],
		["upper-case-override", { env: { DOCENT_SYMBOLS: "ASCII" } }], ["upper-case-term", { env: { TERM: "DUMB" } }], ["bad-override-falls-back", { env: { DOCENT_SYMBOLS: "emoji", TERM: "dumb" } }], ["empty-env", { env: {} }],
		["override-with-spaces", { env: { DOCENT_SYMBOLS: " ascii " } }],
	]));
	add("status-duration", "status-duration", cases([0, 1, 999, 1000, 59_999, 60_000, 119_999, 3_599_999, 3_600_000, 3_780_000, 7_200_000, 90_061_000, -5, -60_000, null, 1.9e12], (ms, i) => ({ id: `ms-${i}`, ms })));
	const history = [{ thread: "", answer: { ms: 30_000 } }, { thread: "", auto: true, answer: { ms: 600_000 } }, { thread: "card-a", answer: { ms: 95_000 } }, { thread: "card-a", answer: {} }, { thread: "card-b", answer: { ms: 5_000 } }];
	add("status-metrics", "status-metrics", named([
		["tests-case", { history, thread: "card-a", favorites: [{ thread: "card-a" }, { thread: "card-a" }, { thread: "" }] }], ["empty-history", { history: [], thread: "", favorites: [] }], ["history-null", { history: null, thread: "", favorites: null }],
		["favorites-unknown", { history, thread: "" }], ["favorites-empty", { history, thread: "", favorites: [] }], ["no-thread-field-is-main", { history: [{ answer: { ms: 1000 } }, { thread: "", answer: { ms: 1000 } }], thread: "", favorites: null }],
		["bad-ms-ignored", { history: [{ thread: "", answer: { ms: -5 } }, { thread: "", answer: { ms: 0 } }, { thread: "", answer: { ms: "abc" } }, { thread: "", answer: { ms: "2000" } }, { thread: "", answer: null }, { thread: "" }], thread: "", favorites: null }],
		["auto-excluded-from-learning", { history: [{ thread: "a", auto: true, answer: { ms: 9000 } }, { thread: "a", auto: false, answer: { ms: 1000 } }, { thread: "b", auto: 0, answer: { ms: 2000 } }, { thread: "b", auto: 1, answer: { ms: 4000 } }], thread: "a", favorites: [] }],
		["current-thread-counts", { history: [{ thread: "x" }, { thread: "x" }, { thread: "y" }], thread: "y", favorites: [{ thread: "x" }, { thread: "y" }] }],
	]));
	const view = (over = {}) => ({
		ask: null, spinnerFrame: 0, scroll: "", session: { title: "결제 화면 만들기", project: "shop-app", provider: "claude" }, conversation: "결제 수단 계획", modelName: "Opus 5.5", depth: "HARD", profileName: "기본",
		metrics: { current: 2, total: 5, saved: 3, learningMs: 130_000, favorites: 2 }, ...over,
	});
	const segmentViews = [
		["default", view()], ["easy", view({ depth: "EASY" })], ["normal", view({ depth: "NORMAL" })], ["depth-missing-is-normal", view({ depth: undefined })], ["depth-empty-is-normal", view({ depth: "" })], ["depth-unknown", view({ depth: "WEIRD" })],
		["favorites-null", view({ metrics: { current: 0, total: 0, saved: 0, learningMs: 0, favorites: null } })], ["no-session", view({ session: null })], ["session-title-missing", view({ session: { id: "s-123", project: "" } })],
		["session-project-missing-uses-provider", view({ session: { title: "t", provider: "codex" } })], ["session-no-folder-info", view({ session: { id: "x" } })], ["scroll-shown", view({ scroll: "42%" })],
		["working-unicode", view({ ask: { startedAt: 1_000_000 - 75_000 }, spinnerFrame: 3 })], ["working-no-start", view({ ask: {}, spinnerFrame: 12 })], ["working-spinner-wraps", view({ ask: { startedAt: 1_000_000 }, spinnerFrame: 10 })],
		["disconnected", view({ ask: { disconnected: true, startedAt: 5 } })], ["cancelling", view({ ask: { cancelling: true } })], ["disconnected-beats-cancelling", view({ ask: { disconnected: true, cancelling: true } })],
		["whitespace-collapsed", view({ conversation: "a \n  b", modelName: "Opus \t 5.5", profileName: " 기 본 " })], ["long-hours", view({ metrics: { current: 12, total: 99, saved: 7, learningMs: 3_780_000, favorites: 0 } })],
	];
	add("status-segments", "status-segments", cases(segmentViews.flatMap(([id, v]) => [[`${id}/unicode`, v, "unicode"], [`${id}/ascii`, v, "ascii"]]).concat([["default/unknown-symbols", view(), "emoji"], ["working-unicode/default-symbols", view({ ask: { startedAt: 1 } }), undefined]]), ([id, v, symbols]) => ({ id, view: v, ...(symbols === undefined ? {} : { symbols }), now: 1_000_000 })));
	const rowCases = [];
	for (const width of [200, 100, 60, 40, 30, 12, 3, 2, 1, 0]) {
		for (const row of [1, 2]) rowCases.push([`row${row}-w${width}/truecolor`, view({ ask: { startedAt: 1_000_000 - 3000 }, scroll: "10%" }), "unicode", row, width, envs.truecolor]);
	}
	rowCases.push(["row2-w60/plain", view(), "unicode", 2, 60, envs.plain], ["row2-w60/ascii-dumb", view(), "ascii", 2, 60, envs.dumb], ["row1-w50/c256", view(), "unicode", 1, 50, envs.c256], ["all-w80/ansi", view(), "unicode", 0, 80, envs.ansi],
		["row2-wide-model-name", view({ modelName: "아주 긴 한글 모델 이름 Opus 5.5 Max", profileName: "한글 프로필 이름이 매우 긴 경우" }), "unicode", 2, 50, envs.plain], ["row1-long-title", view({ session: { title: "아주아주 긴 세션 제목이 들어가는 경우에도 폭을 넘기지 않아야 해요", project: "p" } }), "unicode", 1, 40, envs.plain],
		["row1-warning-role", view({ ask: { disconnected: true } }), "unicode", 1, 80, envs.truecolor]);
	add("status-row", "status-row", cases(rowCases, ([id, v, symbols, row, width, env]) => ({ id, view: v, symbols, row, width, env, now: 1_000_000 })));

	// ---- 테마 ----
	const themeEnvs = [
		["truecolor-colorterm", { COLORTERM: "truecolor" }], ["24bit-colorterm", { COLORTERM: "24BIT" }], ["term-direct", { TERM: "xterm-direct" }], ["term-truecolor", { TERM: "screen-truecolor" }], ["term-24bit-suffix", { TERM: "foo_24bit" }],
		["ghostty", { TERM: "xterm-ghostty" }], ["kitty", { TERM: "xterm-kitty" }], ["kitty-bare", { TERM: "kitty" }], ["wezterm", { TERM: "wezterm" }], ["alacritty", { TERM: "alacritty" }], ["foot-extra", { TERM: "foot-extra" }], ["kaku-dot", { TERM: "kaku.1" }], ["not-kittyish", { TERM: "xterm-kittyx" }],
		["xterm-256color", { TERM: "xterm-256color" }], ["screen-256", { TERM: "screen_256color" }], ["bare-256", { TERM: "256" }], ["256-in-middle", { TERM: "tmux-256color-bce" }], ["no-256-token", { TERM: "xterm256" }], ["vt100", { TERM: "vt100" }], ["xterm", { TERM: "xterm" }], ["empty", {}],
		["no-color-empty", { NO_COLOR: "", TERM: "xterm-256color" }], ["no-color-set", { NO_COLOR: "1", COLORTERM: "truecolor" }], ["dumb", { TERM: "dumb" }], ["dumb-upper", { TERM: "DUMB", COLORTERM: "truecolor" }], ["colorterm-upper-term-upper", { TERM: "XTERM-256COLOR", COLORTERM: "TrueColor" }],
	];
	const themeText = "문장\u001b]52;c;clipboard\u0007\u001b[2J\u202e끝";
	const ansiLine = "\u001b[1m굵게\u001b[0m 일반 \u001b[3m기울임\u001b[0m";
	add("theme", "theme", cases(themeEnvs, ([id, env]) => ({ id, env, roles: ROLES, text: themeText, ansi: ansiLine })));

	// ---- Herdr ----
	add("herdr-resume", "herdr-resume", named([
		["default", { baseUrl: "http://127.0.0.1:4747" }], ["other-https", { baseUrl: "https://mini.example.ts.net" }], ["quote-rejected", { baseUrl: "http://x/'oops" }], ["control-rejected", { baseUrl: "http://x/\u0007bad" }], ["del-rejected", { baseUrl: "http://x/\u007f" }],
		["undefined", {}], ["empty", { baseUrl: "" }], ["trailing-slash-is-other", { baseUrl: "http://127.0.0.1:4747/" }], ["other-port", { baseUrl: "http://127.0.0.1:5000" }], ["ipv6", { baseUrl: "http://[::1]:4747" }], ["newline-rejected", { baseUrl: "http://x\n" }],
		["double-quote-ok", { baseUrl: "http://x/\"y" }], ["space-ok", { baseUrl: "http://x y" }], ["hangul-ok", { baseUrl: "http://예시.한국" }],
	]));
	return specs;
}

export function buildGoldens() {
	return buildSpecs().map(({ file, ...rest }) => {
		const input = plain(rest.input);
		return { file, doc: { ...rest, input, expected: plain(EVALUATORS[rest.operation](input)) } };
	});
}

// ---------- 폭 표(Rust). pi-tui 0.99.1 이 쓰는 속성을 이 Node 의 ICU 와 get-east-asian-width 로 훑어 범위 목록으로 쓴다.
function rustWidthTables() {
	const re = (source, flags = "u") => new RegExp(`^${source}$`, flags);
	const spacing = /^(?:[\p{Spacing_Mark}--[\u1734\u302E\u302F]]|[\u065F\u0F7F\u102B\u102C\u1031\u1033-\u1035\u1038\u103A-\u103E])+$/v;
	const tables = [
		["DEFAULT_IGNORABLE", "pi-tui zeroWidthRegex, leadingNonPrinting, nonPrintingChar", (ch) => re("\\p{Default_Ignorable_Code_Point}").test(ch)],
		["CONTROL", "\\p{Control}", (ch) => re("\\p{Control}").test(ch)],
		["FORMAT", "\\p{Format}", (ch) => re("\\p{Format}").test(ch)],
		["MARK", "\\p{Mark}", (ch) => re("\\p{Mark}").test(ch)],
		["SPACING_MARK", "pi-tui terminalSpacingMarkRegex (한 글자)", (ch) => spacing.test(ch)],
		["WIDE", "get-east-asian-width eastAsianWidth(cp) === 2", (ch) => eastAsianWidth(ch.codePointAt(0)) === 2],
		["LETTER", "\\p{L} (마우스 낱말)", (ch) => re("\\p{L}").test(ch)],
		["NUMBER", "\\p{N} (마우스 낱말)", (ch) => re("\\p{N}").test(ch)],
		["EMOJI", "\\p{Emoji}", (ch) => re("\\p{Emoji}").test(ch)],
		["EMOJI_PRESENTATION", "\\p{Emoji_Presentation}", (ch) => re("\\p{Emoji_Presentation}").test(ch)],
		["EMOJI_MODIFIER_BASE", "\\p{Emoji_Modifier_Base}", (ch) => re("\\p{Emoji_Modifier_Base}").test(ch)],
		["EMOJI_MODIFIER", "\\p{Emoji_Modifier}", (ch) => re("\\p{Emoji_Modifier}").test(ch)],
	];
	const out = [
		"// 자동 생성 파일: node scripts/golden/terminal.mjs --rust-tables 로 다시 만든다. 손으로 고치지 않는다.",
		`// 유니코드 ${process.versions.unicode} (Node ${process.version}, ICU ${process.versions.icu}), get-east-asian-width 1.6.0, pi-tui 0.99.1 이 부르는 속성.`,
		"// 값은 `시작-끝` 16진 코드 포인트 범위(양끝 포함)를 쉼표로 이은 글이다. 짝 없는 서로게이트(D800-DFFF)는 Rust 문자열에 없으므로 뺐다.",
		"",
	];
	for (const [name, note, test] of tables) {
		const ranges = [];
		let start = -1;
		for (let cp = 0; cp <= 0x110000; cp++) {
			const inside = cp <= 0x10ffff && !(cp >= 0xd800 && cp <= 0xdfff) && test(String.fromCodePoint(cp));
			if (inside && start < 0) start = cp;
			if (!inside && start >= 0) { ranges.push(start === cp - 1 ? hex(start) : `${hex(start)}-${hex(cp - 1)}`); start = -1; }
		}
		out.push(`/// ${note}`, `pub const ${name}: &str = "${ranges.join(",")}";`);
	}
	return `${out.join("\n")}\n`;
}

async function syncFiles(outDir, items, check) {
	const want = new Set(items.map((item) => item.file));
	const diffs = [];
	for (const { file, doc } of items) {
		const path = join(outDir, file);
		const text = `${JSON.stringify(doc, null, 2)}\n`;
		if (check) {
			const got = await readFile(path, "utf8").catch(() => null);
			if (got !== text) diffs.push(`${got === null ? "missing" : "changed"}: ${relative(ROOT, path)}`);
		} else {
			await mkdir(dirname(path), { recursive: true });
			await writeFile(path, text, "utf8");
		}
	}
	if (check) for (const name of await readdir(outDir).catch(() => [])) if (name.endsWith(".json") && !want.has(name)) diffs.push(`extra: ${relative(ROOT, join(outDir, name))}`);
	return diffs;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
	if (process.argv.includes("--rust-tables")) {
		await writeFile(TABLES_PATH, rustWidthTables(), "utf8");
		console.log(`terminal: wrote ${relative(ROOT, TABLES_PATH)}`);
	} else {
		const check = process.argv.includes("--check");
		const items = buildGoldens();
		const diffs = await syncFiles(OUT_DIR, items, check);
		if (diffs.length) {
			for (const line of diffs) console.error(line);
			process.exit(1);
		}
		console.log(`terminal: ${check ? "" : "wrote "}${items.length} golden files${check ? " up to date" : ""}`);
	}
}
