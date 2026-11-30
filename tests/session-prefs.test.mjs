// 세션 표시 설정(직접 정한 이름, 고정): 저장소와 HTTP 입구를 시험한다.
import assert from "node:assert/strict";
import test from "node:test";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fixture } from "./omp-fixture.mjs";

const home = await mkdtemp(join(tmpdir(), "docent-prefs-test-"));
process.env.DOCENT_HOME = home;
const store = await import("../app/store.mjs");
const { createProfile } = await import("../app/learning.mjs");

test("name and pinned are set, trimmed, cleared independently, and the entry disappears when both are gone", async () => {
	assert.deepEqual(await store.sessionPrefs("default"), []);
	assert.deepEqual(await store.setSessionPref("default", "s1", { name: "  결제 작업  " }), { sessionId: "s1", name: "결제 작업" });
	assert.deepEqual(await store.setSessionPref("default", "s1", { pinned: true }), { sessionId: "s1", name: "결제 작업", pinned: true });
	assert.deepEqual(await store.sessionPrefs("default"), [{ sessionId: "s1", name: "결제 작업", pinned: true }]);
	assert.deepEqual(await store.setSessionPref("default", "s1", { name: "" }), { sessionId: "s1", pinned: true });
	assert.deepEqual(await store.setSessionPref("default", "s1", { name: "다시" }), { sessionId: "s1", name: "다시", pinned: true });
	assert.deepEqual(await store.setSessionPref("default", "s1", { name: null }), { sessionId: "s1", pinned: true });
	assert.deepEqual(await store.setSessionPref("default", "s1", { pinned: false }), { sessionId: "s1" });
	assert.deepEqual(await store.sessionPrefs("default"), [], "an entry with neither name nor pinned is not stored");
	assert.deepEqual(await store.setSessionPref("default", "s2", { name: "   " }), { sessionId: "s2" });
	assert.deepEqual(await store.sessionPrefs("default"), [], "a blank name never creates an entry");
});

test("bad input is refused with 400 and changes nothing", async () => {
	for (const [id, patch] of [
		["", { pinned: true }],
		[7, { pinned: true }],
		["x".repeat(2049), { pinned: true }],
		["s", {}],
		["s", { pinned: "yes" }],
		["s", { name: 5 }],
		["s", { name: "가".repeat(81) }],
	]) await assert.rejects(store.setSessionPref("default", id, patch), { status: 400 }, JSON.stringify([id, patch]));
	assert.deepEqual(await store.setSessionPref("default", "s", { name: "가".repeat(80) }), { sessionId: "s", name: "가".repeat(80) });
	await store.setSessionPref("default", "s", { name: null });
	assert.deepEqual(await store.sessionPrefs("default"), []);
	await assert.rejects(store.sessionPrefs("no-such-profile"), { status: 404 });
	await assert.rejects(store.setSessionPref("no-such-profile", "s", { pinned: true }), { status: 404 });
	await assert.rejects(store.sessionPrefs(""), { status: 400 });
});

test("each profile keeps its own names and pins", async () => {
	const other = await createProfile("다른 사람");
	await store.setSessionPref("default", "shared", { name: "내 이름", pinned: true });
	await store.setSessionPref(other.id, "shared", { name: "그 사람 이름" });
	assert.deepEqual(await store.sessionPrefs("default"), [{ sessionId: "shared", name: "내 이름", pinned: true }]);
	assert.deepEqual(await store.sessionPrefs(other.id), [{ sessionId: "shared", name: "그 사람 이름" }]);
	await store.setSessionPref(other.id, "shared", { name: null });
	assert.deepEqual(await store.sessionPrefs(other.id), []);
	assert.equal((await store.sessionPrefs("default")).length, 1, "clearing one profile leaves the other");
});

test("GET and POST /api/session-prefs round-trip and refuse bad bodies", async (t) => {
	const f = await fixture(t);
	assert.deepEqual((await f.api("/api/session-prefs?profileId=default")).body, []);
	const set = await f.api("/api/session-prefs", "POST", { profileId: "default", id: f.sessionId, name: "  이름  ", pinned: true });
	assert.equal(set.status, 200);
	assert.deepEqual(set.body, { sessionId: f.sessionId, name: "이름", pinned: true });
	assert.deepEqual((await f.api("/api/session-prefs?profileId=default")).body, [{ sessionId: f.sessionId, name: "이름", pinned: true }]);
	assert.deepEqual((await f.api("/api/session-prefs", "POST", { id: f.sessionId, name: null })).body, { sessionId: f.sessionId, pinned: true }, "profileId defaults to default");
	assert.equal((await f.api("/api/session-prefs", "POST", { profileId: "default", id: f.sessionId, pinned: "no" })).status, 400);
	assert.equal((await f.api("/api/session-prefs", "POST", { profileId: "default", name: "x" })).status, 400);
	assert.equal((await f.api("/api/session-prefs", "POST", { profileId: "default", id: f.sessionId })).status, 400);
	assert.equal((await f.api("/api/session-prefs?profileId=nobody")).status, 404);
	assert.equal((await f.api("/api/session-prefs", "POST", { profileId: "default", id: f.sessionId, pinned: false })).status, 200);
	assert.deepEqual((await f.api("/api/session-prefs?profileId=default")).body, []);
	const crossSite = await fetch(`${f.address}/api/session-prefs`, { method: "POST", headers: { "content-type": "text/plain;charset=UTF-8", origin: "https://evil.example" }, body: JSON.stringify({ id: f.sessionId, pinned: true }) });
	assert.equal(crossSite.status, 415);
});
