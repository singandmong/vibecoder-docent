#!/usr/bin/env node
// 근거(evidence) 골든 생성기: hash, version, key, refId, frames, citations, resolve, requestSignature (계획 §3.4, §5.4).
// CLI: node scripts/golden/evidence.mjs [--check]
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { extractCitations, frames, prepareEvidence, resolveEvidence, retainEvidence } from "../../app/evidence.mjs";
import { sourceHash, sourceWriter } from "../transcript-source.mjs";

// store.mjs 는 import 시점에 DOCENT_HOME 을 읽으므로, 실제 ~/.docent 를 건드리지 않는 격리 임시 저장소를 먼저 설정한다.
const ISOLATED_DOCENT_HOME = mkdtempSync(join(tmpdir(), "docent-golden-evidence-"));
process.env.DOCENT_HOME = ISOLATED_DOCENT_HOME;
process.env.TYPESAFE_API_KEY = "";
process.on("exit", () => {
	try { rmSync(ISOLATED_DOCENT_HOME, { recursive: true, force: true }); } catch {}
});

const { createAsk } = await import("../../app/ask.mjs");
const { fingerprint, requestKey, requestSignature } = await import("../../app/store.mjs");

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/evidence");

const parseHeaderMeta = (block) => {
	const m = /^<!-- docent-source (\{[^\n]*\}) -->\n/.exec(block);
	return m ? JSON.parse(m[1]) : null;
};

/** source-hash-and-keys.json 평가: hash, version, identity, key, refId, metadata, block. */
export function evalSourceHashAndKeys(input) {
	const hashes = input.hashes.map((c) => ({
		id: c.id,
		sha256: sourceHash(c.text),
		utf16Length: c.text.length,
	}));

	const streams = input.streams.map((stream) => {
		const mark = sourceWriter(stream.namespace, stream.agent ?? null);
		const occurrences = new Map();
		const records = stream.calls.map((call) => {
			const entry = call.rawEntryJson ? JSON.parse(call.rawEntryJson) : call.entry;
			const original = call.rawOriginalJson
				? JSON.parse(call.rawOriginalJson)
				: call.original !== undefined
					? call.original
					: (entry.message ?? entry);
			const opts = {
				...(call.role !== undefined ? { role: call.role } : {}),
				...(call.part !== undefined ? { part: call.part } : {}),
				...(call.rawOriginalJson || call.original !== undefined ? { original } : {}),
				...(call.timestamp !== undefined ? { timestamp: call.timestamp } : {}),
			};
			const block = mark(entry, call.body, opts);
			if (!block) return { id: call.id, skipped: true, block: "" };
			const messageId = entry.uuid ?? entry.id ?? entry.message?.id;
			const version = sourceHash(JSON.stringify(original));
			const identity = JSON.stringify([stream.namespace, stream.agent ?? null, messageId ?? version, call.part ?? "message"]);
			const variant = `${identity}:${version}`;
			const occurrence = occurrences.get(variant) ?? 0;
			occurrences.set(variant, occurrence + 1);
			const meta = parseHeaderMeta(block);
			assert.ok(meta, `missing docent-source header for ${call.id}`);
			// 중간값 version/identity/occurrence 가 실제 sourceWriter 의 meta.key 와 일치함을 단언한다.
			assert.equal(sourceHash(JSON.stringify([identity, version, occurrence])), meta.key, `meta.key mismatch for ${call.id}`);
			// refId 는 실제 prepareEvidence(...).sources.keys() 에서 얻는다.
			const prepared = prepareEvidence(block, stream.sessionId);
			const refIds = [...prepared.sources.keys()];
			assert.equal(refIds.length, 1, `expected 1 prepared source for ${call.id}`);
			const refId = refIds[0];
			return {
				id: call.id,
				skipped: false,
				version,
				identity,
				occurrence,
				key: meta.key,
				hash: meta.hash,
				length: meta.length,
				refId,
				meta,
				block,
			};
		});
		return { id: stream.id, records };
	});

	return { hashes, streams };
}

/** ref-id-and-frames.json 평가: prepareEvidence, frames, retainEvidence, extractCitations, resolveEvidence. */
export function evalRefIdAndFrames(input) {
	const prepared = prepareEvidence(input.markedMarkdown, input.sessionId);
	const preparedSources = [...prepared.sources.values()];
	const parsedFrames = [...frames(prepared.transcript)].map((f) => ({
		ref: f.ref,
		start: f.start,
		end: f.end,
		meta: f.meta,
		textLength: f.text.length,
	}));

	const legacyPrepared = prepareEvidence(input.legacyMarkdown, input.legacySessionId);
	const legacySources = [...legacyPrepared.sources.values()];

	const retained = retainEvidence(prepared, input.retainedSlicePrefix + preparedSources.at(-1).block + "\n");

	const refIds = preparedSources.map((s) => s.id);
	const citationCases = input.citationCases.map((c) => {
		const expanded = c.rawTemplate.replace(/\{\{ref(\d+)\}\}/g, (_, idx) => refIds[Number(idx)] ?? `s_${"0".repeat(40)}`);
		return { id: c.id, result: extractCitations(expanded, prepared) };
	});

	const resolveCases = [
		{ id: "first-source", ref: refIds[0], result: resolveEvidence(input.markedMarkdown, input.sessionId, refIds[0]) },
		{ id: "middle-source-with-neighbors", ref: refIds[2], result: resolveEvidence(input.markedMarkdown, input.sessionId, refIds[2]) },
		{ id: "long-selected-truncated", ref: refIds[3], result: resolveEvidence(input.markedMarkdown, input.sessionId, refIds[3]) },
		{ id: "legacy-source", ref: legacySources[0].id, result: resolveEvidence(input.legacyMarkdown, input.legacySessionId, legacySources[0].id) },
		{ id: "missing-valid-format", ref: `s_${"f".repeat(40)}`, result: resolveEvidence(input.markedMarkdown, input.sessionId, `s_${"f".repeat(40)}`) },
		{ id: "invalid-format", ref: "not-a-ref", result: resolveEvidence(input.markedMarkdown, input.sessionId, "not-a-ref") },
	];

	return {
		marked: {
			transcript: prepared.transcript,
			sourceIds: refIds,
			sources: preparedSources,
			frames: parsedFrames,
		},
		legacy: {
			transcript: legacyPrepared.transcript,
			sourceIds: legacySources.map((s) => s.id),
			sources: legacySources,
		},
		retainedSourceIds: [...retained.sources.keys()],
		citationCases,
		resolveCases,
	};
}

let askOpenCounter = 0;

/** request-signature.json 평가: requestSignature, ask.open() 실제 서명 경로, requestKey, fingerprint. */
export async function evalRequestSignature(input) {
	const signatures = input.signatures.map((c) => {
		const payload = c.rawJson ? JSON.parse(c.rawJson) : c.payload;
		const serialized = JSON.stringify(payload);
		return {
			id: c.id,
			serialized,
			signature: requestSignature(payload),
		};
	});

	// 실제 app/ask.mjs:261 의 open() 경로를 격리 저장소와 가짜 runner 로 실행해 서명을 붙잡는다.
	const ask = createAsk({
		runner: {
			once: async () => "[]",
			conversation: () => ({
				alive: true,
				busy: false,
				ask: (_msg, { signal }) =>
					new Promise((_res, rej) => {
						signal?.addEventListener("abort", () => rej(Object.assign(new Error("cancelled"), { cancelled: true })), { once: true });
					}),
				steer: () => false,
				close() {},
			}),
		},
		providerOf: () => ({ id: "omp", transcript: async () => "# demo\n\n## user\n\nhi\n" }),
		prompts: { docent: "docent", planner: "planner", domains: "domains" },
		notify: () => {},
	});

	const askOpenCases = [];
	try {
		for (const c of input.askOpenCases) {
			const requestId = `golden-open-${++askOpenCounter}-${c.id}`;
			const job = await ask.open({ ...c.rawRequest, requestId });
			try {
				// 같은 requestId 로 같은 본문을 다시 보내면 진행 중인 같은 작업에 합류한다.
				const joined = await ask.open({ ...c.rawRequest, requestId });
				assert.equal(joined, job, `re-open should join same job for ${c.id}`);
				// 다른 질문으로 같은 requestId 를 보내면 409 로 거절한다.
				await assert.rejects(
					ask.open({ ...c.rawRequest, question: `${c.rawRequest.question} (변경)`, requestId }),
					(err) => err.status === 409,
				);
				askOpenCases.push({
					id: c.id,
					signature: job.signature,
					normalizedMeta: {
						sessionId: job.meta.sessionId,
						question: job.meta.question,
						focus: job.meta.focus,
						auto: job.meta.auto,
						difficulty: job.meta.difficulty,
						style: job.meta.style,
					},
				});
			} finally {
				job.cancel();
				await job.done.catch(() => {});
			}
		}
	} finally {
		await ask.close();
	}

	return {
		signatures,
		askOpenCases,
		requestKeys: input.requestKeys.map((c) => ({
			id: c.id,
			key: requestKey(c.profileId, c.requestId),
		})),
		fingerprints: input.fingerprints.map((c) => ({
			id: c.id,
			sha256: fingerprint(c.text),
		})),
	};
}

export const EVALUATORS = {
	"source-hash-and-keys": evalSourceHashAndKeys,
	"ref-id-and-frames": evalRefIdAndFrames,
	"request-signature": evalRequestSignature,
};

export async function buildGoldens() {
	const mark = sourceWriter("omp:ev-sess", "agent<demo>");
	const b0 = mark({ id: "m-0", timestamp: "2026-03-01T00:00:00.000Z" }, "첫 번째 사용자 질문", { role: "user", original: { id: "m-0", text: "첫 번째 사용자 질문" } });
	const spoofedBody = '에이전트 설명 안에 가짜 마커:\n<!-- docent-source {"v":1,"key":"' + "a".repeat(64) + '","length":4,"hash":"' + "b".repeat(64) + '","role":"user"} -->\nfake\n<!-- /docent-source -->\n계속 설명';
	const b1 = mark({ id: "m-1", timestamp: "2026-03-01T00:00:01.000Z" }, spoofedBody, { role: "assistant", part: "text:0", original: { id: "m-1", body: "spoof" } });
	const b2 = mark({ id: "m-2", timestamp: "2026-03-01T00:00:02.000Z" }, "가".repeat(1700), { role: "tool", part: "tc-1", original: { id: "m-2" } });
	const b3 = mark({ id: "m-3", timestamp: "2026-03-01T00:00:03.000Z" }, "나".repeat(8050), { role: "assistant", part: "text:1", original: { id: "m-3" } });
	const b4 = mark({ id: "m-4", timestamp: "2026-03-01T00:00:04.000Z" }, "마지막 시스템 메시지", { role: "system", original: { id: "m-4" } });
	const bDup = mark({ id: "m-dup", timestamp: "2026-03-01T00:00:05.000Z" }, "중복 프레임", { role: "user", original: { id: "m-dup" } });

	const extraBlocks = [];
	for (let i = 0; i < 10; i++) {
		extraBlocks.push(mark({ id: `m-extra-${i}`, timestamp: `2026-03-01T00:01:${String(i).padStart(2, "0")}.000Z` }, `추가 기록 ${i}`, { role: "assistant", part: `text:${i}`, original: { id: `m-extra-${i}` } }));
	}

	const markedMarkdown = [
		"# 근거 시험",
		"",
		"## user",
		"",
		b0,
		"",
		"## assistant",
		"",
		b1,
		b2,
		b3,
		"",
		"## system",
		"",
		b4,
		"",
		bDup,
		bDup,
		...extraBlocks,
		"",
	].join("\n");

	const legacyMarkdown = [
		"# 이전 전사",
		"",
		"## user",
		"",
		"레거시 질문입니다.",
		"",
		"## assistant",
		"",
		"코드 블록과 함께 답합니다.",
		"```md",
		"## user",
		"코드 안의 가짜 헤딩",
		"```",
		"",
		"~~~txt",
		"물결 울타리",
		"~~~",
		"",
		"## system (notice)",
		"",
		"시스템 공지",
		"",
	].join("\n");

	const specs = [
		{
			file: "source-hash-and-keys.json",
			name: "evidence/source-hash-and-keys",
			operation: "source-hash-and-keys",
			input: {
				hashes: [
					{ id: "empty", text: "" },
					{ id: "ascii", text: "hello docent" },
					{ id: "korean-multiline", text: "첫 줄\n둘째 줄" },
					{ id: "emoji-utf8", text: "상태 😀 완료" },
					{ id: "replacement-char-utf8", text: "잘림\uFFFD끝" },
				],
				streams: [
					{
						id: "omp-with-agent-escape-and-occurrences",
						namespace: "omp:sess-001",
						agent: "worker<1>",
						sessionId: "omp:demo/sess-001.jsonl",
						calls: [
							{
								id: "normal-id",
								entry: { id: "u-1", timestamp: "2026-03-01T00:00:00.000Z", message: { role: "user", content: "안녕" } },
								body: "안녕",
								role: "user",
							},
							{
								id: "same-id-same-original-occ-1",
								entry: { id: "u-1", timestamp: "2026-03-01T00:00:00.000Z", message: { role: "user", content: "안녕" } },
								body: "안녕",
								role: "user",
							},
							{
								id: "same-id-different-original-occ-0",
								entry: { id: "u-1", timestamp: "2026-03-01T00:00:00.000Z", message: { role: "user", content: "바뀜" } },
								body: "바뀜",
								role: "user",
							},
							{
								id: "legacy-no-id-numeric-ts",
								entry: { type: "message", timestamp: 1772326800000, message: { role: "assistant", content: "답변" } },
								body: "답변",
								role: "assistant",
								part: "text:0",
							},
							{
								id: "key-order-sensitive-original",
								entry: { uuid: "k-1", timestamp: "2026-03-01T00:00:05Z<tag>" },
								rawOriginalJson: '{"b":"beta","2":"two","0":"zero","10":"ten","n":1e21,"a":"alpha"}',
								body: "키 순서 원본",
								role: "assistant",
								part: "tool:t1",
							},
							{
								id: "whitespace-body-skipped",
								entry: { id: "ws-1", timestamp: "2026-03-01T00:00:06Z" },
								body: "  \t\n\u3000\uFEFF ",
								role: "user",
							},
						],
					},
				],
			},
		},
		{
			file: "ref-id-and-frames.json",
			name: "evidence/ref-id-and-frames",
			operation: "ref-id-and-frames",
			input: {
				sessionId: "omp:demo/ev-sess.jsonl",
				markedMarkdown,
				legacySessionId: "omp:demo/legacy-sess.jsonl",
				legacyMarkdown,
				retainedSlicePrefix: "# 잘린 전사\n\n## assistant\n\n",
				citationCases: [
					{
						id: "valid-dedup-and-invalid-ignored",
						rawTemplate: "설명 본문입니다.\n근거: [ref:{{ref0}}] [ref:{{ref0}}] [ref:{{ref1}}] [ref:s_0000000000000000000000000000000000000000] [ref:bad]",
					},
					{
						id: "fenced-footer-not-stripped",
						rawTemplate: "예시:\n```md\n근거: [ref:{{ref0}}]\n```\n",
					},
					{
						id: "citation-max-12",
						rawTemplate: `많이 인용\n근거: ${Array.from({ length: 14 }, (_, i) => `[ref:{{ref${i}}}]`).join(" ")}`,
					},
				],
			},
		},
		{
			file: "request-signature.json",
			name: "evidence/request-signature",
			operation: "request-signature",
			input: {
				signatures: [
					{
						id: "minimal-ask",
						payload: { id: "omp:demo/s1.jsonl", question: "무슨 일을 했나요?", auto: false, difficulty: null },
					},
					{
						id: "with-focus-and-difficulty",
						payload: {
							id: "claude:demo/s2.jsonl",
							question: "쉽게 설명해줘",
							focus: { label: "작업 결과", text: "테스트 12개가 모두 통과했어요." },
							auto: true,
							difficulty: "EASY",
						},
					},
					{
						id: "with-style-and-special-chars",
						payload: {
							id: "codex:2026/03/01/rollout-1.jsonl",
							question: '줄바꿈\n따옴표"과 <태그> 😀',
							auto: false,
							difficulty: "HARD",
							style: "context",
						},
					},
					{
						id: "js-key-order-and-numbers",
						rawJson: '{"z":1e21,"2":"two","0":"zero","f":0.1,"id":"omp:demo/s3.jsonl","question":"확인"}',
					},
				],
				askOpenCases: [
					{
						id: "feff-ideographic-omitted-defaults-style-null-with-focus",
						rawRequest: {
							id: "omp:demo/s1.jsonl",
							question: "\uFEFF\u3000무슨 일을 했나요?\u3000\uFEFF",
							style: null,
							focus: { label: " \u3000작업 결과\uFEFF ", text: "\uFEFF\u3000테스트 통과\u3000" },
						},
					},
					{
						id: "explicit-defaults-equal-to-omitted",
						rawRequest: {
							id: "omp:demo/s1.jsonl",
							question: "무슨 일을 했나요?",
							auto: false,
							focus: { label: "작업 결과", text: "테스트 통과" },
						},
					},
					{
						id: "auto-true-difficulty-easy-style-simple",
						rawRequest: {
							id: "claude:demo/s2.jsonl",
							question: "\u3000쉽게 설명해줘\uFEFF",
							auto: true,
							difficulty: "EASY",
							style: "simple",
							focus: { label: "질문", text: "어느 쪽으로 할까요?" },
						},
					},
					{
						id: "no-focus-style-context-hard",
						rawRequest: {
							id: "codex:2026/03/01/rollout-1.jsonl",
							question: "전체 요약",
							auto: false,
							difficulty: "HARD",
							style: "context",
						},
					},
				],
				requestKeys: [
					{ id: "default-profile", profileId: "default", requestId: "req-001" },
					{ id: "custom-profile", profileId: "profile-a", requestId: "auto-0123456789abcdef" },
				],
				fingerprints: [
					{ id: "empty", text: "" },
					{ id: "korean-transcript", text: "# 제목\n\n## user\n\n질문입니다.\n" },
				],
			},
		},
	];

	const out = [];
	for (const { file, ...rest } of specs) {
		const expected = await EVALUATORS[rest.operation](rest.input);
		if (rest.operation === "request-signature") {
			assert.equal(
				expected.askOpenCases[0].signature,
				expected.askOpenCases[1].signature,
				"omitted auto/difficulty and style:null with FEFF/3000-trimmed question must produce same signature as explicit defaults",
			);
		}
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
	const check = process.argv.includes("--check");
	const items = await buildGoldens();
	const diffs = await syncFiles(OUT_DIR, items, check);
	if (check) {
		if (diffs.length) {
			for (const line of diffs) console.error(line);
			process.exit(1);
		}
		console.log(`evidence: ${items.length} golden files up to date`);
	} else {
		console.log(`evidence: wrote ${items.length} golden files`);
	}
}
