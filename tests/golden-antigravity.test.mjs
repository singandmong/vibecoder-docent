import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtemp, readdir, readFile, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { EVALUATORS, OUT_DIR } from "../scripts/golden/antigravity.mjs";

const execFileAsync = promisify(execFile);
const SCRIPT = fileURLToPath(new URL("../scripts/golden/antigravity.mjs", import.meta.url));
const ROOT = resolve(OUT_DIR, "../../..");

test("antigravity golden files exist and match 0.x implementation", async (t) => {
	const files = (await readdir(OUT_DIR)).filter((f) => f.endsWith(".json")).sort();
	assert.ok(files.length >= 2, `expected >= 2 antigravity golden files, got ${files.length}`);
	for (const file of files) {
		await t.test(file, async () => {
			const golden = JSON.parse(await readFile(join(OUT_DIR, file), "utf8"));
			assert.equal(typeof golden.name, "string");
			assert.equal(typeof golden.now, "number");
			assert.equal(golden.timeZone, "UTC");
			const evaluate = EVALUATORS[golden.operation];
			assert.equal(typeof evaluate, "function", `missing evaluator for ${golden.operation}`);
			assert.deepEqual(await evaluate(golden), golden.expected);
		});
	}
});

test("antigravity --materialize supports provider, transcript, protobuf-decode and rejects unknown shapes", async (t) => {
	const work = await mkdtemp(join(tmpdir(), "docent-agy-mat-"));
	t.after(() => rm(work, { recursive: true, force: true }));

	// 1. provider.json
	const provDir = join(work, "provider");
	await execFileAsync(process.execPath, [SCRIPT, "--materialize", provDir, join(OUT_DIR, "provider.json")]);
	assert.ok((await stat(join(provDir, ".gemini/antigravity/conversation_summaries.db"))).isFile());
	assert.ok((await stat(join(provDir, ".gemini/antigravity/conversations/00000000-0000-4000-8000-000000000001.db"))).isFile());

	// 2. transcripts/antigravity/basic.json ({summary, steps})
	const trDir = join(work, "transcript");
	await execFileAsync(process.execPath, [SCRIPT, "--materialize", trDir, join(ROOT, "tests/golden/transcripts/antigravity/basic.json")]);
	assert.ok((await stat(join(trDir, ".gemini/antigravity-cli/conversations/00000000-0000-4000-8000-000000000201.db"))).isFile());

	// 3. protobuf-decode.json ({cases}, one subdir per case)
	const protoDir = join(work, "proto");
	await execFileAsync(process.execPath, [SCRIPT, "--materialize", protoDir, join(OUT_DIR, "protobuf-decode.json")]);
	assert.ok((await stat(join(protoDir, "wire-types-and-nanos-floor/.gemini/antigravity-cli/conversations/00000000-0000-4000-8000-000000000101.db"))).isFile());
	assert.ok((await stat(join(protoDir, "broken-payloads-skipped/.gemini/antigravity-cli/conversations/00000000-0000-4000-8000-000000000102.db"))).isFile());

	// 4. unknown shape → exit code 1
	await assert.rejects(
		execFileAsync(process.execPath, [SCRIPT, "--materialize", join(work, "bad"), join(ROOT, "tests/golden/js-semantics/key-order.json")]),
		(err) => err.code === 1,
	);
});
