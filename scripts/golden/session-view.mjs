#!/usr/bin/env node
// session-view 골든 생성기 (계획 §3.1, §5.4): 세션 목록의 단계, 정렬, 작업 중 판정, 경로 줄임.
// 기대값은 app/session-view.mjs 의 실제 0.x export 호출 결과다. now 는 입력(ms)으로 받고 시간대에 기대지 않는다.
// 정렬 골든은 한글, 영문, 숫자만 쓰고 이름 정렬은 localeCompare("ko") 다.
// CLI: node scripts/golden/session-view.mjs [--check]
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
	AGENT_ORDER, AUTO_KINDS, AUTO_LABEL, LEVEL_LABEL, LEVELS, LOCAL_HOST_LABEL, NO_PROJECT_LABEL, WORKING_MS,
	agentLabel, choicesAt, drill, hasOtherHosts, hostKey, hostLabel, isAuto, isWorking, levelKey, levelValueLabel,
	projectKey, projectLabel, agentKey, sessionPlace, shortPath,
} from "../../app/session-view.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/session-view");

const plain = (value) => JSON.parse(JSON.stringify(value ?? null));
const batch = (fn) => (input) => plain({ cases: input.cases.map((c) => ({ id: c.id, result: fn(c) })) });

export const EVALUATORS = {
	"is-working": batch((c) => isWorking(c.session, c.now)),
	"choices-at": batch((c) => choicesAt(c.level, c.sessions, c.now)),
	drill: batch((c) => drill(c.sessions, { scope: c.scope, enabled: c.enabled, now: c.now })),
	"short-path": batch((c) => shortPath(c.session)),
	"session-place-parts": batch((c) => sessionPlace(c.session, c.options)),
	labels(input) {
		return plain({
			LEVELS, LEVEL_LABEL, AUTO_LABEL, AUTO_KINDS, AGENT_ORDER, WORKING_MS, LOCAL_HOST_LABEL, NO_PROJECT_LABEL,
			agentLabels: input.agentIds.map((id) => ({ id, label: agentLabel(id) })),
			hostLabels: input.keys.map((key) => ({ key, label: hostLabel(key) })),
			projectLabels: input.keys.map((key) => ({ key, label: projectLabel(key) })),
			levelValueLabels: LEVELS.flatMap((level) => input.keys.map((key) => ({ level, key, label: levelValueLabel(level, key) }))),
			sessionKeys: input.sessions.map((c) => ({
				id: c.id,
				auto: isAuto(c.session),
				host: hostKey(c.session),
				agent: agentKey(c.session),
				project: projectKey(c.session),
				levelKeys: LEVELS.map((level) => levelKey(level, c.session)),
			})),
			hasOtherHosts: input.lists.map((c) => ({ id: c.id, result: hasOtherHosts(c.sessions) })),
		});
	},
};

const NOW = Date.parse("2026-12-02T00:00:00Z");
const ago = (ms) => new Date(NOW - ms).toISOString();
const S = (id, over = {}) => ({ id, provider: "omp", host: null, repo: null, updated: ago(3_600_000), ...over });

function buildSpecs() {
	const isWorkingCases = [
		["claude-60s", S("a", { provider: "claude", updated: ago(60_000) }), true],
		["claude-180s", S("a", { provider: "claude", updated: ago(180_000) })],
		["edge-120000", S("a", { updated: ago(120_000) })],
		["edge-120001", S("a", { updated: ago(120_001) })],
		["edge-119999", S("a", { updated: ago(119_999) })],
		["future-updated", S("a", { updated: ago(-5_000) })],
		["open-true-fresh", S("a", { open: true, updated: ago(60_000) })],
		["open-true-stale", S("a", { open: true, updated: ago(3_600_000) })],
		["open-false-fresh", S("a", { open: false, updated: ago(10_000) })],
		["open-null-fresh", S("a", { open: null, updated: ago(10_000) })],
		["open-string-false", S("a", { open: "false", updated: ago(10_000) })],
		["closed-true-fresh", S("a", { closed: true, updated: ago(10_000) })],
		["closed-true-open-true", S("a", { closed: true, open: true, updated: ago(10_000) })],
		["closed-string-true", S("a", { closed: "true", updated: ago(10_000) })],
		["auto-bot-open", S("a", { auto: "bot", open: true, updated: ago(10_000) })],
		["auto-empty-string", S("a", { auto: "", updated: ago(10_000) })],
		["auto-unknown-kind-still-auto", S("a", { auto: "nonsense", updated: ago(10_000) })],
		["updated-missing", { id: "a", provider: "omp" }],
		["updated-garbage", S("a", { updated: "not-a-date" })],
		["updated-offset-same-instant", S("a", { updated: "2026-12-02T08:59:00+09:00" })],
		["updated-offset-stale", S("a", { updated: "2026-12-02T08:57:00+09:00" })],
		["updated-null", S("a", { updated: null })],
	].map(([id, session]) => ({ id, session, now: NOW }));
	isWorkingCases.push({ id: "session-null", session: null, now: NOW }, { id: "session-empty-object", session: {}, now: NOW });

	const hostMix = [
		S("h1", { host: "나다" }), S("h2", { host: "가나" }), S("h3", { host: "Beta" }), S("h4", { host: "alpha" }),
		S("h5", { host: "" }), S("h6", { host: "도슨트2" }), S("h7", { host: "도슨트10" }), S("h8", { host: "1번" }),
		S("h9", { host: null }), S("h10", { host: "가나" }), S("h11", { host: "Alpha" }), S("h12", { host: "10번" }), S("h13", { host: "2번" }),
	];
	const agents = ["codex", "omp", "claude", "pi", "gemini", "antigravity", "zeta", "가나", "Alpha", "alpha", "10번", "2번"].map((provider, i) => S(`g${i}`, { provider }));
	const projects = [
		S("p1", { repo: "old", updated: ago(9e6) }),
		S("p2", { repo: "new", updated: ago(1e3), open: true }),
		S("p3", {}),
		S("p4", { repo: "idle-newest", updated: ago(60_000), open: false }),
		S("p5", { repo: "working-oldest", updated: ago(100_000), open: true }),
		S("p6", { repo: "나다", updated: ago(5e6) }),
		S("p7", { repo: "가나", updated: ago(5e6) }),
		S("p8", { repo: "Beta", updated: ago(5e6) }),
		S("p9", { repo: "alpha", updated: ago(5e6) }),
		S("p10", { repo: "2번", updated: ago(5e6) }),
		S("p11", { repo: "10번", updated: ago(5e6) }),
		S("p12", { repo: "", updated: ago(1) }),
		S("p13", { repo: "stale-with-bot", updated: ago(4e6), auto: "bot" }),
		S("p14", { repo: "stale-with-bot", updated: ago(2000), auto: "bot", open: true }),
		S("p15", { repo: "closed-fresh", updated: ago(500), closed: true }),
		S("p16", { repo: "bad-time", updated: "garbage" }),
		S("p17", { repo: "no-time", updated: undefined }),
		S("p18", { repo: "offset-time", updated: "2026-12-01T20:00:00+09:00" }),
	];
	const choicesCases = [
		{ id: "host-order-ko-latin-digits", level: "host", sessions: hostMix },
		{ id: "agent-order-known-then-ko", level: "agent", sessions: agents },
		{ id: "agent-missing-provider", level: "agent", sessions: [S("m1", { provider: undefined }), S("m2", { provider: "omp" }), S("m3", { provider: "" })] },
		{ id: "project-working-latest-label", level: "project", sessions: projects },
		{ id: "project-tie-latest-by-label", level: "project", sessions: [S("t1", { repo: "나다" }), S("t2", { repo: "가나" }), S("t3", { repo: "beta" }), S("t4", { repo: "Alpha" }), S("t5", { repo: "1번" })] },
		{ id: "project-none-last-even-if-working", level: "project", sessions: [S("n1", { repo: null, open: true, updated: ago(1) }), S("n2", { repo: "z", updated: ago(9e6) })] },
		{ id: "counts-and-working", level: "project", sessions: [S("c1", { repo: "x", open: true, updated: ago(1) }), S("c2", { repo: "x", updated: ago(3e6) }), S("c3", { repo: "x", auto: "worker", updated: ago(1) }), S("c4", { repo: "x", closed: true, updated: ago(1) })] },
		{ id: "empty", level: "project", sessions: [] },
	].map((c) => ({ ...c, now: NOW }));

	const book = (id, over) => S(id, { host: "book", ...over });
	const drillCases = [
		{ id: "single-host-skipped-agent-skipped", sessions: [S("d1", { repo: "a" }), S("d2", { repo: "b" })] },
		{ id: "vanished-scope-clears-from-that-level", sessions: [book("d1", { repo: "x" }), S("d2", { repo: "y" }), S("d3", { provider: "claude", repo: "y" })], scope: { host: "", agent: "codex", project: "y" } },
		{ id: "picked-through-agent", sessions: [book("d1", { repo: "x" }), S("d2", { repo: "y" }), S("d3", { provider: "claude", repo: "y" })], scope: { host: "", agent: "claude" } },
		{ id: "all-levels-off", sessions: [S("d1", { repo: "a" }), S("d2", { provider: "codex", repo: "b" })], enabled: { host: false, agent: false, project: false } },
		{ id: "other-host-asks-host-first", sessions: [book("d1", { repo: "x" }), S("d2", { repo: "y" })] },
		{ id: "host-picked-empty-string-is-this-computer", sessions: [book("d1", { repo: "x" }), S("d2", { repo: "y" }), S("d3", { repo: "z" })], scope: { host: "" } },
		{ id: "host-picked-remote-single-agent-skipped", sessions: [book("d1", { repo: "x" }), book("d2", { repo: "y" }), S("d3", { provider: "claude", repo: "z" })], scope: { host: "book" } },
		{ id: "project-picked-finishes", sessions: [S("d1", { repo: "a" }), S("d2", { repo: "b" })], scope: { project: "b" } },
		{ id: "agent-gone-resets-valid-later-project", sessions: [S("d1", { repo: "a" }), S("d2", { provider: "claude", repo: "b" })], scope: { agent: "gemini", project: "b" } },
		{ id: "empty-list", sessions: [] },
		{ id: "host-off-with-other-hosts", sessions: [book("d1", { repo: "x" }), S("d2", { repo: "y" })], enabled: { host: false } },
		{ id: "agent-off-only", sessions: [S("d1", { repo: "a" }), S("d2", { provider: "codex", repo: "b" })], enabled: { agent: false } },
		{ id: "scope-on-disabled-level-ignored", sessions: [S("d1", { repo: "a" }), S("d2", { provider: "codex", repo: "b" })], scope: { agent: "codex" }, enabled: { agent: false } },
		{ id: "scope-nulls-explicit", sessions: [S("d1", { repo: "a" }), S("d2", { repo: "b" })], scope: { host: null, agent: null, project: null } },
		{ id: "no-project-picked-by-empty-string", sessions: [S("d1", {}), S("d2", { repo: "b" })], scope: { project: "" } },
		{ id: "single-project-skipped-to-sessions", sessions: [S("d1", { repo: "a" }), S("d2", { repo: "a", updated: ago(10) })] },
		{ id: "ko-host-order-asked", sessions: hostMix },
	].map((c) => ({ ...c, now: NOW }));

	const shortPathCases = [
		["home-itself", { cwd: "/home/demo", home: "/home/demo" }],
		["under-home-trailing-slash-home", { cwd: "/home/demo/dev/x", home: "/home/demo/" }],
		["home-many-trailing-slashes", { cwd: "/home/demo/dev", home: "/home/demo///" }],
		["sibling-prefix-not-home", { cwd: "/home/demo2/x", home: "/home/demo" }],
		["windows-separators", { cwd: "C:\\home\\demo\\x", home: "C:\\home\\demo" }],
		["windows-vs-posix-home", { cwd: "C:\\home\\demo\\x", home: "C:/home/demo" }],
		["windows-case-differs-not-shortened", { cwd: "c:\\home\\demo\\x", home: "C:\\home\\demo" }],
		["no-home", { cwd: "/srv/work" }],
		["empty-home", { cwd: "/srv/work", home: "" }],
		["empty-cwd", { cwd: "", home: "/home/demo" }],
		["no-cwd", { home: "/home/demo" }],
		["cwd-null-home-null", { cwd: null, home: null }],
		["root-home", { cwd: "/x", home: "/" }],
		["backslash-cwd-no-home", { cwd: "a\\b" }],
	].map(([id, session]) => ({ id, session }));
	shortPathCases.push({ id: "session-null", session: null }, { id: "session-empty", session: {} });

	const placeCases = [
		["all-parts", { provider: "omp", repo: "docent", branch: "main", host: "book" }],
		["no-host-hide", { provider: "claude", host: null }, { showHost: false }],
		["this-computer-shown", { provider: "omp", repo: "docent", branch: "main", host: null }],
		["this-computer-empty-host-string", { provider: "omp", host: "" }],
		["host-hidden-by-option", { provider: "omp", repo: "r", host: "book" }, { showHost: false }],
		["unknown-agent-label", { provider: "zeta", repo: "r" }],
		["missing-agent", { repo: "r", branch: "b" }],
		["only-branch", { branch: "feature/x" }, { showHost: false }],
		["empty-everything-hidden", {}, { showHost: false }],
		["empty-everything-shown", {}],
		["options-empty-object", { provider: "pi", host: "book" }, {}],
	].map(([id, session, options]) => ({ id, session, ...(options ? { options } : {}) }));
	placeCases.push({ id: "session-null-hidden", session: null, options: { showHost: false } }, { id: "session-null-shown", session: null });

	return [
		{ file: "is-working.json", name: "session-view/is-working", operation: "is-working", input: { cases: isWorkingCases } },
		{ file: "choices-at.json", name: "session-view/choices-at", operation: "choices-at", input: { cases: choicesCases } },
		{ file: "drill.json", name: "session-view/drill", operation: "drill", input: { cases: drillCases } },
		{ file: "short-path.json", name: "session-view/short-path", operation: "short-path", input: { cases: shortPathCases } },
		{ file: "session-place-parts.json", name: "session-view/session-place-parts", operation: "session-place-parts", input: { cases: placeCases } },
		{
			file: "labels.json",
			name: "session-view/labels",
			operation: "labels",
			input: {
				agentIds: ["omp", "claude", "codex", "antigravity", "gemini", "pi", "zeta", "", null, "가나"],
				keys: ["", "book", "가나", "omp"],
				sessions: [
					{ id: "full", session: { provider: "omp", host: "book", repo: "docent", auto: "bot" } },
					{ id: "no-auto", session: { provider: "claude" } },
					{ id: "auto-empty", session: { auto: "" } },
					{ id: "empty", session: {} },
					{ id: "null", session: null },
				],
				lists: [
					{ id: "none", sessions: [] },
					{ id: "all-local", sessions: [{ host: null }, { host: "" }, {}] },
					{ id: "one-remote", sessions: [{ host: null }, { host: "book" }] },
					{ id: "null-entry", sessions: [null, { host: null }] },
				],
			},
		},
	];
}

export function buildGoldens() {
	return buildSpecs().map(({ file, ...rest }) => {
		const input = plain(rest.input);
		return { file, doc: { ...rest, input, expected: EVALUATORS[rest.operation](input) } };
	});
}

async function syncFiles(outDir, items, check) {
	const want = new Set(items.map((item) => item.file));
	const diffs = [];
	for (const { file, doc } of items) {
		const path = join(outDir, file);
		const text = `${JSON.stringify(doc, null, 2)}\n`;
		if (check) {
			const got = await readFile(path, "utf8").catch(() => null);
			if (got !== text) diffs.push(`${got === null ? "missing" : "changed"}: ${relative(ROOT, path)}`);
		} else {
			await mkdir(dirname(path), { recursive: true });
			await writeFile(path, text, "utf8");
		}
	}
	if (check) for (const name of await readdir(outDir).catch(() => [])) if (name.endsWith(".json") && !want.has(name)) diffs.push(`extra: ${relative(ROOT, join(outDir, name))}`);
	return diffs;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
	const check = process.argv.includes("--check");
	const items = buildGoldens();
	const diffs = await syncFiles(OUT_DIR, items, check);
	if (diffs.length) {
		for (const line of diffs) console.error(line);
		process.exit(1);
	}
	console.log(`session-view: ${check ? "" : "wrote "}${items.length} golden files${check ? " up to date" : ""}`);
}
