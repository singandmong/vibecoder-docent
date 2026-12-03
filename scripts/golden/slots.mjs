#!/usr/bin/env node
// slots 골든 생성기 (계획 §3.1, §5.4): 모델 답 원문을 결론, 설명, 자세히로 나누는 규칙(parseAnswer).
// 기대값은 app/slots.mjs 의 실제 0.x export 호출 결과다. 입력은 문자열 하나라 시간과 환경에 기대지 않는다.
// CLI: node scripts/golden/slots.mjs [--check]
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseAnswer } from "../../app/slots.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/slots");

const plain = (value) => JSON.parse(JSON.stringify(value ?? null));
const batch = (fn) => (input) => plain({ cases: input.cases.map((c) => ({ id: c.id, result: fn(c) })) });

export const EVALUATORS = {
	"parse-answer": batch((c) => parseAnswer(c.raw)),
};

const lines = (...rows) => rows.join("\n");

function buildSpecs() {
	const tableMarkdown = lines(
		"### 바뀐 흐름", "", "1. 입력을 확인해요.", "   - 빈 값은 보내지 않아요.", "     - 공백만 있는 값도 포함해요.",
		"   - 다음 문장은 목록 내용이에요.", "     이렇게 말하면 돼요:", "2. 확인된 값만 저장해요.", "",
		"| 조건 | 결과 |", "| --- | --- |", "| 빈 입력 | 안내 표시 |", "| 정상 입력 | 저장 |", "",
		"> 주의: 이전 값은 지우지 않아요.", ">", "> 실제 변경 범위만 설명해요.", "",
		"```js", "function save(value) {", "  return { value };", "}", "```",
	);
	const literalFences = lines(
		"````md", "더 자세히:", "이렇게 말하면 돼요:", "```text", "근거: [ref:literal]", "```", "<!-- docent-learning literal -->", "````",
		"", "> ~~~md", "> [ref:quoted-literal]", "> <!-- docent-source literal -->", "> ~~~",
	);

	const cases = [
		// ---- 기존 시험(tests/slots.test.mjs) ----
		["detail-sections-keep-markdown", `입력 확인이 생겼어요\n저장 전에 잘못된 값을 걸러요.\n\n기존 값은 그대로 남아요.\n더 자세히:\n${tableMarkdown}`],
		["literal-fences-and-hidden-metadata", lines(
			"표식의 차이를 설명해요", "본문 근거[ref:hidden]와 `[ref:inline-literal]`은 달라요.",
			"<!-- docent-learning", "{\"private\": true}", "-->", "더 자세히:", literalFences, "",
			"더 자세히:", "| 뜻 | 예 |", "| --- | --- |", "| 본문 | 확인됨[ref:table-hidden] |",
			"근거: [ref:footer-hidden]", "<!-- docent-source {\"private\":true} -->",
		)],
		// ---- 상태 이모지와 결론 ----
		["status-done", "✅ 끝났어요\n\n설명이에요."],
		["status-running-no-space", "⏳하는 중이에요\n설명"],
		["status-blocked", "⛔  막혔어요  \n설명"],
		["status-only-emoji", "✅"],
		["status-only-emoji-then-explain", "✅\n설명이 이어져요"],
		["status-emoji-not-first-char", "결론 ✅ 끝\n설명"],
		["other-emoji-is-text", "🙂 안녕하세요\n설명"],
		["leading-blank-lines-skipped", "\n \t\n  결론이에요  \n설명이에요"],
		["indented-status-line", "   ✅ 들여쓴 결론\n설명"],
		["no-status-concept", "캐시는 임시 저장소예요\n\n자주 쓰는 값을 가까이 둬요"],
		["empty", ""],
		["whitespace-only", "  \n\n \t"],
		["headline-only", "결론만 있어요"],
		["headline-with-ref-stripped", "결론이에요[ref:a1]\n설명"],
		["crlf-line-endings", "✅ 결론이에요\r\n\r\n설명 첫 줄\r\n설명 둘째 줄\r\n더 자세히:\r\n자세한 내용\r\n"],
		["surrogate-first-char", "😀 이모지로 시작\n설명"],
		// ---- 설명과 자세히 ----
		["explain-trimmed-inner-blank-kept", "결론\n\n\n첫 문단\n\n\n둘째 문단\n\n"],
		["details-single", "결론\n설명\n더 자세히:\n세부 내용이에요."],
		["details-two-sections", "결론\n설명\n더 자세히:\n첫 세부\n더 자세히:\n둘째 세부"],
		["details-empty-section-dropped", "결론\n설명\n더 자세히:\n더 자세히:\n둘째만 남아요\n더 자세히:\n   \n"],
		["details-head-space-before-colon", "결론\n설명\n더 자세히 :\n세부"],
		["details-head-trailing-spaces", "결론\n설명\n더 자세히:   \n세부"],
		["details-head-fullwidth-colon-is-text", "결론\n더 자세히：\n세부"],
		["details-head-with-text-is-not-slot", "결론\n더 자세히: 바로 이어 쓴 글\n더 자세히:\n세부"],
		["details-head-indented-is-not-slot", "결론\n  더 자세히:\n세부"],
		["details-head-as-first-line-is-headline", "더 자세히:\n설명\n세부"],
		["details-leading-trailing-newlines-trimmed", "결론\n설명\n더 자세히:\n\n\n세부 하나\n\n세부 둘\n\n\n"],
		["details-before-explain-order", "결론\n더 자세히:\n세부\n설명처럼 보이는 줄"],
		["details-only-no-explain", "결론\n더 자세히:\n세부만 있어요"],
		["details-inside-fence-not-slot", "결론\n설명\n```md\n더 자세히:\n세부처럼 보이는 글\n```\n끝"],
		["details-inside-unclosed-fence-not-slot", "결론\n설명\n```md\n더 자세히:\n끝나지 않은 펜스"],
		["details-inside-tilde-fence-not-slot", "결론\n~~~\n더 자세히:\n~~~\n뒤 글"],
		["details-after-fence-closed", "결론\n```\ncode\n```\n더 자세히:\n세부"],
		["details-fence-spans-into-section", "결론\n설명\n더 자세히:\n```\n더 자세히:\n```\n세부 끝"],
		// ---- 펜스 규칙 ----
		["fence-longer-closing-closes", "결론\n```\ncode\n````\n더 자세히:\n세부"],
		["fence-shorter-closing-does-not-close", "결론\n````\ncode\n```\n더 자세히:\n아직 펜스 안\n````\n더 자세히:\n세부"],
		["fence-closing-with-info-does-not-close", "결론\n```\ncode\n```js\n더 자세히:\n펜스 안\n```\n더 자세히:\n세부"],
		["fence-different-marker-does-not-close", "결론\n```\ncode\n~~~\n더 자세히:\n펜스 안\n```\n끝"],
		["fence-in-quote-opens-and-closes", "결론\n> ```js\n> code\n> ```\n더 자세히:\n세부"],
		["fence-nested-quote-markers", "결론\n> > ~~~\n> > text\n> > ~~~\n더 자세히:\n세부"],
		["fence-indented", "결론\n    ```\n더 자세히:\n    ```\n끝"],
		["fence-two-backticks-not-fence", "결론\n``\n더 자세히:\n세부"],
		["fence-with-info-opens", "결론\n```js title=x\n더 자세히:\n```\n끝"],
		// ---- 숨김 표시와 근거 ----
		["metadata-multiline-hidden", "결론\n설명\n<!-- docent-learning\n{\"a\":1}\n더 자세히:\n-->\n뒤 글"],
		["metadata-single-line-hidden", "결론\n<!-- docent-source {\"x\":1} -->\n설명"],
		["metadata-closing-tag-line", "결론\n<!-- /docent-learning -->\n설명"],
		["metadata-no-space-after-open", "결론\n<!--docent-source x -->\n설명"],
		["metadata-indented", "결론\n   <!-- docent-learning x -->\n설명"],
		["metadata-suffixed-name-still-matches-word-boundary", "결론\n<!-- docent-learning-extra x -->\n설명"],
		["metadata-name-continues-letters-not-matched", "결론\n<!-- docent-sources x -->\n설명"],
		["metadata-other-comment-kept", "결론\n<!-- 그냥 주석 -->\n설명"],
		["metadata-unterminated-swallows-rest", "결론\n설명\n<!-- docent-learning\n영원히 숨겨져요\n더 자세히:\n세부"],
		["metadata-inside-fence-kept", "결론\n```html\n<!-- docent-learning x -->\n```\n끝"],
		["metadata-not-at-line-start-kept", "결론\n앞글 <!-- docent-learning x --> 뒷글"],
		["footer-ref-line-hidden", "결론\n설명\n근거: [ref:a1]"],
		["footer-ref-line-with-spaces", "결론\n설명\n  근거 :  [ref:a1] [ref:a2]"],
		["footer-none-hidden", "결론\n설명\n근거: 없음"],
		["footer-none-trailing-spaces", "결론\n설명\n근거: 없음   "],
		["footer-none-with-more-text-kept", "결론\n설명\n근거: 없음 그리고 더"],
		["footer-without-ref-kept", "결론\n설명\n근거: 어딘가에 있어요"],
		["footer-fullwidth-colon-kept", "결론\n근거： [ref:a1]"],
		["footer-inside-details-hidden", "결론\n설명\n더 자세히:\n세부\n근거: [ref:z]"],
		["footer-inside-fence-kept", "결론\n```\n근거: [ref:literal]\n```"],
		["inline-ref-stripped", "결론\n앞[ref:a1]뒤 [ref:b2:3] 끝"],
		["inline-ref-in-code-kept", "결론\n`[ref:keep]` 와 [ref:drop] 와 ``[ref:keep2]``"],
		["inline-ref-in-unclosed-code-stripped", "결론\n`[ref:x] 닫히지 않은 코드"],
		["inline-ref-empty-name-kept", "결론\n[ref:] 와 [ref:a b]"],
		["inline-ref-multiline-not-matched", "결론\n[ref:a\nb] 줄바꿈"],
		["inline-ref-in-fence-kept", "결론\n```\n[ref:literal]\n```\n[ref:gone]"],
		["inline-ref-in-quote-stripped", "결론\n> 인용[ref:q] 글"],
		["inline-ref-in-headline-stripped", "결론[ref:h]이에요\n설명"],
		["inline-ref-adjacent-code-parts", "결론\n`a`[ref:x]`b`"],
		// ---- 큰 글 ----
		["long-explain-and-details", `긴 결론이에요\n${"설명 문장이에요. ".repeat(100)}\n더 자세히:\n${Array.from({ length: 20 }, (_, i) => `세부 ${i}번 줄이에요.`).join("\n")}`],
	];

	return [{ file: "parse-answer.json", name: "slots/parse-answer", operation: "parse-answer", input: { cases: cases.map(([id, raw]) => ({ id, raw })) } }];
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
	console.log(`slots: ${check ? "" : "wrote "}${items.length} golden files${check ? " up to date" : ""}`);
}
