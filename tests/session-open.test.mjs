import assert from "node:assert/strict";
import test from "node:test";
import { openSessionFiles, resetOpenSessionCache } from "../app/session-open.mjs";

const lsofOutput = [
	"p123",
	"n/Users/me/.omp/agent/sessions/-tmp/a.jsonl",
	"n/Library/Fonts/x.ttf",
	"p456",
	"n/Users/me/.claude/projects/p/b.jsonl",
	"n/Users/me/.omp/agent/sessions/-tmp/a.jsonl",
].join("\n");

test("에이전트가 연 세션 파일만 골라낸다", async () => {
	const files = await openSessionFiles({ run: () => lsofOutput });
	assert.deepEqual([...files].sort(), ["/Users/me/.claude/projects/p/b.jsonl", "/Users/me/.omp/agent/sessions/-tmp/a.jsonl"]);
});

test("gemini 와 pi 세션 경로도 알아본다", async () => {
	const out = ["n/Users/me/.gemini/tmp/x/a.jsonl", "n/Users/me/.pi/agent/sessions/b.jsonl", "n/Users/me/.omp/agent/sessions/-tmp/c.jsonl"].join("\n");
	assert.deepEqual([...await openSessionFiles({ run: () => out })].sort(), ["/Users/me/.gemini/tmp/x/a.jsonl", "/Users/me/.omp/agent/sessions/-tmp/c.jsonl", "/Users/me/.pi/agent/sessions/b.jsonl"]);
});

test("열린 파일을 못 알아보면 null 로 알린다(끝남으로 단정하지 않는다)", async () => {
	resetOpenSessionCache();
	assert.equal(await openSessionFiles({ run: () => null }), null);
	assert.equal(await openSessionFiles({ run: () => "p1\nn/Library/Fonts/x.ttf" }).then((set) => set.size), 0);
});

test("같은 순간에는 한 번만 묻고, 기억이 지나면 다시 묻는다", async () => {
	resetOpenSessionCache();
	let calls = 0;
	const run = () => { calls++; return lsofOutput; };
	await Promise.all([openSessionFiles({ now: 1000, run }), openSessionFiles({ now: 1000, run })]);
	assert.equal(calls, 2, "run 을 직접 주면 기억을 쓰지 않는다");
	resetOpenSessionCache();
	assert.equal((await openSessionFiles({ run })).size, 2);
	assert.equal((await openSessionFiles({ run })).size, 2);
});

test("lsof 실패도 TTL 동안 기억한다", async () => {
	resetOpenSessionCache();
	let calls = 0;
	const lsof = async () => { calls++; return null; };
	const now = 1_000_000;
	assert.equal(await openSessionFiles({ now, lsof }), null);
	assert.equal(await openSessionFiles({ now: now + 4_000, lsof }), null);
	assert.equal(calls, 1);
	assert.equal(await openSessionFiles({ now: now + 7_000, lsof }), null);
	assert.equal(calls, 2);
	resetOpenSessionCache();
});
