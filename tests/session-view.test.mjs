import { test } from "node:test";
import assert from "node:assert/strict";
import { drill, isWorking, shortPath, sessionPlace, choicesAt, splitTitle } from "../app/session-view.mjs";

const NOW = Date.parse("2026-12-02T00:00:00Z");
const ago = (ms) => new Date(NOW - ms).toISOString();
const s = (over) => ({ id: Math.random().toString(36), provider: "omp", host: null, repo: null, updated: ago(3_600_000), ...over });

test("작업 중: 열림을 모르는 에이전트는 최근 2분 출력으로, 끝났거나 닫힌 세션과 자동 실행은 아님", () => {
	assert.equal(isWorking(s({ provider: "claude", updated: ago(60_000) }), NOW), true);
	assert.equal(isWorking(s({ provider: "claude", updated: ago(180_000) }), NOW), false);
	assert.equal(isWorking(s({ open: true, updated: ago(60_000) }), NOW), true);
	assert.equal(isWorking(s({ open: false, updated: ago(10_000) }), NOW), false);
	assert.equal(isWorking(s({ closed: true, updated: ago(10_000) }), NOW), false);
	assert.equal(isWorking(s({ auto: "bot", open: true, updated: ago(10_000) }), NOW), false);
});

test("드릴다운: 다른 컴퓨터가 없으면 기기 단계를 건너뛰고, 선택지가 하나뿐인 단계는 저절로 들어간다", () => {
	const list = [s({ repo: "a" }), s({ repo: "b" })];
	const view = drill(list, { now: NOW });
	assert.deepEqual(view.steps.map((step) => [step.level, step.skipped]), [["agent", true]]);
	assert.equal(view.level, "project");
	assert.deepEqual(view.choices.map((c) => c.label), ["a", "b"]);
});

test("드릴다운: 고른 값이 목록에서 사라지면 그 단계부터 전체로 되돌린다", () => {
	const list = [s({ host: "book", repo: "x" }), s({ repo: "y" }), s({ provider: "claude", repo: "y" })];
	const gone = drill(list, { scope: { host: "", agent: "codex", project: "y" }, now: NOW });
	assert.equal(gone.scope.host, "");
	assert.equal(gone.scope.agent, null);
	assert.equal(gone.scope.project, null);
	assert.equal(gone.level, "agent");
	const done = drill(list, { scope: { host: "", agent: "claude" }, now: NOW });
	assert.equal(done.level, null);
	assert.equal(done.sessions.length, 1);
});

test("드릴다운: 끈 단계는 묻지 않고 모두 끄면 세션 전체가 바로 나온다", () => {
	const list = [s({ repo: "a" }), s({ provider: "codex", repo: "b" })];
	const view = drill(list, { enabled: { host: false, agent: false, project: false }, now: NOW });
	assert.equal(view.level, null);
	assert.equal(view.sessions.length, 2);
});

test("선택지 순서: 이 컴퓨터 먼저, 에이전트는 정한 순서, 프로젝트 없음은 맨 뒤", () => {
	assert.deepEqual(choicesAt("host", [s({ host: "book" }), s({})], NOW).map((c) => c.label), ["이 컴퓨터", "book"]);
	assert.deepEqual(choicesAt("agent", [s({ provider: "codex" }), s({ provider: "omp" }), s({ provider: "claude" })], NOW).map((c) => c.label), ["OMP", "Claude Code", "Codex"]);
	assert.deepEqual(choicesAt("project", [s({}), s({ repo: "old", updated: ago(9e6) }), s({ repo: "new", updated: ago(1e3), open: true })], NOW).map((c) => c.label), ["new", "old", "프로젝트 없음"]);
});

test("경로 줄임: 홈 자체, 홈 아래, 다른 곳, Windows 구분자", () => {
	assert.equal(shortPath({ cwd: "/Users/q", home: "/Users/q" }), "~");
	assert.equal(shortPath({ cwd: "/Users/q/dev/x", home: "/Users/q/" }), "~/dev/x");
	assert.equal(shortPath({ cwd: "/Users/qq/x", home: "/Users/q" }), "/Users/qq/x");
	assert.equal(shortPath({ cwd: "C:\\Users\\q\\x", home: "C:\\Users\\q" }), "~/x");
	assert.equal(shortPath({ cwd: "/tmp" }), "/tmp");
});

test("세션 정보 조각: 빈 칸은 빼고 기기는 원할 때만", () => {
	assert.deepEqual(sessionPlace({ provider: "omp", repo: "docent", branch: "main", host: "book" }), ["book", "OMP", "docent", "main"]);
	assert.deepEqual(sessionPlace({ provider: "claude", host: null }, { showHost: false }), ["Claude Code"]);
});

test("splitTitle: 글리프나 숫자가 있는 코드만 말머리로 뗀다", () => {
	assert.deepEqual(splitTitle("\u{F0B7B} GW: 카카오 게이트웨이"), { code: "GW", title: "카카오 게이트웨이" });
	assert.deepEqual(splitTitle("CCC-204: 서비스 워커"), { code: "CCC-204", title: "서비스 워커" });
	assert.deepEqual(splitTitle("API: 정리"), { code: null, title: "API: 정리" });
	assert.deepEqual(splitTitle("💽 DISK: 경고"), { code: null, title: "💽 DISK: 경고" });
	assert.deepEqual(splitTitle("\uE0B0 GW:"), { code: null, title: "GW:" });
});
