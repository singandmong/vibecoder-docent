#!/usr/bin/env node
// 긴 전사 줄이기(app/trim.mjs) 골든 생성기: MAX_CHARS(120000), EARLY_USER_MAX(500), MIN_RECENT(4), RECENT_TURNS(12), 보호된 docent-source 헤딩.
// CLI: node scripts/golden/trim.mjs [--check]
import assert from "node:assert/strict";
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { MAX_CHARS, trimTranscript } from "../../app/trim.mjs";
import { sourceHash, sourceWriter } from "../transcript-source.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/trim");

/** 단일 trim 사례 평가. */
export function evalTrimCase(input) {
	const actual = input.max === undefined ? trimTranscript(input.markdown) : trimTranscript(input.markdown, input.max);
	return {
		inputLength: input.markdown.length,
		outputLength: actual.length,
		trimmed: actual !== input.markdown,
		sha256: sourceHash(actual),
		markdown: actual,
	};
}

/** 다중 trim 사례 묶음 평가. */
export function evalTrimBatch(input) {
	return {
		cases: input.cases.map((c) => ({
			id: c.id,
			...evalTrimCase(c),
		})),
	};
}

export const EVALUATORS = {
	"trim-single": evalTrimCase,
	"trim-batch": evalTrimBatch,
};

/** 6개 턴으로 구성된 마크다운을 정확히 `targetLength` 자(UTF-16)가 되도록 만든다. */
function buildSixTurnMarkdown(targetLength) {
	const header = "# 긴 전사 경계 시험\n\n- 원본: omp:demo/trim.jsonl\n- 작업 폴더: /work/demo\n- 시작: 2026-03-01T00:00:00.000Z";
	const mark = sourceWriter("omp:trim-demo");
	const turns = [
		// turn 0: EARLY_USER_MAX = 500 정확
		`## user\n\n${mark({ id: "u0" }, "가".repeat(500), { role: "user", original: { id: "u0" } })}\n\n## assistant\n\n${mark({ id: "a0" }, "a".repeat(20_000), { role: "assistant", original: { id: "a0" } })}`,
		// turn 1: EARLY_USER_MAX + 1 = 501 (잘림)
		`## user\n\n${mark({ id: "u1" }, "나".repeat(501), { role: "user", original: { id: "u1" } })}\n\n## assistant\n\n${mark({ id: "a1" }, "b".repeat(20_000), { role: "assistant", original: { id: "a1" } })}`,
		`## user\n\n${mark({ id: "u2" }, "세 번째 질문", { role: "user", original: { id: "u2" } })}\n\n## assistant\n\n${mark({ id: "a2" }, "c".repeat(20_000), { role: "assistant", original: { id: "a2" } })}`,
		`## user\n\n${mark({ id: "u3" }, "네 번째 질문", { role: "user", original: { id: "u3" } })}\n\n## assistant\n\n${mark({ id: "a3" }, "d".repeat(20_000), { role: "assistant", original: { id: "a3" } })}`,
		`## user\n\n${mark({ id: "u4" }, "다섯 번째 질문", { role: "user", original: { id: "u4" } })}\n\n## assistant\n\n${mark({ id: "a4" }, "e".repeat(20_000), { role: "assistant", original: { id: "a4" } })}`,
	];
	const lastUser = `## user\n\n${mark({ id: "u5" }, "여섯 번째 질문", { role: "user", original: { id: "u5" } })}\n\n## assistant\n\n`;
	const prefix = `${[header, ...turns, lastUser].join("\n\n")}`;
	// 마지막 assistant 본문 길이를 맞춰 전체 길이를 정확히 targetLength 로 고정한다.
	const probe = (n) => `${prefix}${mark({ id: "a5" }, "f".repeat(n), { role: "assistant", original: { id: "a5" } })}\n`;
	const baseLen = probe(10_000).length;
	const need = 10_000 + (targetLength - baseLen);
	const md = probe(need);
	assert.equal(md.length, targetLength, `expected markdown length ${targetLength}, got ${md.length}`);
	return md;
}

export function buildGoldens() {
	assert.equal(MAX_CHARS, 120_000);

	// 1. 정확히 MAX_CHARS (120000) → 줄이지 않음
	const exact120k = buildSixTurnMarkdown(120_000);
	// 2. MAX_CHARS + 1 (120001) → 앞 2턴을 사용자 발화만 남김(500 정확 유지, 501 잘림)
	const over120k = buildSixTurnMarkdown(120_001);

	// 3. 소형 경계 사례 묶음: MIN_RECENT=4, EARLY_USER_MAX 500/501, docent-source 안의 리터럴 `## user`, recent 반감(12→6→4)
	const mark = sourceWriter("omp:trim-small");
	const fourTurnsLong = [
		"# 4턴 유지 시험",
		...Array.from({ length: 4 }, (_, i) => `## user\n\n질문 ${i}\n\n## assistant\n\n${"x".repeat(400)}`),
	].join("\n\n") + "\n";

	const protectedHeadBody = "코드 예시:\n```md\n## user\n이것은 턴 분리가 아닙니다.\n```";
	const sixTurnsMarked = [
		"# 보호 헤딩과 500/501 경계",
		`## user\n\n${mark({ id: "s-u0" }, "가".repeat(500), { role: "user", original: { id: "s-u0" } })}\n\n## assistant\n\n${mark({ id: "s-a0" }, "답0 ".repeat(120), { role: "assistant", original: { id: "s-a0" } })}`,
		`## user\n\n${mark({ id: "s-u1" }, "나".repeat(501), { role: "user", original: { id: "s-u1" } })}\n\n## assistant\n\n${mark({ id: "s-a1" }, "답1 ".repeat(120), { role: "assistant", original: { id: "s-a1" } })}`,
		`## user\n\n${mark({ id: "s-u2" }, "세 번째", { role: "user", original: { id: "s-u2" } })}\n\n## assistant\n\n${mark({ id: "s-a2" }, protectedHeadBody, { role: "assistant", original: { id: "s-a2" } })}`,
		`## user\n\n${mark({ id: "s-u3" }, "네 번째", { role: "user", original: { id: "s-u3" } })}\n\n## assistant\n\n${mark({ id: "s-a3" }, "답3", { role: "assistant", original: { id: "s-a3" } })}`,
		`## user\n\n${mark({ id: "s-u4" }, "다섯 번째", { role: "user", original: { id: "s-u4" } })}\n\n## assistant\n\n${mark({ id: "s-a4" }, "답4", { role: "assistant", original: { id: "s-a4" } })}`,
		`## user\n\n${mark({ id: "s-u5" }, "여섯 번째", { role: "user", original: { id: "s-u5" } })}\n\n## assistant\n\n${mark({ id: "s-a5" }, "답5", { role: "assistant", original: { id: "s-a5" } })}`,
	].join("\n\n") + "\n";

	const sixteenPlainTurns = [
		"# 16턴 반감 시험",
		`## user\n\n${"다".repeat(500)}\n\n## assistant\n\n${"z".repeat(300)}`,
		`## user\n\n${"라".repeat(501)}\n\n## assistant\n\n${"z".repeat(300)}`,
		...Array.from({ length: 14 }, (_, i) => `## user\n\n질문 ${i + 2}\n\n## assistant\n\n${"z".repeat(300)}`),
	].join("\n\n") + "\n";

	const specs = [
		{
			file: "max-chars-120000-exact.json",
			name: "trim/max-chars-120000-exact",
			operation: "trim-single",
			input: { markdown: exact120k },
		},
		{
			file: "max-chars-120001-overflow.json",
			name: "trim/max-chars-120001-overflow",
			operation: "trim-single",
			input: { markdown: over120k },
		},
		{
			file: "early-user-and-protected-heads.json",
			name: "trim/early-user-and-protected-heads",
			operation: "trim-batch",
			input: {
				cases: [
					{ id: "min-recent-4-unchanged", markdown: fourTurnsLong, max: 500 },
					{ id: "marked-500-vs-501-and-protected-user-heading", markdown: sixTurnsMarked, max: 1800 },
					{ id: "sixteen-plain-turns-halving-to-4", markdown: sixteenPlainTurns, max: 2200 },
				],
			},
		},
	];

	return specs.map(({ file, ...rest }) => ({
		file,
		doc: { ...rest, expected: EVALUATORS[rest.operation](rest.input) },
	}));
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
	const items = buildGoldens();
	const diffs = await syncFiles(OUT_DIR, items, check);
	if (check) {
		if (diffs.length) {
			for (const line of diffs) console.error(line);
			process.exit(1);
		}
		console.log(`trim: ${items.length} golden files up to date`);
	} else {
		console.log(`trim: wrote ${items.length} golden files`);
	}
}
