import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { GOLDEN_DIR, buildCases, caseText } from "../scripts/golden/questions.mjs";
import { askQuestionLines, isQuestionTool, questionEvent, questionsOf, resetQuestionGapWarnings, warnQuestionGap } from "../scripts/event-text.mjs";
import { piAdapter } from "../scripts/transcript-pi.mjs";

const HOSTS = ["omp", "pi", "claude", "codex", "gemini", "antigravity"];

const files = [];
for (const host of readdirSync(GOLDEN_DIR)) for (const file of readdirSync(join(GOLDEN_DIR, host)).filter((f) => f.endsWith(".json"))) files.push({ host, file });

test("질문 골든: 모든 호스트 디렉터리가 있고 호스트마다 질문 도구 사례가 있다", () => {
	assert.deepEqual(readdirSync(GOLDEN_DIR).sort(), [...HOSTS].sort());
	for (const host of HOSTS) {
		const cases = files.filter((f) => f.host === host).map((f) => JSON.parse(readFileSync(join(GOLDEN_DIR, f.host, f.file), "utf8")));
		assert.ok(cases.some((c) => isQuestionTool(host, c.input.tool) && c.expected.questions.length), `${host}: 읽히는 사례가 없어요`);
		assert.ok(cases.some((c) => !isQuestionTool(host, c.input.tool)), `${host}: 질문 도구가 아닌 이름 사례가 없어요`);
	}
});

for (const { host, file } of files) {
	const c = JSON.parse(readFileSync(join(GOLDEN_DIR, host, file), "utf8"));
	test(`질문 골든 ${host}/${file}: ${c.name}`, () => {
		assert.equal(c.input.host, host);
		const result = questionsOf(c.input.host, c.input.tool, c.input.args);
		assert.deepEqual({ questions: result.questions, unrecognized: result.unrecognized, lines: askQuestionLines(result.questions) }, c.expected);
		// 질문 도구가 아니면 비었어도 경고 대상이 아니다.
		if (!isQuestionTool(host, c.input.tool)) assert.deepEqual(result, { questions: [], unrecognized: false });
	});
}

test("질문 골든 파일은 생성기(scripts/golden/questions.mjs) 출력과 같다", () => {
	const expected = buildCases().map(({ host, id, case: c }) => `${host}/${id}.json`).sort();
	assert.deepEqual(files.map((f) => `${f.host}/${f.file}`).sort(), expected);
	for (const { host, id, case: c } of buildCases()) assert.equal(readFileSync(join(GOLDEN_DIR, host, `${id}.json`), "utf8"), caseText(c), `${host}/${id}.json 이 생성기와 달라요. node scripts/golden/questions.mjs`);
});

test("omp HTML 폼 골든이 옛 transcript-omp 시험의 단언을 덮는다(질문 일곱 개, 추천, 여러 개 선택)", () => {
	const read = (id) => JSON.parse(readFileSync(join(GOLDEN_DIR, "omp", `${id}.json`), "utf8")).expected;
	const asked = ["html-form-mixed", "html-booldeck", "html-paragraph-only"].flatMap((id) => read(id).questions.map((q) => [q.question, q.options.map((o) => o.label)]));
	assert.deepEqual(asked, [
		["세션 저장소", ["SQLite: 파일 하나", "Redis: 여러 대가 같이 씀"]],
		["어느 화면을 고칠까요?", ["웹", "텔레그램"]],
		["보관 일수", []],
		["모델", ["작은 모델", "큰 모델"]],
		["목록 N+1 질의", ["고치기", "두기"]],
		["배지 늦게 바뀜", ["고치기", "두기"]],
		["계속할까요?", []],
	]);
	const lines = read("html-form-mixed").lines.join("\n");
	assert.match(lines, /질문: 세션 저장소\n {4}- SQLite: 파일 하나\n {4}- Redis: 여러 대가 같이 씀 \(추천\)/);
	assert.match(lines, /질문: 어느 화면을 고칠까요\? \(여러 개 선택\)\n {4}- 웹\n {4}- 텔레그램 \(추천\)/);
	assert.match(lines, /질문: 모델\n {4}- 작은 모델\n {4}- 큰 모델 \(추천\)/);
});

test("질문 도구 경고는 (호스트, 도구) 마다 한 번만, 모양을 못 읽었거나 비었을 때 쓴다", () => {
	resetQuestionGapWarnings();
	const logs = [];
	const log = (line) => logs.push(line);
	const empty = questionsOf("omp", "ask", {});
	assert.equal(empty.unrecognized, true);
	assert.equal(warnQuestionGap("omp", "ask", empty, log), true);
	assert.equal(warnQuestionGap("omp", "ask", empty, log), false);
	assert.equal(warnQuestionGap("claude", "AskUserQuestion", questionsOf("claude", "AskUserQuestion", { questions: [] }), log), true);
	resetQuestionGapWarnings();
	const fallback = questionsOf("omp", "ask", { prompt: "무엇을?" });
	assert.equal(fallback.unrecognized, true);
	assert.equal(fallback.questions.length, 1);
	assert.equal(warnQuestionGap("omp", "ask", fallback, log), true);
	assert.equal(warnQuestionGap("omp", "ask", fallback, log), false);
	assert.equal(warnQuestionGap("omp", "read", questionsOf("omp", "read", {}), log), false);
	assert.equal(logs.length, 3);
	assert.match(logs[0], /omp.*ask/);
	resetQuestionGapWarnings();
});

test("questionEvent 는 질문 하나를 사건 카드로, 추가 필드를 뒤에 붙인다", () => {
	const { questions } = questionsOf("claude", "AskUserQuestion", { questions: [{ question: "계속할까요?", options: [{ label: "예", description: "바로" }, { label: "아니오" }] }] });
	assert.deepEqual(questionEvent(questions[0], { ts: "t" }), { kind: "question", text: "계속할까요?", options: [{ label: "예", description: "바로" }, { label: "아니오", description: "" }], ts: "t" });
	assert.deepEqual(Object.keys(questionEvent(questions[0], { ts: "t" })), ["kind", "text", "options", "ts"]);
});

test("알 수 없는 호스트 이름은 질문 도구가 아니다", () => {
	for (const host of ["toString", "constructor", "__proto__", "nope"]) assert.deepEqual(questionsOf(host, "ask", { questions: [{ question: "?" }] }), { questions: [], unrecognized: false });
});

test("pi 어댑터는 호스트 이름 pi 로 대체 질문 카드와 한 번 경고를 이어 준다", () => {
	resetQuestionGapWarnings();
	const logs = [];
	const orig = console.error;
	console.error = (...args) => logs.push(args.join(" "));
	try {
		const entries = [
			{ type: "session", id: "p-1", cwd: "/work/p", timestamp: "2026-12-03T00:00:00Z" },
			{ type: "message", id: "u", timestamp: "2026-12-03T00:00:01Z", message: { role: "user", content: [{ type: "text", text: "물어봐 줘" }] } },
			{ type: "message", id: "a", timestamp: "2026-12-03T00:00:02Z", message: { role: "assistant", content: [
				{ type: "toolCall", id: "a1", name: "ask", arguments: { prompt: "다음 단계?" } },
				{ type: "toolCall", id: "a2", name: "ask", arguments: { prompt: "또 다른 모양?" } },
			] } },
		].map((e) => JSON.stringify(e)).join("\n");
		const qs = piAdapter.events(entries).filter((e) => e.kind === "question");
		assert.deepEqual(qs, [
			{ kind: "question", text: '{"prompt":"다음 단계?"}', options: [], ts: "2026-12-03T00:00:02Z" },
			{ kind: "question", text: '{"prompt":"또 다른 모양?"}', options: [], ts: "2026-12-03T00:00:02Z" },
		]);
		assert.match(piAdapter.transcript(entries), /→ ask\(다음 단계\?\)\n {2}질문: \{"prompt":"다음 단계\?"\}/);
		assert.equal(logs.length, 1);
		assert.match(logs[0], /pi.*ask/);
	} finally {
		console.error = orig;
		resetQuestionGapWarnings();
	}
});
