import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import test from "node:test";
import { EVALUATORS, OUT_DIR } from "../scripts/golden/trim.mjs";

test("trim golden files exist and match app/trim.mjs", async (t) => {
	const files = (await readdir(OUT_DIR)).filter((f) => f.endsWith(".json")).sort();
	assert.ok(files.length >= 3, `expected >= 3 trim golden files, got ${files.length}`);
	for (const file of files) {
		await t.test(file, async () => {
			const golden = JSON.parse(await readFile(join(OUT_DIR, file), "utf8"));
			assert.equal(typeof golden.name, "string");
			const evaluate = EVALUATORS[golden.operation];
			assert.equal(typeof evaluate, "function", `missing evaluator for ${golden.operation}`);
			assert.deepEqual(evaluate(golden.input), golden.expected);
		});
	}
});
