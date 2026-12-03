#!/usr/bin/env node
// 0.x(Node) 와 1.0(Rust 등 DOCENT_BIN) 의 전사·HTTP API 동등성 검사 도구 (계획 §5.7).
//   파일 방식: node scripts/parity-diff.mjs files --bin <DOCENT_BIN> <세션 파일|폴더>...
//   HTTP 방식: node scripts/parity-diff.mjs http --a <URL> --b <URL>
//              node scripts/parity-diff.mjs http --home <복사본> [--docent-home <경로>] --bin <DOCENT_BIN>
// 출력에는 개수와 id 만 담는다(전사 본문, 경로 내용, 비밀값 출력 금지). 불일치가 있으면 종료 코드 1.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { readdir, realpath, stat } from "node:fs/promises";
import { createServer } from "node:net";
import { homedir } from "node:os";
import { dirname, join, resolve, sep } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { isDeepStrictEqual, parseArgs as nodeParseArgs } from "node:util";
import { antigravityProvider } from "../app/antigravity.mjs";
import { localProviders } from "../app/catalog.mjs";
import { ompCommand } from "../app/omp-bin.mjs";
import { claudeAdapter } from "./transcript-claude.mjs";
import { codexAdapter } from "./transcript-codex.mjs";
import { geminiAdapter } from "./transcript-gemini.mjs";
import { ompAdapter } from "./transcript-omp.mjs";
import { piAdapter } from "./transcript-pi.mjs";

const SCRIPTS_DIR = dirname(fileURLToPath(import.meta.url));
const ROOT = dirname(SCRIPTS_DIR);
const ADAPTERS = [ompAdapter, piAdapter, claudeAdapter, codexAdapter, geminiAdapter];
const FILE_HOSTS = new Set(ADAPTERS.map((a) => a.id));
const ALL_HOSTS = new Set([...FILE_HOSTS, "antigravity"]);
const ANTIGRAVITY_SOURCES = [
	["ide", ".gemini/antigravity"],
	["cli", ".gemini/antigravity-cli"],
];
const ANTIGRAVITY_DB = /^([A-Za-z0-9_-]{8,64})\.db$/;
const CONCURRENCY = 2;
const HTTP_TIMEOUT_MS = 30_000;
const STARTUP_TIMEOUT_MS = 15_000;
// 시작한 서버 자식 프로세스. 신호로 끝날 때 남기지 않으려고 모아 둔다.
const children = new Set();

const USAGE = [
	"usage: node scripts/parity-diff.mjs files --bin <DOCENT_BIN> [--host <host>] [--json] <세션 파일|폴더>...",
	"       node scripts/parity-diff.mjs http --a <URL> --b <URL> [--json]",
	"       node scripts/parity-diff.mjs http --home <복사본> [--docent-home <경로>] --bin <DOCENT_BIN> [--json]",
].join("\n");

/** 순서를 지키며 limit 개씩 동시에 처리한다. */
async function mapLimit(items, limit, fn) {
	const out = new Array(items.length);
	let next = 0;
	await Promise.all(Array.from({ length: Math.min(limit, items.length) }, async () => {
		while (next < items.length) {
			const i = next++;
			out[i] = await fn(items[i]);
		}
	}));
	return out;
}

const sha256Text = (text) => createHash("sha256").update(text, "utf8").digest("hex");
const shortIdHash = (value) => createHash("sha256").update(value, "utf8").digest("hex").slice(0, 12);
const toPosix = (p) => p.split(sep).join("/");
const resolveBin = (bin) => (bin.includes("/") || bin.includes("\\") ? resolve(bin) : bin);
const homePrefix = (absPath, idx) => {
	if (idx === 0) return sep;
	const prefix = absPath.slice(0, idx);
	return prefix.endsWith(":") ? `${prefix}${sep}` : prefix;
};

/** 프로세스 stdout 을 메모리에 쌓지 않고 바로 sha256 으로 계산한다. stderr 은 버린다. */
function runHashed(command, args) {
	return new Promise((done) => {
		const hash = createHash("sha256");
		let stdoutBytes = 0;
		let settled = false;
		const finish = (result) => {
			if (settled) return;
			settled = true;
			done(result);
		};
		let child;
		try {
			child = spawn(command, args, { stdio: ["ignore", "pipe", "ignore"] });
		} catch {
			return finish({ code: 1, sha256: null, stdoutBytes: 0 });
		}
		child.stdout.on("data", (chunk) => {
			stdoutBytes += chunk.length;
			hash.update(chunk);
		});
		child.on("error", () => finish({ code: 1, sha256: null, stdoutBytes }));
		child.on("close", (code, signal) => finish({ code: code ?? (signal ? 1 : 0), sha256: hash.digest("hex"), stdoutBytes }));
	});
}

// 문서화된 Antigravity 미지원: 종료 코드 2 이고 stdout 이 비어 있다.
const isUnsupportedAntigravity = (res) => res.code === 2 && res.stdoutBytes === 0;

// ───────── 파일 방식: 0.x 규칙(app/catalog.mjs, app/antigravity.mjs)으로 호스트 판별·탐색 ─────────

function makeProviderCache() {
	const fileProviders = new Map();
	const agyProviders = new Map();
	return {
		fileProvider(adapter, home) {
			const key = `${adapter.id}\0${home}`;
			let p = fileProviders.get(key);
			if (!p) {
				p = localProviders([adapter], { home })[0];
				fileProviders.set(key, p);
			}
			return p;
		},
		antigravity(home) {
			if (!agyProviders.has(home)) {
				agyProviders.set(home, antigravityProvider({ home, placeOf: async () => null }));
			}
			return agyProviders.get(home);
		},
	};
}

/** adapter.dir 이 경로 안에 있으면 app/catalog.mjs 의 idOf 규칙으로 판별한다. */
async function detectByCatalog(absPath, cache) {
	const posix = toPosix(absPath);
	for (const adapter of ADAPTERS) {
		const marker = `/${adapter.dir}/`;
		const idx = posix.lastIndexOf(marker);
		if (idx < 0) continue;
		const home = homePrefix(absPath, idx);
		const sid = await cache.fileProvider(adapter, home).idOf(absPath);
		return { matchedRoot: true, target: sid ? { host: adapter.id, id: sid, path: absPath, home } : null };
	}
	return { matchedRoot: false, target: null };
}

/** Antigravity 대화 DB 경로(`<home>/.gemini/antigravity[-cli]/conversations/<uuid>.db`) 판별. */
async function detectAntigravity(absPath) {
	const posix = toPosix(absPath);
	for (const [source, dir] of ANTIGRAVITY_SOURCES) {
		const convMarker = `/${dir}/conversations/`;
		const convIdx = posix.lastIndexOf(convMarker);
		if (convIdx >= 0) {
			const rest = posix.slice(convIdx + convMarker.length);
			const m = !rest.includes("/") ? ANTIGRAVITY_DB.exec(rest) : null;
			if (!m) return { matchedRoot: true, target: null };
			const st = await stat(absPath).catch(() => null);
			if (!st?.isFile() || !st.size) return { matchedRoot: true, target: null };
			const home = homePrefix(absPath, convIdx);
			return { matchedRoot: true, target: { host: "antigravity", id: `antigravity:${source}/${m[1]}`, path: absPath, home } };
		}
		if (posix.includes(`/${dir}/`) || posix.endsWith(`/${dir}`)) {
			return { matchedRoot: true, target: null };
		}
	}
	return { matchedRoot: false, target: null };
}

async function detectFileTarget(absPath, cache, hostOverride) {
	const cat = await detectByCatalog(absPath, cache);
	if (cat.matchedRoot) {
		if (!cat.target) return null;
		return !hostOverride || cat.target.host === hostOverride ? cat.target : null;
	}
	const agy = await detectAntigravity(absPath);
	if (agy.matchedRoot) {
		if (!agy.target) return null;
		return !hostOverride || agy.target.host === hostOverride ? agy.target : null;
	}
	if (hostOverride) {
		const st = await stat(absPath).catch(() => null);
		if (!st?.isFile() || !st.size) return null;
		return { host: hostOverride, id: `${hostOverride}:file#${shortIdHash(absPath)}`, path: absPath, home: null };
	}
	return null;
}

function exit2(message) {
	const err = new Error(message);
	err.exitCode = 2;
	return err;
}

async function isDir(path) {
	const st = await stat(path).catch(() => null);
	return Boolean(st?.isDirectory());
}

/** HOME 루트면 알려진 제공자 폴더만, 아니면 폴더 전체를 걸으며 파일마다 0.x 규칙으로 판별한다. */
async function collectFromDirectory(absDir, cache, hostOverride) {
	const known = [...ADAPTERS.map((a) => a.dir), ...ANTIGRAVITY_SOURCES.map(([, d]) => d)];
	const roots = (await Promise.all(known.map(async (d) => ((await isDir(join(absDir, d))) ? join(absDir, d) : null)))).filter(Boolean);
	const out = [];
	const walk = async (dir) => {
		const entries = await readdir(dir, { withFileTypes: true }).catch(() => []);
		for (const entry of entries) {
			if (entry.name === ".git" || entry.name === "node_modules") continue;
			const full = join(dir, entry.name);
			if (entry.isDirectory()) await walk(full);
			else if (entry.isFile() && (entry.name.endsWith(".jsonl") || entry.name.endsWith(".db"))) {
				const target = await detectFileTarget(full, cache, hostOverride);
				if (target) out.push(target);
			}
		}
	};
	for (const start of roots.length ? roots : [absDir]) await walk(start);
	return out;
}

async function compareFiles({ bin, inputs, hostOverride = null }) {
	const cache = makeProviderCache();
	const byPath = new Map();
	const skippedIds = [];
	for (const input of inputs) {
		const abs = resolve(input);
		const st = await stat(abs).catch(() => null);
		if (!st) {
			throw exit2("입력 파일 또는 폴더를 찾을 수 없어요.");
		}
		if (st.isDirectory()) {
			for (const target of await collectFromDirectory(abs, cache, hostOverride)) {
				byPath.set(target.path, target);
			}
		} else if (st.isFile()) {
			const target = await detectFileTarget(abs, cache, hostOverride);
			if (target) byPath.set(target.path, target);
			else skippedIds.push(`unknown:file#${shortIdHash(abs)}`);
		}
	}

	const binPath = resolveBin(bin);
	const targets = [...byPath.values()].sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
	const results = await mapLimit(targets, CONCURRENCY, async (target) => {
		const binCmd = ompCommand(binPath, ["__transcript", target.host, target.path]);
		if (target.host === "antigravity") {
			const cand = await runHashed(binCmd.command, binCmd.args);
			if (isUnsupportedAntigravity(cand)) return { id: target.id, host: target.host, status: "skipped" };
			let refHash = null;
			try {
				refHash = sha256Text(await cache.antigravity(target.home).transcript(target.id));
			} catch {}
			const ok = refHash !== null && cand.code === 0 && refHash === cand.sha256;
			return { id: target.id, host: target.host, status: ok ? "matched" : "mismatched" };
		}

		const scriptPath = join(SCRIPTS_DIR, `transcript-${target.host}.mjs`);
		const [ref, cand] = await Promise.all([
			runHashed(process.execPath, [scriptPath, target.path]),
			runHashed(binCmd.command, binCmd.args),
		]);
		if (ref.code === 0 && cand.code === 0 && ref.sha256 === cand.sha256) {
			return { id: target.id, host: target.host, status: "matched" };
		}
		return { id: target.id, host: target.host, status: "mismatched" };
	});

	const mismatches = [];
	let matched = 0;
	for (const r of results) {
		if (r.status === "matched") matched++;
		else if (r.status === "skipped") skippedIds.push(r.id);
		else mismatches.push(r.id);
	}
	mismatches.sort();
	skippedIds.sort();
	return {
		mode: "files",
		total: matched + mismatches.length + skippedIds.length,
		matched,
		mismatched: mismatches.length,
		skipped: skippedIds.length,
		mismatches,
		skippedIds,
	};
}

// ───────── HTTP 방식: /api/sessions(open, herdr 제외), /api/transcript sha256, /api/evidence available ─────────

async function reservePort() {
	const server = createServer();
	server.listen(0, "127.0.0.1");
	await once(server, "listening");
	const { port } = server.address();
	await new Promise((done) => server.close(done));
	return port;
}

async function startServer({ command, args, home, docentHome }) {
	const port = await reservePort();
	const url = `http://127.0.0.1:${port}`;
	const child = spawn(command, args, {
		cwd: ROOT,
		env: {
			...process.env,
			DOCENT_NO_KEYRING: "1",
			HOME: home,
			USERPROFILE: home,
			DOCENT_HOME: docentHome,
			DOCENT_HOST: "127.0.0.1",
			DOCENT_PORT: String(port),
			DOCENT_PEERS: "",
			DOCENT_ON_LISTEN: "",
			TYPESAFE_API_KEY: "",
			DOCENT_TELEGRAM_TOKEN: "",
			DOCENT_TELEGRAM_API: "",
		},
		stdio: ["ignore", "ignore", "ignore"],
	});
	children.add(child);
	child.once("exit", () => children.delete(child));
	let startupError = false;
	child.on("error", () => { startupError = true; });

	const stop = async () => {
		if (child.exitCode !== null || child.signalCode !== null) return;
		const exited = once(child, "exit").catch(() => {});
		child.kill("SIGTERM");
		const timer = setTimeout(() => child.kill("SIGKILL"), 5000);
		await exited;
		clearTimeout(timer);
	};

	const deadline = Date.now() + STARTUP_TIMEOUT_MS;
	while (Date.now() < deadline) {
		if (startupError || child.exitCode !== null || child.signalCode !== null) {
			await stop();
			throw new Error("서버 프로세스를 시작하지 못했어요.");
		}
		const ok = await fetch(`${url}/api/health`, { signal: AbortSignal.timeout(1000) }).then((r) => r.ok).catch(() => false);
		if (ok) return { url, stop };
		await delay(40);
	}
	await stop();
	throw new Error("서버 준비를 기다리다 시간이 지났어요.");
}

async function fetchJson(url) {
	try {
		const res = await fetch(url, { signal: AbortSignal.timeout(HTTP_TIMEOUT_MS) });
		const body = await res.json().catch(() => null);
		return { status: res.status, body };
	} catch {
		return { status: 0, body: null };
	}
}

async function fetchHashed(url) {
	try {
		const res = await fetch(url, { signal: AbortSignal.timeout(HTTP_TIMEOUT_MS) });
		const hash = createHash("sha256");
		if (res.body) {
			for await (const chunk of res.body) hash.update(chunk);
		}
		return { status: res.status, sha256: hash.digest("hex") };
	} catch {
		return { status: 0, sha256: null };
	}
}

function stripSession(session) {
	if (!session || typeof session !== "object" || Array.isArray(session)) return session;
	const copy = { ...session };
	delete copy.open;
	delete copy.herdr;
	return copy;
}

function indexSessions(list) {
	const map = new Map();
	const duplicates = new Set();
	for (const item of list) {
		const id = typeof item?.id === "string" ? item.id : null;
		if (!id) {
			duplicates.add("unknown:session");
			continue;
		}
		if (map.has(id)) duplicates.add(id);
		map.set(id, stripSession(item));
	}
	return { map, duplicates };
}

async function compareHttpUrls(urlA, urlB) {
	const baseA = urlA.replace(/\/+$/, "");
	const baseB = urlB.replace(/\/+$/, "");

	// 1. /api/sessions (open, herdr 제외)
	const [sessResA, sessResB] = await Promise.all([
		fetchJson(`${baseA}/api/sessions?local=1`),
		fetchJson(`${baseB}/api/sessions?local=1`),
	]);
	const sessionMismatches = [];
	let sessionIds = [];
	let sessionMatched = 0;
	if (sessResA.status !== 200 || sessResB.status !== 200 || !Array.isArray(sessResA.body) || !Array.isArray(sessResB.body)) {
		sessionMismatches.push("/api/sessions");
	} else {
		const a = indexSessions(sessResA.body);
		const b = indexSessions(sessResB.body);
		const allIds = [...new Set([...a.map.keys(), ...b.map.keys(), ...a.duplicates, ...b.duplicates])].sort();
		sessionIds = [...new Set([...a.map.keys(), ...b.map.keys()])].sort();
		for (const id of allIds) {
			if (a.duplicates.has(id) || b.duplicates.has(id) || !a.map.has(id) || !b.map.has(id)) {
				sessionMismatches.push(id);
			} else if (!isDeepStrictEqual(a.map.get(id), b.map.get(id))) {
				sessionMismatches.push(id);
			} else {
				sessionMatched++;
			}
		}
	}

	// 2. 모든 /api/transcript 의 sha256
	const transcriptResults = await mapLimit(sessionIds, CONCURRENCY, async (id) => {
		const q = `?id=${encodeURIComponent(id)}`;
		const [resA, resB] = await Promise.all([
			fetchHashed(`${baseA}/api/transcript${q}`),
			fetchHashed(`${baseB}/api/transcript${q}`),
		]);
		const ok = resA.status >= 200 && resA.status < 500 && resA.status === resB.status && (resA.status !== 200 || resA.sha256 === resB.sha256);
		return { id, ok };
	});
	const transcriptMismatches = [];
	let transcriptMatched = 0;
	for (const r of transcriptResults) {
		if (r.ok) transcriptMatched++;
		else transcriptMismatches.push(r.id);
	}

	// 3. 저장된 모든 인용의 /api/evidence available
	const [profResA, profResB] = await Promise.all([
		fetchJson(`${baseA}/api/profiles`),
		fetchJson(`${baseB}/api/profiles`),
	]);
	const evidenceMismatches = [];
	let evidenceMatched = 0;
	if (profResA.status !== 200 || profResB.status !== 200 || !Array.isArray(profResA.body) || !Array.isArray(profResB.body)) {
		evidenceMismatches.push("/api/profiles");
	} else {
		const profileIds = [...new Set([...profResA.body, ...profResB.body].map((p) => p?.id).filter((id) => typeof id === "string" && id))].sort();
		const citations = new Map();
		const historyErrors = [];
		await mapLimit(profileIds, CONCURRENCY, async (profileId) => {
			const q = `?profileId=${encodeURIComponent(profileId)}`;
			const [histA, histB] = await Promise.all([
				fetchJson(`${baseA}/api/history${q}`),
				fetchJson(`${baseB}/api/history${q}`),
			]);
			if (histA.status !== 200 || histB.status !== 200 || !Array.isArray(histA.body) || !Array.isArray(histB.body)) {
				historyErrors.push(`/api/history:${profileId}`);
			}
			for (const res of [histA, histB]) {
				if (res.status !== 200 || !Array.isArray(res.body)) continue;
				for (const row of res.body) {
					for (const citation of row?.answer?.citations ?? []) {
						const ref = citation?.id;
						const sessionId = citation?.sessionId ?? row?.sessionId;
						if (typeof ref !== "string" || !ref || typeof sessionId !== "string" || !sessionId) continue;
						const key = `${profileId}\0${sessionId}\0${ref}`;
						if (!citations.has(key)) citations.set(key, { profileId, sessionId, ref });
					}
				}
			}
		});
		evidenceMismatches.push(...historyErrors.sort());
		const citationList = [...citations.values()].sort((a, b) =>
			a.profileId !== b.profileId ? (a.profileId < b.profileId ? -1 : 1)
				: a.sessionId !== b.sessionId ? (a.sessionId < b.sessionId ? -1 : 1)
				: a.ref < b.ref ? -1 : a.ref > b.ref ? 1 : 0,
		);
		const evidenceResults = await mapLimit(citationList, CONCURRENCY, async ({ profileId, sessionId, ref }) => {
			const q = `?id=${encodeURIComponent(sessionId)}&ref=${encodeURIComponent(ref)}&profileId=${encodeURIComponent(profileId)}`;
			const [evA, evB] = await Promise.all([
				fetchJson(`${baseA}/api/evidence${q}`),
				fetchJson(`${baseB}/api/evidence${q}`),
			]);
			const ok = evA.status >= 200 && evA.status < 500 && evA.status === evB.status && (
				evA.status !== 200 || (typeof evA.body?.available === "boolean" && evA.body.available === evB.body?.available)
			);
			return { id: `${profileId} ${sessionId} ${ref}`, ok };
		});
		for (const r of evidenceResults) {
			if (r.ok) evidenceMatched++;
			else evidenceMismatches.push(r.id);
		}
	}

	const sessionsTotal = sessionMatched + sessionMismatches.length;
	const transcriptsTotal = transcriptMatched + transcriptMismatches.length;
	const evidenceTotal = evidenceMatched + evidenceMismatches.length;
	return {
		mode: "http",
		sessions: { total: sessionsTotal, matched: sessionMatched, mismatched: sessionMismatches.length, mismatches: sessionMismatches },
		transcripts: { total: transcriptsTotal, matched: transcriptMatched, mismatched: transcriptMismatches.length, mismatches: transcriptMismatches },
		evidence: { total: evidenceTotal, matched: evidenceMatched, mismatched: evidenceMismatches.length, mismatches: evidenceMismatches },
		mismatched: sessionMismatches.length + transcriptMismatches.length + evidenceMismatches.length,
	};
}

async function compareHttpHome({ home, docentHome, bin }) {
	const absHome = resolve(home);
	if (!(await isDir(absHome))) throw exit2("HOME 복사본 폴더를 찾을 수 없어요.");
	const absDocentHome = docentHome ? resolve(docentHome) : join(absHome, ".docent");
	if ((await realpath(absHome)) === (await realpath(homedir())) || absDocentHome === join(homedir(), ".docent")) {
		throw exit2("--home 은 복사본이어야 해요.");
	}
	const binCmd = ompCommand(resolveBin(bin), ["serve"]);
	const servers = [];
	try {
		// ponytail: 포트 예약과 서버 시작 사이에 경쟁이 있을 수 있다. 실패하면 다시 실행.
		servers.push(await startServer({ command: process.execPath, args: [join(ROOT, "app/server.mjs")], home: absHome, docentHome: absDocentHome }));
		servers.push(await startServer({ command: binCmd.command, args: binCmd.args, home: absHome, docentHome: absDocentHome }));
		return await compareHttpUrls(servers[0].url, servers[1].url);
	} finally {
		await Promise.all(servers.map((server) => server.stop()));
	}
}

// ───────── 출력(개수와 id 만) 및 CLI ─────────

function formatReport(report, asJson) {
	if (asJson) return JSON.stringify(report, null, 2);
	if (report.mode === "files") {
		const lines = [
			"mode: files",
			`total: ${report.total}`,
			`matched: ${report.matched}`,
			`mismatched: ${report.mismatched}`,
			`skipped: ${report.skipped}`,
			...report.mismatches.map((id) => `mismatch: ${id}`),
			...report.skippedIds.map((id) => `skipped: ${id}`),
		];
		return lines.join("\n");
	}
	const lines = [
		"mode: http",
		`sessions: total=${report.sessions.total} matched=${report.sessions.matched} mismatched=${report.sessions.mismatched}`,
		`transcripts: total=${report.transcripts.total} matched=${report.transcripts.matched} mismatched=${report.transcripts.mismatched}`,
		`evidence: total=${report.evidence.total} matched=${report.evidence.matched} mismatched=${report.evidence.mismatched}`,
		`mismatched: ${report.mismatched}`,
		...report.sessions.mismatches.map((id) => `mismatch session: ${id}`),
		...report.transcripts.mismatches.map((id) => `mismatch transcript: ${id}`),
		...report.evidence.mismatches.map((id) => `mismatch evidence: ${id}`),
	];
	return lines.join("\n");
}

function parseCli(argv) {
	const { values, positionals } = nodeParseArgs({
		args: argv,
		allowPositionals: true,
		options: {
			bin: { type: "string" }, host: { type: "string" }, json: { type: "boolean" },
			a: { type: "string" }, b: { type: "string" }, home: { type: "string" }, "docent-home": { type: "string" },
		},
	});
	const [mode, ...inputs] = positionals;
	const bin = values.bin ?? process.env.DOCENT_BIN;
	const json = Boolean(values.json);
	if (mode === "files") {
		if (values.host && !ALL_HOSTS.has(values.host)) throw exit2("알 수 없는 호스트 이름이에요.");
		if (!bin) throw exit2("--bin <DOCENT_BIN> 이 필요해요.");
		if (!inputs.length) throw exit2("검사할 세션 파일이나 폴더가 필요해요.");
		return { mode, bin, host: values.host ?? null, json, inputs };
	}
	if (mode === "http" && !inputs.length) {
		const { a, b, home } = values;
		if ((a || b) && home) throw exit2("--a/--b 와 --home 은 함께 쓸 수 없어요.");
		if (a || b) {
			if (!a || !b) throw exit2("--a 와 --b 를 모두 지정해야 해요.");
			return { mode, a, b, json };
		}
		if (home) {
			if (!bin) throw exit2("--home 과 함께 --bin <DOCENT_BIN> 이 필요해요.");
			return { mode, home, docentHome: values["docent-home"], bin, json };
		}
		throw exit2("--a/--b 또는 --home 중 하나를 지정해야 해요.");
	}
	throw exit2("알 수 없는 방식이에요.");
}

async function main() {
	const argv = process.argv.slice(2);
	if (!argv.length || argv.includes("-h") || argv.includes("--help")) {
		console.log(USAGE);
		process.exit(0);
	}
	for (const sig of ["SIGINT", "SIGTERM"]) {
		process.once(sig, () => {
			for (const child of children) child.kill("SIGKILL");
			process.exit(130);
		});
	}
	let parsed;
	try {
		parsed = parseCli(argv);
	} catch (error) {
		console.error(`parity-diff: ${error.exitCode ? error.message : "잘못된 옵션이에요."}\n${USAGE}`);
		process.exit(2);
	}
	try {
		const report = parsed.mode === "files"
			? await compareFiles({ bin: parsed.bin, inputs: parsed.inputs, hostOverride: parsed.host })
			: parsed.home
				? await compareHttpHome({ home: parsed.home, docentHome: parsed.docentHome, bin: parsed.bin })
				: await compareHttpUrls(parsed.a, parsed.b);
		console.log(formatReport(report, parsed.json));
		process.exit(report.mismatched > 0 ? 1 : 0);
	} catch (error) {
		console.error(`parity-diff: ${error.message}`);
		process.exit(error.exitCode ?? 1);
	}
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
	await main();
}
