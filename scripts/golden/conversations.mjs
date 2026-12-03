#!/usr/bin/env node
// conversations 골든 생성기 (계획 §3.1, §5.4): 대화 목록, 스레드 소속, 카드 표시, 질문 대상 줄임, 출처 표시.
// 기대값은 app/conversations.mjs 의 실제 0.x export 호출 결과다. 스레드 id 는 서버가 붙인 16자리 hex 를 입력으로 받는다.
// sourceLabel 의 시각은 오프셋 없는 로컬 시각 문자열("2026-10-12T11:30:00")만 써서 시간대와 무관하다. 출력은 ko-KR 고정 형식이다.
// CLI: node scripts/golden/conversations.mjs [--check]
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
	DOMAINS, EXPLAIN_ACTIONS, FOCUS_MAX, FOLLOWUP_ACTIONS, answerFocus, answerMeta, blockTitle, cardDisplay, cardsPayload,
	conversationList, excerpt, explainStyle, inThread, sourceLabel, summarySentences, threadRows,
} from "../../app/conversations.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/conversations");

const plain = (value) => JSON.parse(JSON.stringify(value ?? null));
const batch = (fn) => (input) => plain({ cases: input.cases.map((c) => ({ id: c.id, result: fn(c) })) });

export const EVALUATORS = {
	"block-title": batch((c) => blockTitle(c.text)),
	"summary-sentences": batch((c) => (c.max === undefined ? summarySentences(c.text) : summarySentences(c.text, c.max))),
	"card-display": batch((c) => cardDisplay(c.answer, c.label)),
	excerpt: batch((c) => {
		const out = c.max === undefined ? excerpt(c.text) : excerpt(c.text, c.max);
		return { length: out.length, text: out };
	}),
	"answer-focus": batch((c) => {
		const focus = answerFocus(c.answer);
		return { label: focus.label, length: focus.text.length, text: focus.text };
	}),
	"in-thread": batch((c) => inThread(c.row, c.thread)),
	"thread-rows": batch((c) => threadRows(c.rows, c.thread)),
	"conversation-list": batch((c) => conversationList(c.rows, c.cards)),
	"cards-payload": batch((c) => cardsPayload(c.cards)),
	"source-label": batch((c) => sourceLabel(c.entry)),
	"answer-meta": batch((c) => answerMeta(c.record)),
	constants: (input) => plain({
		FOCUS_MAX, DOMAINS, EXPLAIN_ACTIONS, FOLLOWUP_ACTIONS,
		explainStyles: input.ids.map((id) => ({ id, action: explainStyle(id) ?? null })),
	}),
};

/** 위치마다 다른 한글 음절로 이뤄진 정확히 n 글자(UTF-16 단위 n, 전부 BMP). 앞뒤 절단 위치를 검증할 수 있다. */
const varied = (n, seed = 0) => Array.from({ length: n }, (_, i) => String.fromCharCode(0xac00 + ((i * 7 + seed) % 2000))).join("");
const hex = (n) => n.toString(16).padStart(16, "0");

function buildSpecs() {
	const blockTitleCases = [
		["plain", "배포를 마쳤어요"],
		["markdown-heading-bold-code", "## **결론**: `npm` 설치가 끝났어요"],
		["bullets-and-numbers", "1) 첫 단계를 확인해요"],
		["numbered-dot", "12. 열두 번째 항목이에요"],
		["quote-and-list-markers", ">- * 겹친 표시 뒤의 글이에요"],
		["status-emoji-stripped", "✅ 모두 끝났어요"],
		["status-emoji-after-markers", "## ⏳ 진행 중인 작업이에요"],
		["first-line-longer-than-8-wins", "짧은글\n이건 아홉 글자보다 긴 줄이에요\n마지막"],
		["exactly-8-is-not-longer", "여덟글자입니다\n둘째 줄이에요 길어요"],
		["only-short-lines-take-first", "가나\n다라"],
		["blank-lines-skipped", "\n\n   \n실제 첫 줄이에요\n"],
		["underscores-and-asterisks-removed", "__굵게__ 와 *기울임* 과 `코드` 문장이에요"],
		["exactly-100", "가".repeat(100)],
		["exactly-101", "가".repeat(101)],
		["101-with-trailing-markdown", `${"나".repeat(99)}**가나**`],
		["empty", ""],
		["whitespace-only", "  \n \t "],
		["markers-only", "## > - "],
		["null", null],
		["tabs-and-indent", "\t\t- 들여쓴 목록 문장이에요"],
		["star-inside-kept-letters", "a*b*c 와 snake_case_name 문장이에요"],
	].map(([id, text]) => ({ id, text }));

	const summaryCases = [
		["three-default", "첫째 문장이에요. 둘째 문장이에요. 셋째 문장이에요. 넷째 문장이에요."],
		["code-fence-removed", "앞 문장이에요.\n```js\nconst a = 1;\n```\n뒤 문장이에요."],
		["unclosed-fence-kept", "앞 문장이에요.\n```js\nconst a = 1;"],
		["table-lines-skipped", "문장이에요.\n| a | b |\n| - | - |\n끝 문장이에요."],
		["links-flattened", "[문서](https://example.com/a) 를 보세요. **굵게** 와 __또__ 와 `코드` 예요."],
		["heading-bullets-markers", "## 흐름\n- 첫째예요. 둘째예요.\n> 인용이에요!\n1. 번호예요?"],
		["cjk-full-stop-needs-space", "끝났어요。다음 문장이에요。 또 다음이에요."],
		["question-and-bang", "맞나요? 네! 그래요. 끝"],
		["no-terminal-punct", "구두점 없는 한 줄"],
		["empty", ""],
		["null", null],
		["blank-only", "\n  \n"],
		["image-link-partial", "![그림](x.png) 설명이에요."],
		["unclosed-link-kept", "[링크 닫지 않음(x 설명이에요."],
	].map(([id, text]) => ({ id, text }));
	summaryCases.push(
		{ id: "max-1", text: "하나예요. 둘이에요. 셋이에요.", max: 1 },
		{ id: "max-2", text: "하나예요. 둘이에요. 셋이에요.", max: 2 },
		{ id: "max-0", text: "하나예요. 둘이에요.", max: 0 },
		{ id: "max-bigger-than-sentences", text: "하나예요. 둘이에요.", max: 10 },
	);

	const answerWithTitle = { title: "명시한 제목", headline: "**결론**: 서버가 들고 있어요.", explain: "첫 문장이에요. 둘째 문장이에요." };
	const cardDisplayCases = [
		{ id: "no-answer-uses-label", answer: null, label: "원래 제목" },
		{ id: "no-answer-empty-label", answer: null, label: "" },
		{
			id: "headline-and-explain-three-sentences",
			answer: { headline: "**결론**: 검색 상태는 서버가 들고 있어요.", explain: "## 흐름\n- 첫째 문장이에요. 둘째 문장이에요. 셋째 문장이에요. 넷째 문장이에요.\n```js\nconst code = 1;\n```" },
			label: "원래 제목",
		},
		{ id: "explicit-title-moves-conclusion-to-summary", answer: { title: "짧은 제목", headline: "결론 한 줄입니다." }, label: "x" },
		{ id: "explicit-title-with-explain", answer: answerWithTitle, label: "x" },
		{ id: "empty-title-falls-to-headline", answer: { title: "", headline: "헤드라인이 제목이에요", explain: "설명이에요." }, label: "라벨" },
		{ id: "details-first-used-when-no-explain", answer: { headline: "헤드라인이에요 정말로", details: ["자세한 첫 섹션이에요. 둘째 문장이에요.", "둘째 섹션"] }, label: "라벨" },
		{ id: "explain-beats-details", answer: { headline: "헤드라인이에요 정말로", explain: "설명이 먼저예요.", details: ["자세한 섹션이에요."] }, label: "라벨" },
		{ id: "empty-headline-falls-to-label", answer: { headline: "", explain: "설명만 있어요." }, label: "라벨 제목" },
		{ id: "empty-answer-object", answer: {}, label: "라벨 제목" },
		{ id: "long-headline-clipped-100", answer: { headline: "가".repeat(120), explain: "설명이에요." }, label: "라벨" },
		{ id: "title-without-headline", answer: { title: "제목만", explain: "설명이에요." }, label: "라벨" },
	];

	const excerptCases = [
		{ id: "empty", text: "" },
		{ id: "null", text: null },
		{ id: "short", text: "짧은 글" },
		{ id: "focus-max-exact-7800", text: varied(FOCUS_MAX) },
		{ id: "focus-max-plus-one-7801", text: varied(FOCUS_MAX + 1) },
		{ id: "focus-max-plus-one-ascii", text: "a".repeat(FOCUS_MAX + 1) },
		{ id: "9000", text: varied(9000, 3) },
		{ id: "custom-max-exact", text: varied(100), max: 100 },
		{ id: "custom-max-plus-one", text: varied(101), max: 100 },
		{ id: "custom-max-100-over", text: varied(150), max: 100 },
		{ id: "custom-max-99-odd-half", text: varied(120), max: 99 },
		{ id: "keeps-newlines-in-ends", text: `${"가\n".repeat(60)}${"나\n".repeat(60)}`, max: 100 },
	];

	const ans = (headline, explain, details) => ({ headline, explain, details });
	const answerFocusCases = [
		{ id: "all-parts", answer: ans("결론 1", "설명 1", ["자세히 1"]) },
		{ id: "headline-only", answer: { headline: "결론만 있어요" } },
		{ id: "no-headline-label-fallback", answer: { explain: "설명만 있어요" } },
		{ id: "empty-object", answer: {} },
		{ id: "null-answer", answer: null },
		{ id: "details-not-array-ignored", answer: { headline: "결론", explain: "설명", details: "문자열" } },
		{ id: "empty-parts-filtered", answer: { headline: "결론", explain: "", details: ["", "자세히", ""] } },
		{ id: "multiple-details", answer: { headline: "결론", explain: "설명", details: ["하나", "둘", "셋"] } },
		{ id: "label-from-markdown-headline", answer: { headline: "## ✅ **끝났어요** 정말로", explain: "설명" } },
		{ id: "joined-exactly-7800", answer: { headline: "결론", explain: "가".repeat(FOCUS_MAX - 4) } },
		{ id: "joined-7801", answer: { headline: "결론", explain: "가".repeat(FOCUS_MAX - 3) } },
		{ id: "joined-7801-varied", answer: { headline: "결론", explain: varied(FOCUS_MAX - 3, 5) } },
		{ id: "long-explain-9000", answer: { headline: "결론", explain: "가".repeat(9000) } },
		{ id: "long-details-sum", answer: { headline: "결론", explain: varied(4000, 1), details: [varied(3000, 2), varied(3000, 4)] } },
	];

	const row = (thread, extra = {}) => ({ ...(thread === undefined ? {} : { thread }), ...extra });
	const inThreadCases = [
		{ id: "same", row: row("aa"), thread: "aa" },
		{ id: "different", row: row("aa"), thread: "bb" },
		{ id: "row-empty-thread-empty", row: row(""), thread: "" },
		{ id: "row-missing-thread-vs-empty", row: row(undefined, { q: 1 }), thread: "" },
		{ id: "row-missing-thread-vs-undefined", row: row(undefined, { q: 1 }) },
		{ id: "row-has-thread-vs-whole", row: row("aa"), thread: "" },
		{ id: "row-has-thread-vs-undefined", row: row("aa") },
		{ id: "row-null-whole", row: null, thread: "" },
		{ id: "row-null-thread", row: null, thread: "aa" },
		{ id: "row-thread-null", row: { thread: null }, thread: "" },
	];
	const rows3 = [
		{ question: "전체", thread: "" }, { question: "카드", thread: hex(1) }, { question: "누락" }, { question: "다시", thread: hex(1) }, { question: "또 전체", thread: "" },
	];
	const threadRowsCases = [
		{ id: "whole", rows: rows3, thread: "" },
		{ id: "whole-undefined", rows: rows3 },
		{ id: "card", rows: rows3, thread: hex(1) },
		{ id: "unknown-thread", rows: rows3, thread: hex(9) },
		{ id: "empty-rows", rows: [], thread: "" },
	];

	const A = (n) => ({ headline: `결론 ${n}`, explain: `설명 ${n}` });
	const card1 = { kind: "assistant", sub: "result", thread: hex(0xa1), focus: { label: "검색 결과를 정리했어요", text: "검색 결과를 정리했어요" } };
	const card2 = { kind: "assistant", sub: "plan", thread: hex(0xa2), focus: { label: "다음 계획을 세웠어요", text: "다음 계획을 세웠어요" } };
	const conversationCases = [
		{ id: "empty", rows: [], cards: [] },
		{ id: "whole-only-three-rows", rows: [
			{ thread: "", ts: "2026-10-12T01:00:00Z", answer: A(1) },
			{ ts: "2026-10-12T01:01:00Z", answer: A(2) },
			{ thread: "", ts: "2026-10-12T01:02:00Z", answer: A(3) },
		], cards: [] },
		{ id: "cards-dedup-first-wins", rows: [], cards: [card1, { ...card1, past: true, focus: { label: "다른 제목", text: "다른 본문" } }, card2] },
		{ id: "card-skipped-without-thread-or-text", rows: [], cards: [
			{ focus: { label: "스레드 없음", text: "본문" } },
			{ thread: "", focus: { label: "빈 스레드", text: "본문" } },
			{ thread: hex(7), focus: { label: "본문 없음", text: "" } },
			{ thread: hex(8), focus: { label: "초점 없음" } },
			{ thread: hex(9) },
			null,
			card1,
		] },
		{ id: "card-whole-conversation-collision", rows: [{ thread: "", ts: "t", answer: A(1) }], cards: [{ thread: "", focus: { label: "x", text: "y" } }] },
		{ id: "card-activity-and-last-answer", rows: [
			{ thread: card1.thread, ts: "2026-10-12T01:00:00Z", answer: A(1) },
			{ thread: card1.thread, ts: "2026-10-12T01:05:00Z", answer: A(2) },
			{ thread: "", ts: "2026-10-12T00:30:00Z", answer: A(0) },
		], cards: [card1] },
		{ id: "card-focus-copies-only-label-and-text", rows: [], cards: [{ thread: hex(5), focus: { label: "라벨", text: "본문", extra: "버림" }, sub: "result", extra: 1 }] },
		{ id: "saved-order-last-activity-desc", rows: [
			{ thread: hex(0xb1), ts: "2026-10-12T01:00:00Z", focus: { label: "옛 주제", text: "옛 주제" }, answer: A(1) },
			{ thread: hex(0xb2), ts: "2026-10-12T02:00:00Z", focus: { label: "새 주제", text: "새 주제" }, answer: A(2) },
			{ thread: hex(0xb3), ts: "2026-10-12T02:10:00Z", focus: { label: "중간 주제", text: "중간 주제" }, answer: A(3) },
			{ thread: hex(0xb1), ts: "2026-10-12T03:00:00Z", focus: { label: "옛 주제", text: "옛 주제" }, answer: A(4) },
		], cards: [] },
		{ id: "saved-tie-last-ts-by-thread-id", rows: [
			{ thread: hex(0xc3), ts: "2026-10-12T01:00:00Z", focus: { label: "셋", text: "셋" } },
			{ thread: hex(0xc1), ts: "2026-10-12T01:00:00Z", focus: { label: "하나", text: "하나" } },
			{ thread: hex(0xc2), ts: "2026-10-12T01:00:00Z", focus: { label: "둘", text: "둘" } },
			{ thread: "d4d4d4d4d4d4d4d4", ts: "2026-10-12T01:00:00Z", focus: { label: "넷", text: "넷" } },
			{ thread: "0123456789abcdef", ts: "2026-10-12T01:00:00Z", focus: { label: "숫자 먼저", text: "숫자 먼저" } },
		], cards: [] },
		{ id: "saved-missing-ts-sorts-last", rows: [
			{ thread: hex(0xe1), focus: { label: "시각 없음", text: "본문" } },
			{ thread: hex(0xe2), ts: "2026-10-12T01:00:00Z", focus: { label: "시각 있음", text: "본문" } },
		], cards: [] },
		{ id: "saved-without-focus-text", rows: [
			{ thread: hex(0xf1), ts: "2026-10-12T01:00:00Z", answer: A(1) },
			{ thread: hex(0xf2), ts: "2026-10-12T01:01:00Z", focus: { label: "", text: "본문만" } },
			{ thread: hex(0xf3), ts: "2026-10-12T01:02:00Z", focus: { label: "라벨만", text: "" } },
			{ thread: hex(0xf4), ts: "2026-10-12T01:03:00Z", focus: { text: "라벨 없음" } },
		], cards: [] },
		{ id: "saved-label-and-focus-from-last-row", rows: [
			{ thread: hex(0x91), ts: "2026-10-12T01:00:00Z", focus: { label: "처음 라벨", text: "처음 본문" }, answer: A(1) },
			{ thread: hex(0x91), ts: "2026-10-12T01:01:00Z", focus: { label: "마지막 라벨", text: "마지막 본문" }, answer: A(2) },
		], cards: [] },
		{ id: "mixed-all-card-saved", rows: [
			{ thread: "", ts: "2026-10-12T00:00:00Z", answer: A(0) },
			{ thread: card2.thread, ts: "2026-10-12T00:10:00Z", answer: A(1) },
			{ thread: hex(0xd1), ts: "2026-10-12T00:20:00Z", focus: { label: "지난 카드", text: "예전 결과" }, answer: A(2) },
		], cards: [card1, card2] },
		{ id: "row-answer-missing", rows: [{ thread: card1.thread, ts: "2026-10-12T01:00:00Z" }], cards: [card1] },
	];

	const many = Array.from({ length: 45 }, (_, n) => ({ thread: hex(0x1000 + n), label: `카드 ${n}` }));
	const cardsPayloadCases = [
		{ id: "empty", cards: [] },
		{ id: "valid-two", cards: [{ thread: hex(1), label: "하나" }, { thread: hex(2), label: "둘" }] },
		{ id: "duplicate-thread-first-wins", cards: [{ thread: hex(1), label: "처음" }, { thread: hex(1), label: "나중" }] },
		{ id: "invalid-threads", cards: [
			{ thread: "", label: "빈 스레드" }, { thread: "../x", label: "경로" }, { thread: "ABCDEF0123456789", label: "대문자" },
			{ thread: "abcdef012345678", label: "15자" }, { thread: "abcdef01234567890", label: "17자" }, { thread: "abcdef012345678g", label: "비 hex" },
			{ thread: 12, label: "숫자" }, { thread: null, label: "널" }, { label: "스레드 없음" }, { thread: ` ${hex(3)}`, label: "공백" }, { thread: hex(4), label: "유효" },
		] },
		{ id: "label-trim-and-blank-dropped", cards: [{ thread: hex(1), label: "   " }, { thread: hex(2), label: "  앞뒤 공백  " }, { thread: hex(3), label: "" }, { thread: hex(4) }, { thread: hex(5), label: null }] },
		{ id: "label-exactly-200", cards: [{ thread: hex(1), label: "가".repeat(200) }] },
		{ id: "label-201-clipped", cards: [{ thread: hex(1), label: "가".repeat(201) }] },
		{ id: "label-padded-clipped-then-trimmed", cards: [{ thread: hex(1), label: `  ${"가".repeat(300)}  ` }] },
		{ id: "label-space-at-cut-trimmed-again", cards: [{ thread: hex(1), label: `${"가".repeat(199)} 나다` }] },
		{ id: "label-non-string", cards: [{ thread: hex(1), label: 5 }, { thread: hex(2), label: { a: 1 } }, { thread: hex(3), label: true }] },
		{ id: "null-and-non-object-entries", cards: [null, 3, "x", [], { thread: hex(1), label: "끝" }] },
		{ id: "exactly-40", cards: many.slice(0, 40) },
		{ id: "41-keeps-last-40", cards: many.slice(0, 41) },
		{ id: "45-keeps-last-40", cards: many },
		{ id: "dedup-then-limit", cards: [...many.slice(0, 41), { thread: many[0].thread, label: "중복은 버림" }] },
		{ id: "invalid-do-not-count-toward-limit", cards: [...many.slice(0, 40), { thread: "bad", label: "x" }, { thread: hex(0), label: "" }] },
	];

	const L = (iso) => iso; // 오프셋 없는 로컬 시각 문자열
	const sourceCases = [
		{ id: "assistant-morning", entry: { role: "assistant", timestamp: L("2026-09-26T11:30:00") } },
		{ id: "user-afternoon", entry: { role: "user", timestamp: L("2026-10-12T15:07:00") } },
		{ id: "tool", entry: { role: "tool", timestamp: L("2026-10-12T09:05:00") } },
		{ id: "system", entry: { role: "system", timestamp: L("2026-01-05T09:05:00") } },
		{ id: "unknown-role", entry: { role: "robot", timestamp: L("2026-10-12T09:05:00") } },
		{ id: "no-role", entry: { timestamp: L("2026-10-12T09:05:00") } },
		{ id: "subagent-prefix", entry: { role: "assistant", agent: "scout", timestamp: L("2026-10-12T01:02:00") } },
		{ id: "subagent-empty-name-no-prefix", entry: { role: "user", agent: "", timestamp: L("2026-10-12T01:02:00") } },
		{ id: "midnight-12-05", entry: { role: "user", timestamp: L("2026-10-12T00:05:00") } },
		{ id: "noon-12-00", entry: { role: "user", timestamp: L("2026-10-12T12:00:00") } },
		{ id: "last-minute", entry: { role: "user", timestamp: L("2026-12-31T23:59:00") } },
		{ id: "single-digit-hour-two-digit-minute", entry: { role: "user", timestamp: L("2026-03-01T07:00:00") } },
		{ id: "no-timestamp", entry: { role: "assistant" } },
		{ id: "empty-timestamp", entry: { role: "assistant", timestamp: "" } },
		{ id: "garbage-timestamp", entry: { role: "assistant", timestamp: "어제" } },
		{ id: "null-timestamp", entry: { role: "tool", timestamp: null } },
		{ id: "seconds-ignored", entry: { role: "user", timestamp: L("2026-10-12T11:30:59") } },
	];

	const meta = (record) => ({ record });
	const metaCases = [
		meta({ difficulty: "EASY", difficultySource: "question", model: "fixture/other", modelSource: "session", ms: 2400 }),
		meta({ difficulty: "EASY", difficultySource: "domain", model: "fixture/a", ms: 1000 }),
		meta({ difficulty: "MEDIUM", difficultySource: "profile", model: null, ms: 0 }),
		meta({ difficulty: "HARD", difficultySource: "unknown-source", model: "m", modelSource: "default" }),
		meta({ difficulty: "EASY" }),
		meta({ model: "fixture/a" }),
		meta({ model: "fixture/a", modelSource: "session" }),
		meta({ model: "fixture/a", modelSource: "default" }),
		meta({ model: null }),
		meta({ model: null, modelSource: "default" }),
		meta({ model: null, modelSource: "session" }),
		meta({ model: "" }),
		meta({ model: 5 }),
		meta({ ms: 2499 }),
		meta({ ms: 2500 }),
		meta({ ms: 500 }),
		meta({ ms: 499 }),
		meta({ ms: 1500 }),
		meta({ ms: -500 }),
		meta({ ms: -1500 }),
		meta({ ms: -2500 }),
		meta({ ms: 0 }),
		meta({ ms: "2400" }),
		meta({ ms: null }),
		meta({ ms: 3_600_000 }),
		meta({ difficulty: "", model: "m", ms: 1000 }),
		meta({}),
		meta(null),
	].map((c, i) => ({ id: `case-${String(i).padStart(2, "0")}`, ...c }));

	return [
		{ file: "block-title.json", name: "conversations/block-title", operation: "block-title", input: { cases: blockTitleCases } },
		{ file: "summary-sentences.json", name: "conversations/summary-sentences", operation: "summary-sentences", input: { cases: summaryCases } },
		{ file: "card-display.json", name: "conversations/card-display", operation: "card-display", input: { cases: cardDisplayCases } },
		{ file: "excerpt.json", name: "conversations/excerpt", operation: "excerpt", input: { cases: excerptCases } },
		{ file: "answer-focus.json", name: "conversations/answer-focus", operation: "answer-focus", input: { cases: answerFocusCases } },
		{ file: "in-thread.json", name: "conversations/in-thread", operation: "in-thread", input: { cases: inThreadCases } },
		{ file: "thread-rows.json", name: "conversations/thread-rows", operation: "thread-rows", input: { cases: threadRowsCases } },
		{ file: "conversation-list.json", name: "conversations/conversation-list", operation: "conversation-list", input: { cases: conversationCases } },
		{ file: "cards-payload.json", name: "conversations/cards-payload", operation: "cards-payload", input: { cases: cardsPayloadCases } },
		{ file: "source-label.json", name: "conversations/source-label", operation: "source-label", input: { cases: sourceCases } },
		{ file: "answer-meta.json", name: "conversations/answer-meta", operation: "answer-meta", input: { cases: metaCases } },
		{ file: "constants.json", name: "conversations/constants", operation: "constants", input: { ids: ["simple", "quick", "context", "쉽게", "SIMPLE", "", "nope"] } },
	];
}

export function buildGoldens() {
	return buildSpecs().map(({ file, ...rest }) => {
		const input = plain(rest.input);
		return { file, doc: { ...rest, input, expected: EVALUATORS[rest.operation](input) } };
	});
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
	const check = process.argv.includes("--check");
	const items = buildGoldens();
	const diffs = await syncFiles(OUT_DIR, items, check);
	if (diffs.length) {
		for (const line of diffs) console.error(line);
		process.exit(1);
	}
	console.log(`conversations: ${check ? "" : "wrote "}${items.length} golden files${check ? " up to date" : ""}`);
}
