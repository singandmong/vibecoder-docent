import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import test from "node:test";
import { EVALUATORS, OUT_DIR } from "../scripts/golden/js-semantics.mjs";

test("js-semantics golden files exist and match 0.x implementation", async (t) => {
	const files = (await readdir(OUT_DIR)).filter((f) => f.endsWith(".json")).sort();
	assert.ok(files.length >= 10, `expected >= 10 js-semantics golden files, got ${files.length}`);
	for (const file of files) {
		await t.test(file, async () => {
			const golden = JSON.parse(await readFile(join(OUT_DIR, file), "utf8"));
			assert.equal(typeof golden.name, "string");
			assert.ok(Array.isArray(golden.evidence) && golden.evidence.length > 0, `${file} must cite 0.x functions`);
			const evaluate = EVALUATORS[golden.operation];
			assert.equal(typeof evaluate, "function", `missing evaluator for ${golden.operation}`);
			assert.deepEqual(evaluate(golden.input), golden.expected);
		});
	}
});
