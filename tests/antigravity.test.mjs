import assert from "node:assert/strict";
import test from "node:test";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import { DatabaseSync } from "node:sqlite";

// Antigravity 는 작업 폴더를 file URI 로 적는다. 시험 경로를 이 OS 의 절대 경로로 만들어 Windows 에서도 같은 규칙을 시험한다.
const P = (posix) => (process.platform === "win32" ? `C:${posix.replaceAll("/", "\\")}` : posix);
const uris = (...paths) => JSON.stringify(paths.map((p) => pathToFileURL(p).href));

// 라이브 시험은 질문 사건만 쓰므로 분류 API 는 부르지 않는다.
const { antigravityProvider } = await import("../app/antigravity.mjs");
const { localProviders } = await import("../app/catalog.mjs");

// ───────── 작은 protobuf 인코더 ─────────
const varint = (n) => {
	const out = [];
	do {
		let byte = n % 128;
		n = Math.floor(n / 128);
		if (n) byte |= 0x80;
		out.push(byte);
	} while (n);
	return Buffer.from(out);
};
const ld = (field, buf) => Buffer.concat([varint(field * 8 + 2), varint(buf.length), buf]);
const str = (field, s) => ld(field, Buffer.from(s, "utf8"));
const vi = (field, n) => Buffer.concat([varint(field * 8), varint(n)]);
const when = (iso) => {
	const ms = Date.parse(iso);
	return ld(5, ld(1, Buffer.concat([vi(1, Math.floor(ms / 1000)), vi(2, (ms % 1000) * 1e6)])));
};
const userStep = (text, iso) => Buffer.concat([ld(19, str(2, text)), when(iso)]);
const agentStep = ({ answer, fixed, thought, calls = [] }, iso) => Buffer.concat([
	ld(20, Buffer.concat([
		...(answer ? [str(1, answer)] : []),
		...(thought ? [str(3, thought)] : []),
		...calls.map((c) => ld(7, Buffer.concat([str(1, c.id), str(2, c.name), str(3, c.args)]))),
		...(fixed ? [str(8, fixed)] : []),
	])),
	when(iso),
]);
const resultStep = (body, iso) => Buffer.concat([ld(140, Buffer.concat([ld(1, Buffer.concat([str(1, "cmd"), str(2, "ls")])), ld(2, str(1, `Created At: 2026-01-01\n${body}`))])), when(iso)]);

const UUID = (n) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const T0 = "2026-03-01T01:00:00.000Z";

async function setup(t) {
	const home = await mkdtemp(join(tmpdir(), "docent-agy-test-"));
	const dbs = [];
	t.after(async () => { for (const db of dbs) try { db.close(); } catch {} await rm(home, { recursive: true, force: true }); });
	const roots = { ide: join(home, ".gemini/antigravity"), cli: join(home, ".gemini/antigravity-cli") };
	for (const root of Object.values(roots)) await mkdir(join(root, "conversations"), { recursive: true });
	const summaries = {};
	for (const [source, root] of Object.entries(roots)) {
		const db = new DatabaseSync(join(root, "conversation_summaries.db"));
		db.exec("CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT, preview TEXT, step_count INT, last_modified_time TEXT, workspace_uris TEXT, status TEXT, nesting_depth INT, parent_conversation_id TEXT, not_fully_idle INT, killed INT, last_user_input_time TEXT)");
		summaries[source] = db;
		dbs.push(db);
	}
	const addSummary = (source, id, o = {}) => summaries[source].prepare("INSERT INTO conversation_summaries VALUES (?,?,?,?,?,?,?,?,?,?,?,?)").run(
		id, o.title ?? "", o.preview ?? "", 1, o.time ?? "2026-03-01 01:02:03.123456+00:00", o.uris ?? "", "CASCADE_RUN_STATUS_IDLE", o.depth ?? 0, "", o.idle ?? 0, o.killed ?? 0, o.time ?? "");
	/** 대화 db 를 만든다. `wal` 이면 WAL 모드로 열린 채 돌려준다(쓰기가 -wal 에만 쌓이게). */
	const addConversation = (source, id, steps, { wal = false } = {}) => {
		const db = new DatabaseSync(join(roots[source], "conversations", `${id}.db`));
		if (wal) db.exec("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0");
		db.exec("CREATE TABLE steps (idx INT, step_type INT, status INT, step_payload BLOB)");
		dbs.push(db);
		const add = (type, payload, idx) => db.prepare("INSERT INTO steps VALUES (?,?,?,?)").run(idx, type, 3, payload);
		steps.forEach(([type, payload], idx) => add(type, payload, idx));
		return { add: (type, payload) => add(type, payload, db.prepare("SELECT COUNT(*) AS n FROM steps").get().n), db };
	};
	const provider = (extra = {}) => antigravityProvider({ home, placeOf: async () => null, ...extra });
	return { home, addSummary, addConversation, provider };
}

const sample = (n = 1) => [
	[101, Buffer.from([1, 2, 3])],
	[14, userStep("이 저장소를 고쳐 줘\n두 번째 줄", T0)],
	[15, agentStep({ answer: "초안 답", fixed: "고친 답. 두 번째 문장.", thought: "비밀 생각" }, "2026-03-01T01:00:05.000Z")],
	[15, agentStep({ calls: [{ id: `c${n}`, name: "run_command", args: JSON.stringify({ cmd: "ls -la" }) }] }, "2026-03-01T01:00:06.000Z")],
	[132, resultStep("file-a\nfile-b", "2026-03-01T01:00:07.000Z")],
	[15, agentStep({ calls: [{ id: "q1", name: "ask_question", args: JSON.stringify({ questions: [{ question: "어느 쪽으로 할까요?", options: ["가", "나"], is_multi_select: false }] }) }] }, "2026-03-01T01:00:08.000Z")],
	[15, Buffer.from([0xff, 0xff, 0xff])], // 깨진 단계
	[15, agentStep({ answer: "마지막 답입니다." }, "2026-03-01T01:00:09.000Z")],
];

test("list normalizes both sources: time, title, cwd, sizes, worker depth", async (t) => {
	const { addSummary, addConversation, provider } = await setup(t);
	addSummary("ide", UUID(1), { title: "  제목   하나 ", uris: uris(P("/work/my repo")), time: "2026-03-01 01:02:03.123456+00:00" });
	addSummary("cli", UUID(2), { title: "", preview: "\n 미리보기 첫 줄 \n둘째", uris: "" });
	addSummary("cli", UUID(3), { title: "", preview: "", uris: "not json" });
	addSummary("cli", UUID(4), { title: "x".repeat(200), uris: JSON.stringify(["http://nope"]), depth: 1 });
	addConversation("ide", UUID(1), sample());
	const list = await provider().list();
	const byId = Object.fromEntries(list.map((s) => [s.id, s]));
	assert.deepEqual(Object.keys(byId).sort(), [`antigravity:cli/${UUID(2)}`, `antigravity:cli/${UUID(3)}`, `antigravity:cli/${UUID(4)}`, `antigravity:ide/${UUID(1)}`]);
	const ide = byId[`antigravity:ide/${UUID(1)}`];
	assert.equal(ide.title, "제목 하나");
	assert.equal(ide.cwd, P("/work/my repo"));
	assert.equal(ide.project, "my repo");
	assert.equal(ide.updated, "2026-03-01T01:02:03.123Z");
	assert.equal(ide.provider, "antigravity");
	assert.ok(ide.bytes > 0);
	assert.deepEqual([ide.host, ide.started, ide.first], [null, null, null]);
	assert.equal(byId[`antigravity:cli/${UUID(2)}`].title, "미리보기 첫 줄");
	assert.equal(byId[`antigravity:cli/${UUID(2)}`].cwd, null);
	// 본문 db 가 없으면 크기를 보내지 않는다(홈 폴더 대화가 짧은 시험으로 숨지 않게).
	assert.equal(byId[`antigravity:cli/${UUID(2)}`].bytes, undefined);
	assert.equal(byId[`antigravity:cli/${UUID(3)}`].title, "Antigravity 대화");
	assert.equal(byId[`antigravity:cli/${UUID(3)}`].cwd, null);
	assert.equal(byId[`antigravity:cli/${UUID(4)}`].title.length, 80);
	assert.equal(byId[`antigravity:cli/${UUID(4)}`].cwd, null);
	assert.equal(byId[`antigravity:cli/${UUID(4)}`].auto, "worker");
	assert.equal(ide.auto, undefined);
});

test("open follows herdr, not_fully_idle and killed; an idle waiting window is not marked ended", async (t) => {
	const { addSummary, provider } = await setup(t);
	addSummary("ide", UUID(1), { title: "창에 열림" });
	addSummary("ide", UUID(2), { title: "실행 중", idle: 1 });
	addSummary("ide", UUID(3), { title: "끝남", killed: 1 });
	addSummary("ide", UUID(4), { title: "대기" });
	const entry = { workspace: "w1", label: "작업", number: 1, pane: "w1:p1" };
	const herdr = { sessions: async () => new Map([[`id:${UUID(1)}`, entry], [`id:${UUID(3)}`, entry]]) };
	const byTitle = Object.fromEntries((await provider({ herdr }).list()).map((s) => [s.title, s]));
	assert.deepEqual([byTitle["창에 열림"].open, byTitle["창에 열림"].herdr], [true, entry]);
	assert.equal(byTitle["실행 중"].open, true);
	assert.equal(byTitle["끝남"].open, true, "Herdr 창에 있으면 killed 보다 우선해 열림");
	assert.equal("open" in byTitle["대기"], false);
	const noHerdr = Object.fromEntries((await provider().list()).map((s) => [s.title, s]));
	assert.equal(noHerdr["끝남"].open, false);
	assert.equal("herdr" in noHerdr["끝남"], false);
});

test("a small old conversation in a probe folder is a probe, a herdr window keeps it human", async (t) => {
	const { addSummary, addConversation, provider } = await setup(t);
	addSummary("ide", UUID(1), { title: "시험", uris: uris(P("/scratch-zone/a")), time: "2020-01-01 00:00:00.000000+00:00" });
	addSummary("ide", UUID(2), { title: "열린 시험", uris: uris(P("/scratch-zone/b")), time: "2020-01-01 00:00:00.000000+00:00" });
	addConversation("ide", UUID(1), sample());
	const rules = [{ path: `${P("/scratch-zone")}/**`, auto: "probe" }];
	const herdr = { sessions: async () => new Map([[`id:${UUID(2)}`, { workspace: "w", label: "l", number: 1, pane: "w:p1" }]]) };
	const byTitle = Object.fromEntries((await provider({ rules, herdr }).list()).map((s) => [s.title, s]));
	assert.equal(byTitle["시험"].auto, "probe");
	assert.equal(byTitle["열린 시험"].auto, undefined);
});

test("describe adds started, first user text and the last answer sentence; auto sessions skip recent; a missing cwd is closed", async (t) => {
	const { home, addSummary, addConversation, provider } = await setup(t);
	const alive = join(home, "work");
	await mkdir(alive);
	addSummary("ide", UUID(1), { title: "사람", uris: uris(alive) });
	addSummary("ide", UUID(2), { title: "워커", depth: 1, uris: uris(P("/no/such/dir/anywhere")) });
	addConversation("ide", UUID(1), sample());
	addConversation("ide", UUID(2), sample(2));
	const p = provider({ placeOf: async () => ({ repo: "repo", gitdir: null }), rules: [{ path: `${home}/**`, auto: null }] });
	const [human, worker] = await p.describe(await p.list());
	assert.equal(human.started, T0);
	assert.equal(human.first, "이 저장소를 고쳐 줘 두 번째 줄");
	assert.equal(human.recent, "마지막 답입니다.");
	assert.equal(human.repo, "repo");
	assert.equal(human.closed, undefined);
	assert.equal(worker.recent, undefined);
	assert.equal(worker.closed, true);
});

test("transcript: user, preferred fixed answer, no thoughts, tool call and short result, ask_question, broken step skipped", async (t) => {
	const { addSummary, addConversation, provider } = await setup(t);
	addSummary("cli", UUID(1), { title: "전사 시험", uris: uris(P("/work/x")) });
	addConversation("cli", UUID(1), sample());
	const md = await provider().transcript(`antigravity:cli/${UUID(1)}`);
	assert.match(md, /^# 전사 시험\n/);
	assert.ok(md.includes(`- 원본: Antigravity\n- 작업 폴더: ${P("/work/x")}\n- 시작: 2026-03-01T01:00:00.000Z\n`));
	assert.match(md, /## user\n[\s\S]*이 저장소를 고쳐 줘\n두 번째 줄/);
	assert.ok(md.includes("고친 답. 두 번째 문장."));
	assert.ok(!md.includes("초안 답"));
	assert.ok(!md.includes("비밀 생각"));
	assert.ok(md.includes("→ run_command(ls -la)"));
	assert.ok(md.includes("⇒ file-a\n  file-b"));
	assert.ok(!md.includes("Created At"));
	assert.match(md, /→ ask_question\(\)\n  질문: 어느 쪽으로 할까요\?\n    - 가\n    - 나/);
	assert.ok(md.includes("마지막 답입니다."), "깨진 단계 뒤의 단계도 읽는다");
	assert.ok(md.includes("<!-- docent-source"));
	assert.equal(await provider().transcript(`antigravity:cli/${UUID(1)}`), md);
});

test("transcript without a conversation db is 422, a malformed id is 400", async (t) => {
	const { home, addSummary, provider } = await setup(t);
	addSummary("ide", UUID(1), { title: "본문 없음" });
	await writeFile(join(home, ".gemini/antigravity/conversations", `${UUID(1)}.pb`), "old");
	const p = provider();
	await assert.rejects(p.transcript(`antigravity:ide/${UUID(1)}`), (e) => e.status === 422 && /본문 파일이 없어/.test(e.message));
	for (const bad of ["antigravity:web/abcdefgh", "antigravity:ide/../../etc/passwd", "antigravity:ide/short", "claude:ide/abcdefgh"]) {
		assert.throws(() => p.check(bad), (e) => e.status === 400, bad);
	}
	assert.doesNotThrow(() => p.check(`antigravity:ide/${UUID(1)}`));
	assert.equal(p.idOf("/any/path"), null);
	assert.equal(p.owns(`antigravity:cli/${UUID(1)}`), true);
	assert.equal(p.owns("claude:x"), false);
});

async function waitUntil(predicate) {
	const deadline = Date.now() + 6000;
	while (!predicate()) {
		if (Date.now() >= deadline) throw new Error("Timed out waiting for events");
		await delay(20);
	}
}

test("watch sends only the new question, including a write that lands only in the -wal file", async (t) => {
	const { addSummary, addConversation, provider } = await setup(t);
	addSummary("ide", UUID(1), { title: "라이브" });
	const conv = addConversation("ide", UUID(1), sample(), { wal: true });
	const sent = [];
	const stop = provider().watch(`antigravity:ide/${UUID(1)}`, (ev) => sent.push(ev));
	t.after(stop);
	await waitUntil(() => sent.some((e) => e.kind === "hello"));
	// 테스트 환경에는 Jev 키가 없어 마지막 답이 결과 카드로 함께 재생된다 (ADR 0087).
	const replayed = sent.filter((e) => e.past);
	assert.deepEqual(replayed.map((e) => [e.kind, e.sub, e.text]), [["question", "question", "어느 쪽으로 할까요?"], ["assistant", "result", "마지막 답입니다."]]);
	assert.deepEqual(replayed[0].options, [{ label: "가", description: "" }, { label: "나", description: "" }]);
	const before = sent.length;
	conv.add(14, userStep("새 사용자 글", "2026-03-01T01:01:00.000Z"));
	conv.add(15, agentStep({ calls: [{ id: "q2", name: "ask_question", args: JSON.stringify({ questions: [{ question: "새 질문?", options: ["예"] }] }) }] }, "2026-03-01T01:01:05.000Z"));
	await waitUntil(() => sent.some((e) => e.text === "새 질문?"));
	await delay(1200);
	const fresh = sent.slice(before).filter((e) => e.kind !== "warn");
	assert.deepEqual(fresh.map((e) => [e.kind, e.text, Boolean(e.past)]), [["question", "새 질문?", false]]);
});

test("the provider is built from localProviders sources and shares its rules and placeOf", async (t) => {
	const { home, addSummary, addConversation } = await setup(t);
	addSummary("ide", UUID(1), { title: "연결", uris: uris(P("/scratch-zone/x")), time: "2020-01-01 00:00:00.000000+00:00" });
	addConversation("ide", UUID(1), sample());
	const seen = [];
	const providers = localProviders([], {
		home,
		sessionRules: [{ path: `${P("/scratch-zone")}/**`, auto: "probe" }],
		sources: [(input) => { seen.push(Object.keys(input).sort()); return antigravityProvider(input); }, () => null],
	});
	assert.deepEqual(providers.map((p) => p.id), ["antigravity"]);
	assert.deepEqual(seen, [["herdr", "home", "placeOf", "rules"]]);
	assert.equal((await providers[0].list())[0].auto, "probe");
});
