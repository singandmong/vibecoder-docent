import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import test from "node:test";
import { evalTranscriptGolden, OUT_DIR } from "../scripts/golden/transcripts.mjs";

const HOSTS = ["omp", "pi", "claude", "codex", "gemini", "antigravity"];

test("transcript golden files cover all 6 hosts and match 0.x adapters", async (t) => {
	for (const host of HOSTS) {
		const dir = join(OUT_DIR, host);
		const files = (await readdir(dir)).filter((f) => f.endsWith(".json")).sort();
		assert.ok(files.length >= 2, `expected >= 2 golden files for ${host}, got ${files.length}`);
		for (const file of files) {
			await t.test(`${host}/${file}`, async () => {
				const golden = JSON.parse(await readFile(join(dir, file), "utf8"));
				assert.equal(golden.host, host);
				assert.equal(typeof golden.name, "string");
				const actual = await evalTranscriptGolden(golden);
				assert.deepEqual(actual, golden.expected);
			});
		}
	}
});
