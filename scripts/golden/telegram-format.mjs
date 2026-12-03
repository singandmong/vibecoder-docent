#!/usr/bin/env node
// telegram-format 골든 생성기 (계획 §3.1, §5.4): 답과 카드를 텔레그램 HTML 메시지로 바꾸는 순수 변환.
// 기대값은 app/telegram-format.mjs 의 실제 0.x export 호출 결과다. 길이는 UTF-16 코드 단위로 센다(JS 의 String#length).
// cardText 의 시각은 오프셋 없는 로컬 시각 문자열("2026-12-02T09:05:00")만 써서 시간대와 무관하게 "HH:MM" 이 그대로 나온다.
// 이 모듈은 시간대를 인자로 받지 않는다. 오프셋이 붙은 ts 는 시간대에 따라 달라져 골든에 넣지 않았다.
// CLI: node scripts/golden/telegram-format.mjs [--check]
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { answerMessages, answerSummary, cardText, escapeHtml, focusSummary, sourceText } from "../../app/telegram-format.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/telegram-format");

const plain = (value) => JSON.parse(JSON.stringify(value ?? null));
const batch = (fn) => (input) => plain({ cases: input.cases.map((c) => ({ id: c.id, result: fn(c) })) });
const withMax = (c) => (c.max === undefined ? undefined : { max: c.max });
const measured = (messages) => ({ lengths: messages.map((m) => m.length), messages });

export const EVALUATORS = {
	"escape-html": batch((c) => escapeHtml(c.text)),
	"answer-messages": batch((c) => measured(c.max === undefined ? answerMessages(c.raw) : answerMessages(c.raw, { max: c.max }))),
	"focus-summary": batch((c) => focusSummary(c.focus, c.sub)),
	"answer-summary": batch((c) => answerSummary(c.answer)),
	"card-text": batch((c) => cardText(c.card, c.lines, c.session, c.options)),
	"source-text": batch((c) => measured(sourceText(c.text, withMax(c)))),
};

const rep = (s, n) => s.repeat(n);
const rows = (...r) => r.join("\n");
const TS = "2026-12-02T09:05:00";
const SESSION = { sessionId: "claude:x", title: "로그인 고치기", host: "book", provider: "claude", repo: "shop", branch: "fix/login" };
const askText = (options, question = "어떤 DB 를 쓸까요?") => `${question}${options.length ? `\n\n선택지:\n${options.join("\n")}` : ""}`;
const askFocus = (options) => ({ label: "어떤 DB 를 쓸까요?", text: askText(options) });

function buildSpecs() {
	const escapeCases = [
		["amp-lt-gt-only", `a&b <c> "d" 'e'`],
		["already-escaped-double-escaped", "&amp; &lt;"],
		["plain-korean", "한글 그대로"],
		["empty", ""],
		["null", null],
		["number", 5],
		["only-specials", "<>&&<>"],
		["tag-like", "<script>alert(1)</script>"],
		["emoji-and-quotes", "😀 \"따옴표\" '작은'"],
	].map(([id, text]) => ({ id, text }));

	const code = (n) => Array.from({ length: n }, (_, i) => `const value${i} = ${i}; // <tag> & more`).join("\n");
	const longParas = (n) => Array.from({ length: n }, (_, i) => `**문단 ${i}** ${rep("가나다라 ", 12)}`.trim()).join("\n\n");
	const answerCases = [
		// ---- 기존 시험 ----
		["escape-script-and-amp", "✅ <script>alert(1)</script> & 끝\n\n본문 <img src=x> & 더해요"],
		["status-done", "✅ 끝났어요\n\n설명"],
		["status-running", "⏳ 하는 중\n\n설명"],
		["status-blocked", "⛔ 막혔어요\n\n설명"],
		["no-status-concept", "캐시는 임시 저장소예요\n\n자주 쓰는 값을 가까이 둬요"],
		["code-fence-bare-unclosed", "✅ 예요\n\n```\nplain <x>\n"],
		["details-expandable-and-plain-quotes", "✅ 결론이에요\n\n> 바깥 인용\n\n더 자세히:\n설명이에요.\n\n> 주의: 안쪽 인용\n> 둘째 줄\n\n| 이름 | 뜻 |\n|---|---|\n| a | b <c> |"],
		["inline-formatting-and-https-link", "✅ 예요\n\n## 제목이에요\n**굵게** 와 __또 굵게__ 와 `a<b` 코드 [문서](https://example.com/a?x=1&y=2) 끝"],
		["non-https-links-text-only", "✅ 예요\n\n[클릭](javascript:alert(1)) 그리고 [옛 주소](http://example.com) 그리고 [데이터](data:text/html,x)"],
		["long-9000-default-max", `✅ 긴 답이에요\n\n${longParas(30)}\n\n더 자세히:\n${Array.from({ length: 10 }, (_, i) => `세부 ${i} ${rep("마바사 ", 80)}`).join("\n\n")}`],
		["code-cut-reopened-max-1500", `✅ 코드예요\n\n\`\`\`js\n${code(400)}\n\`\`\`\n\n끝이에요`, 1500],
		// ---- 빈 입력과 머리글 ----
		["empty", ""],
		["whitespace-only", " \n\n "],
		["status-only", "✅"],
		["status-only-with-explain", "⏳\n\n설명이에요"],
		["headline-only", "결론만 있어요"],
		["headline-escaped", "결론 <b>& 끝\n\n설명"],
		["headline-markdown-flattened", "✅ **굵은** 결론 [링크](https://example.com) 이에요\n\n설명"],
		["headline-heading-marker-kept-in-text", "## 제목처럼 쓴 결론\n\n설명"],
		["hidden-ref-and-metadata", "✅ 결론[ref:a]\n\n본문 [ref:b] 끝\n근거: [ref:c]\n<!-- docent-source {\"x\":1} -->"],
		// ---- 블록 ----
		["headings-levels", "결론\n\n# 하나\n## 둘 ##\n###### 여섯\n####### 일곱은 문단\n    # 들여쓰기 네 칸은 문단"],
		["heading-inline-bold-flattened", "결론\n\n## **굵은** 제목 `코드`"],
		["paragraph-lines-joined-with-newline", "결론\n\n첫 줄\n둘째 줄 **굵게**\n\n새 문단"],
		["lists-kept-as-text", "결론\n\n- 하나\n- 둘 & 셋\n1. 번호\n   - 안쪽"],
		["table-block-pre-escaped", "결론\n\n| a | b |\n|---|---|\n| <x> | & |\n\n| 두번째 | 표 |"],
		["table-then-text-no-blank", "결론\n\n| a |\n본문이 바로 이어져요"],
		["quote-nested-markers-stripped", "결론\n\n> 첫째\n>> 둘째\n> > 셋째 **굵게**\n>\n> 다섯째"],
		["quote-blank-line-splits-blocks", "결론\n\n> 하나\n\n> 둘"],
		["quote-lazy-continuation-not-joined", "결론\n\n> 인용\n이어진 문단"],
		["code-lang-with-symbols", "결론\n\n```c++\nint x;\n```\n\n```c#\nint y;\n```\n\n```objective-c.x\nz\n```"],
		["code-info-string-after-lang-dropped", "결론\n\n```js title=\"a b\"\nlet x;\n```"],
		["code-lang-with-quote-char", "결론\n\n```js\"><b>\nlet x;\n```"],
		["code-tilde-fence", "결론\n\n~~~py\nprint('<ok>')\n~~~"],
		["code-longer-fence-contains-shorter", "결론\n\n````md\n```js\ninner\n```\n````"],
		["code-empty-body", "결론\n\n```\n```\n\n끝"],
		["code-blank-lines-inside-kept", "결론\n\n```\na\n\n\nb\n```"],
		["code-indented-fence", "결론\n\n   ```\n   x\n   ```"],
		["code-after-text-no-blank-line", "결론\n\n앞 글\n```\n코드\n```\n뒤 글"],
		["unclosed-fence-takes-rest", "결론\n\n```js\nline1\nline2 <x>"],
		// ---- 인라인 ----
		["inline-bold-nested-underscores", "결론\n\n**바깥 __안쪽__ 끝** 와 __a **b** c__"],
		["inline-bold-unclosed-literal", "결론\n\n**닫히지 않은 굵게 와 __ 밑줄"],
		["inline-code-double-backtick", "결론\n\n`` a`b `` 와 ` x `"],
		["inline-code-unclosed", "결론\n\n`닫히지 않은 코드 <x>"],
		["inline-code-protects-bold", "결론\n\n`**굵게 아님**` 와 **굵게**"],
		["link-https-quote-and-amp-in-url", "결론\n\n[문서](https://example.com/a?x=1&y=\"2\"<z>) 끝"],
		["link-uppercase-scheme", "결론\n\n[대문자](HTTPS://EXAMPLE.COM) 끝"],
		["link-label-escaped", "결론\n\n[a<b>&c](https://example.com) 끝"],
		["link-https-bare-no-host", "결론\n\n[빈](https://) 끝"],
		["link-url-with-space-not-link", "결론\n\n[a](https://x y) 끝"],
		["link-label-with-newline-not-link", "결론\n\n[a\nb](https://example.com) 끝"],
		["link-in-bold-flattened-in-headline", "[**굵은 링크**](https://example.com) 결론\n\n설명"],
		["inline-in-quote", "결론\n\n> **굵게** 와 `코드` 와 [링크](https://example.com)"],
		// ---- 자세히 ----
		["details-two-sections", "결론\n\n설명\n더 자세히:\n첫 세부\n더 자세히:\n둘째 세부"],
		["details-only-code", "결론\n더 자세히:\n```js\nlet a = 1;\n```"],
		["details-quote-plain", "결론\n더 자세히:\n> 인용 **굵게**\n> 둘째"],
		["details-heading-and-table", "결론\n더 자세히:\n### 제목\n| a | b |\n|---|---|\n| 1 | 2 |"],
		["details-without-explain", "결론\n더 자세히:\n세부만"],
		["details-empty-sections-dropped", "결론\n설명\n더 자세히:\n더 자세히:\n   "],
		// ---- 분할: 최대 길이 경계 ----
		["boundary-max-100-exact", `제목\n\n${rep("가", 89)}`, 100],
		["boundary-max-100-plus-one", `제목\n\n${rep("가", 90)}`, 100],
		["boundary-default-3800-exact", `제목\n\n${rep("가", 3789)}`],
		["boundary-default-3800-plus-one", `제목\n\n${rep("가", 3790)}`],
		["boundary-details-merge-fits-max-100", `제목\n\n설명\n더 자세히:\n${rep("가", 43)}`, 100],
		["boundary-details-merge-plus-one-max-100", `제목\n\n설명\n더 자세히:\n${rep("가", 44)}`, 100],
		["boundary-details-no-main-explain-fits", `제목\n더 자세히:\n${rep("가", 47)}`, 100],
		["boundary-details-no-main-explain-plus-one", `제목\n더 자세히:\n${rep("가", 48)}`, 100],
		["boundary-details-chunk-alone-fits-max-100", `제목\n\n${rep("가", 85)}\n더 자세히:\n${rep("나", 58)}`, 100],
		["boundary-details-chunk-alone-plus-one-max-100", `제목\n\n${rep("가", 85)}\n더 자세히:\n${rep("나", 59)}`, 100],
		["boundary-escape-counts-in-length", `제목\n\n${rep("&", 20)}`, 100],
		["boundary-escape-plus-one-char-splits", `제목\n\n${rep("&", 21)}`, 100],
		["boundary-escape-expansion-forces-split", `제목\n\n${rep("<", 20)}`, 60],
		["split-paragraph-lines-halved", `제목\n\n${Array.from({ length: 12 }, (_, i) => `줄 ${String(i).padStart(2, "0")} ${rep("나", 20)}`).join("\n")}`, 120],
		["split-single-long-line-by-chars", `제목\n\n${rep("다", 250)}`, 100],
		["split-astral-chars-by-code-point", `제목\n\n${rep("😀", 40)}`, 50],
		["split-bold-paragraph-closes-tags", `제목\n\n**${rep("굵", 120)}**`, 60],
		["split-heading-line", `${rep("긴", 90)}\n\n설명`, 60],
		["split-table-rows-halved", `제목\n\n${Array.from({ length: 8 }, (_, i) => `| 행 ${i} | ${rep("값", 20)} |`).join("\n")}`, 120],
		["split-quote-lines-halved", `제목\n\n${Array.from({ length: 8 }, (_, i) => `> 인용 ${i} ${rep("글", 20)}`).join("\n")}`, 120],
		["split-code-reopened-lang", `제목\n\n\`\`\`rust\n${Array.from({ length: 12 }, (_, i) => `let v${i} = ${i}; // <ok>`).join("\n")}\n\`\`\``, 120],
		["split-pack-joins-small-blocks", `제목\n\n${Array.from({ length: 10 }, (_, i) => `문단 ${i}`).join("\n\n")}`, 50],
		["split-pack-keeps-single-newline-gap", `제목\n\n앞 글\n\`\`\`\nx\n\`\`\`\n뒤 글`, 30],
		["split-details-long-multi-chunk", `제목\n\n설명\n더 자세히:\n${Array.from({ length: 6 }, (_, i) => `세부 ${i} ${rep("라", 30)}`).join("\n\n")}`, 120],
		["split-details-second-section-gap", `제목\n더 자세히:\n${rep("가", 40)}\n더 자세히:\n${rep("나", 40)}`, 100],
		["split-details-code-reopen", `제목\n더 자세히:\n\`\`\`js\n${Array.from({ length: 10 }, (_, i) => `a${i}();`).join("\n")}\n\`\`\``, 100],
		["split-details-plain-quote-halved", `제목\n더 자세히:\n${Array.from({ length: 6 }, (_, i) => `> 인용 ${i} ${rep("글", 12)}`).join("\n")}`, 110],
		["split-details-max-below-overhead", "제목\n더 자세히:\nab", 10],
		["split-single-char-block-cannot-shrink", "제목\n\n가", 5],
	];

	const focusCases = [
		// 기존 시험
		{ id: "options-0", focus: askFocus([]), sub: "question" },
		{ id: "options-2-em-dash", focus: askFocus(["SQLite — 파일 하나", "Postgres"]), sub: "question" },
		{ id: "options-5-and-more", focus: askFocus(["A — 가", "B — 나", "C — 다", "D", "E"]), sub: "question" },
		{ id: "options-3-exact-no-more", focus: askFocus(["A", "B", "C"]), sub: "question" },
		{ id: "options-4-more-1", focus: askFocus(["A", "B", "C", "D"]), sub: "question" },
		{ id: "option-line-clipped-with-more", focus: askFocus(["A", "B", `C — ${rep("긴 설명 ", 60)}`, "D"]), sub: "question" },
		{ id: "option-line-clipped-last-no-more", focus: askFocus(["A", `B — ${rep("긴 설명 ", 60)}`]), sub: "question" },
		{ id: "question-sentence-picked", focus: { label: "설명이 먼저예요", text: "설명이 먼저예요. 진행할까요?\n\n선택지:\n네" }, sub: "question" },
		{ id: "empty-label-option-only-description", focus: { label: "고를까요?", text: "고를까요?\n\n선택지:\n — 설명만 있어요" }, sub: "question" },
		{ id: "option-markdown-stripped", focus: { label: "고를까요?", text: "고를까요?\n\n선택지:\n**추천** `npm` — 빠름" }, sub: "question" },
		{ id: "option-dash-without-spaces", focus: { label: "고를까요?", text: "고를까요?\n\n선택지:\nA—B" }, sub: "question" },
		{ id: "option-bullets-continuation-joined", focus: { label: "고를까요?", text: "고를까요?\n\n선택지:\n- A — 첫 줄\n둘째 줄\n- B" }, sub: "question" },
		{ id: "option-bullet-kinds", focus: { label: "고를까요?", text: "고를까요?\n\n선택지:\n- 하나\n* 둘\n+ 셋\n• 넷" }, sub: "question" },
		{ id: "option-no-bullets-line-each", focus: { label: "고를까요?", text: "고를까요?\n\n선택지:\n하나\n둘\n1. 셋" }, sub: "question" },
		{ id: "option-first-line-not-bullet-then-bullets", focus: { label: "고를까요?", text: "고를까요?\n\n선택지:\n머리글\n- 하나\n- 둘" }, sub: "question" },
		{ id: "options-block-empty-falls-through", focus: { label: "고를까요?", text: "고를까요?\n\n선택지:\n\n  \n" }, sub: "question" },
		{ id: "options-mark-without-newline-ignored", focus: { label: "라벨", text: "본문\n선택지:" }, sub: "question" },
		{ id: "last-options-mark-wins", focus: { label: "라벨", text: "앞 질문일까요?\n선택지:\n하나\n\n뒤 질문일까요?\n선택지:\n둘\n셋" }, sub: "question" },
		{ id: "options-ignored-when-not-question", focus: askFocus(["A", "B"]), sub: "result" },
		{ id: "options-ignored-when-sub-missing", focus: askFocus(["A", "B"]) },
		{ id: "question-fullwidth-mark", focus: { label: "라벨", text: "정말 그럴까？ 아닐까.\n선택지:\n네" }, sub: "question" },
		{ id: "question-no-question-sentence-uses-label", focus: { label: "라벨 문장", text: "서술문만 있어요.\n선택지:\n네" }, sub: "question" },
		{ id: "question-skips-fence-and-table", focus: { label: "라벨", text: "```\n코드는 질문일까?\n```\n| 표는 질문일까? |\n진짜 질문이에요?\n선택지:\n네" }, sub: "question" },
		{ id: "options-header-with-fullwidth-colon-not-mark", focus: { label: "라벨", text: "질문일까요?\n선택지：\n하나" }, sub: "question" },
		{ id: "options-mark-at-text-start", focus: { label: "라벨", text: "선택지:\n하나\n둘" }, sub: "question" },
		// 기존 시험: 일반 카드
		{ id: "label-and-next-differing-line", focus: { label: "제목이에요", text: "\n# 제목이에요\n```js\nconst a = 1;\n```\n\n선택지:\n- **둘째 줄** 내용\n> 인용" } },
		{ id: "label-only-text", focus: { label: "제목이에요", text: "제목이에요" } },
		{ id: "options-header-skipped-then-bullet", focus: { label: "제목", text: "선택지:\n\n- 첫째\n- 둘째" } },
		{ id: "link-flattened", focus: { label: "a", text: "- [링크](https://x.y) 설명" } },
		{ id: "empty-everything", focus: { label: "", text: "" } },
		{ id: "focus-null", focus: null },
		{ id: "focus-missing-fields", focus: {} },
		{ id: "label-and-text-both-clipped-90", focus: { label: rep("가", 200), text: `${rep("가", 200)}\n${rep("나", 200)}` } },
		{ id: "label-exactly-90", focus: { label: rep("가", 90), text: rep("가", 90) } },
		{ id: "label-91-clipped-to-89-plus-ellipsis", focus: { label: rep("가", 91), text: rep("가", 91) } },
		{ id: "label-clipped-ellipsis-prefix-line-skipped", focus: { label: `${rep("가", 150)}…`, text: `${rep("가", 150)}\n다음 줄이에요.` } },
		{ id: "label-ellipsis-natural", focus: { label: "자연스러운…", text: "자연스러운…\n다음 줄" } },
		{ id: "label-markdown-stripped", focus: { label: "## ✅ **굵은** 제목", text: "굵은 제목\n본문 문장이에요. 둘째예요." } },
		{ id: "next-line-first-sentence-only", focus: { label: "라벨", text: "라벨\n첫 문장이에요. 둘째 문장이에요." } },
		{ id: "next-line-equal-to-label-sentence-dropped", focus: { label: "같은 문장이에요.", text: "다른 줄이에요 같은 문장이에요.\n같은 문장이에요." } },
		{ id: "fence-open-hides-rest", focus: { label: "라벨", text: "```js\n안 보이는 줄\n" } },
		{ id: "table-and-quote-lines", focus: { label: "라벨", text: "| 표 | 줄 |\n> 인용 줄이에요" } },
		{ id: "tilde-fence-toggles", focus: { label: "라벨", text: "~~~\n숨김\n~~~\n보이는 줄이에요" } },
		{ id: "whitespace-collapsed-in-line", focus: { label: "라벨", text: "라벨\n여러   칸\t공백이에요" } },
	];

	const answerSummaryCases = [
		{ id: "raw-conclusion-and-sentence", answer: { raw: "✅ 결론이에요 정말로\n\n쉬운 설명이에요. 두 번째 문장이에요." } },
		{ id: "headline-explain-fields", answer: { headline: "## 헤드라인이에요 입니다", explain: "- 설명 한 문장. 둘째." } },
		{ id: "raw-headline-only", answer: { raw: "결론만 있어요" } },
		{ id: "raw-empty", answer: { raw: "" } },
		{ id: "answer-empty-object", answer: {} },
		{ id: "answer-null", answer: null },
		{ id: "fields-win-over-raw", answer: { headline: "필드 결론이에요", explain: "필드 설명이에요.", raw: "✅ 원문 결론\n\n원문 설명." } },
		{ id: "only-headline-field-no-raw-parse", answer: { headline: "머리만 있어요 길게" } },
		{ id: "only-explain-field-uses-explain-title", answer: { explain: "설명 한 줄이에요. 둘째 문장." } },
		{ id: "explain-equal-to-conclusion-dropped", answer: { headline: "같은 문장이에요.", explain: "같은 문장이에요." } },
		{ id: "conclusion-clipped-90", answer: { headline: rep("가", 120), explain: "설명이에요." } },
		{ id: "sentence-clipped-90", answer: { headline: "결론이에요 정말", explain: `${rep("나", 120)}. 둘째.` } },
		{ id: "raw-with-details-ignored", answer: { raw: "결론이에요 정말로\n\n설명이에요.\n\n더 자세히:\n세부 문장." } },
		{ id: "raw-hidden-metadata", answer: { raw: "결론이에요 정말로[ref:a]\n\n설명이에요.[ref:b]\n근거: [ref:c]" } },
		{ id: "markdown-stripped", answer: { headline: "**굵은 결론** `코드` 이에요", explain: "> 인용 설명이에요. [링크](https://x.y) 둘째." } },
	];

	const tc = (id, card, lines, session, options) => ({ id, card, ...(lines === undefined ? {} : { lines }), ...(session === undefined ? {} : { session }), ...(options === undefined ? {} : { options }) });
	const cardCases = [
		// 기존 시험
		tc("question-options-0", { sub: "question", ts: TS, focus: askFocus([]) }, undefined, SESSION, { showHost: true }),
		tc("question-options-2-em-dash", { sub: "question", ts: TS, focus: askFocus(["SQLite — 파일 하나", "Postgres"]) }, undefined, SESSION, { showHost: true }),
		tc("question-options-5", { sub: "question", ts: TS, focus: askFocus(["A — 가", "B — 나", "C — 다", "D", "E"]) }, undefined, SESSION, { showHost: true }),
		tc("question-option-clipped", { sub: "question", ts: TS, focus: askFocus(["A", "B", `C — ${rep("긴 설명 ", 60)}`, "D"]) }, undefined, SESSION, { showHost: true }),
		tc("question-sentence-no-session", { sub: "question", focus: { label: "설명이 먼저예요", text: "설명이 먼저예요. 진행할까요?\n\n선택지:\n네" } }),
		tc("em-dash-never-in-output", { sub: "question", focus: { label: "x", text: "x?\n\n선택지:\n— 설명" } }),
		tc("result-at-fallback-no-host", { sub: "result", at: TS, focus: { label: "로그인 오류를 고쳤어요", text: "로그인 오류를 고쳤어요\n쿠키 만료를 늘렸어요. 시험도 더했어요." } }, undefined, SESSION),
		tc("plan-label-only", { sub: "plan", focus: { label: "계획" } }, undefined, SESSION),
		tc("plan-label-500-clipped", { sub: "plan", focus: { label: rep("가", 500), text: "x" } }),
		tc("old-server-no-ts-no-session", { sub: "result", focus: { label: "결과" } }),
		tc("old-server-session-id-only", { sub: "result", focus: { label: "결과" } }, undefined, { sessionId: "x" }, { showHost: true }),
		tc("old-server-title-only", { sub: "result", focus: { label: "결과" } }, undefined, { sessionId: "x", title: "옛 세션" }),
		tc("title-only-showhost", { sub: "result", focus: { label: "결과" } }, undefined, { sessionId: "x", title: "옛 세션" }, { showHost: true }),
		tc("host-only-showhost", { sub: "result", focus: { label: "결과" } }, undefined, { sessionId: "x", host: "book" }, { showHost: true }),
		tc("host-only-hidden", { sub: "result", focus: { label: "결과" } }, undefined, { sessionId: "x", host: "book" }),
		tc("escape-html-in-focus", { sub: "result", focus: { label: "a<b", text: "x & y > z" } }),
		tc("answer-lines-replace-summary", { sub: "question", ts: TS, focus: askFocus(["A", "B"]) }, ["결론 <b>", "설명 &", "셋째"], SESSION),
		tc("answer-lines-first-form-for-comparison", { sub: "question", ts: TS, focus: askFocus(["A", "B"]) }, undefined, SESSION),
		// 경계
		tc("lines-empty-array-no-summary", { sub: "result", ts: TS, focus: { label: "결과", text: "본문" } }, [], SESSION),
		tc("lines-one", { sub: "result", focus: { label: "결과" } }, ["한 줄"]),
		tc("lines-null-falls-back-to-focus", { sub: "result", focus: { label: "결과" } }, null),
		tc("lines-clipped-90-each", { sub: "result", focus: { label: "결과" } }, [rep("가", 100), rep("나", 91)]),
		tc("lines-whitespace-collapsed", { sub: "result", focus: { label: "결과" } }, ["여러   칸\t공백\n줄바꿈"]),
		tc("unknown-sub-new-card", { sub: "odd", ts: TS, focus: { label: "결과" } }),
		tc("missing-sub-new-card", { ts: TS, focus: { label: "결과" } }),
		tc("sub-question-label", { sub: "question", ts: TS, focus: { label: "질문입니다?" } }),
		tc("sub-plan-clock", { sub: "plan", ts: TS, focus: { label: "계획" } }),
		tc("ts-wins-over-at", { sub: "result", ts: "2026-12-02T23:59:00", at: "2026-12-02T01:00:00", focus: { label: "결과" } }),
		tc("ts-midnight", { sub: "result", ts: "2026-12-02T00:00:00", focus: { label: "결과" } }),
		tc("ts-seconds-ignored", { sub: "result", ts: "2026-12-02T09:05:59", focus: { label: "결과" } }),
		tc("ts-garbage-no-clock", { sub: "result", ts: "어제", focus: { label: "결과" } }),
		tc("ts-null-falls-to-at", { sub: "result", ts: null, at: TS, focus: { label: "결과" } }),
		tc("ts-empty-string-no-clock", { sub: "result", ts: "", at: TS, focus: { label: "결과" } }),
		tc("card-without-focus", { sub: "result" }),
		tc("card-empty", {}),
		tc("title-clipped-90", { sub: "result", focus: { label: "결과" } }, undefined, { title: rep("긴", 100) }),
		tc("title-escaped", { sub: "result", focus: { label: "결과" } }, undefined, { title: "<a> & b" }),
		tc("title-whitespace-collapsed", { sub: "result", focus: { label: "결과" } }, undefined, { title: "  여러   칸\n줄  " }),
		tc("place-clipped-90", { sub: "result", focus: { label: "결과" } }, undefined, { provider: "omp", repo: rep("저", 100), branch: "b" }),
		tc("place-escaped", { sub: "result", focus: { label: "결과" } }, undefined, { provider: "omp", repo: "a<b>&c", branch: "x" }),
		tc("place-unknown-provider", { sub: "result", focus: { label: "결과" } }, undefined, { provider: "zeta", repo: "r" }),
		tc("place-repo-only", { sub: "result", focus: { label: "결과" } }, undefined, { repo: "r" }),
		tc("place-branch-only", { sub: "result", focus: { label: "결과" } }, undefined, { branch: "main" }),
		tc("place-host-null-showhost-this-computer", { sub: "result", focus: { label: "결과" } }, undefined, { provider: "omp", host: null }, { showHost: true }),
		tc("place-host-null-only-showhost", { sub: "result", focus: { label: "결과" } }, undefined, { host: null }, { showHost: true }),
		tc("place-host-empty-string-showhost", { sub: "result", focus: { label: "결과" } }, undefined, { host: "" }, { showHost: true }),
		tc("place-host-absent-showhost-none", { sub: "result", focus: { label: "결과" } }, undefined, {}, { showHost: true }),
		tc("place-host-hidden-with-provider", { sub: "result", focus: { label: "결과" } }, undefined, { provider: "omp", host: "book" }, { showHost: false }),
		tc("session-null", { sub: "result", focus: { label: "결과" } }, undefined, null),
		tc("options-empty-object", { sub: "result", focus: { label: "결과" } }, undefined, SESSION, {}),
		tc("full-question-with-title-host", { sub: "question", at: TS, focus: { label: "배포할까요?", text: "배포할까요?\n\n선택지:\n- 지금 — 바로\n- 나중에" } }, undefined, { ...SESSION, title: "배포 <v2> & 확인" }, { showHost: true }),
	];

	const bigRaw = Array.from({ length: 300 }, (_, i) => `줄 ${i} ${rep("원문 ", 20)}`).join("\n");
	const sourceCases = [
		{ id: "escaped-single", text: "a <b> & c" },
		{ id: "whitespace-only-empty", text: "   " },
		{ id: "empty", text: "" },
		{ id: "null", text: null },
		{ id: "big-default-max", text: bigRaw },
		{ id: "big-9000-one-line-max-2000", text: rep("가", 9000), max: 2000 },
		{ id: "exact-fit-max-100", text: rep("가", 64), max: 100 },
		{ id: "plus-one-max-100", text: rep("가", 65), max: 100 },
		{ id: "escape-counts-max-100", text: rep("&", 13), max: 100 },
		{ id: "escape-counts-plus-one-max-100", text: rep("&", 14), max: 100 },
		{ id: "lines-halved-max-100", text: Array.from({ length: 8 }, (_, i) => `줄 ${i} ${rep("글", 10)}`).join("\n"), max: 100 },
		{ id: "keeps-blank-lines-and-indent", text: "  앞 공백\n\n\n    들여쓰기\n끝", max: 200 },
		{ id: "trailing-newline-kept", text: "끝에 줄바꿈\n", max: 200 },
		{ id: "astral-by-code-point", text: rep("😀", 60), max: 80 },
		{ id: "max-below-overhead", text: "abc", max: 10 },
		{ id: "max-equals-overhead-36", text: "abc", max: 36 },
		{ id: "crlf-kept-in-quote", text: "하나\r\n둘", max: 200 },
	];

	const c2 = (arr, key) => arr.map(([id, v, max]) => ({ id, [key]: v, ...(max === undefined ? {} : { max }) }));
	return [
		{ file: "escape-html.json", name: "telegram-format/escape-html", operation: "escape-html", input: { cases: escapeCases } },
		{ file: "answer-messages.json", name: "telegram-format/answer-messages", operation: "answer-messages", input: { cases: c2(answerCases, "raw") } },
		{ file: "focus-summary.json", name: "telegram-format/focus-summary", operation: "focus-summary", input: { cases: focusCases } },
		{ file: "answer-summary.json", name: "telegram-format/answer-summary", operation: "answer-summary", input: { cases: answerSummaryCases } },
		{ file: "card-text.json", name: "telegram-format/card-text", operation: "card-text", input: { cases: cardCases } },
		{ file: "source-text.json", name: "telegram-format/source-text", operation: "source-text", input: { cases: sourceCases } },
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
	console.log(`telegram-format: ${check ? "" : "wrote "}${items.length} golden files${check ? " up to date" : ""}`);
}
