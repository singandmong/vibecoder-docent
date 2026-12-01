import assert from "node:assert/strict";
import test from "node:test";
import { autoKindOf, cleanSessionRules } from "../app/session-place.mjs";

const home = "/Users/me";
const now = Date.parse("2026-12-02T00:00:00Z");
const quiet = new Date(now - 11 * 60_000).toISOString();
const kind = (cwd, extra = {}, options = {}) => autoKindOf({ cwd, bytes: 1000, updated: quiet, ...extra }, { home, now, platform: "darwin", ...options });

test("봇과 워커 경로는 조각 경계로만 맞는다", () => {
	for (const cwd of ["~/.orca/bots/a", "~/orca/workspaces", "~/orca/workspaces/r/b", "~/Library/Application Support/orca/bots/x", "~/.hermes", "~/.grokbot/s"]) {
		assert.equal(kind(cwd.replace("~", home)), "bot", cwd);
	}
	for (const cwd of ["/Users/me/orca-docs", "/Users/me/orca", "/Users/me/orca/workspaces-old", "/Users/me/.hermes2", "/Users/other/.hermes", "/Users/me/.orca/skills", "/Users/me/work"]) {
		assert.equal(kind(cwd), null, cwd);
	}
	assert.equal(kind("/var/folders/ab/T/x"), "worker");
	assert.equal(kind("/private/var/folders/ab/T/x/"), "worker");
	assert.equal(kind("/var/foldersX/a"), null);
	assert.equal(autoKindOf({ cwd: "/var/folders/a" }, { home: "/private/var/folders/h", platform: "darwin" }), "worker");
	assert.equal(autoKindOf({ cwd: "/private/var/folders/h/.hermes" }, { home: "/var/folders/h", platform: "darwin" }), "bot");
});

test("cwd 가 없으면 사람 세션이고, 제공자가 붙인 auto 는 남고, Herdr 창의 세션은 사람이다", () => {
	assert.equal(kind(null), null);
	assert.equal(kind(""), null);
	assert.equal(kind(undefined, { auto: "worker" }), "worker");
	assert.equal(kind("/Users/me/work", { auto: "orchestration" }), "orchestration");
	assert.equal(kind("/Users/me/.hermes", { auto: "worker" }), "worker");
	assert.equal(kind("/Users/me/work", { auto: "nonsense" }), null);
	for (const cwd of ["/Users/me/.hermes", "/var/folders/a", "/tmp/a"]) assert.equal(kind(cwd, { herdr: { number: 1 } }), null, cwd);
});

test("짧은 시험은 임시 폴더에서 작고 10분 넘게 조용할 때만", () => {
	for (const cwd of ["/tmp", "/tmp/x", "/private/tmp/x", "/Users/me/tmp/x", "/Users/me", "/Users/me/", "/Users/me/Documents/CODEX/2026-12-01", "/Users/me/Documents/CODEX/d/sub", "/Users/me/Library/Application Support/Claude/scratch-workspaces/a"]) {
		assert.equal(kind(cwd), "probe", cwd);
	}
	// ~ 는 홈 자체만. 그 아래 폴더와 임시 폴더 밖의 짧은 세션은 사람이다.
	for (const cwd of ["/Users/me/x", "/Users/me/Documents/CODEX", "/Users/me/tmpx", "/tmpx", "/Users/me/work/tmp"]) assert.equal(kind(cwd), null, cwd);
	assert.equal(kind("/tmp/x", { bytes: 32 * 1024 }), null);
	assert.equal(kind("/tmp/x", { bytes: 32 * 1024 - 1 }), "probe");
	// Codex 는 한 번 묻고 끝나도 세션 머리만 170KB 안팎이다.
	assert.equal(kind("/Users/me", { provider: "codex", bytes: 175_000 }), "probe");
	assert.equal(kind("/Users/me", { provider: "codex", bytes: 256 * 1024 }), null);
	assert.equal(kind("/tmp/x", { updated: new Date(now - 10 * 60_000).toISOString() }), null);
	assert.equal(kind("/tmp/x", { bytes: undefined }), null);
	assert.equal(kind("/tmp/x", { updated: undefined }), null);
});

test("macOS 와 Windows 는 대소문자를 무시하고, Windows 구분자도 읽는다", () => {
	assert.equal(kind("/users/ME/.Hermes"), "bot");
	assert.equal(kind("/users/ME/.Hermes", {}, { platform: "linux" }), null);
	assert.equal(autoKindOf({ cwd: "C:\\Users\\Me\\.hermes\\a" }, { home: "c:\\users\\me", platform: "win32" }), "bot");
});

test("사용자 규칙이 먼저이고 auto: null 은 사람 세션이다", () => {
	const rules = [
		{ path: "~/.hermes/mine/**", auto: null },
		{ path: "~/work/**/auto/*", auto: "orchestration" },
		{ path: "/srv/*/jobs", auto: "worker" },
		{ path: "~/.hermes/**", auto: "worker" },
	];
	const own = (cwd) => kind(cwd, {}, { rules });
	assert.equal(own("/Users/me/.hermes/mine/a"), null);
	assert.equal(own("/Users/me/.hermes/other"), "worker");
	assert.equal(own("/Users/me/work/auto/x"), "orchestration");
	assert.equal(own("/Users/me/work/a/b/auto/x"), "orchestration");
	assert.equal(own("/Users/me/work/auto/x/y"), null);
	assert.equal(own("/srv/a/jobs"), "worker");
	assert.equal(own("/srv/a/b/jobs"), null);
	assert.equal(own("/Users/me/.grokbot"), "bot");
	assert.equal(own("/Users/me/.hermes/mine/a", { bytes: 999_999 }), null);
	assert.equal(own("/Users/me/.hermes/mine/a", { updated: new Date(now).toISOString() }), null);
});

test("사용자 규칙의 probe 도 크기와 10분 조용함 조건을 거치고, auto: null 은 바로 사람이다", () => {
	const rules = [{ path: "~/scratch/**", auto: "probe" }, { path: "~/mine/**", auto: null }, { path: "~/big/**", auto: "probe" }];
	const own = (cwd, extra) => kind(cwd, extra, { rules });
	assert.equal(own("/Users/me/scratch/a"), "probe");
	assert.equal(own("/Users/me/scratch/a", { bytes: 32 * 1024 }), null);
	assert.equal(own("/Users/me/scratch/a", { bytes: 32 * 1024 - 1 }), "probe");
	assert.equal(own("/Users/me/scratch/a", { bytes: 200_000, provider: "codex" }), "probe");
	assert.equal(own("/Users/me/scratch/a", { updated: new Date(now - 10 * 60_000).toISOString() }), null);
	// auto: null 은 크기와 관계없이 사람 세션이고, 기본 규칙(bot)보다 먼저다.
	assert.equal(own("/Users/me/mine/a"), null);
	assert.equal(own("/Users/me/mine/a", { bytes: 0 }), null);
	assert.equal(kind("/Users/me/big/a", { bytes: 300_000 }, { rules: [{ path: "~/big/**", auto: "probe" }] }), null);
});

test("형식이 틀린 규칙은 버리고 로그를 한 줄 남긴다", () => {
	const logs = [];
	const log = (line) => logs.push(line);
	const good = [{ path: "~/a/**", auto: "bot" }, { path: "~", auto: null }];
	const bad = [null, "x", { path: "", auto: "bot" }, { path: "relative", auto: "bot" }, { path: "~/b", auto: "robot" }, { path: "~/c" }, { path: 3, auto: "bot" }];
	assert.deepEqual(cleanSessionRules([...good, ...bad], { log }), good);
	assert.equal(logs.length, 1);
	assert.deepEqual(cleanSessionRules({ path: "~/a" }, { log }), []);
	assert.equal(logs.length, 2);
	assert.deepEqual(cleanSessionRules(undefined, { log }), []);
	assert.deepEqual(cleanSessionRules(good, { log }), good);
	assert.equal(logs.length, 2);
});
