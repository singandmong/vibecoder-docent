// `docent herdr` 를 CLI 바깥에서 시험한다. DOCENT_BIN 이 있으면 그 실행 파일, 없으면 node bin/docent.mjs 를 띄우고
// 가짜 herdr(실행 스크립트)가 받은 인자를 본다. 함수를 직접 부르는 tests/herdr-launch.test.mjs 와 달리 인자 해석과 종료 코드까지 지난다.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import baseTest from "node:test";
import { docentCommand, fixture } from "./omp-fixture.mjs";

// 가짜 herdr 는 shebang 스크립트라 Windows 에서는 실행되지 않는다.
const test = (name, fn) => baseTest(name, { skip: process.platform === "win32" && "Herdr is not available on Windows" }, fn);

async function fakeHerdr(t) {
	const dir = await mkdtemp(join(tmpdir(), "docent-herdr-cli-"));
	t.after(() => rm(dir, { recursive: true, force: true }));
	const log = join(dir, "calls.jsonl");
	const bin = join(dir, "herdr");
	await writeFile(log, "");
	await writeFile(bin, `#!${process.execPath}
const { appendFileSync } = require("node:fs");
const args = process.argv.slice(2);
appendFileSync(${JSON.stringify(log)}, JSON.stringify(args) + "\\n");
if (args[0] === "agent" && args[1] === "list") console.log(JSON.stringify({ result: { agents: [] } }));
else if (args[0] === "pane" && args[1] === "split") console.log(JSON.stringify({ result: { pane: { pane_id: "w9:p2" } } }));
else console.log(JSON.stringify({ result: { type: "ok" } }));
`, { mode: 0o755 });
	return { dir, bin, calls: async () => (await readFile(log, "utf8")).split("\n").filter(Boolean).map((line) => JSON.parse(line)) };
}

const herdrEnv = (bin) => ({ HERDR_ENV: "1", HERDR_PANE_ID: "w9:p1", HERDR_BIN_PATH: bin, HERDR_WORKSPACE_ID: "w9" });

const docent = (args, env) => new Promise((resolve) => {
	const { command, args: commandArgs } = docentCommand(args);
	execFile(command, commandArgs, { env: { ...process.env, DOCENT_NO_KEYRING: "1", ...env }, timeout: 30_000 }, (error, stdout, stderr) => resolve({ code: error ? error.code : 0, stdout, stderr }));
});

test("docent herdr --split sends a right split and a run command for the given session file to herdr", async (t) => {
	const f = await fixture(t);
	const fake = await fakeHerdr(t);
	const port = String(new URL(f.address).port);
	const { code, stdout, stderr } = await docent(
		["herdr", "--split", "--session-file", f.sessionFile, "--cwd", "/elsewhere", "--port", port],
		{ ...herdrEnv(fake.bin), HOME: f.home, USERPROFILE: f.home, DOCENT_HOME: f.stateHome },
	);
	assert.equal(code, 0, stderr);
	assert.match(stdout, /오른쪽 창\(w9:p2\)에 도슨트를 띄웠어요/);
	const calls = await fake.calls();
	assert.deepEqual(calls.find((args) => args[1] === "split"), ["pane", "split", "w9:p1", "--direction", "right", "--cwd", "/elsewhere"]);
	const run = calls.find((args) => args[1] === "run");
	assert.equal(run[2], "w9:p2");
	assert.ok(run[3].includes(`'--session' '${f.sessionId}'`), run[3]);
	assert.ok(run[3].includes(`'--url' 'http://127.0.0.1:${port}'`), run[3]);
});

test("docent herdr outside Herdr exits 2 without calling herdr", async (t) => {
	const f = await fixture(t);
	const fake = await fakeHerdr(t);
	const { HERDR_ENV: _a, HERDR_PANE_ID: _b, HERDR_BIN_PATH: _c, HERDR_WORKSPACE_ID: _d, ...clean } = process.env;
	const { code, stderr } = await docent(["herdr", "--split", "--port", String(new URL(f.address).port)], { ...clean, HERDR_ENV: "", HERDR_PANE_ID: "", HERDR_BIN_PATH: "", PATH: `${fake.dir}:${process.env.PATH}`, HOME: f.home, DOCENT_HOME: f.stateHome });
	assert.equal(code, 2, stderr);
	assert.deepEqual(await fake.calls(), []);
});

test("docent herdr rejects an unknown option with exit 2", async () => {
	const { code, stderr } = await docent(["herdr", "--bogus"], {});
	assert.equal(code, 2);
	assert.match(stderr, /알 수 없는 옵션이에요: --bogus/);
});
