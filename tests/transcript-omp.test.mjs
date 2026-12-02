import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { ompAdapter } from "../scripts/transcript-omp.mjs";
import { sessionFixture } from "./session-fixture.mjs";

const fixture = [
	{ type: "session", id: "omp-1", cwd: "/work/omp", timestamp: "2026-09-25T00:00:00Z" },
	{ type: "title", title: "저장 위치 정하기" },
	{ type: "message", id: "u", timestamp: "2026-09-25T00:00:01Z", message: { role: "user", content: [{ type: "text", text: "결과를 어디에 둘까?" }] } },
	{
		type: "message", id: "a", timestamp: "2026-09-25T00:00:02Z", message: {
			role: "assistant",
			content: [
				{ type: "text", text: "먼저 물어볼게요." },
				{ type: "toolCall", id: "ask-1", name: "ask", arguments: { questions: [{ question: "어디에 저장할까요?", options: [{ label: "docs", description: "문서 폴더" }, { label: "루트" }] }] } },
			],
		},
	},
	{ type: "message", id: "r", timestamp: "2026-09-25T00:00:03Z", message: { role: "toolResult", toolCallId: "ask-1", toolName: "read", isError: true, content: "ENOENT: no such file" } },
	{ type: "custom", customType: "session_exit", timestamp: "2026-09-25T00:00:04Z" },
];

test("omp session file through the adapter: whole file and a cut mid-line", async (t) => {
	const file = await sessionFixture(t, ompAdapter, "--work-omp--/omp-1.jsonl", fixture);
	assert.deepEqual(file.meta, { title: "저장 위치 정하기", cwd: "/work/omp", started: "2026-09-25T00:00:00Z", first: "결과를 어디에 둘까?" });
	assert.ok(file.transcript.startsWith(`# 저장 위치 정하기\n\n- 원본: ${file.path}\n- 작업 폴더: /work/omp\n- 시작: 2026-09-25T00:00:00Z\n`));
	assert.match(file.transcript, /→ ask\(/);
	assert.deepEqual(file.events.map((e) => e.kind), ["user", "assistant", "question", "error", "done"]);
	assert.deepEqual(file.events[2].options, [{ label: "docs", description: "문서 폴더" }, { label: "루트", description: "" }]);
	// 답 줄 가운데서 자르면 꼬리는 도구 오류부터. 머리에는 아직 사용자 발화만 있다.
	const cut = await file.cutAt(3);
	assert.deepEqual(cut.events, file.events.slice(3));
	assert.deepEqual(cut.meta, file.meta);
	// 발화·답이 아직 없는 세션(title/session 엔트리만)은 목록에서 숨긴다.
	assert.equal((await file.cutAt(1)).meta, null);
	// 첫 사용자 발화가 반쪽 줄로 잘려 읽히지 않으면 아직 대화 엔트리가 없는 것과 같다.
	assert.equal((await file.cutAt(2)).meta, null);
});

const ompSession = (messages, title = "") => [
	{ type: "session", id: "t-1", cwd: "/work/t", timestamp: "2026-11-29T00:00:00Z" },
	{ type: "title", title },
	...messages.map((text, i) => ({ type: "message", id: `u${i}`, timestamp: "2026-11-29T00:00:01Z", message: { role: "user", content: [{ type: "text", text }] } })),
];

const titleFor = async (t, text, entryTitle = "") => {
	const file = await sessionFixture(t, ompAdapter, "--work-t--/t-1.jsonl", ompSession([text], entryTitle));
	assert.ok(file.transcript.startsWith(`# ${file.meta.title}\n`));
	return file.meta.title;
};

test("omp 빈 title 은 첫 사용자 발화의 본문 줄에서 뽑는다(Orca 머리글 건너뜀)", async (t) => {
	// 핸드오프: 구분선 다음 Subject 값
	assert.equal(await titleFor(t, "──── From: ORCA_SESSION_ID:abc (handoff) ────\nSubject: 역할 확장 검토\n\n본문 첫 줄"), "역할 확장 검토");
	// 알림 한 줄 + <<< >>> 인용 블록 뒤의 진짜 지시
	const notice = [
		"[Orca: recent chats, last 48 h]",
		"<<<",
		"[Orca: nested line]",
		"chat-1 | 이건 인용된 자료",
		">>>",
		"[Orca event: PR opened]",
		"[Payload: {\"a\":1}]",
		"모니터 출력이 비면 한 줄로 알리고 조치하지 마라",
		"둘째 줄",
	].join("\n");
	assert.equal(await titleFor(t, notice), "모니터 출력이 비면 한 줄로 알리고 조치하지 마라");
	// 워커 머리글: === TASK === 뒤, # 제목 줄은 건너뛰고 첫 내용 줄
	const worker = [
		"You are working inside Orca, a multi-agent IDE.",
		"```",
		"orca --help",
		"```",
		"=== CLI COMMANDS ===",
		"---",
		"=== TASK ===",
		"# 목표",
		"PR 사후 검토. 읽기 전용.",
	].join("\n");
	assert.equal(await titleFor(t, worker), "PR 사후 검토. 읽기 전용.");
	// 내용 줄이 없으면 제목 줄이 대신 쓰인다
	assert.equal(await titleFor(t, "=== TASK ===\n## 목표만 있음"), "목표만 있음");
	// 진짜 title 엔트리가 있으면 그대로
	assert.equal(await titleFor(t, "Subject: 무시됨", "정한 제목"), "정한 제목");
	// 대괄호 줄이 하네스 모양이 아니면 사용자 말로 보고 제목을 삼는다
	assert.equal(await titleFor(t, "[이거 뭐예요?]"), "[이거 뭐예요?]");
});

test("omp 대화 엔트리가 하나도 없는 세션은 목록에서 숨긴다", async (t) => {
	const file = await sessionFixture(t, ompAdapter, "--work-t--/t-1.jsonl", [
		{ type: "session", id: "t-1", cwd: "/work/t", timestamp: "2026-11-29T00:00:00Z" },
		{ type: "title", title: "" },
		{ type: "model_change", model: "x" },
	]);
	assert.equal(file.meta, null);
});

test("머리가 잘린 파일은 대화 엔트리가 없어 보여도 숨기지 않는다", async (t) => {
	const file = await sessionFixture(t, ompAdapter, "--work-t--/t-1.jsonl", [
		{ type: "session", id: "t-1", cwd: "/work/t", timestamp: "2026-11-29T00:00:00Z" },
		{ type: "title", title: "" },
	]);
	const text = await readFile(file.path, "utf8");
	// 뒤에 발화가 이어질 수 있으므로 제목 없음으로 목록에 남긴다.
	const again = await ompAdapter.meta(text, file.path, { headFull: true });
	assert.deepEqual(again, { title: "(제목 없음)", cwd: "/work/t", started: "2026-11-29T00:00:00Z", first: null });
});

test("omp 19 의 HTML 폼 ask 도 질문 카드와 전사 질문 줄이 된다", async (t) => {
	const html = `<form>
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
	const deck = `<form><p>고칠 것을 골라 주세요</p><booldeck yes="고치기" no="두기"><card name="n1"><pre class="mermaid">flowchart LR
  a --> b</pre><p>목록 N+1 질의</p></card><card name="n2"><p>배지 늦게 바뀜</p></card></booldeck></form>`;
	const file = await sessionFixture(t, ompAdapter, "--work-h--/h-1.jsonl", [
		{ type: "session", id: "h-1", cwd: "/work/h", timestamp: "2026-12-02T00:00:00Z" },
		{ type: "message", id: "u", timestamp: "2026-12-02T00:00:01Z", message: { role: "user", content: [{ type: "text", text: "정해 줘" }] } },
		{ type: "message", id: "a", timestamp: "2026-12-02T00:00:02Z", message: { role: "assistant", content: [
			{ type: "toolCall", id: "ask-1", name: "ask", arguments: { i: "저장소 묻기", html } },
			{ type: "toolCall", id: "ask-2", name: "ask", arguments: { i: "고칠 것 묻기", html: deck } },
			{ type: "toolCall", id: "ask-3", name: "ask", arguments: { i: "그냥 묻기", html: "<form><p>계속할까요?</p></form>" } },
		] } },
	]);
	const questions = file.events.filter((e) => e.kind === "question").map((e) => [e.text, e.options.map((o) => o.label)]);
	assert.deepEqual(questions, [
		["세션 저장소", ["SQLite: 파일 하나", "Redis: 여러 대가 같이 씀"]],
		["어느 화면을 고칠까요?", ["웹", "텔레그램"]],
		["보관 일수", []],
		["모델", ["작은 모델", "큰 모델"]],
		["목록 N+1 질의", ["고치기", "두기"]],
		["배지 늦게 바뀜", ["고치기", "두기"]],
		["계속할까요?", []],
	]);
	assert.match(file.transcript, /→ ask\(저장소 묻기\)\n {2}질문: 세션 저장소\n {4}- SQLite: 파일 하나\n {4}- Redis: 여러 대가 같이 씀 \(추천\)/);
	assert.match(file.transcript, /질문: 어느 화면을 고칠까요\? \(여러 개 선택\)\n {4}- 웹\n {4}- 텔레그램 \(추천\)/);
	assert.match(file.transcript, /질문: 모델\n {4}- 작은 모델\n {4}- 큰 모델 \(추천\)/);
});
