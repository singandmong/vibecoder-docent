// 빈 라우트와 HTTP 기본 계약을 서버 바깥에서 고정하는 시험 (계획 §3.2, §3.5, §3.6, §5.3).
import assert from "node:assert/strict";
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { request } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { createHash } from "node:crypto";
import { fixture } from "./omp-fixture.mjs";

const line = (value) => JSON.stringify(value) + "\n";

/** Host·Origin 등 fetch 로 바꿀 수 없는 헤더를 직접 넣어 보낸다. */
function rawRequest(port, { method = "GET", path, headers = {}, body } = {}) {
	return new Promise((resolve, reject) => {
		const req = request({ host: "127.0.0.1", port, path, method, headers }, (res) => {
			const chunks = [];
			res.on("data", (chunk) => chunks.push(chunk));
			res.on("end", () => {
				const text = Buffer.concat(chunks).toString("utf8");
				let json = null;
				try { json = JSON.parse(text); } catch {}
				resolve({ status: res.statusCode, headers: res.headers, text, json });
			});
		});
		req.on("error", reject);
		if (body !== undefined) req.write(body);
		req.end();
	});
}

/** learning.json 을 원하는 초기 상태로 덮어쓰고 서버를 재시작해 새 상태를 읽게 한다. */
async function writeLearning(f, patch) {
	const file = join(f.stateHome, "learning.json");
	const base = JSON.parse(await readFile(file, "utf8"));
	await writeFile(file, `${JSON.stringify({ ...base, ...patch })}\n`);
	await f.restart();
}

/** PATH 앞에 넣을 가짜 tailscale 실행 파일(POSIX 전용). */
async function fakeTailscaleDir(t, { ip = "127.0.0.1", statusOut = JSON.stringify({ Peer: {} }) } = {}) {
	const dir = await mkdtemp(join(tmpdir(), "docent-tailscale-bin-"));
	t.after(() => rm(dir, { recursive: true, force: true }));
	const bin = join(dir, "tailscale");
	const shQuote = (s) => `'${String(s).replaceAll("'", "'\\''")}'`;
	await writeFile(bin, `#!/bin/sh
if [ "$1" = "ip" ] && [ "$2" = "-4" ]; then
	printf '%s\\n' ${shQuote(ip)}
elif [ "$1" = "status" ] && [ "$2" = "--json" ]; then
	printf '%s' ${shQuote(statusOut)}
else
	exit 1
fi
`, { mode: 0o755 });
	return dir;
}

/** keyword-extractor.txt 호출에 유효한 JSON 을 돌려주는 가짜 omp. */
async function keywordExtractorOmp(t, responseJson) {
	const dir = await mkdtemp(join(tmpdir(), "docent-kw-omp-"));
	t.after(() => rm(dir, { recursive: true, force: true }));
	const bin = join(dir, "omp.mjs");
	await writeFile(bin, `const args = process.argv.slice(2);
const flag = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : null);
if (args[0] === "--version") {
	console.log("omp-kw-fixture 0.0.0");
} else if (args[0] === "models") {
	console.log(JSON.stringify({ models: [{ kind: "chat", provider: "fixture", id: "cheap", selector: "fixture/cheap", name: "Cheap" }] }));
} else if ((flag("--system-prompt") ?? "").endsWith("keyword-extractor.txt")) {
	process.stdout.write(${JSON.stringify(responseJson)});
} else {
	process.stdout.write("[]");
}
`);
	return bin;
}

test("GET/POST /api/host validates input, toggles tailscale share, and persists config.json", async (t) => {
	const tsDir = process.platform !== "win32" ? await fakeTailscaleDir(t, { ip: "127.0.0.1" }) : null;
	const f = await fixture(t, tsDir ? { env: { PATH: `${tsDir}:${process.env.PATH ?? ""}` } } : {});
	const initial = await fetch(`${f.address}/api/host`);
	assert.equal(initial.status, 200);
	assert.equal(initial.headers.get("cache-control"), "no-store");
	assert.deepEqual(await initial.json(), { tailscale: false, url: null });

	for (const bad of [{}, { tailscale: "true" }, { tailscale: 1 }, { tailscale: null }]) {
		const res = await f.api("/api/host", "POST", bad);
		assert.equal(res.status, 400, JSON.stringify(bad));
		assert.equal(typeof res.body.error, "string");
	}

	const off = await f.api("/api/host", "POST", { tailscale: false });
	assert.equal(off.status, 200);
	assert.deepEqual(off.body, { tailscale: false, url: null });
	const saved = JSON.parse(await readFile(join(f.stateHome, "config.json"), "utf8"));
	assert.equal(saved.tailscale, false);

	if (tsDir) {
		const port = new URL(f.address).port;
		const on = await f.api("/api/host", "POST", { tailscale: true });
		assert.equal(on.status, 200, JSON.stringify(on.body));
		assert.deepEqual(on.body, { tailscale: true, url: `http://127.0.0.1:${port}/` });
		assert.deepEqual((await f.api("/api/host")).body, { tailscale: true, url: `http://127.0.0.1:${port}/` });
		const savedOn = JSON.parse(await readFile(join(f.stateHome, "config.json"), "utf8"));
		assert.equal(savedOn.tailscale, true);
	}
});

test("GET /api/peers/discover enforces local-only guard and handles tailscale status", async (t) => {
	const emptyTs = process.platform !== "win32"
		? await fakeTailscaleDir(t, { statusOut: JSON.stringify({ Peer: { p1: { Online: false, OS: "macOS", DNSName: "off.tail.ts.net." } } }) })
		: null;
	const f = await fixture(t, emptyTs ? { env: { PATH: `${emptyTs}:${process.env.PATH ?? ""}` } } : {});
	const port = new URL(f.address).port;

	// 테일스케일 Host 또는 외부 Origin 으로 온 요청은 403 으로 거절한다.
	const remoteHost = await rawRequest(port, { path: "/api/peers/discover", headers: { host: "100.101.102.103:4747" } });
	assert.equal(remoteHost.status, 403);
	assert.equal(remoteHost.headers["cache-control"], "no-store");
	assert.equal(typeof remoteHost.json?.error, "string");

	const remoteOrigin = await rawRequest(port, {
		path: "/api/peers/discover",
		headers: { host: `127.0.0.1:${port}`, origin: "https://evil.example" },
	});
	assert.equal(remoteOrigin.status, 403);
	assert.equal(typeof remoteOrigin.json?.error, "string");

	if (emptyTs) {
		const found = await f.api("/api/peers/discover");
		assert.equal(found.status, 200);
		assert.deepEqual(found.body, []);

		// tailscale status --json 이 JSON 이 아니면 tailscaleStatus() 가 null 을 돌려 503 이 된다.
		const brokenTs = await fakeTailscaleDir(t, { statusOut: "not-json" });
		const fBroken = await fixture(t, { env: { PATH: `${brokenTs}:${process.env.PATH ?? ""}` } });
		const unavailable = await fBroken.api("/api/peers/discover");
		assert.equal(unavailable.status, 503);
		assert.equal(typeof unavailable.body.error, "string");
	}
});

test("GET/PATCH /api/learning and PATCH /api/profiles unknown-field behavior", async (t) => {
	const f = await fixture(t);
	assert.deepEqual((await f.api("/api/learning")).body, { items: [] });
	assert.equal((await f.api("/api/learning?profileId=no-such-profile")).status, 404);

	const record = {
		id: "rec-1",
		recordId: "rec-1",
		ts: "2026-01-01T00:05:00Z",
		profileId: "default",
		sessionId: f.sessionId,
		question: "SSE가 뭐야?",
		auto: false,
		sourceFingerprint: "fp-1",
		answer: { raw: "SSE(서버 단방향 스트림) 설명입니다.", difficulty: "NORMAL", citations: [] },
	};
	const item = {
		id: "item-1",
		profileId: "default",
		concept: "SSE",
		scope: "general",
		targets: ["code"],
		domains: ["backend"],
		status: "unresolved",
		unresolved: "재연결 조건",
		questionCount: 1,
		autoCount: 0,
		lastSeen: "2026-01-01T00:05:00Z",
		lastDoubt: "재연결 조건",
		explanations: [{ recordId: "rec-1", strategy: "비유", sourceChanged: false, repeated: false, relation: "new-incident" }],
		revisions: [],
	};
	await writeLearning(f, { records: [record], items: [item] });

	const listed = await f.api("/api/learning?profileId=default");
	assert.equal(listed.status, 200);
	assert.equal(listed.body.items.length, 1);
	assert.equal(listed.body.items[0].id, "item-1");
	assert.equal(listed.body.items[0].explanations[0].explanation, record.answer.raw);

	const patched = await f.api("/api/learning/item-1", "PATCH", { profileId: "default", status: "understood", unresolved: "" });
	assert.equal(patched.status, 200);
	assert.equal(patched.body.status, "understood");
	assert.equal(patched.body.unresolved, "");
	assert.equal(patched.body.revisions.length, 1);
	assert.equal(patched.body.revisions[0].reason, "explicit-feedback");
	assert.ok(patched.body.feedbackAt);

	// 잘못된 상태·너무 긴 unresolved·없는 항목·없는 프로필은 거절한다.
	assert.equal((await f.api("/api/learning/item-1", "PATCH", { status: "mastered" })).status, 400);
	assert.equal((await f.api("/api/learning/item-1", "PATCH", { status: "review", unresolved: "가".repeat(2001) })).status, 400);
	assert.equal((await f.api("/api/learning/no-such-item", "PATCH", { status: "understood" })).status, 404);
	assert.equal((await f.api("/api/learning/item-1", "PATCH", { profileId: "no-such-profile", status: "understood" })).status, 404);

	// 0.x 실제 동작 고정:
	// - PATCH /api/learning/:id 는 profileId/status/unresolved 만 읽고 모르는 필드를 무시하며 200 을 돌려준다(app/server.mjs:416-417).
	// - 반면 PATCH /api/profiles/:id 는 모르는 필드를 400 으로 거절한다(app/learning.mjs:55).
	const learningExtra = await f.api("/api/learning/item-1", "PATCH", { status: "review", unknownExtraField: 123 });
	assert.equal(learningExtra.status, 200);
	assert.equal(learningExtra.body.status, "review");
	assert.equal(Object.hasOwn(learningExtra.body, "unknownExtraField"), false);

	const profileExtra = await f.api("/api/profiles/default", "PATCH", { unknownExtraField: true });
	assert.equal(profileExtra.status, 400);
	assert.equal(typeof profileExtra.body.error, "string");
});

test("GET /api/evidence resolves saved citations, falls back when source changes, and isolates profiles", async (t) => {
	const f = await fixture(t);
	await f.appendSession({
		type: "assistant",
		uuid: "a1",
		timestamp: "2026-01-01T00:01:00Z",
		message: { role: "assistant", content: [{ type: "text", text: "검색 상태는 URL 쿼리에 보관해요." }] },
	});
	const md = await (await fetch(`${f.address}/api/transcript?id=${encodeURIComponent(f.sessionId)}`)).text();
	const meta = [...md.matchAll(/^<!-- docent-source (\{[^\n]*\}) -->\r?$/gm)].map((m) => JSON.parse(m[1])).find((m) => m.role === "assistant");
	assert.ok(meta, "assistant evidence frame must exist");
	const target = {
		id: `s_${createHash("sha256").update(JSON.stringify([f.sessionId, meta.key, meta.hash])).digest("hex").slice(0, 40)}`,
		label: ["에이전트", meta.timestamp].filter(Boolean).join(", "),
		excerpt: "검색 상태는 URL 쿼리에 보관해요.",
		role: "assistant",
		timestamp: meta.timestamp,
	};

	const fakeRef = `s_${"0".repeat(40)}`;
	assert.equal((await f.api(`/api/evidence?id=${encodeURIComponent(f.sessionId)}&ref=bad-ref`)).status, 400);
	assert.equal((await f.api(`/api/evidence?ref=${target.id}`)).status, 400);
	assert.equal((await f.api(`/api/evidence?id=${encodeURIComponent(f.sessionId)}&ref=${fakeRef}`)).status, 404);
	assert.equal((await f.api(`/api/evidence?id=${encodeURIComponent(f.sessionId)}&ref=${target.id}&profileId=nobody`)).status, 404);

	const other = (await f.api("/api/profiles", "POST", { name: "다른 사람" })).body;
	await writeLearning(f, {
		records: [{
			id: "ev-rec",
			recordId: "ev-rec",
			ts: "2026-01-01T00:02:00Z",
			profileId: "default",
			sessionId: f.sessionId,
			question: "어디에 저장해?",
			auto: false,
			answer: {
				raw: "URL 쿼리에 저장해요.",
				difficulty: "NORMAL",
				citations: [{ id: target.id, sessionId: f.sessionId, label: target.label, excerpt: target.excerpt, role: target.role, timestamp: target.timestamp }],
			},
		}],
	});

	// 원본이 그대로이면 available: true 와 앞뒤 문맥을 돌려준다.
	const live = await f.api(`/api/evidence?id=${encodeURIComponent(f.sessionId)}&ref=${target.id}&profileId=default`);
	assert.equal(live.status, 200);
	assert.equal(live.body.available, true);
	assert.equal(live.body.selected.id, target.id);
	assert.match(live.body.selected.text, /검색 상태는 URL 쿼리에 보관해요/);
	assert.ok(Array.isArray(live.body.before) && live.body.before.length >= 1);
	assert.ok(Array.isArray(live.body.after));

	// 다른 프로필은 default 가 저장한 근거를 열 수 없다.
	assert.equal((await f.api(`/api/evidence?id=${encodeURIComponent(f.sessionId)}&ref=${target.id}&profileId=${encodeURIComponent(other.id)}`)).status, 404);

	// 원본 파일이 사라지면 available: false 와 저장된 당시 발췌를 돌려준다.
	await rm(f.sessionFile);
	const fallback = await f.api(`/api/evidence?id=${encodeURIComponent(f.sessionId)}&ref=${target.id}&profileId=default`);
	assert.equal(fallback.status, 200);
	assert.equal(fallback.body.available, false);
	assert.equal(fallback.body.selected.id, target.id);
	assert.equal(fallback.body.selected.text, target.excerpt);
	assert.deepEqual(fallback.body.before, []);
	assert.deepEqual(fallback.body.after, []);
	assert.equal(typeof fallback.body.message, "string");
});

test("GET /api/sessions/resolve maps session file paths and rejects empty or outside files", async (t) => {
	const f = await fixture(t);
	const resolved = await f.api(`/api/sessions/resolve?path=${encodeURIComponent(f.sessionFile)}`);
	assert.equal(resolved.status, 200);
	assert.deepEqual(resolved.body, { id: f.sessionId });

	const emptyFile = join(dirname(f.sessionFile), "empty.jsonl");
	await writeFile(emptyFile, "");
	assert.equal((await f.api(`/api/sessions/resolve?path=${encodeURIComponent(emptyFile)}`)).status, 404);

	const outside = join(f.home, "outside.jsonl");
	await writeFile(outside, line({ type: "user", uuid: "x", message: { role: "user", content: "밖" } }));
	assert.equal((await f.api(`/api/sessions/resolve?path=${encodeURIComponent(outside)}`)).status, 404);

	assert.equal((await f.api("/api/sessions/resolve")).status, 404);
});

test("GET /api/glossary, GET /api/wiki, and POST /api/wiki/extract aggregate and extract terms", async (t) => {
	const f = await fixture(t);
	assert.deepEqual((await f.api("/api/glossary")).body, []);
	assert.deepEqual((await f.api("/api/wiki")).body, { entries: [], answers: {}, pending: 0 });
	assert.deepEqual((await f.api("/api/wiki/extract", "POST", { profileId: "default" })).body, { updated: 0 });
	assert.equal((await f.api("/api/glossary?profileId=nobody")).status, 404);
	assert.equal((await f.api("/api/wiki?profileId=nobody")).status, 404);
	assert.equal((await f.api("/api/wiki/extract", "POST", { profileId: "nobody" })).status, 404);

	await writeLearning(f, {
		records: [
			{
				id: "w1",
				recordId: "w1",
				ts: "2026-01-01T00:01:00Z",
				profileId: "default",
				sessionId: f.sessionId,
				question: "도플러가 뭐야?",
				auto: false,
				keywords: [{ term: "doppler", gloss: "옛 비밀값 도구" }],
				answer: { raw: "API(프로그램끼리 대화하는 약속)로 비밀값을 가져와요.", headline: "비밀값 관리" },
			},
			{
				id: "w2",
				recordId: "w2",
				ts: "2026-01-01T00:02:00Z",
				profileId: "default",
				sessionId: f.sessionId,
				question: "코드 예시 보여줘",
				auto: false,
				keywords: [{ term: "Doppler", gloss: "새 비밀값 관리 서비스" }],
				answer: { raw: "```js\nconst ok = true;\n```\n설정이 끝났어요.", headline: "설정 완료" },
			},
			{
				id: "w3",
				recordId: "w3",
				ts: "2026-01-01T00:03:00Z",
				profileId: "default",
				sessionId: f.sessionId,
				question: "토큰이 뭐야?",
				auto: false,
				answer: { raw: "토큰은 접근 열쇠예요.", headline: "토큰 뜻" },
			},
		],
	});

	const gloss = await f.api("/api/glossary?profileId=default");
	assert.equal(gloss.status, 200);
	const dopplerG = gloss.body.find((entry) => entry.term.toLowerCase() === "doppler");
	assert.equal(dopplerG.count, 2);
	assert.equal(dopplerG.gloss, "새 비밀값 관리 서비스");
	assert.ok(gloss.body.some((entry) => entry.term === "API" && entry.gloss === "프로그램끼리 대화하는 약속"));

	const wikiBefore = await f.api("/api/wiki?profileId=default");
	assert.equal(wikiBefore.status, 200);
	assert.equal(wikiBefore.body.pending, 1);
	assert.equal(wikiBefore.body.entries[0].term, "Doppler");
	assert.equal(wikiBefore.body.entries[0].count, 2);
	assert.equal(wikiBefore.body.entries[0].contexts[0].code.text, "const ok = true;");
	assert.deepEqual(Object.keys(wikiBefore.body.answers).sort(), ["w1", "w2"]);

	// 기본 픽스처 omp 는 keyword-extractor 에 '[]' 를 돌려주므로 서버가 502 로 거절한다.
	const badExtract = await f.api("/api/wiki/extract", "POST", { profileId: "default" });
	assert.equal(badExtract.status, 502);
	assert.equal(typeof badExtract.body.error, "string");

	// 유효한 JSON 을 돌려주는 가짜 omp 로 추출 성공 경로를 고정한다.
	const kwOmp = await keywordExtractorOmp(t, JSON.stringify({
		items: [{ id: "w3", keywords: [{ term: "token", gloss: "접근을 증명하는 열쇠" }] }],
	}));
	const fOk = await fixture(t, { env: { OMP_BIN: kwOmp } });
	await writeLearning(fOk, {
		records: [{
			id: "w3",
			recordId: "w3",
			ts: "2026-01-01T00:03:00Z",
			profileId: "default",
			sessionId: fOk.sessionId,
			question: "토큰이 뭐야?",
			auto: false,
			answer: { raw: "토큰은 접근 열쇠예요.", headline: "토큰 뜻" },
		}],
	});
	const extracted = await fOk.api("/api/wiki/extract", "POST", { profileId: "default" });
	assert.equal(extracted.status, 200);
	assert.deepEqual(extracted.body, { updated: 1 });
	const wikiAfter = await fOk.api("/api/wiki?profileId=default");
	assert.equal(wikiAfter.body.pending, 0);
	assert.deepEqual(wikiAfter.body.entries.map((entry) => entry.term), ["token"]);
	assert.deepEqual((await fOk.api("/api/wiki/extract", "POST", { profileId: "default" })).body, { updated: 0 });
});

test("GET /api/prefetch reflects profile autoExplain flag and rejects unknown profiles", async (t) => {
	const f = await fixture(t);
	const on = await f.api("/api/prefetch");
	assert.equal(on.status, 200);
	assert.deepEqual(on.body, { enabled: true, used: 0, queued: 0, limit: 5 });

	assert.equal((await f.api("/api/profiles/default", "PATCH", { autoExplain: false })).status, 200);
	assert.deepEqual((await f.api("/api/prefetch?profileId=default")).body, { enabled: false, used: 0, queued: 0, limit: 5 });
	assert.equal((await f.api("/api/prefetch?profileId=no-such-profile")).status, 404);
});

test("static asset allowlist, headers, MIME types, __DOCENT_VERSION__ replacement, and non-allowlisted 404", async (t) => {
	const f = await fixture(t);
	const { version } = (await f.api("/api/health")).body;
	assert.match(version, /^\d+\.\d+\.\d+$/);

	// 루트 index.html: no-cache + __DOCENT_VERSION__ 치환
	const rootRes = await fetch(`${f.address}/`);
	assert.equal(rootRes.status, 200);
	assert.equal(rootRes.headers.get("content-type"), "text/html; charset=utf-8");
	assert.equal(rootRes.headers.get("cache-control"), "no-cache");
	const html = await rootRes.text();
	assert.equal(html.includes("__DOCENT_VERSION__"), false);
	assert.equal(html.includes(version), true);

	// /favicon.svg: 허용 목록의 별도 라우트
	const favRes = await fetch(`${f.address}/favicon.svg`);
	assert.equal(favRes.status, 200);
	assert.equal(favRes.headers.get("content-type"), "image/svg+xml");
	assert.equal(favRes.headers.get("cache-control"), "no-cache");
	assert.ok((await favRes.text()).includes("<svg"));

	// STATIC_ASSETS 15개 전부: MIME(.mjs 는 text/javascript), 캐시(글꼴 7일, 나머지 no-cache), nosniff
	const expectedAssets = [
		["/assets/docent-markdown.js", "text/javascript; charset=utf-8", "no-cache"],
		["/assets/docent-markdown.css", "text/css; charset=utf-8", "no-cache"],
		["/assets/PretendardVariable.woff2", "font/woff2", "public, max-age=604800"],
		["/assets/Pretendard-LICENSE.txt", "text/plain; charset=utf-8", "no-cache"],
		["/mobile.css", "text/css; charset=utf-8", "no-cache"],
		["/mobile.mjs", "text/javascript; charset=utf-8", "no-cache"],
		["/conversations.mjs", "text/javascript; charset=utf-8", "no-cache"],
		["/transport.mjs", "text/javascript; charset=utf-8", "no-cache"],
		["/session-client.mjs", "text/javascript; charset=utf-8", "no-cache"],
		["/session-view.mjs", "text/javascript; charset=utf-8", "no-cache"],
		["/manifest.webmanifest", "application/manifest+json; charset=utf-8", "no-cache"],
		["/sw.js", "text/javascript; charset=utf-8", "no-cache"],
		["/offline.html", "text/html; charset=utf-8", "no-cache"],
		["/app-icon-192.png", "image/png", "no-cache"],
		["/app-icon-512.png", "image/png", "no-cache"],
	];
	assert.equal(expectedAssets.length, 15);
	for (const [path, mime, cache] of expectedAssets) {
		const res = await fetch(`${f.address}${path}`);
		assert.equal(res.status, 200, `${path} should be 200`);
		assert.equal(res.headers.get("content-type"), mime, `${path} MIME`);
		assert.equal(res.headers.get("cache-control"), cache, `${path} cache-control`);
		assert.equal(res.headers.get("x-content-type-options"), "nosniff", `${path} nosniff`);
		assert.ok((await res.arrayBuffer()).byteLength > 0, `${path} non-empty`);
	}

	// 허용 목록 밖 파일은 404
	for (const blocked of ["/server.mjs", "/store.mjs", "/index.html", "/markdown.jsx", "/assets/terminal-cjk.js", "/package.json", "/nonexistent"]) {
		const res = await fetch(`${f.address}${blocked}`);
		assert.equal(res.status, 404, `${blocked} must be 404`);
		assert.deepEqual(await res.json(), { error: "not found" });
	}

	// fetch 는 `..` 를 미리 정리하므로 원시 요청으로 보낸다.
	const port = new URL(f.address).port;
	for (const path of ["/../package.json", "/assets/../server.mjs", "/assets/%2e%2e/server.mjs"]) {
		const res = await rawRequest(port, { path });
		assert.equal(res.status, 404, `${path} must be 404`);
	}
});

test("/api/* no-store header, 413 body > 64KiB, 415 wrong content-type, 400 broken/non-object JSON and bad URI", async (t) => {
	const f = await fixture(t);
	const port = new URL(f.address).port;

	// /api/* 는 성공과 오류 응답 모두 cache-control: no-store 를 붙인다.
	for (const path of ["/api/health", "/api/sessions", "/api/does-not-exist"]) {
		const res = await fetch(`${f.address}${path}`);
		assert.equal(res.headers.get("cache-control"), "no-store", `${path} no-store`);
	}

	// 415: application/json 이 아닌 타입 또는 타입 없음
	for (const contentType of ["text/plain", "application/x-www-form-urlencoded", null]) {
		const headers = { host: `127.0.0.1:${port}`, ...(contentType ? { "content-type": contentType } : {}) };
		const res = await rawRequest(port, { method: "POST", path: "/api/profiles", headers, body: JSON.stringify({ name: "x" }) });
		assert.equal(res.status, 415, `content-type=${contentType}`);
		assert.equal(res.headers["cache-control"], "no-store");
		assert.equal(typeof res.json?.error, "string");
	}

	// 413: 본문 64KiB 초과는 413, 정확히 64KiB 이하는 413 이 아니다.
	const exact64k = `{"name":"${"a".repeat(64 * 1024 - 11)}"}`;
	assert.equal(Buffer.byteLength(exact64k), 64 * 1024);
	const atLimit = await rawRequest(port, {
		method: "POST",
		path: "/api/profiles",
		headers: { host: `127.0.0.1:${port}`, "content-type": "application/json" },
		body: exact64k,
	});
	// 이름 길이 제한(80자)으로 400 이지만 413(본문 초과)은 아니다.
	assert.equal(atLimit.status, 400);

	const over64k = `{"name":"${"a".repeat(64 * 1024 - 10)}"}`;
	assert.equal(Buffer.byteLength(over64k), 64 * 1024 + 1);
	const tooLarge = await rawRequest(port, {
		method: "POST",
		path: "/api/profiles",
		headers: { host: `127.0.0.1:${port}`, "content-type": "application/json" },
		body: over64k,
	});
	assert.equal(tooLarge.status, 413);
	assert.equal(tooLarge.headers["cache-control"], "no-store");
	assert.equal(typeof tooLarge.json?.error, "string");

	// 400: 깨진 JSON 과 객체가 아닌 JSON
	for (const payload of ["{broken", "", "[]", "null", "42", '"text"']) {
		const res = await rawRequest(port, {
			method: "POST",
			path: "/api/profiles",
			headers: { host: `127.0.0.1:${port}`, "content-type": "application/json" },
			body: payload,
		});
		assert.equal(res.status, 400, `payload=${payload}`);
		assert.equal(res.headers["cache-control"], "no-store");
		assert.equal(typeof res.json?.error, "string");
	}

	// 400: 깨진 퍼센트 인코딩 (URIError)
	const badUri = await rawRequest(port, {
		method: "PATCH",
		path: "/api/profiles/%E0%A4%A",
		headers: { host: `127.0.0.1:${port}`, "content-type": "application/json" },
		body: JSON.stringify({ name: "ok" }),
	});
	assert.equal(badUri.status, 400);
	assert.equal(typeof badUri.json?.error, "string");
});

test("HOME and DOCENT_HOME stay separated: sessions come from HOME, state writes go to DOCENT_HOME", async (t) => {
	const sessionsHome = await mkdtemp(join(tmpdir(), "docent-sep-home-"));
	const docentHome = await mkdtemp(join(tmpdir(), "docent-sep-state-"));
	t.after(async () => {
		await rm(sessionsHome, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 });
		await rm(docentHome, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 });
	});

	// HOME 쪽에만 실제 세션, DOCENT_HOME 쪽에는 미끼 세션을 둔다.
	const realSession = join(sessionsHome, ".claude/projects/homeproj/only-in-home.jsonl");
	const decoySession = join(docentHome, ".claude/projects/decoyproj/only-in-state.jsonl");
	await mkdir(dirname(realSession), { recursive: true });
	await mkdir(dirname(decoySession), { recursive: true });
	await writeFile(realSession, line({ type: "user", uuid: "h1", cwd: "/homeproj", timestamp: "2026-01-01T00:00:00Z", message: { role: "user", content: "홈 세션" } }));
	await writeFile(decoySession, line({ type: "user", uuid: "d1", cwd: "/decoyproj", timestamp: "2026-01-01T00:00:00Z", message: { role: "user", content: "상태 폴더 미끼" } }));

	const f = await fixture(t, { env: { HOME: sessionsHome, DOCENT_HOME: docentHome } });

	const listed = await f.api("/api/sessions");
	assert.equal(listed.status, 200);
	assert.deepEqual(listed.body.map((s) => s.id), ["claude:homeproj/only-in-home.jsonl"]);

	assert.equal((await f.api("/api/profiles", "POST", { name: "분리 확인" })).status, 201);
	assert.equal((await f.api("/api/host", "POST", { tailscale: false })).status, 200);

	// 상태 파일은 DOCENT_HOME 에만 기록되고 HOME 에는 생기지 않는다.
	const learning = JSON.parse(await readFile(join(docentHome, "learning.json"), "utf8"));
	assert.ok(learning.profiles.some((p) => p.name === "분리 확인"));
	const config = JSON.parse(await readFile(join(docentHome, "config.json"), "utf8"));
	assert.equal(config.tailscale, false);

	await assert.rejects(access(join(sessionsHome, ".docent")), { code: "ENOENT" });
	await assert.rejects(access(join(sessionsHome, "learning.json")), { code: "ENOENT" });
	await assert.rejects(access(join(sessionsHome, "config.json")), { code: "ENOENT" });
});

test("without DOCENT_HOME, state goes to $HOME/.docent", { skip: process.platform === "win32" }, async (t) => {
	const f = await fixture(t, { env: { DOCENT_HOME: undefined } });
	assert.equal((await f.api("/api/profiles", "POST", { name: "홈 기본값" })).status, 201);
	const learning = JSON.parse(await readFile(join(f.home, ".docent", "learning.json"), "utf8"));
	assert.ok(learning.profiles.some((p) => p.name === "홈 기본값"));
});
