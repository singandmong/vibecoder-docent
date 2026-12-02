#!/usr/bin/env node
// 질문 도구 골든 생성기. 0.x 구현(scripts/event-text.mjs 의 questionsOf)으로 expected 를 만들어
// tests/golden/questions/<host>/<id>.json = {name, input:{host, tool, args}, expected:{questions, unrecognized, lines}} 로 쓴다.
// 자료는 모두 합성이다(실제 경로, 이름, 호스트, 토큰 없음). 호스트가 새 버전을 내면 표본을 CASES 에 하나 더하고 다시 돌린다.
// 사용: node scripts/golden/questions.mjs        (파일을 다시 쓴다)
import { mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { askQuestionLines, questionsOf } from "../event-text.mjs";

export const GOLDEN_DIR = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "tests", "golden", "questions");

const FORM_MIXED = `<form>
  <p>세션은 메모리에만 있어 재시작하면 사라져요 &amp; 다시 로그인해야 해요.</p>
  <fieldset>
    <legend>세션 저장소</legend>
    <label><input type="radio" name="store" value="sqlite"> SQLite: 파일 하나</label>
    <label><input type="radio" name="store" value="redis" checked> Redis: 여러 대가 같이 씀</label>
  </fieldset>
  <p>어느 화면을 고칠까요?</p>
  <label><input type="checkbox" name="screens" value="web"> 웹</label>
  <label><input type="checkbox" name="screens" value="tg" checked> 텔레그램</label>
  <label>보관 일수 <input type="number" name="ttl" value="30"></label>
  <label>모델 <select name="model"><option value="a">작은 모델</option><option value="b" selected>큰 모델</option></select></label>
</form>`;
const FORM_DECK = `<form><p>고칠 것을 골라 주세요</p><booldeck yes="고치기" no="두기"><card name="n1"><pre class="mermaid">flowchart LR
  a --> b</pre><p>목록 N+1 질의</p></card><card name="n2"><p>배지 늦게 바뀜</p></card></booldeck></form>`;

const ARRAY_ARGS = { questions: [{ question: "어디에 저장할까요?", options: [{ label: "docs", description: "문서 폴더" }, { label: "루트" }] }] };

/** [host, id, name, tool, args] */
const CASES = [
	// ── omp: 옛 questions 배열, HTML 폼, 못 읽는 모양 ──
	["omp", "array-description-recommended", "omp ask 옛 questions 배열: 설명과 추천 번호", "ask", { questions: [{ question: "저장소를 고를까요?", options: [{ label: "SQLite", description: "파일 하나" }, { label: "Redis", description: "여러 대가 같이 씀" }], recommended: 1 }] }],
	["omp", "array-multi", "omp ask 배열: multi 와 multiSelect 는 여러 개 선택", "ask", { questions: [{ question: "무엇을 고칠까요?", options: [{ label: "웹" }, { label: "터미널" }], multi: true }, { header: "범위", question: "어디까지?", options: [{ label: "전부" }], multiSelect: true }] }],
	["omp", "array-string-options", "omp ask 배열: 선택지가 문자열이어도 읽는다", "ask", { questions: [{ question: "계속할까요?", options: ["예", "아니오"] }] }],
	["omp", "array-unknown-item-shape", "omp ask: questions 항목 모양을 못 읽으면 인자 글 전체가 질문 하나", "ask", { questions: [{ prompt: "어느 쪽으로 할까요?", choices: ["가", "나"] }] }],
	["omp", "array-empty", "omp ask: questions 가 빈 배열이면 비어서 못 읽음", "ask", { questions: [] }],
	["omp", "html-form-mixed", "omp ask HTML 폼: fieldset, radio, checkbox, 입력 칸, select", "ask", { i: "저장소 묻기", html: FORM_MIXED }],
	["omp", "html-booldeck", "omp ask HTML 폼: booldeck 카드마다 예/아니오 질문 하나", "ask", { i: "고칠 것 묻기", html: FORM_DECK }],
	["omp", "html-paragraph-only", "omp ask HTML 폼: 읽을 입력이 없으면 폼 글 전체가 질문 하나", "ask", { i: "그냥 묻기", html: "<form><p>계속할까요?</p></form>" }],
	["omp", "html-select-multiple", "omp ask HTML 폼: select multiple 은 여러 개 선택, 엔티티 풀기", "ask", { html: `<form><label>쓸 도구 &lt;고르기&gt; <select name="t" multiple><option>가</option><option selected>나</option></select></label></form>` }],
	["omp", "html-empty-falls-back-to-args", "omp ask: 폼에 글이 없으면 인자 글 전체가 질문 하나", "ask", { i: "빈 폼", html: "<form></form>" }],
	["omp", "unknown-shape-args-text", "omp ask: 모르는 인자 모양은 인자 글 전체가 선택지 없는 질문 하나", "ask", { prompt: "다음에 무엇을 할까요?" }],
	["omp", "empty-args", "omp ask: 인자가 비면 못 읽음(경고 대상)", "ask", {}],
	["omp", "not-a-question-tool", "omp read 는 질문 도구가 아님", "read", { path: "a.txt" }],
	// ── pi: omp 와 같다 ──
	["pi", "array", "pi ask 도 omp 와 같은 배열을 읽는다", "ask", ARRAY_ARGS],
	["pi", "html-form-mixed", "pi ask 도 omp 와 같은 HTML 폼을 읽는다", "ask", { i: "저장소 묻기", html: FORM_MIXED }],
	["pi", "not-a-question-tool", "pi 의 다른 도구는 질문이 아님", "bash", { command: "ls" }],
	// ── Claude Code ──
	["claude", "header-multiselect", "Claude AskUserQuestion: header, 설명, multiSelect", "AskUserQuestion", { questions: [{ header: "저장소", question: "어느 저장소를 쓸까요?", multiSelect: false, options: [{ label: "SQLite", description: "파일 하나" }, { label: "Redis", description: "여러 대가 같이 씀" }] }, { header: "화면", question: "어느 화면을 고칠까요?", multiSelect: true, options: [{ label: "웹", description: "" }, { label: "터미널", description: "" }] }] }],
	["claude", "no-questions-key", "Claude AskUserQuestion: questions 가 없으면 인자 글 전체가 질문 하나", "AskUserQuestion", { prompt: "다시 시도할까요?", extra: 1 }],
	["claude", "empty-questions", "Claude AskUserQuestion: questions 가 빈 배열이면 못 읽음", "AskUserQuestion", { questions: [] }],
	["claude", "not-a-question-tool", "Claude 의 Bash 는 질문 도구가 아님", "Bash", { command: "ls" }],
	// ── Codex ──
	["codex", "title-string-options", "Codex request_user_input: title 이 물음, 선택지는 문자열", "request_user_input", { questions: [{ title: "어느 쪽으로 할까요?", options: ["가", "나"] }] }],
	["codex", "async-object-options", "Codex request_user_input_async: 선택지가 {label, description}", "request_user_input_async", { questions: [{ question: "배포할까요?", options: [{ label: "배포", description: "지금 바로" }, { title: "보류" }] }] }],
	["codex", "json-string-args", "Codex 인자가 JSON 문자열로 와도 읽는다", "request_user_input_async", JSON.stringify({ questions: [{ title: "계속할까요?", options: ["예", "아니오"] }] })],
	["codex", "broken-json-args", "Codex 인자가 깨진 글이면 그 글 전체가 질문 하나", "request_user_input", '{"questions": [{"title": "끊긴 질문'],
	["codex", "not-a-question-tool", "Codex 의 exec 는 질문 도구가 아님", "exec", { cmd: "ls" }],
	// ── Gemini CLI ──
	["gemini", "options", "Gemini ask_user: question 과 options", "ask_user", { questions: [{ question: "결과를 어디에 저장할까요?", options: [{ label: "docs 폴더", description: "문서와 함께 둔다" }, { label: "루트" }] }] }],
	["gemini", "no-questions-key", "Gemini ask_user: 모르는 모양이면 인자 글 전체가 질문 하나", "ask_user", { message: "어느 파일을 볼까요?" }],
	["gemini", "not-a-question-tool", "Gemini 의 shell 은 질문 도구가 아님", "run_shell_command", { command: "ls" }],
	// ── Antigravity ──
	["antigravity", "json-string-multi", "Antigravity ask_question: 인자 JSON 문자열, is_multi_select", "ask_question", JSON.stringify({ questions: [{ question: "어느 쪽으로 할까요?", options: ["가", "나"], is_multi_select: true }] })],
	["antigravity", "object-options-empty-label", "Antigravity ask_question: {label}, {text} 선택지를 읽고 빈 선택지는 버린다", "ask_question", JSON.stringify({ questions: [{ question: "무엇을 고를까요?", options: [{ label: "하나" }, { text: "둘" }, { label: "" }, "셋"] }] })],
	["antigravity", "placeholder-text", "Antigravity ask_question: 물음 글이 없으면 자리 글(선택지 있음 / 없음)", "ask_question", JSON.stringify({ questions: [{ options: ["예"] }, {}] })],
	["antigravity", "capital-question-key", "Antigravity ask_question: Question, text 키도 읽는다", "ask_question", JSON.stringify({ questions: [{ Question: "대문자 키 질문?" }, { text: "text 키 질문?" }] })],
	["antigravity", "not-json", "Antigravity ask_question: 인자가 JSON 이 아니면 그 글 전체가 질문 하나", "ask_question", "그냥 글로 온 질문입니다"],
	["antigravity", "not-a-question-tool", "Antigravity 의 view_file 은 질문 도구가 아님", "view_file", JSON.stringify({ path: "a.txt" })],
];

/** 모든 골든 사례를 {host, id, case} 로. expected 는 지금 구현이 만든다. */
export function buildCases() {
	return CASES.map(([host, id, name, tool, args]) => {
		const { questions, unrecognized } = questionsOf(host, tool, args);
		return { host, id, case: { name, input: { host, tool, args }, expected: { questions, unrecognized, lines: askQuestionLines(questions) } } };
	});
}

export const caseText = (c) => `${JSON.stringify(c, null, 2)}\n`;

function main() {
	for (const dir of readdirSync(GOLDEN_DIR, { withFileTypes: true }).filter((d) => d.isDirectory())) rmSync(join(GOLDEN_DIR, dir.name), { recursive: true });
	for (const { host, id, case: c } of buildCases()) {
		mkdirSync(join(GOLDEN_DIR, host), { recursive: true });
		writeFileSync(join(GOLDEN_DIR, host, `${id}.json`), caseText(c));
	}
	console.log(`questions golden: ${buildCases().length}개`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
	mkdirSync(GOLDEN_DIR, { recursive: true });
	main();
}
