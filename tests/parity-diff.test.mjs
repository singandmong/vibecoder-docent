// scripts/parity-diff.mjs 의 파일 방식·HTTP 방식 동등성 검사를 CLI 바깥에서 시험한다 (계획 §5.7).
import assert from "node:assert/strict";
import { execFile, execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { chmod, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { prepareEvidence } from "../app/evidence.mjs";
import { claudeAdapter } from "../scripts/transcript-claude.mjs";
import { fixture } from "./omp-fixture.mjs";

const DatabaseSync = await import("node:sqlite").then((m) => m.DatabaseSync, () => null);
const ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const PARITY = join(ROOT, "scripts/parity-diff.mjs");
const DOCENT_NODE = join(ROOT, "scripts/docent-node.mjs");

const SECRET_BODY = "SECRET_TRANSCRIPT_BODY_DO_NOT_LEAK_9481";
const SECRET_CWD = "secret-workspace-dir-7731";
const AGY_UUID = "00000000-0000-4000-8000-000000000001";

const jsonl = (entries) => entries.map((e) => `${JSON.stringify(e)}\n`).join("");

function runParity(args, env = {}) {
	return new Promise((resolve) => {
		execFile(process.execPath, [PARITY, ...args], {
			cwd: ROOT,
			env: { ...process.env, DOCENT_NO_KEYRING: "1", ...env },
			timeout: 30_000,
		}, (error, stdout, stderr) => {
			resolve({ code: error ? (typeof error.code === "number" ? error.code : 1) : 0, stdout, stderr });
		});
	});
}

// ───────── 작은 Antigravity protobuf 인코더 (합성 DB 용) ─────────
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
const agentStep = (text, iso) => Buffer.concat([ld(20, str(1, text)), when(iso)]);

/** 모든 호스트(omp, pi, claude+subagent, codex, gemini, 선택적 antigravity)의 합성 세션 HOME 을 만든다. */
async function createSyntheticHome(t, { withEvidence = false } = {}) {
	const home = await mkdtemp(join(tmpdir(), "docent-parity-test-"));
	t.after(() => rm(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 }));
	const fakeCwd = process.platform === "win32" ? `C:\\work\\${SECRET_CWD}` : `/work/${SECRET_CWD}`;

	const write = async (rel, content) => {
		const target = join(home, rel);
		await mkdir(dirname(target), { recursive: true });
		await writeFile(target, content);
		return target;
	};

	const ompFile = await write(".omp/agent/sessions/proj/s1.jsonl", jsonl([
		{ type: "session", id: "s1", cwd: fakeCwd, timestamp: "2026-01-01T00:00:00.000Z" },
		{ type: "message", id: "u1", timestamp: "2026-01-01T00:00:01.000Z", message: { role: "user", content: [{ type: "text", text: `omp 질문 ${SECRET_BODY}` }] } },
		{ type: "message", id: "a1", timestamp: "2026-01-01T00:00:02.000Z", message: { role: "assistant", content: [{ type: "text", text: "omp 답변입니다." }] } },
	]));

	await write(".pi/agent/sessions/proj/s2.jsonl", jsonl([
		{ type: "session", id: "s2", cwd: fakeCwd, timestamp: "2026-01-01T00:01:00.000Z" },
		{ type: "session_info", name: "pi 세션" },
		{ type: "model_change", provider: "demo", modelId: "m1" },
		{ type: "message", id: "u1", timestamp: "2026-01-01T00:01:01.000Z", message: { role: "user", content: [{ type: "text", text: `pi 질문 ${SECRET_BODY}` }] } },
		{ type: "message", id: "a1", timestamp: "2026-01-01T00:01:02.000Z", message: { role: "assistant", content: [{ type: "text", text: "pi 답변입니다." }] } },
	]));

	const claudeText = jsonl([
		{ type: "user", uuid: "cu1", cwd: fakeCwd, timestamp: "2026-01-01T00:02:00.000Z", message: { role: "user", content: `claude 질문 ${SECRET_BODY}` } },
		{ type: "assistant", uuid: "ca1", timestamp: "2026-01-01T00:02:01.000Z", message: { role: "assistant", content: [{ type: "text", text: "claude 답변입니다." }, { type: "tool_use", id: "t1", name: "Agent", input: { description: "조사" } }] } },
	]);
	const claudeFile = await write(".claude/projects/proj/s3.jsonl", claudeText);
	await write(".claude/projects/proj/s3/subagents/agent-child.jsonl", jsonl([
		{ type: "assistant", uuid: "sub1", timestamp: "2026-01-01T00:02:02.000Z", message: { role: "assistant", content: [{ type: "text", text: `서브에이전트 ${SECRET_BODY}` }] } },
	]));
	await write(".claude/projects/proj/s3/subagents/agent-child.meta.json", JSON.stringify({ toolUseId: "t1", agentType: "scout" }));

	await write(".codex/sessions/2026/01/02/rollout-s4.jsonl", jsonl([
		{ type: "session_meta", timestamp: "2026-01-02T00:00:00.000Z", payload: { id: "s4", cwd: fakeCwd, timestamp: "2026-01-02T00:00:00.000Z" } },
		{ type: "response_item", timestamp: "2026-01-02T00:00:01.000Z", payload: { type: "message", role: "user", content: [{ type: "input_text", text: `codex 질문 ${SECRET_BODY}` }] } },
		{ type: "response_item", timestamp: "2026-01-02T00:00:02.000Z", payload: { type: "message", role: "assistant", content: [{ type: "output_text", text: "codex 답변입니다." }] } },
	]));

	await write(".gemini/tmp/proj/.project_root", fakeCwd);
	await write(".gemini/tmp/proj/chats/session-2026-01-02-s5.jsonl", jsonl([
		{ sessionId: "s5", projectHash: "abc123", startTime: "2026-01-02T00:05:00.000Z", lastUpdated: "2026-01-02T00:05:05.000Z" },
		{ id: "gu1", timestamp: "2026-01-02T00:05:01.000Z", type: "user", content: `gemini 질문 ${SECRET_BODY}` },
		{ id: "ga1", timestamp: "2026-01-02T00:05:02.000Z", type: "gemini", content: "gemini 답변입니다." },
	]));

	let agyDb = null;
	if (DatabaseSync) {
		const agyRoot = join(home, ".gemini/antigravity");
		await mkdir(join(agyRoot, "conversations"), { recursive: true });
		const sum = new DatabaseSync(join(agyRoot, "conversation_summaries.db"));
		sum.exec("CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT, preview TEXT, step_count INT, last_modified_time TEXT, workspace_uris TEXT, status TEXT, nesting_depth INT, parent_conversation_id TEXT, not_fully_idle INT, killed INT, last_user_input_time TEXT)");
		sum.prepare("INSERT INTO conversation_summaries VALUES (?,?,?,?,?,?,?,?,?,?,?,?)").run(
			AGY_UUID, "합성 대화", "", 2, "2026-01-02 00:06:00.000000+00:00", JSON.stringify([pathToFileURL(fakeCwd).href]), "CASCADE_RUN_STATUS_IDLE", 0, "", 0, 0, "2026-01-02 00:06:00.000000+00:00",
		);
		sum.close();
		agyDb = join(agyRoot, "conversations", `${AGY_UUID}.db`);
		const db = new DatabaseSync(agyDb);
		db.exec("CREATE TABLE steps (idx INT, step_type INT, status INT, step_payload BLOB)");
		db.prepare("INSERT INTO steps VALUES (?,?,?,?)").run(0, 14, 3, userStep(`agy 질문 ${SECRET_BODY}`, "2026-01-02T00:06:00.000Z"));
		db.prepare("INSERT INTO steps VALUES (?,?,?,?)").run(1, 15, 3, agentStep("agy 답변입니다.", "2026-01-02T00:06:01.000Z"));
		db.close();
	}

	let validRef = null;
	let staleRef = null;
	if (withEvidence) {
		const claudeSid = "claude:proj/s3.jsonl";
		const md = await claudeAdapter.transcript(claudeText, claudeFile);
		const prepared = prepareEvidence(md, claudeSid);
		const firstSource = [...prepared.sources.values()][0];
		assert.ok(firstSource);
		validRef = firstSource.id;
		staleRef = `s_${"f".repeat(40)}`;
		await write(".docent/learning.json", JSON.stringify({
			version: 1,
			profiles: [{ id: "default", name: "기본", defaultDifficulty: "NORMAL", domainDifficulties: {}, model: null, modelScope: null, autoExplain: false }],
			items: [],
			records: [{
				id: "rec-1",
				recordId: "rec-1",
				ts: "2026-01-02T01:00:00.000Z",
				profileId: "default",
				sessionId: claudeSid,
				question: `질문 ${SECRET_BODY}`,
				answer: {
					raw: `설명 ${SECRET_BODY}`,
					citations: [
						{ id: validRef, sessionId: claudeSid, label: "사용자", excerpt: `발췌 ${SECRET_BODY}`, role: "user" },
						{ id: staleRef, sessionId: claudeSid, label: "사라진 근거", excerpt: `옛 발췌 ${SECRET_BODY}`, role: "assistant" },
					],
				},
			}],
			requests: {},
		}));
	}

	return { home, ompFile, claudeFile, agyDb, validRef, staleRef };
}

function assertNoLeak(text, home) {
	assert.equal(text.includes(SECRET_BODY), false, "전사 본문이 출력에 새면 안 돼요");
	assert.equal(text.includes(SECRET_CWD), false, "작업 폴더 경로가 출력에 새면 안 돼요");
	assert.equal(text.includes(home), false, "HOME 경로가 출력에 새면 안 돼요");
}

test("files mode reports 0 mismatches with DOCENT_BIN=scripts/docent-node.mjs and skips unsupported antigravity", async (t) => {
	const { home } = await createSyntheticHome(t);
	const expectedSkipped = DatabaseSync ? 1 : 0;

	const jsonRun = await runParity(["files", "--json", home], { DOCENT_BIN: DOCENT_NODE });
	assert.equal(jsonRun.code, 0, jsonRun.stderr);
	assertNoLeak(jsonRun.stdout + jsonRun.stderr, home);
	const report = JSON.parse(jsonRun.stdout);
	assert.equal(report.mode, "files");
	assert.equal(report.matched, 5);
	assert.equal(report.mismatched, 0);
	assert.equal(report.skipped, expectedSkipped);
	assert.deepEqual(report.mismatches, []);
	if (DatabaseSync) assert.deepEqual(report.skippedIds, [`antigravity:ide/${AGY_UUID}`]);

	// 기본 텍스트 출력도 개수와 id 만 담고 0 으로 끝난다.
	const textRun = await runParity(["files", "--bin", DOCENT_NODE, home]);
	assert.equal(textRun.code, 0, textRun.stderr);
	assertNoLeak(textRun.stdout + textRun.stderr, home);
	assert.match(textRun.stdout, /matched: 5/);
	assert.match(textRun.stdout, /mismatched: 0/);
	assert.match(textRun.stdout, new RegExp(`skipped: ${expectedSkipped}`));

	// 표준 폴더 바깥의 알 수 없는 단독 파일은 건너뛴 것으로 세고 경로를 출력하지 않는다.
	const standalone = join(home, `standalone-${SECRET_CWD}.jsonl`);
	await writeFile(standalone, jsonl([{ type: "session", id: "solo" }]));
	const soloRun = await runParity(["files", "--bin", DOCENT_NODE, "--json", standalone]);
	assert.equal(soloRun.code, 0, soloRun.stderr);
	assertNoLeak(soloRun.stdout + soloRun.stderr, home);
	const soloReport = JSON.parse(soloRun.stdout);
	assert.equal(soloReport.matched, 0);
	assert.equal(soloReport.skipped, 1);

	// --host 는 표준 HOME 폴더에서 해당 호스트만 골라 비교한다.
	const onlyClaude = await runParity(["files", "--bin", DOCENT_NODE, "--host", "claude", "--json", home]);
	assert.equal(onlyClaude.code, 0, onlyClaude.stderr);
	assertNoLeak(onlyClaude.stdout + onlyClaude.stderr, home);
	const claudeReport = JSON.parse(onlyClaude.stdout);
	assert.equal(claudeReport.matched, 1);
	assert.equal(claudeReport.mismatched, 0);
	assert.equal(claudeReport.skipped, 0);
});

test("files mode compares antigravity DB sha256 when bin supports __transcript antigravity", { skip: !DatabaseSync && "node:sqlite is unavailable" }, async (t) => {
	const { home, agyDb } = await createSyntheticHome(t);
	const fakeMatchBin = join(home, "agy-match-bin.mjs");
	await writeFile(fakeMatchBin, `import { antigravityProvider } from ${JSON.stringify(pathToFileURL(join(ROOT, "app/antigravity.mjs")).href)};
const [, , cmd, host] = process.argv;
if (cmd !== "__transcript" || host !== "antigravity") process.exit(2);
const provider = antigravityProvider({ home: ${JSON.stringify(home)}, placeOf: async () => null });
process.stdout.write(await provider.transcript(${JSON.stringify(`antigravity:ide/${AGY_UUID}`)}));
`);

	const okRun = await runParity(["files", "--bin", fakeMatchBin, "--json", agyDb]);
	assert.equal(okRun.code, 0, okRun.stderr);
	assertNoLeak(okRun.stdout + okRun.stderr, home);
	const okReport = JSON.parse(okRun.stdout);
	assert.equal(okReport.matched, 1);
	assert.equal(okReport.mismatched, 0);
	assert.equal(okReport.skipped, 0);

	const fakeDiffBin = join(home, "agy-diff-bin.mjs");
	await writeFile(fakeDiffBin, `process.stdout.write("different-antigravity-output\\n");\n`);
	const badRun = await runParity(["files", "--bin", fakeDiffBin, "--json", agyDb]);
	assert.equal(badRun.code, 1);
	assertNoLeak(badRun.stdout + badRun.stderr, home);
	const badReport = JSON.parse(badRun.stdout);
	assert.equal(badReport.matched, 0);
	assert.equal(badReport.mismatched, 1);
	assert.equal(badReport.skipped, 0);
	assert.deepEqual(badReport.mismatches, [`antigravity:ide/${AGY_UUID}`]);
});

test("files mode reports 1 mismatch and exit code 1 when a fake bin alters one host transcript", async (t) => {
	const { home } = await createSyntheticHome(t);
	const fakeBin = join(home, "fake-bin.mjs");
	await writeFile(fakeBin, `import { spawn } from "node:child_process";
const args = process.argv.slice(2);
if (args[0] === "__transcript" && args[1] === "claude") {
	process.stdout.write("tampered-transcript-output\\n");
	process.exit(0);
}
const child = spawn(process.execPath, [${JSON.stringify(DOCENT_NODE)}, ...args], { stdio: "inherit" });
child.on("exit", (code, signal) => process.exit(code ?? (signal ? 1 : 0)));
`);

	const res = await runParity(["files", "--bin", fakeBin, "--json", home]);
	assert.equal(res.code, 1);
	assertNoLeak(res.stdout + res.stderr, home);
	assert.equal(res.stdout.includes("tampered-transcript-output"), false);
	const report = JSON.parse(res.stdout);
	assert.equal(report.matched, 4);
	assert.equal(report.mismatched, 1);
	assert.deepEqual(report.mismatches, ["claude:proj/s3.jsonl"]);
});

test("http mode (--home) reports 0 mismatches across sessions, transcripts, and stored evidence", async (t) => {
	const { home } = await createSyntheticHome(t, { withEvidence: true });
	const expectedSessions = DatabaseSync ? 6 : 5;

	const res = await runParity(["http", "--home", home, "--bin", DOCENT_NODE, "--json"]);
	assert.equal(res.code, 0, res.stderr);
	assertNoLeak(res.stdout + res.stderr, home);
	const report = JSON.parse(res.stdout);
	assert.equal(report.mode, "http");
	assert.equal(report.sessions.total, expectedSessions);
	assert.equal(report.sessions.matched, expectedSessions);
	assert.equal(report.sessions.mismatched, 0);
	assert.equal(report.transcripts.total, expectedSessions);
	assert.equal(report.transcripts.matched, expectedSessions);
	assert.equal(report.transcripts.mismatched, 0);
	assert.equal(report.evidence.total, 2);
	assert.equal(report.evidence.matched, 2);
	assert.equal(report.evidence.mismatched, 0);
	assert.equal(report.mismatched, 0);
});

test("http mode (--a/--b and --home) with omp-fixture reports 0 mismatches and ignores open/herdr fields", async (t) => {
	const f = await fixture(t);

	// 1. 같은 fixture HOME 으로 Node 서버와 DOCENT_BIN serve 비교
	const sameHome = await runParity(["http", "--home", f.home, "--docent-home", f.stateHome, "--bin", DOCENT_NODE, "--json"]);
	assert.equal(sameHome.code, 0, sameHome.stderr);
	assertNoLeak(sameHome.stdout + sameHome.stderr, f.home);
	const homeReport = JSON.parse(sameHome.stdout);
	assert.equal(homeReport.mismatched, 0);
	assert.equal(homeReport.sessions.matched, 1);
	assert.equal(homeReport.transcripts.matched, 1);

	// 2. --a/--b 비교: open 과 herdr 필드만 다르게 주는 프록시 서버와 견줘도 0 불일치
	const proxy = createServer(async (req, res) => {
		const target = `${f.address}${req.url}`;
		const upstream = await fetch(target);
		const url = new URL(req.url, "http://127.0.0.1");
		if (url.pathname === "/api/sessions") {
			const list = await upstream.json();
			const altered = list.map((s) => ({
				...s,
				open: !s.open,
				herdr: { workspace: "ws-diff", label: "diff", number: 7, pane: "p9" },
			}));
			res.writeHead(200, { "content-type": "application/json; charset=utf-8" });
			res.end(JSON.stringify(altered));
			return;
		}
		const buf = Buffer.from(await upstream.arrayBuffer());
		res.writeHead(upstream.status, { "content-type": upstream.headers.get("content-type") ?? "application/octet-stream" });
		res.end(buf);
	});
	proxy.listen(0, "127.0.0.1");
	await once(proxy, "listening");
	t.after(() => new Promise((done) => proxy.close(done)));
	const proxyUrl = `http://127.0.0.1:${proxy.address().port}`;

	const byUrls = await runParity(["http", "--a", f.address, "--b", proxyUrl, "--json"]);
	assert.equal(byUrls.code, 0, byUrls.stderr);
	const urlReport = JSON.parse(byUrls.stdout);
	assert.equal(urlReport.mismatched, 0);
	assert.equal(urlReport.sessions.matched, 1);
	assert.equal(urlReport.transcripts.matched, 1);
});

test("http mode reports 1 mismatch and exit code 1 when a fake bin alters one transcript or evidence availability", async (t) => {
	const { home, validRef } = await createSyntheticHome(t, { withEvidence: true });
	const fakeBin = join(home, "fake-http-bin.mjs");
	await writeFile(fakeBin, `import { spawn } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:http";
import { createServer as createNetServer } from "node:net";

if (process.argv[2] !== "serve") process.exit(2);
const outPort = Number(process.env.DOCENT_PORT);
const r = createNetServer();
r.listen(0, "127.0.0.1");
await once(r, "listening");
const innerPort = r.address().port;
await new Promise((done) => r.close(done));

const inner = spawn(process.execPath, [${JSON.stringify(join(ROOT, "app/server.mjs"))}], {
	env: { ...process.env, DOCENT_PORT: String(innerPort) },
	stdio: ["ignore", "ignore", "ignore"],
});
const innerUrl = "http://127.0.0.1:" + innerPort;
for (let i = 0; i < 400; i++) {
	const ok = await fetch(innerUrl + "/api/health").then((res) => res.ok).catch(() => false);
	if (ok) break;
	await new Promise((done) => setTimeout(done, 25));
}

const server = createServer(async (req, res) => {
	const url = new URL(req.url, "http://127.0.0.1");
	const upstream = await fetch(innerUrl + req.url);
	if (process.env.ALTER_SESSION === "1" && url.pathname === "/api/sessions") {
		const list = await upstream.json();
		const altered = list.map((s) => (s.id === "claude:proj/s3.jsonl" ? { ...s, title: "DIFFERENT_SECRET_TITLE" } : s));
		res.writeHead(200, { "content-type": "application/json; charset=utf-8" });
		res.end(JSON.stringify(altered));
		return;
	}
	if (url.pathname === "/api/transcript" && url.searchParams.get("id") === "claude:proj/s3.jsonl") {
		const text = await upstream.text();
		res.writeHead(200, { "content-type": "text/markdown; charset=utf-8" });
		res.end(text + "\\nTAMPERED_SECRET_DIFF\\n");
		return;
	}
	if (process.env.FLIP_EVIDENCE === "1" && url.pathname === "/api/evidence" && url.searchParams.get("ref") === ${JSON.stringify(validRef)}) {
		const data = await upstream.json();
		res.writeHead(200, { "content-type": "application/json; charset=utf-8" });
		res.end(JSON.stringify({ ...data, available: !data.available }));
		return;
	}
	const buf = Buffer.from(await upstream.arrayBuffer());
	res.writeHead(upstream.status, { "content-type": upstream.headers.get("content-type") ?? "application/octet-stream" });
	res.end(buf);
});
server.listen(outPort, "127.0.0.1");
const shutdown = () => {
	server.close();
	inner.once("exit", () => process.exit(0));
	inner.kill("SIGTERM");
	setTimeout(() => process.exit(0), 2000).unref();
};
process.on("SIGTERM", shutdown);
process.on("SIGINT", shutdown);
`);
	await chmod(fakeBin, 0o755);

	const transcriptDiff = await runParity(["http", "--home", home, "--bin", fakeBin, "--json"]);
	assert.equal(transcriptDiff.code, 1);
	assertNoLeak(transcriptDiff.stdout + transcriptDiff.stderr, home);
	assert.equal(transcriptDiff.stdout.includes("TAMPERED_SECRET_DIFF"), false);
	const report1 = JSON.parse(transcriptDiff.stdout);
	assert.equal(report1.sessions.mismatched, 0);
	assert.equal(report1.transcripts.mismatched, 1);
	assert.deepEqual(report1.transcripts.mismatches, ["claude:proj/s3.jsonl"]);
	assert.equal(report1.evidence.mismatched, 0);
	assert.equal(report1.mismatched, 1);

	const allDiff = await runParity(["http", "--home", home, "--bin", fakeBin, "--json"], { FLIP_EVIDENCE: "1", ALTER_SESSION: "1" });
	assert.equal(allDiff.code, 1);
	assertNoLeak(allDiff.stdout + allDiff.stderr, home);
	assert.equal(allDiff.stdout.includes("DIFFERENT_SECRET_TITLE"), false);
	const report2 = JSON.parse(allDiff.stdout);
	assert.equal(report2.sessions.mismatched, 1);
	assert.deepEqual(report2.sessions.mismatches, ["claude:proj/s3.jsonl"]);
	assert.equal(report2.transcripts.mismatched, 1);
	assert.equal(report2.evidence.mismatched, 1);
	assert.deepEqual(report2.evidence.mismatches, [`default claude:proj/s3.jsonl ${validRef}`]);
	assert.equal(report2.mismatched, 3);
});

test("http mode (--home) fails cleanly without leaking paths when bin exits before listening", async (t) => {
	const { home } = await createSyntheticHome(t);
	const brokenBin = join(home, "broken-bin.mjs");
	await writeFile(brokenBin, `console.error(${JSON.stringify(`LEAK ${SECRET_BODY} ${home}`)});\nprocess.exit(1);\n`);

	const res = await runParity(["http", "--home", home, "--bin", brokenBin]);
	assert.notEqual(res.code, 0);
	assertNoLeak(res.stdout + res.stderr, home);
});

test("http mode (--home) refuses the real HOME with exit 2", async (t) => {
	const { home } = await createSyntheticHome(t);
	const res = await runParity(["http", "--home", home, "--bin", DOCENT_NODE], { HOME: home, USERPROFILE: home });
	assert.equal(res.code, 2);
	assertNoLeak(res.stdout + res.stderr, home);
});

test("SIGTERM to http mode kills both spawned servers", { skip: process.platform === "win32" && "POSIX signals and pgrep only" }, async (t) => {
	const { home } = await createSyntheticHome(t);
	const script = spawn(process.execPath, [PARITY, "http", "--home", home, "--bin", DOCENT_NODE], {
		cwd: ROOT,
		env: { ...process.env, DOCENT_NO_KEYRING: "1" },
		stdio: "ignore",
	});
	t.after(() => script.kill("SIGKILL"));
	const kids = () => {
		try {
			return execFileSync("pgrep", ["-P", String(script.pid)], { encoding: "utf8" }).split("\n").filter(Boolean).map(Number);
		} catch {
			return [];
		}
	};
	let pids = [];
	for (let i = 0; i < 300 && pids.length < 2; i++) {
		await new Promise((done) => setTimeout(done, 50));
		pids = kids();
	}
	assert.equal(pids.length, 2, "servers did not start");
	const exited = once(script, "exit");
	script.kill("SIGTERM");
	const [code] = await exited;
	assert.equal(code, 130);
	await new Promise((done) => setTimeout(done, 200));
	for (const pid of pids) {
		assert.throws(() => process.kill(pid, 0), { code: "ESRCH" });
	}
});
