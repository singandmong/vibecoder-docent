import assert from "node:assert/strict";
import test from "node:test";
import { answerMessages, answerSummary, cardText, escapeHtml, focusSummary, sourceText } from "../app/telegram-format.mjs";

const count = (text, re) => (text.match(re) || []).length;
function assertBalanced(html) {
	assert.equal(count(html, /<b>/g), count(html, /<\/b>/g), `b: ${html.slice(0, 80)}`);
	assert.equal(count(html, /<pre>/g), count(html, /<\/pre>/g), "pre");
	assert.equal(count(html, /<blockquote\b/g), count(html, /<\/blockquote>/g), "blockquote");
	assert.equal(count(html, /<code\b/g), count(html, /<\/code>/g), "code");
}

test("escapeHtml escapes only & < >", () => {
	assert.equal(escapeHtml(`a&b <c> "d" 'e'`), `a&amp;b &lt;c&gt; "d" 'e'`);
});

test("script tags and ampersands in an answer are escaped", () => {
	const [message] = answerMessages("✅ <script>alert(1)</script> & 끝\n\n본문 <img src=x> & 더해요");
	assert.ok(!message.includes("<script>") && !message.includes("<img"));
	assert.ok(message.includes("&lt;script&gt;") && message.includes("&amp;"));
	assertBalanced(message);
});

test("status emoji comes from the status and is omitted when there is none", () => {
	assert.ok(answerMessages("✅ 끝났어요\n\n설명")[0].startsWith("✅ <b>끝났어요</b>\n\n설명"));
	assert.ok(answerMessages("⏳ 하는 중\n\n설명")[0].startsWith("⏳ "));
	assert.ok(answerMessages("⛔ 막혔어요\n\n설명")[0].startsWith("⛔ "));
	const [concept] = answerMessages("캐시는 임시 저장소예요\n\n자주 쓰는 값을 가까이 둬요");
	assert.equal(concept, "<b>캐시는 임시 저장소예요</b>\n\n자주 쓰는 값을 가까이 둬요");
	assert.ok(!/[✅⏳⛔]/u.test(concept));
});

test("a 9000 character answer splits into balanced chunks within 3800", () => {
	const para = (n) => `**문단 ${n}** ${"가나다라 ".repeat(60)}`.trim();
	const body = Array.from({ length: 30 }, (_, i) => para(i)).join("\n\n");
	const raw = `✅ 긴 답이에요\n\n${body}\n\n더 자세히:\n${Array.from({ length: 10 }, (_, i) => `세부 ${i} ${"마바사 ".repeat(80)}`).join("\n\n")}`;
	assert.ok(raw.length > 9000);
	const messages = answerMessages(raw);
	assert.ok(messages.length >= 3);
	for (const message of messages) {
		assert.ok(message.length <= 3800, `length ${message.length}`);
		assertBalanced(message);
	}
});

test("a code fence cut in the middle is closed and reopened", () => {
	const code = Array.from({ length: 400 }, (_, i) => `const value${i} = ${i}; // <tag> & more`).join("\n");
	const messages = answerMessages(`✅ 코드예요\n\n\`\`\`js\n${code}\n\`\`\`\n\n끝이에요`, { max: 1500 });
	assert.ok(messages.length >= 3);
	for (const message of messages) {
		assert.ok(message.length <= 1500);
		assertBalanced(message);
	}
	const withCode = messages.filter((m) => m.includes("<pre>"));
	assert.ok(withCode.length >= 2);
	assert.ok(withCode.every((m) => m.includes('<pre><code class="language-js">') && m.includes("</code></pre>")));
	assert.ok(messages.join("").includes("&lt;tag&gt; &amp; more"));
});

test("a fence without a language uses a bare pre and unclosed fences still close", () => {
	const [message] = answerMessages("✅ 예요\n\n```\nplain <x>\n");
	assert.ok(message.includes("<pre>plain &lt;x&gt;</pre>"));
	assertBalanced(message);
});

test("details become an expandable quote and quote lines inside stay plain", () => {
	const raw = "✅ 결론이에요\n\n> 바깥 인용\n\n더 자세히:\n설명이에요.\n\n> 주의: 안쪽 인용\n> 둘째 줄\n\n| 이름 | 뜻 |\n|---|---|\n| a | b <c> |";
	const messages = answerMessages(raw);
	assert.equal(messages.length, 1);
	const [message] = messages;
	assert.ok(message.includes("<blockquote>바깥 인용</blockquote>"));
	const details = message.slice(message.indexOf("<blockquote expandable>"));
	assert.ok(details.startsWith("<blockquote expandable>더 자세히\n설명이에요."));
	assert.ok(details.includes("&gt; 주의: 안쪽 인용\n&gt; 둘째 줄"));
	assert.equal(count(details, /<blockquote/g), 1);
	assert.ok(details.includes("<pre>| 이름 | 뜻 |\n|---|---|\n| a | b &lt;c&gt; |</pre>"));
	assertBalanced(message);
});

test("headings, bold, inline code and https links convert", () => {
	const [message] = answerMessages("✅ 예요\n\n## 제목이에요\n**굵게** 와 __또 굵게__ 와 `a<b` 코드 [문서](https://example.com/a?x=1&y=2) 끝");
	assert.ok(message.includes("<b>제목이에요</b>"));
	assert.ok(message.includes("<b>굵게</b> 와 <b>또 굵게</b>"));
	assert.ok(message.includes("<code>a&lt;b</code>"));
	assert.ok(message.includes('<a href="https://example.com/a?x=1&amp;y=2">문서</a>'));
	assertBalanced(message);
});

test("javascript: and http: links keep only their text", () => {
	const [message] = answerMessages("✅ 예요\n\n[클릭](javascript:alert(1)) 그리고 [옛 주소](http://example.com) 그리고 [데이터](data:text/html,x)");
	assert.ok(!message.includes("<a"));
	assert.ok(!message.includes("href"));
	assert.ok(message.includes("클릭") && message.includes("옛 주소") && message.includes("데이터"));
});

const SESSION = { sessionId: "claude:x", title: "로그인 고치기", host: "book", provider: "claude", repo: "shop", branch: "fix/login" };
const TS = new Date(2026, 11, 2, 9, 5).toISOString();
const askFocus = (options) => ({ label: "어떤 DB 를 쓸까요?", text: `어떤 DB 를 쓸까요?${options.length ? `\n\n선택지:\n${options.join("\n")}` : ""}` });

test("질문 카드: 선택지 0, 2, 5개와 긴 줄표 치환, 세션 정보 세 줄", () => {
	const head = ["<b>로그인 고치기</b>", "book / Claude Code / shop / fix/login", "질문 09:05"];
	const lines = (options) => cardText({ sub: "question", ts: TS, focus: askFocus(options) }, undefined, SESSION, { showHost: true }).split("\n");
	assert.deepEqual(lines([]), [...head, "어떤 DB 를 쓸까요?"]);
	assert.deepEqual(lines(["SQLite — 파일 하나", "Postgres"]), [...head, "어떤 DB 를 쓸까요?", "- SQLite: 파일 하나", "- Postgres"]);
	assert.deepEqual(lines(["A — 가", "B — 나", "C — 다", "D", "E"]), [...head, "어떤 DB 를 쓸까요?", "- A: 가", "- B: 나", "- C: 다 외 2개"]);
	const long = lines(["A", "B", `C — ${"긴 설명 ".repeat(60)}`, "D"]).at(-1);
	assert.ok(long.endsWith("… 외 1개") && [...long].length <= 90, long);
	const sentence = cardText({ sub: "question", focus: { label: "설명이 먼저예요", text: "설명이 먼저예요. 진행할까요?\n\n선택지:\n네" } }).split("\n");
	assert.deepEqual(sentence, ["질문", "진행할까요?", "- 네"]);
});

test("선택지 정리: 빈 레이블, 마크다운, 공백 없는 엠 대시, 줄바꿈 설명", () => {
	const lines = (block) => focusSummary({ label: "고를까요?", text: `고를까요?\n\n선택지:\n${block}` }, "question");
	assert.deepEqual(lines(" — 설명만 있어요"), ["고를까요?", "- 설명만 있어요"]);
	assert.deepEqual(lines("**추천** `npm` — 빠름"), ["고를까요?", "- 추천 npm: 빠름"]);
	assert.deepEqual(lines("A—B"), ["고를까요?", "- A: B"]);
	// 목록 표시가 있는 블록은 설명이 줄바꿈되어도 한 선택지로 본다.
	assert.deepEqual(lines("- A — 첫 줄\n둘째 줄\n- B"), ["고를까요?", "- A: 첫 줄 둘째 줄", "- B"]);
	const html = cardText({ sub: "question", focus: { label: "x", text: "x?\n\n선택지:\n— 설명" } });
	assert.ok(!html.includes("—") && html.includes("- 설명"));
});

test("결과와 계획 카드는 제목과 첫 문장이고, 기기는 다른 컴퓨터가 있을 때만 보인다", () => {
	const focus = { label: "로그인 오류를 고쳤어요", text: "로그인 오류를 고쳤어요\n쿠키 만료를 늘렸어요. 시험도 더했어요." };
	assert.equal(cardText({ sub: "result", at: TS, focus }, undefined, SESSION), "<b>로그인 고치기</b>\nClaude Code / shop / fix/login\n결과 09:05\n로그인 오류를 고쳤어요\n쿠키 만료를 늘렸어요.");
	assert.equal(cardText({ sub: "plan", focus: { label: "계획" } }, undefined, SESSION).split("\n")[2], "계획");
	assert.ok(cardText({ sub: "plan", focus: { label: "가".repeat(500), text: "x" } }).split("\n").every((line) => [...line].length <= 100));
});

test("ts 와 세션 정보가 없거나 옛 서버라 필드가 없으면 있는 줄만 그린다", () => {
	const card = { sub: "result", focus: { label: "결과" } };
	assert.equal(cardText(card), "결과\n결과");
	assert.equal(cardText(card, undefined, { sessionId: "x" }, { showHost: true }), "결과\n결과");
	assert.equal(cardText(card, undefined, { sessionId: "x", title: "옛 세션" }), "<b>옛 세션</b>\n결과\n결과");
});

test("cardText 의 위치 줄은 제목이 아니라 위치 정보로 정하고, 기기만 있어도 showHost 면 보인다", () => {
	const card = { sub: "result", focus: { label: "결과" } };
	assert.equal(cardText(card, undefined, { sessionId: "x", title: "옛 세션" }, { showHost: true }), "<b>옛 세션</b>\n결과\n결과");
	assert.equal(cardText(card, undefined, { sessionId: "x", host: "book" }, { showHost: true }), "book\n결과\n결과");
	assert.equal(cardText(card, undefined, { sessionId: "x", host: "book" }), "결과\n결과");
});

test("focusSummary takes the label and the next line that differs, skipping markers and fences", () => {
	const text = "\n# 제목이에요\n```js\nconst a = 1;\n```\n\n선택지:\n- **둘째 줄** 내용\n> 인용";
	assert.deepEqual(focusSummary({ label: "제목이에요", text }), ["제목이에요", "둘째 줄 내용"]);
	assert.deepEqual(focusSummary({ label: "제목이에요", text: "제목이에요" }), ["제목이에요"]);
	assert.deepEqual(focusSummary({ label: "제목", text: "선택지:\n\n- 첫째\n- 둘째" }), ["제목", "첫째"]);
	assert.deepEqual(focusSummary({ label: "a", text: "- [링크](https://x.y) 설명" }), ["a", "링크 설명"]);
	assert.deepEqual(focusSummary({ label: "", text: "" }), []);
	const long = focusSummary({ label: "가".repeat(200), text: `${"가".repeat(200)}\n${"나".repeat(200)}` });
	assert.equal(long.length, 2);
	for (const line of long) assert.ok([...line].length <= 90 && line.endsWith("…"));
});

test("cardText 는 HTML 을 이스케이프하고, 답이 오면 1~3줄은 두고 요약 자리만 바꾼다", () => {
	assert.equal(cardText({ sub: "result", focus: { label: "a<b", text: "x & y > z" } }), "결과\na&lt;b\nx &amp; y &gt; z");
	const card = { sub: "question", ts: TS, focus: askFocus(["A", "B"]) };
	const first = cardText(card, undefined, SESSION).split("\n");
	const edited = cardText(card, ["결론 <b>", "설명 &", "셋째"], SESSION).split("\n");
	assert.deepEqual(edited, [...first.slice(0, 3), "결론 &lt;b&gt;", "설명 &amp;"]);
});

test("answerSummary gives the conclusion and the first explanation sentence", () => {
	assert.deepEqual(answerSummary({ raw: "✅ 결론이에요 정말로\n\n쉬운 설명이에요. 두 번째 문장이에요." }), ["결론이에요 정말로", "쉬운 설명이에요."]);
	assert.deepEqual(answerSummary({ headline: "## 헤드라인이에요 입니다", explain: "- 설명 한 문장. 둘째." }), ["헤드라인이에요 입니다", "설명 한 문장."]);
	assert.deepEqual(answerSummary({ raw: "결론만 있어요" }), ["결론만 있어요"]);
	assert.deepEqual(answerSummary({ raw: "" }), []);
});

test("sourceText wraps the raw text in expandable quotes within max", () => {
	assert.deepEqual(sourceText("a <b> & c"), ["<blockquote expandable>a &lt;b&gt; &amp; c</blockquote>"]);
	assert.deepEqual(sourceText("   "), []);
	const raw = Array.from({ length: 300 }, (_, i) => `줄 ${i} ${"원문 ".repeat(20)}`).join("\n");
	const parts = sourceText(raw);
	assert.ok(parts.length >= 2);
	for (const part of parts) {
		assert.ok(part.length <= 3800);
		assert.ok(part.startsWith("<blockquote expandable>") && part.endsWith("</blockquote>"));
		assertBalanced(part);
	}
	const long = sourceText("가".repeat(9000), { max: 2000 });
	assert.ok(long.every((part) => part.length <= 2000));
});

test("no output uses the middle dot or em dash", () => {
	const all = [...answerMessages("✅ 예요\n\n설명\n\n더 자세히:\n세부"), cardText({ sub: "question", focus: askFocus(["A — 가", "B", "C", "D"]) }, undefined, SESSION, { showHost: true })].join("");
	assert.ok(!all.includes("·") && !all.includes("—"));
});
