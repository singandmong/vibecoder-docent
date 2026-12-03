#!/usr/bin/env node
// session-place 골든 생성기 (계획 §3.1, §5.4): 세션이 사람 세션인지 자동 실행인지 경로와 크기로 가르는 규칙.
// 기대값은 app/session-place.mjs 의 실제 0.x export 호출 결과다. now, home, platform 을 모두 입력으로 받는다.
// 기본 규칙 자체가 /tmp, /var/folders 같은 고정 경로라 이 골든에도 그 글자가 남는다. 합성 HOME 은 /home/demo 다.
// CLI: node scripts/golden/session-place.mjs [--check]
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { PROBE_IDLE_MS, PROBE_MAX_BYTES, autoKindOf, cleanSessionRules } from "../../app/session-place.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/session-place");

const plain = (value) => JSON.parse(JSON.stringify(value ?? null));

export const EVALUATORS = {
	"auto-kind": (input) => plain({
		cases: input.cases.map((c) => ({ id: c.id, result: autoKindOf(c.session, c.options) })),
	}),
	"clean-rules": (input) => plain({
		cases: input.cases.map((c) => {
			const logs = [];
			return { id: c.id, result: cleanSessionRules(c.value, { log: (line) => logs.push(line) }), logs };
		}),
	}),
	constants: () => plain({ PROBE_MAX_BYTES, PROBE_IDLE_MS }),
};

const HOME = "/home/demo";
const NOW = Date.parse("2026-12-02T00:00:00Z");
const iso = (agoMs) => new Date(NOW - agoMs).toISOString();
const QUIET = iso(11 * 60_000);

/** 사례 한 건: cwd 와 덧붙일 세션 필드, 옵션. 기본은 macOS, 조용히 11분 지난 1000바이트 세션. */
const k = (id, cwd, extra = {}, options = {}) => ({
	id,
	session: { cwd, bytes: 1000, updated: QUIET, ...extra },
	options: { home: HOME, now: NOW, platform: "darwin", ...options },
});

function buildSpecs() {
	const botPaths = ["~/.orca/bots/a", "~/.orca/bots", "~/orca/workspaces", "~/orca/workspaces/r/b", "~/Library/Application Support/orca/bots/x", "~/.hermes", "~/.hermes/deep/er/dir", "~/.grokbot/s"];
	const humanNear = ["~/orca-docs", "~/orca", "~/orca/workspaces-old", "~/.hermes2", "/home/other/.hermes", "~/.orca/skills", "~/work", "~/.orca/bots-extra"];
	const expand = (p) => p.replace("~", HOME);

	const rule = [
		{ path: "~/.hermes/mine/**", auto: null },
		{ path: "~/work/**/auto/*", auto: "orchestration" },
		{ path: "/srv/*/jobs", auto: "worker" },
		{ path: "~/.hermes/**", auto: "worker" },
	];
	const probeRules = [{ path: "~/scratch/**", auto: "probe" }, { path: "~/mine/**", auto: null }, { path: "~/big/**", auto: "probe" }];

	const cases = [
		...botPaths.map((p) => k(`bot:${p}`, expand(p))),
		...humanNear.map((p) => k(`near-miss:${p}`, expand(p))),
		// 임시 경로와 macOS 의 /private 접두사
		k("worker:var-folders", "/var/folders/ab/T/x"),
		k("worker:private-var-folders-trailing-slash", "/private/var/folders/ab/T/x/"),
		k("worker:var-folders-itself", "/var/folders"),
		k("human:var-foldersX", "/var/foldersX/a"),
		k("human:private-tmpx-not-folded", "/private/tmpx"),
		k("human:private-only", "/private"),
		k("home-under-private-var", "/var/folders/a", {}, { home: "/private/var/folders/h" }),
		k("bot-home-under-var-cwd-private", "/private/var/folders/h/.hermes", {}, { home: "/var/folders/h" }),
		k("probe:private-tmp", "/private/tmp/x"),
		k("probe:double-slashes", "//tmp//x//"),
		// auto 필드, herdr, cwd 없음
		k("no-cwd-null", null),
		k("no-cwd-empty", ""),
		k("no-cwd-auto-worker", undefined, { auto: "worker" }),
		...["bot", "worker", "orchestration", "probe"].map((a) => k(`auto-kept:${a}`, `${HOME}/work`, { auto: a })),
		k("auto-overrides-path", `${HOME}/.hermes`, { auto: "worker" }),
		k("auto-unknown-ignored", `${HOME}/work`, { auto: "nonsense" }),
		k("auto-empty-ignored", `${HOME}/work`, { auto: "" }),
		k("auto-unknown-then-path-rule", `${HOME}/.hermes`, { auto: "robot" }),
		...[`${HOME}/.hermes`, "/var/folders/a", "/tmp/a"].map((p) => k(`herdr-is-human:${p}`, p, { herdr: { number: 1 } })),
		k("herdr-with-auto-field", `${HOME}/work`, { auto: "bot", herdr: { number: 1 } }),
		// probe 조건
		...["/tmp", "/tmp/x", `${HOME}/tmp/x`, HOME, `${HOME}/`, `${HOME}/Documents/CODEX/2026-12-01`, `${HOME}/Documents/CODEX/d/sub`, `${HOME}/Library/Application Support/Claude/scratch-workspaces/a`]
			.map((p) => k(`probe:${p}`, p)),
		...[`${HOME}/x`, `${HOME}/Documents/CODEX`, `${HOME}/tmpx`, "/tmpx", `${HOME}/work/tmp`].map((p) => k(`human:${p}`, p)),
		k("probe-bytes-32768", "/tmp/x", { bytes: 32 * 1024 }),
		k("probe-bytes-32767", "/tmp/x", { bytes: 32 * 1024 - 1 }),
		k("probe-bytes-0", "/tmp/x", { bytes: 0 }),
		k("probe-codex-175000", HOME, { provider: "codex", bytes: 175_000 }),
		k("probe-codex-262143", HOME, { provider: "codex", bytes: 256 * 1024 - 1 }),
		k("probe-codex-262144", HOME, { provider: "codex", bytes: 256 * 1024 }),
		k("probe-claude-uses-default-limit", HOME, { provider: "claude", bytes: 175_000 }),
		k("probe-unknown-provider-default", "/tmp/x", { provider: "zeta", bytes: 1000 }),
		k("probe-idle-600000-not-enough", "/tmp/x", { updated: iso(10 * 60_000) }),
		k("probe-idle-600001", "/tmp/x", { updated: iso(10 * 60_000 + 1) }),
		k("probe-updated-future", "/tmp/x", { updated: iso(-60_000) }),
		k("probe-updated-offset-quiet", "/tmp/x", { updated: "2026-12-01T20:00:00+09:00" }),
		k("probe-bytes-missing", "/tmp/x", { bytes: undefined }),
		k("probe-updated-missing", "/tmp/x", { updated: undefined }),
		k("probe-updated-garbage", "/tmp/x", { updated: "garbage" }),
		k("tilde-cwd-expanded-bot", "~/.hermes"),
		k("probe-tilde-cwd-home-itself", "~"),
		// 대소문자와 플랫폼
		k("fold-darwin", "/HOME/Demo/.Hermes"),
		k("fold-linux-case-sensitive", "/HOME/Demo/.Hermes", {}, { platform: "linux" }),
		k("linux-exact-case", `${HOME}/.hermes`, {}, { platform: "linux" }),
		k("linux-tmp-probe", "/tmp/x", {}, { platform: "linux" }),
		k("fold-win32-backslashes", "C:\\Home\\Demo\\.Hermes\\a", {}, { home: "c:\\home\\demo", platform: "win32" }),
		k("win32-forward-slash-cwd-bot", "C:/home/demo/.hermes/a", {}, { home: "C:\\home\\demo", platform: "win32" }),
		k("win32-drive-not-var-folders", "D:\\var\\folders\\a", {}, { platform: "win32" }),
		// 사용자 규칙
		...[
			["mine-null-beats-default", `${HOME}/.hermes/mine/a`],
			["other-hermes-worker", `${HOME}/.hermes/other`],
			["work-auto-star", `${HOME}/work/auto/x`],
			["work-auto-star-deep-prefix", `${HOME}/work/a/b/auto/x`],
			["work-auto-star-too-deep", `${HOME}/work/auto/x/y`],
			["srv-star", "/srv/a/jobs"],
			["srv-star-too-deep", "/srv/a/b/jobs"],
			["falls-to-default", `${HOME}/.grokbot`],
			["mine-null-ignores-size", `${HOME}/.hermes/mine/a`, { bytes: 999_999 }],
			["mine-null-ignores-fresh", `${HOME}/.hermes/mine/a`, { updated: iso(0) }],
		].map(([id, cwd, extra]) => k(`rules:${id}`, cwd, extra, { rules: rule })),
		k("rules:first-match-wins-over-later-null", `${HOME}/.hermes/mine/a`, {}, { rules: [{ path: "~/.hermes/**", auto: "worker" }, { path: "~/.hermes/mine/**", auto: null }] }),
		k("rules:rule-with-extra-keys-still-applies", `${HOME}/x/a`, {}, { rules: [{ path: "~/x/**", auto: "bot", note: "kept" }] }),
		k("rules:double-star-root", "/anything/at/all", {}, { rules: [{ path: "**", auto: "worker" }] }),
		k("rules:double-star-prefix", "/a/b/logs", {}, { rules: [{ path: "**/logs", auto: "bot" }] }),
		k("rules:double-star-matches-zero", "/logs", {}, { rules: [{ path: "**/logs", auto: "bot" }] }),
		k("rules:exact-no-trailing-star", `${HOME}/exact`, {}, { rules: [{ path: "~/exact", auto: "bot" }] }),
		k("rules:exact-does-not-match-child", `${HOME}/exact/child`, {}, { rules: [{ path: "~/exact", auto: "bot" }] }),
		k("rules:trailing-slash-in-rule", `${HOME}/exact`, {}, { rules: [{ path: "~/exact/", auto: "bot" }] }),
		k("rules:darwin-fold-rule-case", `${HOME}/exact`, {}, { rules: [{ path: "~/EXACT", auto: "bot" }] }),
		k("rules:linux-fold-rule-case-miss", `${HOME}/exact`, {}, { rules: [{ path: "~/EXACT", auto: "bot" }], platform: "linux" }),
		k("rules:windows-drive-rule", "C:\\work\\a\\b", {}, { home: "C:\\home\\demo", platform: "win32", rules: [{ path: "C:\\work\\**", auto: "worker" }] }),
		k("rules:herdr-beats-rules", `${HOME}/.hermes/other`, { herdr: { number: 2 } }, { rules: rule }),
		k("rules:provider-auto-beats-rules", `${HOME}/.hermes/mine/a`, { auto: "bot" }, { rules: rule }),
		k("rules:rule-star-matches-one-segment-only", `${HOME}/a/b`, {}, { rules: [{ path: "~/a/*", auto: "bot" }] }),
		k("rules:rule-star-not-zero-segments", `${HOME}/a`, {}, { rules: [{ path: "~/a/*", auto: "bot" }] }),
		// 사용자 probe 규칙
		...[
			["scratch-probe", `${HOME}/scratch/a`],
			["scratch-big", `${HOME}/scratch/a`, { bytes: 32 * 1024 }],
			["scratch-just-under", `${HOME}/scratch/a`, { bytes: 32 * 1024 - 1 }],
			["scratch-codex", `${HOME}/scratch/a`, { bytes: 200_000, provider: "codex" }],
			["scratch-not-quiet", `${HOME}/scratch/a`, { updated: iso(10 * 60_000) }],
			["mine-null-human", `${HOME}/mine/a`],
			["mine-null-tiny", `${HOME}/mine/a`, { bytes: 0 }],
			["big-probe-too-large", `${HOME}/big/a`, { bytes: 300_000 }],
			["scratch-itself", `${HOME}/scratch`],
		].map(([id, cwd, extra]) => k(`probe-rules:${id}`, cwd, extra, { rules: probeRules })),
		k("probe-rules:user-null-over-default-probe", "/tmp/x", {}, { rules: [{ path: "/tmp/**", auto: null }] }),
		k("probe-rules:user-bot-over-default-probe", "/tmp/x", {}, { rules: [{ path: "/tmp/**", auto: "bot" }] }),
	];

	const bad = [null, "x", { path: "", auto: "bot" }, { path: "relative", auto: "bot" }, { path: "~/b", auto: "robot" }, { path: "~/c" }, { path: 3, auto: "bot" }];
	const good = [{ path: "~/a/**", auto: "bot" }, { path: "~", auto: null }];
	const ruleCases = [
		{ id: "good-all-kept", value: good },
		{ id: "mixed-keeps-good-logs-once", value: [...good, ...bad] },
		{ id: "all-bad", value: bad },
		{ id: "empty-array", value: [] },
		{ id: "absent", },
		{ id: "null", value: null },
		{ id: "object-not-array", value: { path: "~/a" } },
		{ id: "string-not-array", value: "~/a" },
		{ id: "number-zero-not-array", value: 0 },
		{ id: "false-not-array", value: false },
		{ id: "path-prefixes", value: [
			{ path: "~", auto: "bot" }, { path: "~/a", auto: "bot" }, { path: "~\\a", auto: "bot" }, { path: "~x", auto: "bot" },
			{ path: "/abs", auto: "worker" }, { path: "\\abs", auto: "worker" }, { path: "**", auto: "probe" }, { path: "**/x", auto: "probe" },
			{ path: "C:\\x", auto: "bot" }, { path: "c:/x", auto: "bot" }, { path: "C:x", auto: "bot" }, { path: "1:/x", auto: "bot" },
			{ path: "*", auto: "bot" }, { path: " ~/a", auto: "bot" },
		] },
		{ id: "auto-kinds", value: [
			{ path: "~/a", auto: "bot" }, { path: "~/a", auto: "worker" }, { path: "~/a", auto: "orchestration" }, { path: "~/a", auto: "probe" },
			{ path: "~/a", auto: null }, { path: "~/a", auto: "human" }, { path: "~/a", auto: "" }, { path: "~/a", auto: 0 }, { path: "~/a", auto: false },
		] },
		{ id: "extra-keys-preserved-and-order", value: [{ auto: "bot", path: "~/a", note: "x" }, [], [["~/a", "bot"]], true, 1] },
		{ id: "duplicates-kept", value: [{ path: "~/a", auto: "bot" }, { path: "~/a", auto: "bot" }] },
	];

	return [
		{ file: "auto-kind.json", name: "session-place/auto-kind", operation: "auto-kind", input: { cases } },
		{ file: "clean-rules.json", name: "session-place/clean-rules", operation: "clean-rules", input: { cases: ruleCases } },
		{ file: "constants.json", name: "session-place/constants", operation: "constants", input: {} },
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
	console.log(`session-place: ${check ? "" : "wrote "}${items.length} golden files${check ? " up to date" : ""}`);
}
