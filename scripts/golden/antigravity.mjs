#!/usr/bin/env node
// Antigravity 골든 생성기 및 합성 protobuf/SQLite fixture DB 생성 스크립트 (계획 §3.4, §5.4).
// 기존 tests/antigravity.test.mjs 의 protobuf/SQLite 인코딩 방식을 재사용하며, 질문 도구는 제외한다(C 소유).
// CLI:
//   node scripts/golden/antigravity.mjs [--check]
//   node scripts/golden/antigravity.mjs --materialize <target-dir> [golden-file]
import { mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath, pathToFileURL } from "node:url";
import { antigravityProvider } from "../../app/antigravity.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/antigravity");

const UUID = (n) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const FIXTURE_HOME = "/fixture-home";

// ───────── protobuf 인코더 (tests/antigravity.test.mjs 방식 재사용) ─────────
export function encodeVarint(n) {
	const out = [];
	do {
		let byte = n % 128;
		n = Math.floor(n / 128);
		if (n) byte |= 0x80;
		out.push(byte);
	} while (n);
	return Buffer.from(out);
}

export const encodeLd = (field, buf) => Buffer.concat([encodeVarint(field * 8 + 2), encodeVarint(buf.length), buf]);
export const encodeStr = (field, s) => encodeLd(field, Buffer.from(s, "utf8"));
export const encodeVi = (field, n) => Buffer.concat([encodeVarint(field * 8), encodeVarint(n)]);
export const encodeFixed64 = (field, bytes) => Buffer.concat([encodeVarint(field * 8 + 1), Buffer.from(bytes)]);
export const encodeFixed32 = (field, bytes) => Buffer.concat([encodeVarint(field * 8 + 5), Buffer.from(bytes)]);

export function encodeWhen(iso) {
	if (!iso) return Buffer.alloc(0);
	const ms = Date.parse(iso);
	return encodeLd(5, encodeLd(1, Buffer.concat([encodeVi(1, Math.floor(ms / 1000)), encodeVi(2, (ms % 1000) * 1e6)])));
}

export function encodeWhenRaw(secs, nanos) {
	const parts = [];
	if (secs != null) parts.push(encodeVi(1, secs));
	if (nanos != null) parts.push(encodeVi(2, nanos));
	return encodeLd(5, encodeLd(1, Buffer.concat(parts)));
}

export function encodeUserStep(text, iso) {
	return Buffer.concat([encodeLd(19, encodeStr(2, text)), encodeWhen(iso)]);
}

export function encodeAgentStep({ answer, fixed, thought, calls = [] }, iso) {
	return Buffer.concat([
		encodeLd(20, Buffer.concat([
			...(answer ? [encodeStr(1, answer)] : []),
			...(thought ? [encodeStr(3, thought)] : []),
			...calls.map((c) => encodeLd(7, Buffer.concat([
				...(c.id ? [encodeStr(1, c.id)] : []),
				encodeStr(2, c.name),
				encodeStr(3, typeof c.args === "string" ? c.args : JSON.stringify(c.args)),
			]))),
			...(fixed ? [encodeStr(8, fixed)] : []),
		])),
		encodeWhen(iso),
	]);
}

export function encodeResultStep(body, iso, { prefixCreatedAt = true, argKey = "cmd", argVal = "ls" } = {}) {
	const text = prefixCreatedAt ? `Created At: 2026-01-01\n${body}` : body;
	return Buffer.concat([
		encodeLd(140, Buffer.concat([
			encodeLd(1, Buffer.concat([encodeStr(1, argKey), encodeStr(2, argVal)])),
			encodeLd(2, encodeStr(1, text)),
		])),
		encodeWhen(iso),
	]);
}

/** 선언적 step spec → [step_type, Buffer]. */
export function encodeStepSpec(step) {
	if (step.kind === "raw") return [step.stepType, Buffer.from(step.hex, "hex")];
	if (step.kind === "user") return [14, encodeUserStep(step.text, step.ts)];
	if (step.kind === "agent") return [15, encodeAgentStep(step, step.ts)];
	if (step.kind === "result") return [132, encodeResultStep(step.body, step.ts, step)];
	if (step.kind === "ignored") return [step.stepType ?? 101, Buffer.from(step.bytes ?? [1, 2, 3])];
	throw new Error(`unknown antigravity step kind: ${step.kind}`);
}

const toLocalPath = (posix) => (process.platform === "win32" ? `C:${posix.replaceAll("/", "\\")}` : posix);
const expandHome = (p, home) => (p.startsWith(FIXTURE_HOME) ? join(home, p.slice(FIXTURE_HOME.length + 1)) : toLocalPath(p));
/** 경로 문자열에 대해서만 임시 home 과 Windows 구분자(\)를 POSIX `/fixture-home` 으로 정규화한다. */
const normalizePath = (p, home) => (typeof p === "string" ? p.replaceAll("\\", "/").replaceAll(home.replaceAll("\\", "/"), FIXTURE_HOME) : p);
/** 전사 본문의 역슬래시는 건드리지 않고 `- 작업 폴더:` 머리 줄의 경로만 정규화한다. */
const normalizeTranscriptHome = (md, home) => md.replace(/^- 작업 폴더: (.+)$/m, (_, cwd) => `- 작업 폴더: ${normalizePath(cwd, home)}`);

function encodeUris(specUris, home) {
	if (typeof specUris === "string") return specUris;
	if (!Array.isArray(specUris)) return "";
	return JSON.stringify(specUris.map((u) => (u.startsWith("http://") || u.startsWith("https://") ? u : pathToFileURL(expandHome(u, home)).href)));
}

/**
 * 선언적 fixture spec 을 `targetHome` 아래 실제 SQLite DB 들로 만든다.
 * - `<targetHome>/.gemini/antigravity/conversation_summaries.db`
 * - `<targetHome>/.gemini/antigravity-cli/conversation_summaries.db`
 * - `<targetHome>/.gemini/antigravity(-cli)/conversations/<id>.db`
 */
export async function materializeFixture(input, targetHome) {
	const roots = {
		ide: join(targetHome, ".gemini/antigravity"),
		cli: join(targetHome, ".gemini/antigravity-cli"),
	};
	for (const root of Object.values(roots)) await mkdir(join(root, "conversations"), { recursive: true });
	for (const dir of input.existingDirs ?? []) await mkdir(expandHome(dir, targetHome), { recursive: true });

	const summaryDbs = {};
	try {
		for (const [source, root] of Object.entries(roots)) {
			const db = new DatabaseSync(join(root, "conversation_summaries.db"));
			db.exec(
				"CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT, preview TEXT, step_count INT, last_modified_time TEXT, workspace_uris TEXT, status TEXT, nesting_depth INT, parent_conversation_id TEXT, not_fully_idle INT, killed INT, last_user_input_time TEXT)",
			);
			summaryDbs[source] = db;
		}
		for (const row of input.summaries ?? []) {
			summaryDbs[row.source]
				.prepare("INSERT INTO conversation_summaries VALUES (?,?,?,?,?,?,?,?,?,?,?,?)")
				.run(
					row.id,
					row.title ?? "",
					row.preview ?? "",
					row.stepCount ?? 1,
					row.time ?? "2026-03-01 01:02:03.123456+00:00",
					encodeUris(row.uris, targetHome),
					row.status ?? "CASCADE_RUN_STATUS_IDLE",
					row.depth ?? 0,
					row.parentId ?? "",
					row.idle ?? 0,
					row.killed ?? 0,
					row.time ?? "",
				);
		}
	} finally {
		for (const db of Object.values(summaryDbs)) db.close();
	}

	for (const [key, steps] of Object.entries(input.conversations ?? {})) {
		const [source, id] = key.split("/");
		const db = new DatabaseSync(join(roots[source], "conversations", `${id}.db`));
		try {
			db.exec("PRAGMA page_size=4096; CREATE TABLE steps (idx INT, step_type INT, status INT, step_payload BLOB)");
			const insert = db.prepare("INSERT INTO steps VALUES (?,?,?,?)");
			steps.forEach((step, i) => {
				const idx = step.idx ?? i;
				const [type, payload] = encodeStepSpec(step);
				insert.run(idx, type, 3, payload);
			});
		} finally {
			db.close();
		}
	}
}

function normalizeSession(session, home) {
	const out = { ...session };
	if (typeof out.home === "string") out.home = normalizePath(out.home, home);
	if (typeof out.cwd === "string") out.cwd = normalizePath(out.cwd, home);
	return out;
}

/**
 * 골든 JSON 모양(provider, transcripts/antigravity, protobuf-decode)에 맞게 fixture SQLite DB 를 targetDir 에 만든다.
 * 모르는 모양이면 오류를 던진다.
 */
export async function materializeGolden(golden, targetDir) {
	const input = golden?.input;
	if (Array.isArray(input?.summaries) && input?.conversations && typeof input.conversations === "object") {
		await materializeFixture(input, targetDir);
		return { kind: "provider", dirs: [targetDir] };
	}
	if (input?.summary && Array.isArray(input?.steps)) {
		await materializeFixture(
			{
				summaries: [input.summary],
				conversations: { [`${input.summary.source}/${input.summary.id}`]: input.steps },
			},
			targetDir,
		);
		return { kind: "transcript", dirs: [targetDir] };
	}
	if (Array.isArray(input?.cases) && input.cases.every((c) => c && typeof c.id === "string" && typeof c.conversationId === "string" && Array.isArray(c.steps))) {
		const dirs = [];
		for (const c of input.cases) {
			const caseDir = join(targetDir, c.id);
			await materializeFixture(
				{
					summaries: [
						{
							source: "cli",
							id: c.conversationId,
							title: c.title,
							uris: [`${FIXTURE_HOME}/work/proto`],
							time: "2026-03-01 01:00:00.000000+00:00",
						},
					],
					conversations: { [`cli/${c.conversationId}`]: c.steps },
				},
				caseDir,
			);
			dirs.push(caseDir);
		}
		return { kind: "protobuf-decode", dirs };
	}
	throw new Error("unsupported antigravity golden shape");
}

/** Antigravity 전사 한 건만 실행 (scripts/golden/transcripts.mjs 도 재사용). */
export async function evalAntigravityTranscript(input) {
	const home = await mkdtemp(join(tmpdir(), "docent-golden-agy-tr-"));
	try {
		await materializeFixture(
			{
				summaries: [input.summary],
				conversations: { [`${input.summary.source}/${input.summary.id}`]: input.steps },
			},
			home,
		);
		const provider = antigravityProvider({ home, placeOf: async () => null, now: () => input.now ?? 1772326923000 });
		const sid = `antigravity:${input.summary.source}/${input.summary.id}`;
		const md = await provider.transcript(sid);
		return { markdown: normalizeTranscriptHome(md, home) };
	} finally {
		await rm(home, { recursive: true, force: true });
	}
}

/** provider.json 평가: list, describe, transcripts, missing DB 422, invalid IDs 400. */
export async function evalProviderGolden(golden) {
	const { input, now } = golden;
	const home = await mkdtemp(join(tmpdir(), "docent-golden-agy-"));
	try {
		await materializeFixture(input, home);
		// 사용자 규칙이 기본 규칙보다 먼저다. 임시 home 이 /tmp(Linux) 나 /var/folders(macOS) 아래라 기본 규칙이 OS 마다 다른 auto 를 주므로, 끝에 home 전체를 사람 세션으로 둔다. auto 규칙 자체는 session-place 골든이 고정한다.
		const rules = [...(input.rules ?? []).map((r) => ({ ...r, path: expandHome(r.path, home) })), { path: `${home}/**`, auto: null }];
		const herdrEntries = Object.entries(input.herdr ?? {}).map(([id, entry]) => [`id:${id}`, entry]);
		const herdr = herdrEntries.length ? { sessions: async () => new Map(herdrEntries) } : null;
		const placeOf = async (cwd) => {
			const norm = normalizePath(cwd, home);
			return input.places?.[norm] ?? null;
		};
		const provider = antigravityProvider({ home, placeOf, rules, herdr, now: () => now });
		const listed = (await provider.list()).sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
		const described = await provider.describe(listed);
		const transcripts = {};
		for (const sid of input.transcriptIds ?? []) {
			transcripts[sid] = normalizeTranscriptHome(await provider.transcript(sid), home);
		}
		let missingTranscriptError = null;
		if (input.missingTranscriptId) {
			try {
				await provider.transcript(input.missingTranscriptId);
			} catch (err) {
				missingTranscriptError = { status: err.status, message: err.message };
			}
		}
		const invalidIdStatuses = {};
		for (const bad of input.invalidIds ?? []) {
			try {
				provider.check(bad);
				invalidIdStatuses[bad] = null;
			} catch (err) {
				invalidIdStatuses[bad] = err.status;
			}
		}
		return {
			list: listed.map((s) => normalizeSession(s, home)),
			described: described.map((s) => normalizeSession(s, home)),
			transcripts,
			missingTranscriptError,
			invalidIdStatuses,
		};
	} finally {
		await rm(home, { recursive: true, force: true });
	}
}

/** protobuf-decode.json 평가: raw hex payload 를 DB 에 넣어 transcript 출력으로 검증. */
export async function evalProtobufGolden(golden) {
	const results = [];
	for (const c of golden.input.cases) {
		const res = await evalAntigravityTranscript({
			summary: {
				source: "cli",
				id: c.conversationId,
				title: c.title,
				uris: [`${FIXTURE_HOME}/work/proto`],
				time: "2026-03-01 01:00:00.000000+00:00",
			},
			steps: c.steps,
			now: golden.now,
		});
		results.push({ id: c.id, markdown: res.markdown });
	}
	return { cases: results };
}

export const EVALUATORS = {
	provider: evalProviderGolden,
	"protobuf-decode": evalProtobufGolden,
};

export async function buildGoldens() {
	const T0 = "2026-03-01T01:00:00.000Z";
	const sampleSteps = [
		{ kind: "ignored", stepType: 101, bytes: [1, 2, 3] },
		{ kind: "user", text: "이 저장소를 고쳐 줘\n두 번째 줄", ts: T0 },
		{ kind: "agent", answer: "초안 답", fixed: "고친 답. 두 번째 문장.", thought: "내부 생각", ts: "2026-03-01T01:00:05.000Z" },
		{ kind: "agent", calls: [{ id: "c1", name: "run_command", args: { cmd: "ls -la" } }], ts: "2026-03-01T01:00:06.000Z" },
		{ kind: "result", body: "file-a\nfile-b", ts: "2026-03-01T01:00:07.000Z" },
		{ kind: "raw", stepType: 15, hex: "ffffff" }, // 깨진 protobuf 단계는 건너뜀
		{ kind: "agent", answer: "마지막 답입니다.", ts: "2026-03-01T01:00:09.000Z" },
	];

	// wire type 1 (fixed64) 및 wire type 5 (fixed32) 필드가 섞인 합성 protobuf payload
	const wireWithFixedPayload = Buffer.concat([
		encodeFixed64(90, [1, 2, 3, 4, 5, 6, 7, 8]),
		encodeFixed32(91, [9, 10, 11, 12]),
		encodeLd(19, encodeStr(2, "고정 폭 필드를 건너뛴 사용자 글")),
		encodeWhenRaw(1772326800, 999999999), // nanos floor → .999Z
	]);

	// agent step with empty call id (falls back to String(items.length)) and non-JSON args
	const fallbackCallIdPayload = Buffer.concat([
		encodeLd(20, Buffer.concat([
			encodeStr(1, "도구 호출 설명"),
			encodeLd(7, Buffer.concat([encodeStr(2, "custom_tool"), encodeStr(3, "not-json-args")])),
		])),
		encodeWhenRaw(1772326805, 500000), // 0.5ms → floor to 0ms
	]);

	// result step whose lines are ONLY Created At: (skipped in transcript) + valid result step
	const createdAtOnlyResult = encodeResultStep("", "2026-03-01T01:00:06.000Z", { prefixCreatedAt: true });
	const normalResult = encodeResultStep("출력 첫 줄\n출력 둘째 줄", "2026-03-01T01:00:07.000Z", { prefixCreatedAt: true });

	// invalid wire type 3 / field 0 / truncated varint / truncated length
	const brokenPayloads = [
		{ kind: "raw", stepType: 15, hex: "03" }, // field 0, wire 3
		{ kind: "raw", stepType: 14, hex: "08808080" }, // truncated varint
		{ kind: "raw", stepType: 14, hex: "9a010a6162" }, // truncated length-delimited
	];

	const providerSpec = {
		file: "provider.json",
		name: "antigravity/provider",
		operation: "provider",
		now: 1772326923000,
		timeZone: "UTC",
		input: {
			home: FIXTURE_HOME,
			existingDirs: [`${FIXTURE_HOME}/work/active-repo`],
			places: {
				[`${FIXTURE_HOME}/work/active-repo`]: { repo: "active-repo", gitdir: null },
			},
			rules: [{ path: `${FIXTURE_HOME}/scratch/**`, auto: "probe" }],
			herdr: {
				[UUID(1)]: { workspace: "w1", label: "작업", number: 1, pane: "w1:p1" },
			},
			summaries: [
				{
					source: "ide",
					id: UUID(1),
					title: "  제목   하나 ",
					uris: [`${FIXTURE_HOME}/work/active-repo`],
					time: "2026-03-01 01:02:03.123456+00:00",
				},
				{
					source: "cli",
					id: UUID(2),
					title: "",
					preview: "\n 미리보기 첫 줄 \n둘째",
					uris: "",
					time: "2026-03-01 01:00:00.000000+00:00",
				},
				{
					source: "cli",
					id: UUID(3),
					title: "",
					preview: "",
					uris: "not json",
					killed: 1,
					time: "invalid-timestamp",
				},
				{
					source: "cli",
					id: UUID(4),
					title: "가".repeat(90),
					uris: ["http://example.invalid/not-file"],
					depth: 1,
					idle: 1,
					time: "2026-03-01 00:50:00.000000+00:00",
				},
				{
					source: "ide",
					id: UUID(5),
					title: "짧은 시험",
					uris: [`${FIXTURE_HOME}/scratch/probe-a`],
					time: "2020-01-01 00:00:00.000000+00:00",
				},
				{
					source: "ide",
					id: UUID(6),
					title: "사".repeat(80),
					uris: [`${FIXTURE_HOME}/work/active-repo`],
					time: "2026-03-01 00:40:00.000000+00:00",
				},
				{
					source: "ide",
					id: UUID(7),
					title: "아".repeat(81),
					uris: [`${FIXTURE_HOME}/work/active-repo`],
					time: "2026-03-01 00:30:00.000000+00:00",
				},
				{
					source: "ide",
					id: "short",
					title: "잘못된 ID는 목록에서 제외",
					uris: "",
				},
			],
			conversations: {
				[`ide/${UUID(1)}`]: sampleSteps,
				[`cli/${UUID(4)}`]: [
					{ kind: "user", text: "워커 지시", ts: T0 },
					{ kind: "agent", answer: "워커 답은 recent 에서 생략됩니다.", ts: "2026-03-01T01:00:02.000Z" },
				],
				[`ide/${UUID(5)}`]: [
					{ kind: "user", text: "시험 질문", ts: "2020-01-01T00:00:00.000Z" },
				],
				[`ide/${UUID(6)}`]: [
					{ kind: "user", text: "가".repeat(140), ts: T0 },
				],
				[`ide/${UUID(7)}`]: [
					{ kind: "user", text: "나".repeat(141), ts: T0 },
				],
			},
			transcriptIds: [`antigravity:ide/${UUID(1)}`, `antigravity:cli/${UUID(4)}`],
			missingTranscriptId: `antigravity:cli/${UUID(2)}`,
			invalidIds: [
				"antigravity:web/abcdefgh",
				"antigravity:ide/../../etc/passwd",
				"antigravity:ide/short",
				"claude:ide/abcdefgh",
			],
		},
	};

	const protobufSpec = {
		file: "protobuf-decode.json",
		name: "antigravity/protobuf-decode",
		operation: "protobuf-decode",
		now: 1772326923000,
		timeZone: "UTC",
		input: {
			cases: [
				{
					id: "wire-types-and-nanos-floor",
					conversationId: UUID(101),
					title: "와이어 형식 시험",
					steps: [
						{ kind: "raw", stepType: 14, hex: wireWithFixedPayload.toString("hex") },
						{ kind: "raw", stepType: 15, hex: fallbackCallIdPayload.toString("hex") },
						{ kind: "raw", stepType: 132, hex: createdAtOnlyResult.toString("hex") },
						{ kind: "raw", stepType: 132, hex: normalResult.toString("hex") },
					],
				},
				{
					id: "broken-payloads-skipped",
					conversationId: UUID(102),
					title: "깨진 단계 건너뛰기",
					steps: [
						...brokenPayloads,
						{ kind: "raw", stepType: 14, hex: encodeUserStep("정상 사용자 글", T0).toString("hex") },
						{ kind: "raw", stepType: 15, hex: encodeAgentStep({ answer: "정상 답" }, "2026-03-01T01:00:02.000Z").toString("hex") },
					],
				},
			],
		},
	};

	const specs = [providerSpec, protobufSpec];
	const out = [];
	for (const { file, ...rest } of specs) {
		const expected = await EVALUATORS[rest.operation](rest);
		out.push({ file, doc: { ...rest, expected } });
	}
	return out;
}

async function syncFiles(outDir, items, check) {
	const expectedFiles = new Set(items.map((item) => item.file));
	const diffs = [];
	if (!check) await mkdir(outDir, { recursive: true });
	for (const { file, doc } of items) {
		const path = join(outDir, file);
		const want = `${JSON.stringify(doc, null, 2)}\n`;
		if (check) {
			const got = await readFile(path, "utf8").catch(() => null);
			if (got !== want) diffs.push(got === null ? `missing: ${relative(ROOT, path)}` : `changed: ${relative(ROOT, path)}`);
		} else {
			await mkdir(dirname(path), { recursive: true });
			await writeFile(path, want, "utf8");
		}
	}
	if (check) {
		const existing = await readdir(outDir).catch(() => []);
		for (const name of existing) {
			if (name.endsWith(".json") && !expectedFiles.has(name)) diffs.push(`extra: ${relative(ROOT, join(outDir, name))}`);
		}
	}
	return diffs;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
	const matIdx = process.argv.indexOf("--materialize");
	if (matIdx >= 0) {
		const targetDir = process.argv[matIdx + 1];
		const goldenPath = process.argv[matIdx + 2] ?? join(OUT_DIR, "provider.json");
		if (!targetDir) {
			console.error("usage: node scripts/golden/antigravity.mjs --materialize <target-dir> [golden-file]");
			process.exit(2);
		}
		const golden = JSON.parse(await readFile(goldenPath, "utf8"));
		try {
			const res = await materializeGolden(golden, resolve(targetDir));
			console.log(`antigravity: materialized (${res.kind}) into ${res.dirs.join(", ")}`);
		} catch (err) {
			console.error(`antigravity: ${err.message}`);
			process.exit(1);
		}
		process.exit(0);
	}
	const check = process.argv.includes("--check");
	const items = await buildGoldens();
	const diffs = await syncFiles(OUT_DIR, items, check);
	if (check) {
		if (diffs.length) {
			for (const line of diffs) console.error(line);
			process.exit(1);
		}
		console.log(`antigravity: ${items.length} golden files up to date`);
	} else {
		console.log(`antigravity: wrote ${items.length} golden files`);
	}
}
