#!/usr/bin/env node
// terminal-markdown 골든 생성기 (계획 §9-6, P4-B): 터미널 Markdown 은 모양이 0.x 와 달라도 되지만 강조 구간의 글자는 웹 파이프라인과 같아야 한다.
// 그래서 렌더 바이트를 골든으로 삼지 않고 "모양에 묶이지 않는" 값만 둔다.
//   emphasis   웹 remark 파이프라인(0.x 시험의 webEmphasis 그대로)이 정한 굵게, 기울임, 취소선 글자 모음(공백 뺌). 생성할 때 0.x 터미널 렌더도 같은지 확인한다.
//   properties 줄마다 화면 폭 ≤ 너비, SGR 말고 제어 문자 없음, 빈 입력은 줄 없음, (원하면) 공백 뺀 평문 글자.
//   contains   평문에 들어 있어야 하는 구조 표식(링크 주소, 목록 표식, 인용 막대, 코드 울타리, 표 테두리)과 코드 줄 글자.
//   plain-parity NO_COLOR/dumb 에서 색 없는 줄이 색 있는 줄의 SGR 만 뺀 것과 같은지.
// CLI: node scripts/golden/terminal-markdown.mjs [--check]
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { stripVTControlCharacters } from "node:util";
import { visibleWidth } from "@earendil-works/pi-tui";
import { unified } from "unified";
import remarkParse from "remark-parse";
import { docentRemarkPlugins } from "../../app/markdown-remark.mjs";
import { createTerminalMarkdown } from "../../app/terminal-markdown.mjs";
import { createTerminalTheme } from "../../app/terminal-theme.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/terminal-markdown");

const plain = (value) => JSON.parse(JSON.stringify(value ?? null));
const batch = (fn) => (input) => plain({ cases: input.cases.map((c) => ({ id: c.id, result: fn(c) })) });
const COLOR_ENV = { COLORTERM: "truecolor", TERM: "xterm-256color" };
const render = (text, width, env = COLOR_ENV) => createTerminalMarkdown(createTerminalTheme(env)).render(text, width);
const squeeze = (value) => value.replace(/\s+/gu, "");

function webEmphasis(markdown) {
	const processor = unified().use(remarkParse);
	for (const plugin of docentRemarkPlugins()) processor.use(...(Array.isArray(plugin) ? plugin : [plugin]));
	const tree = processor.runSync(processor.parse(markdown));
	const style = { strong: "bold", emphasis: "italic", delete: "strike" };
	const text = (node) => (node.value ?? "") + (node.children ?? []).map(text).join("");
	const found = { bold: "", italic: "", strike: "" };
	const visit = (node, inside) => {
		const kind = style[node.type];
		if (kind && !inside.has(kind)) found[kind] += text(node);
		const next = kind ? new Set([...inside, kind]) : inside;
		for (const child of node.children ?? []) visit(child, next);
	};
	visit(tree, new Set());
	return found;
}

function terminalEmphasis(markdown) {
	const rows = render(markdown, 400);
	const codes = { 1: ["bold", true], 22: ["bold", false], 3: ["italic", true], 23: ["italic", false], 9: ["strike", true], 29: ["strike", false] };
	const state = { bold: false, italic: false, strike: false };
	const found = { bold: "", italic: "", strike: "" };
	for (const row of rows) {
		for (const part of row.split(/(\u001b\[[0-9;]*m)/u)) {
			const sgr = /^\u001b\[([0-9;]*)m$/u.exec(part);
			if (sgr) {
				for (const code of sgr[1].split(";")) if (codes[code]) state[codes[code][0]] = codes[code][1];
			} else {
				for (const kind of Object.keys(state)) if (state[kind]) found[kind] += part;
			}
		}
	}
	return found;
}

const squashFound = (found) => Object.fromEntries(Object.entries(found).map(([kind, value]) => [kind, squeeze(value)]));

const clean = (rows) => !/[\u0000-\u001a\u001c-\u001f\u007f-\u009f\ufeff]/u.test(rows.join("").replace(/\u001b\[[0-9;]*m/g, "")) && !/\u001b(?!\[[0-9;]*m)/u.test(rows.join(""));

export const EVALUATORS = {
	emphasis: batch((c) => {
		const web = squashFound(webEmphasis(c.source));
		const terminal = squashFound(terminalEmphasis(c.source));
		if (JSON.stringify(web) !== JSON.stringify(terminal)) throw new Error(`0.x 터미널과 웹이 다르다: ${c.id} web=${JSON.stringify(web)} terminal=${JSON.stringify(terminal)}`);
		return web;
	}),
	properties: batch((c) => {
		const rows = render(c.source, c.width);
		const result = { empty: rows.length === 0, fit: rows.every((row) => visibleWidth(row) <= c.width), clean: clean(rows) };
		if (c.text) result.text = squeeze(stripVTControlCharacters(rows.join("\n")));
		return result;
	}),
	contains: batch((c) => {
		const joined = stripVTControlCharacters(render(c.source, c.width).join("\n"));
		return c.needles.map((needle) => joined.includes(needle));
	}),
	"plain-parity": batch((c) => {
		const colored = render(c.source, c.width).map((row) => stripVTControlCharacters(row));
		return [{ NO_COLOR: "", TERM: "xterm-256color" }, { TERM: "dumb" }].map((env) => {
			const rows = render(c.source, c.width, env);
			return rows.every((row) => !row.includes("\u001b")) && JSON.stringify(rows) === JSON.stringify(colored);
		});
	}),
};

const RICH_TEXT = [
	"# 제목", "", "**굵게**와 `코드` 그리고 [링크](https://example.com)가 섞인 문단입니다.", "", "- 외부 항목", "  - 내부 항목", "1. 첫 번째", "", "> 인용문입니다.", "",
	"```js", "const answer = 42;", "```", "", "| 이름 | 값 |", "| --- | --- |", "| 가 | 1 |",
].join("\n");

// 0.x tests/terminal-markdown.test.mjs 의 DIFFERENTIAL_CASES 19건 (그대로).
const DIFFERENTIAL_CASES = [
	"**`안녕하세요`**를 확인하세요",
	"**\"문장\"**을 읽습니다",
	"한글**\"문장\"**을 읽습니다",
	"***\"굵게 기울임\"***을 봅니다",
	"**\"a\"** 및 *\"b\"*를 봅니다",
	"~~\"취소\"~~는 취소선입니다",
	"*\"기울임\"*을 읽고 **(괄호)**는 따로 둡니다",
	"앞 **`a`**와 뒤 **`b`**를 둘 다",
	"**「인용」**이라고 하고 *『제목』*이라고 한다",
	"***`코드`***를 보세요",
	"a**b**c 와 *d* 는 ASCII 입니다",
	"**굵게**와 `코드` 그리고 **둘째**를",
	"**안녕.**하세요 그리고 **끝!**입니다",
	"2 * 3 * 4 는 곱셈이고 **\"굵게\"**를 씁니다",
	"`**안녕.**하세요` 와 \\*\\*안녕.\\*\\*하세요",
	"**`a`**를 먼저 쓰고\n둘째 줄에 *\"b\"*를 씁니다",
	"여러 줄 코드 `a\nb **` 뒤에 **\"굵게\"**를 씁니다",
	"여러 줄 코드 `a **\nb` 와 **\"굵게\"**를 그리고 ~~\"끝\"~~은",
	"- **\"목록\"**을 읽고\n- *\"둘째\"*를 읽는다",
];

// 0.x 시험의 나머지 성질(ADR 0061 한글 옆 **, 코드 범위와 코드 블록 안의 **, ASCII 불변)에서 온 추가 사례.
const EXTRA_EMPHASIS = [
	"**안녕.**하세요", "**(괄호)**는 따로 둡니다", "한글**\"문장\"**을 읽습니다 그리고 *\"기울임\"*도", "*\"문장\"*을 읽습니다 그리고 **`코드`**를 봅니다",
	"```md\n**\"문장\"**을\n**안녕.**하세요\n```\n", "~~~\n**안녕.**하세요\n~~~", "a**b**c", "`**안녕.**하세요`", "~~삭제~~ 와 ~~ 공백 ~~ 은 다르다",
	"**굵게 *기울임* 굵게**를", "1. **\"하나\"**를\n2. *\"둘\"*을",
];

function buildSpecs() {
	const specs = [];
	const add = (file, operation, input) => specs.push({ file: `${file}.json`, name: `terminal-markdown/${file}`, operation, input });
	const cases = (rows, shape) => ({ cases: rows.map((row, i) => shape(row, i)) });

	add("emphasis", "emphasis", cases([...DIFFERENTIAL_CASES.map((source, i) => [`differential-${String(i + 1).padStart(2, "0")}`, source]), ...EXTRA_EMPHASIS.map((source, i) => [`extra-${String(i + 1).padStart(2, "0")}`, source])], ([id, source]) => ({ id, source })));

	const hostile = "문장\u001b]52;c;clipboard\u0007\u001b[2J다음\u001b[31m빨강\u001b]8;;https://evil.example\u0007링크\u001b]8;;\u0007끝";
	add("properties", "properties", cases([
		["rich-60", RICH_TEXT, 60], ["rich-30", RICH_TEXT, 30], ["rich-12", RICH_TEXT, 12],
		["wide-korean-10", "안녕하세요 도슨트 설명입니다", 10, true], ["wide-korean-4", "한글만 이어지는 아주긴단어입니다", 4, true], ["ascii-wrap", "alpha beta gamma delta epsilon", 12, true],
		["long-word-hard-break", "supercalifragilisticexpialidocious 끝", 10, true], ["hostile-40", hostile, 40], ["hostile-text", hostile, 40, true], ["empty", "", 40], ["blank", "   \n  ", 40], ["tabs-only", "\t\t", 40],
		["cjk-bold-wrap-14", "**`안녕하세요`**를 아주 길게 이어지는 문장입니다", 14], ["cjk-mixed-wrap-14", "*\"문장\"*을 읽습니다 그리고 **`코드`**를 봅니다", 14, true], ["bold-hangul-text", "**`안녕하세요`**를 확인하세요", 80, true],
		["bold-quote-text", "**\"문장\"**을 읽습니다", 80, true], ["bold-paren-text", "**(괄호)**는 따로 둡니다", 80, true], ["bold-dot-text", "**안녕.**하세요", 80, true], ["bold-after-hangul-text", "한글**\"문장\"**을 읽습니다", 80, true], ["bold-corner-text", "**「인용」**이라고 합니다", 80, true],
		["ascii-bold-text", "a**b**c", 80, true], ["code-span-text", "`**안녕.**하세요`", 80, true], ["code-block-text", "```md\n**\"문장\"**을\n**안녕.**하세요\n```\n", 80], ["controls-in-text", "a\u0000b\u0007c\u001bd\u007fe\u0085f", 40, true], ["marker-never-leaks", "**안녕.**하세요 ***\"x\"***을", 80, true],
		["soft-break-is-line-break", "첫 줄\n둘째 줄", 40, true], ["hard-break", "첫 줄  \n둘째 줄", 40, true], ["tight-list-wrap", "- 아주 긴 목록 항목입니다 여러 줄로 접힙니다\n- 둘째", 14], ["table-narrow", "| 이름 | 값 |\n| --- | --- |\n| 아주긴이름입니다 | 1 |", 10], ["table-too-narrow", "| a | b | c |\n| - | - | - |\n| 1 | 2 | 3 |", 6],
	], ([id, source, width, text]) => ({ id, source, width, ...(text ? { text: true } : {}) })));

	add("contains", "contains", cases([
		["rich-structure", RICH_TEXT, 60, ["굵게", "(https://example.com)", "- 외부 항목", "    - 내부 항목", "1. 첫 번째", "│ 인용문입니다.", "```js", "const answer = 42;", "┌", "┬", "│", "이름", "가"]],
		["rich-no-raw-markers", RICH_TEXT, 60, ["**", "`코드`", "[링크]"]],
		["hostile-literals", "문장\u001b]52;c;clipboard\u0007\u001b[2J다음\u001b[31m빨강\u001b]8;;https://evil.example\u0007링크\u001b]8;;\u0007끝", 40, ["문장", "다음", "끝", "[31m빨강", "https://evil.example", "]52", "[2J"]],
		["code-block-keeps-literal", "```md\n**\"문장\"**을\n**안녕.**하세요\n```\n", 80, ["**안녕.**하세요", "**\"문장\"**을", "```md"]],
		["code-span-keeps-literal", "`**안녕.**하세요`", 80, ["**안녕.**하세요"]], ["escaped-stars-literal", "\\*\\*안녕.\\*\\*하세요", 80, ["**안녕.**하세요"]],
		["link-same-text-no-url", "<https://example.com> 와 [https://a.example](https://a.example)", 80, ["https://example.com", "(https://example.com)", "(https://a.example)"]],
		["link-different-text", "[문서](https://docs.example/a)", 80, ["문서 (https://docs.example/a)"]], ["autolink-bare", "주소 https://example.org/x 입니다", 80, ["https://example.org/x", "(https://example.org/x)"]],
		["heading-levels", "# 하나\n\n## 둘\n\n### 셋\n\n#### 넷", 40, ["하나", "둘", "### 셋", "#### 넷", "# 하나", "## 둘"]], ["ordered-start", "3. 셋\n4. 넷", 40, ["3. 셋", "4. 넷"]], ["task-list", "- [x] 끝\n- [ ] 남음", 40, ["[x] 끝", "[ ] 남음"]],
		["horizontal-rule", "위\n\n---\n\n아래", 20, ["──────────────────", "───────────────────"]], ["strike-text-kept", "~~지움~~", 40, ["지움", "~~"]], ["image-alt-text", "![대체 글](https://example.com/a.png)", 40, ["대체 글", "https://example.com/a.png", "!["]],
		["html-literal", "<div>안녕</div>\n\n본문 <b>굵게</b>", 40, ["<div>안녕</div>", "<b>굵게</b>"]], ["table-cells", "| 이름 | 값 |\n| --- | --- |\n| 가 | 1 |\n| 나 | 2 |", 40, ["이름", "값", "가", "나", "┌", "├", "└"]],
		["quote-nested-list", "> 인용\n> - 항목", 40, ["│ 인용", "│ - 항목"]], ["loose-list", "- 하나\n\n- 둘", 40, ["- 하나", "- 둘"]],
	], ([id, source, width, needles]) => ({ id, source, width, needles })));

	add("plain-parity", "plain-parity", cases([["rich-60", RICH_TEXT, 60], ["rich-20", RICH_TEXT, 20], ["emphasis", "**\"문장\"**을 *읽고* ~~지웁니다~~", 40], ["hostile", "문장\u001b[2J다음", 40]], ([id, source, width]) => ({ id, source, width })));
	return specs;
}

export function buildGoldens() {
	return buildSpecs().map(({ file, ...rest }) => {
		const input = plain(rest.input);
		return { file, doc: { ...rest, input, expected: plain(EVALUATORS[rest.operation](input)) } };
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
	console.log(`terminal-markdown: ${check ? "" : "wrote "}${items.length} golden files${check ? " up to date" : ""}`);
}
