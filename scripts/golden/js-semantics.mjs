#!/usr/bin/env node
// JS 의미론 골든 생성기 (계획 §3.1).
// 실제 0.x 코드 경로(scripts/transcript-*.mjs, app/*.mjs)가 의존하는 ECMAScript 연산의 기대값을 만든다.
// CLI: node scripts/golden/js-semantics.mjs [--check]
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { sourceHash, sourceWriter } from "../transcript-source.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/js-semantics");

const utf8RoundTrip = (s) => Buffer.from(s, "utf8").toString("utf8");
const fromCodeUnits = (units) => String.fromCharCode(...units);

function decodeNumberInput(spec) {
	if (spec.kind === "json") return JSON.parse(spec.raw);
	if (spec.kind === "special") {
		if (spec.value === "-0") return -0;
		if (spec.value === "NaN") return Number.NaN;
		if (spec.value === "Infinity") return Number.POSITIVE_INFINITY;
		if (spec.value === "-Infinity") return Number.NEGATIVE_INFINITY;
	}
	if (spec.kind === "expr" && spec.expr === "0.1 + 0.2") return 0.1 + 0.2;
	throw new Error(`unknown number input: ${JSON.stringify(spec)}`);
}

function decodeCoercionInput(spec) {
	if (spec.kind === "undefined") return undefined;
	if (spec.kind === "special") return decodeNumberInput(spec);
	if (spec.kind === "array_with_undefined") return [null, undefined, "a"];
	if (spec.kind === "value") return spec.value;
	throw new Error(`unknown coercion input: ${JSON.stringify(spec)}`);
}

function decodeJsonInput(spec) {
	if (spec.kind === "code_units") return fromCodeUnits(spec.units);
	if (spec.kind === "value") return spec.value;
	if (spec.kind === "object_with_undefined") return { keep: 1, drop: undefined, arr: [1, undefined, null, "x"] };
	if (spec.kind === "deep_array") {
		let v = "leaf";
		for (let i = 0; i < spec.depth; i++) v = [v];
		return v;
	}
	if (spec.kind === "deep_object") {
		let v = { leaf: true };
		for (let i = 0; i < spec.depth; i++) v = { n: v };
		return v;
	}
	throw new Error(`unknown json input: ${JSON.stringify(spec)}`);
}

/** 0.x 코드의 clip 패턴 (transcript-*.mjs, antigravity.mjs). */
const clip = (s, max) => (s.length > max ? `${s.slice(0, max)}\n…(잘림)` : s);

/** key-order: 정수 꼴 키(배열 인덱스 0..2^32-2)가 오름차순으로 먼저, 나머지는 넣은 순서. */
export function evalKeyOrder(input) {
	return input.cases.map((c) => {
		const obj = JSON.parse(c.rawJson);
		const firstString = Object.values(obj).find((v) => typeof v === "string") ?? null;
		return {
			id: c.id,
			keys: Object.keys(obj),
			json: JSON.stringify(obj),
			firstStringValue: firstString,
		};
	});
}

/** number-to-string: ECMAScript Number::toString 과 JSON.stringify(n). */
export function evalNumberToString(input) {
	return input.cases.map((c) => {
		const n = decodeNumberInput(c.input);
		return {
			id: c.id,
			string: String(n),
			json: JSON.stringify(n),
		};
	});
}

/** json-stringify: 문자열 이스케이프, 짝 없는 서로게이트, 깊이 제한 없음, sourceWriter 의 < > 이스케이프. */
export function evalJsonStringify(input) {
	return input.cases.map((c) => {
		const v = decodeJsonInput(c.input);
		const json = JSON.stringify(v);
		const out = { id: c.id, json };
		if (c.withMetaEscape) {
			const mark = sourceWriter("golden:meta", v);
			const block = mark({ id: "m1" }, "body", { role: "user", original: { id: "m1" } });
			const match = /^<!-- docent-source (\{[^\n]*\}) -->\n/.exec(block);
			out.sourceWriterMetaJson = match ? match[1] : null;
		}
		if (c.withHash) out.sha256 = sourceHash(json);
		return out;
	});
}

/** utf16-slice: UTF-16 단위 길이·자르기, 서로게이트 쌍 가운데 절단 시 UTF-8/SHA-256 에서 U+FFFD 로 치환. */
export function evalUtf16Slice(input) {
	const slices = input.slices.map((c) => {
		const raw = c.end === undefined ? c.text.slice(c.start) : c.text.slice(c.start, c.end);
		const utf8 = utf8RoundTrip(raw);
		return {
			id: c.id,
			inputUtf16Length: c.text.length,
			sliceUtf16Length: raw.length,
			utf8,
			utf8Utf16Length: utf8.length,
			rawSha256: sourceHash(raw),
			utf8Sha256: sourceHash(utf8),
			hashesMatch: sourceHash(raw) === sourceHash(utf8),
		};
	});
	const clips = input.clips.map((c) => {
		const raw = clip(c.text, c.max);
		const utf8 = utf8RoundTrip(raw);
		const mark = sourceWriter("golden:utf16");
		const markedRaw = mark({ id: c.id, timestamp: "2026-03-01T00:00:00.000Z" }, raw, { role: "user", original: { id: c.id } });
		const markedUtf8 = utf8RoundTrip(markedRaw);
		const metaMatch = /^<!-- docent-source (\{[^\n]*\}) -->/.exec(markedUtf8);
		const meta = JSON.parse(metaMatch[1]);
		return {
			id: c.id,
			clippedUtf16Length: raw.length,
			utf8,
			metaLength: meta.length,
			metaHash: meta.hash,
			utf8Sha256: sourceHash(utf8),
		};
	});
	return { slices, clips };
}

/** string-coercion: String(v) (undefined 포함). */
export function evalStringCoercion(input) {
	return input.cases.map((c) => ({
		id: c.id,
		result: String(decodeCoercionInput(c.input)),
	}));
}

/** whitespace-trim: ECMAScript WhiteSpace + LineTerminator 부류, trim/trimStart/trimEnd, /\s+/g. */
export function evalWhitespaceTrim(input) {
	const chars = input.chars.map((c) => {
		const ch = String.fromCodePoint(c.codePoint);
		return {
			id: c.id,
			codePoint: c.codePoint,
			isJsWhitespace: /\s/.test(ch),
			trimmedEmpty: ch.trim() === "",
		};
	});
	const strings = input.strings.map((c) => {
		const s = c.text;
		return {
			id: c.id,
			trim: s.trim(),
			trimStart: s.trimStart(),
			trimEnd: s.trimEnd(),
			collapse: s.replace(/\s+/g, " ").trim(),
		};
	});
	return { chars, strings };
}

/** locale-compare-ko: ICU ko 정렬 (session-view.mjs). 한글·영문·숫자만. */
export function evalLocaleCompareKo(input) {
	return {
		sorted: [...input.items].sort((a, b) => a.localeCompare(b, "ko")),
		pairs: input.pairs.map(([a, b]) => ({ a, b, sign: Math.sign(a.localeCompare(b, "ko")) })),
	};
}

/** locale-compare-root: 로케일 없는 root 정렬 ("en" 고정). 타임스탬프·16진 id·한글/영문/숫자. */
export function evalLocaleCompareRoot(input) {
	return {
		sortedTimestamps: [...input.timestamps].sort((a, b) => a.localeCompare(b, "en")),
		sortedHexIds: [...input.hexIds].sort((a, b) => a.localeCompare(b, "en")),
		sortedAlnum: [...input.alnum].sort((a, b) => a.localeCompare(b, "en")),
		pairs: input.pairs.map(([a, b]) => ({ a, b, sign: Math.sign(a.localeCompare(b, "en")) })),
	};
}

/** default-sort: UTF-16 코드 단위 기본 sort() 와 < > 비교. 한글·영문·숫자만. */
export function evalDefaultSort(input) {
	return {
		sortedStrings: [...input.strings].sort(),
		sortedNumbersAsDefault: [...input.numbers].sort(),
		sortedByLessThan: [...input.strings].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0)),
	};
}

/** mtime-iso: Math.round(mtimeMs) → ISO-8601 (catalog.mjs st.mtime.toISOString()), antigravity isoOf. */
export function evalMtimeIso(input) {
	const antigravityIsoOf = (value) => {
		const date = new Date(String(value ?? "").replace(" ", "T"));
		return Number.isNaN(date.getTime()) ? new Date(0).toISOString() : date.toISOString();
	};
	return {
		mtimeMs: input.mtimeMs.map((c) => {
			const rounded = Math.round(c.ms);
			return {
				id: c.id,
				roundedMs: Object.is(rounded, -0) ? 0 : rounded,
				iso: new Date(rounded).toISOString(),
			};
		}),
		antigravityIso: input.antigravityTimes.map((c) => ({
			id: c.id,
			iso: antigravityIsoOf(c.value),
		})),
	};
}

export const EVALUATORS = {
	"key-order": evalKeyOrder,
	"number-to-string": evalNumberToString,
	"json-stringify": evalJsonStringify,
	"utf16-slice": evalUtf16Slice,
	"string-coercion": evalStringCoercion,
	"whitespace-trim": evalWhitespaceTrim,
	"locale-compare-ko": evalLocaleCompareKo,
	"locale-compare-root": evalLocaleCompareRoot,
	"default-sort": evalDefaultSort,
	"mtime-iso": evalMtimeIso,
};

export function buildGoldens() {
	const specs = [
		{
			file: "key-order.json",
			name: "js-semantics/key-order",
			operation: "key-order",
			evidence: [
				"scripts/transcript-source.mjs:11 (sourceHash(JSON.stringify(original)))",
				"scripts/transcript-omp.mjs:28 (Object.values(rest).find(v => typeof v === 'string'))",
				"scripts/transcript-claude.mjs:37 (Object.values(input).find(v => typeof v === 'string'))",
				"scripts/transcript-codex.mjs:99 (Object.values(args).find(...))",
				"scripts/transcript-gemini.mjs:58 (Object.values(args).find(...))",
				"app/antigravity.mjs:418 (Object.values(JSON.parse(item.args) ?? {}).find(...))",
				"app/store.mjs:176 (requestSignature -> JSON.stringify(payload))",
			],
			input: {
				cases: [
					{
						id: "array-index-before-string",
						rawJson: '{"b":"beta","2":"two","0":"zero","10":"ten","a":"alpha"}',
					},
					{
						id: "array-index-boundaries",
						rawJson: '{"z":"z","4294967295":"max-u32","4294967294":"max-idx","01":"leading-zero","00":"zeros","-1":"neg","1.0":"float"," 1":"space","0":"zero","1":"one"}',
					},
					{
						id: "nested-and-duplicate-keys",
						rawJson: '{"cmd":"first","2":{"b":1,"0":2},"a":1,"cmd":"updated","1":99}',
					},
					{
						id: "object-values-picks-index-string-first",
						rawJson: '{"path":"/work/demo.txt","0":"indexed-arg","flag":true}',
					},
				],
			},
		},
		{
			file: "number-to-string.json",
			name: "js-semantics/number-to-string",
			operation: "number-to-string",
			evidence: [
				"scripts/transcript-source.mjs:11 (JSON.stringify(original))",
				"scripts/transcript-source.mjs:23 (String(timestamp))",
				"scripts/transcript-claude.mjs:99 (`${relative}:${st.size}:${st.mtimeMs}`)",
				"app/catalog.mjs:200 (`${st.size}:${st.mtimeMs}:...`)",
				"app/antigravity.mjs:182 (`${main.mtimeMs}:${main.size}:...`)",
				"app/store.mjs:176 (requestSignature -> JSON.stringify(payload))",
			],
			input: {
				cases: [
					{ id: "zero", input: { kind: "json", raw: "0" } },
					{ id: "neg-zero", input: { kind: "special", value: "-0" } },
					{ id: "one", input: { kind: "json", raw: "1" } },
					{ id: "neg-one", input: { kind: "json", raw: "-1" } },
					{ id: "epoch-ms", input: { kind: "json", raw: "1760000000000" } },
					{ id: "max-safe-int", input: { kind: "json", raw: "9007199254740991" } },
					{ id: "min-safe-int", input: { kind: "json", raw: "-9007199254740991" } },
					{ id: "1e20-fixed", input: { kind: "json", raw: "1e20" } },
					{ id: "1e21-exp", input: { kind: "json", raw: "1e21" } },
					{ id: "neg-1e21-exp", input: { kind: "json", raw: "-1e21" } },
					{ id: "1e-6-fixed", input: { kind: "json", raw: "1e-6" } },
					{ id: "1e-7-exp", input: { kind: "json", raw: "1e-7" } },
					{ id: "5e-6-fixed", input: { kind: "json", raw: "5e-6" } },
					{ id: "5e-7-exp", input: { kind: "json", raw: "5e-7" } },
					{ id: "1.23e-6", input: { kind: "json", raw: "1.23e-6" } },
					{ id: "1.23e-7", input: { kind: "json", raw: "1.23e-7" } },
					{ id: "1.23e20", input: { kind: "json", raw: "1.23e20" } },
					{ id: "1.23e21", input: { kind: "json", raw: "1.23e21" } },
					{ id: "float-0.1", input: { kind: "json", raw: "0.1" } },
					{ id: "float-0.1-plus-0.2", input: { kind: "expr", expr: "0.1 + 0.2" } },
					{ id: "float-1.0", input: { kind: "json", raw: "1.0" } },
					{ id: "mtime-fractional", input: { kind: "json", raw: "1709254923123.5" } },
					{ id: "min-subnormal", input: { kind: "json", raw: "5e-324" } },
					{ id: "max-f64", input: { kind: "json", raw: "1.7976931348623157e+308" } },
					{ id: "nan", input: { kind: "special", value: "NaN" } },
					{ id: "pos-inf", input: { kind: "special", value: "Infinity" } },
					{ id: "neg-inf", input: { kind: "special", value: "-Infinity" } },
				],
			},
		},
		{
			file: "json-stringify.json",
			name: "js-semantics/json-stringify",
			operation: "json-stringify",
			evidence: [
				"scripts/transcript-source.mjs:11,12,19,27 (version, identity, key, metadata with < > escape)",
				"app/evidence.mjs:62 (refId -> JSON.stringify([sessionId, meta.key, meta.hash]))",
				"app/store.mjs:176 (requestSignature -> JSON.stringify(payload))",
			],
			input: {
				cases: [
					{
						id: "ascii-controls",
						input: { kind: "code_units", units: [0, 1, 7, 8, 9, 10, 11, 12, 13, 14, 27, 31, 32] },
					},
					{
						id: "quotes-slashes-angle",
						input: { kind: "value", value: 'a"b\\c/d<script>e</script>' },
						withMetaEscape: true,
					},
					{
						id: "line-paragraph-separators",
						input: { kind: "value", value: "line\u2028sep\u2029end" },
					},
					{
						id: "valid-surrogate-pair-emoji",
						input: { kind: "value", value: "한글😀𠮷" },
					},
					{
						id: "lone-high-surrogate",
						input: { kind: "code_units", units: [0xd83d] },
						withHash: true,
					},
					{
						id: "lone-low-surrogate",
						input: { kind: "code_units", units: [0xde00] },
						withHash: true,
					},
					{
						id: "reversed-surrogate-pair",
						input: { kind: "code_units", units: [0xde00, 0xd83d] },
					},
					{
						id: "high-surrogate-then-ascii",
						input: { kind: "code_units", units: [0xd83d, 0x0041] },
					},
					{
						id: "lone-surrogates-around-valid-pair",
						input: { kind: "code_units", units: [0xd83d, 0xd83d, 0xde00, 0xde00] },
					},
					{
						id: "undefined-in-object-and-array",
						input: { kind: "object_with_undefined" },
					},
					{
						id: "deep-array-200",
						input: { kind: "deep_array", depth: 200 },
						withHash: true,
					},
					{
						id: "deep-object-200",
						input: { kind: "deep_object", depth: 200 },
						withHash: true,
					},
				],
			},
		},
		{
			file: "utf16-slice.json",
			name: "js-semantics/utf16-slice",
			operation: "utf16-slice",
			evidence: [
				"scripts/transcript-omp.mjs:22 (clip: s.length > max ? `${s.slice(0, max)}\\n…(잘림)` : s)",
				"scripts/transcript-claude.mjs:32 (clip), :57 (first), :262 (eventsOf)",
				"scripts/transcript-codex.mjs:16 (clip), :218 (first), :230 (eventsOf)",
				"scripts/transcript-gemini.mjs:28 (clip), :189 (first), :227 (eventsOf)",
				"scripts/transcript-jsonl.mjs:66 (titleOf: flat.length > max ? `${flat.slice(0, max)}…` : flat)",
				"app/antigravity.mjs:100 (clip), :207 (titleOf), :261 (digestOf first)",
				"app/evidence.mjs:63,72,147 (safeMeta, sourceFor excerpt, contextSource)",
				"app/trim.mjs:51 (userOnly: t.slice(0, EARLY_USER_MAX))",
				"app/live.mjs:22 (eventState: ev.text.slice(0, EVENT_EDGE) + ... + ev.text.slice(-EVENT_EDGE))",
				"scripts/transcript-source.mjs:3 (sourceHash: createHash('sha256').update(value) — Node UTF-8 encoding maps lone UTF-16 surrogate from .slice() to U+FFFD 0xEF 0xBF 0xBD)",
				"scripts/transcript-source.mjs:20 (metadata.length = body.length — UTF-16 code unit count; both lone surrogate and U+FFFD have length 1)",
				"scripts/transcript-jsonl.mjs:95,97 (writeFileSync / process.stdout.write — UTF-8 encoding turns lone surrogate into U+FFFD)",
			],
			input: {
				slices: [
					{ id: "ascii-prefix", text: "abcdef", start: 0, end: 3 },
					{ id: "korean-bmp", text: "가나다라마", start: 0, end: 3 },
					{ id: "before-emoji-pair", text: "ab😀cd", start: 0, end: 2 },
					{ id: "mid-emoji-pair-high", text: "ab😀cd", start: 0, end: 3 },
					{ id: "after-emoji-pair", text: "ab😀cd", start: 0, end: 4 },
					{ id: "mid-emoji-pair-low-tail", text: "ab😀cd", start: 3 },
					{ id: "negative-slice-mid-pair", text: "ab😀cd", start: -3 },
					{ id: "cjk-ext-b-mid-pair", text: "한𠮷글", start: 0, end: 2 },
					{ id: "cjk-ext-b-after-pair", text: "한𠮷글", start: 0, end: 3 },
					{ id: "zwj-emoji-mid", text: "a👨‍👩‍👧b", start: 0, end: 4 },
				],
				clips: [
					{ id: "exact-fit-with-emoji", text: "aaa😀", max: 5 },
					{ id: "clip-splits-emoji-pair", text: "aaa😀", max: 4 },
					{ id: "clip-before-emoji", text: "aaa😀", max: 3 },
					{ id: "clip-korean-and-ext-b", text: "가나𠮷다", max: 3 },
				],
			},
		},
		{
			file: "string-coercion.json",
			name: "js-semantics/string-coercion",
			operation: "string-coercion",
			evidence: [
				"scripts/transcript-source.mjs:23-24 (String(timestamp), String(agent))",
				"scripts/transcript-omp.mjs:85,163 (String(e.content ?? ''))",
				"scripts/event-text.mjs:37,42,61 (String(q.question ?? ''), String(o.label ?? ''), String(html))",
				"app/store.mjs:154 (String(a.ts).localeCompare(String(b.ts)))",
				"app/wiki.mjs:70,75,76,84 (String(row.ts), String(entry.lastSeen))",
				"app/antigravity.mjs:190,205,287 (String(value ?? ''), String(row.conversation_id ?? ''))",
			],
			input: {
				cases: [
					{ id: "undefined", input: { kind: "undefined" } },
					{ id: "null", input: { kind: "value", value: null } },
					{ id: "true", input: { kind: "value", value: true } },
					{ id: "false", input: { kind: "value", value: false } },
					{ id: "zero", input: { kind: "value", value: 0 } },
					{ id: "neg-zero", input: { kind: "special", value: "-0" } },
					{ id: "int", input: { kind: "value", value: 42 } },
					{ id: "epoch-ms", input: { kind: "value", value: 1760000000000 } },
					{ id: "nan", input: { kind: "special", value: "NaN" } },
					{ id: "infinity", input: { kind: "special", value: "Infinity" } },
					{ id: "neg-infinity", input: { kind: "special", value: "-Infinity" } },
					{ id: "empty-string", input: { kind: "value", value: "" } },
					{ id: "korean-string", input: { kind: "value", value: "도슨트" } },
					{ id: "empty-array", input: { kind: "value", value: [] } },
					{ id: "number-array", input: { kind: "value", value: [1, 2, 3] } },
					{ id: "array-with-nullish", input: { kind: "array_with_undefined" } },
					{ id: "plain-object", input: { kind: "value", value: { a: 1 } } },
				],
			},
		},
		{
			file: "whitespace-trim.json",
			name: "js-semantics/whitespace-trim",
			operation: "whitespace-trim",
			evidence: [
				"scripts/transcript-source.mjs:9 (if (!body?.trim()) return '')",
				"scripts/transcript-jsonl.mjs:40,64 (l.trim(), .replace(/\\s+/g, ' ').trim())",
				"scripts/transcript-omp.mjs:29,58,80,126 (.replace(/\\s+/g, ' ').trim())",
				"scripts/transcript-gemini.mjs:46 (t.trimStart())",
				"app/antigravity.mjs:101 (s.replace(/\\s+/g, ' ').trim())",
				"app/thread.mjs:7 (String(text ?? '').replace(/\\s+/g, ' ').trim())",
			],
			input: {
				chars: [
					{ id: "tab", codePoint: 0x0009 },
					{ id: "lf", codePoint: 0x000a },
					{ id: "vt", codePoint: 0x000b },
					{ id: "ff", codePoint: 0x000c },
					{ id: "cr", codePoint: 0x000d },
					{ id: "space", codePoint: 0x0020 },
					{ id: "nel-not-js-ws", codePoint: 0x0085 },
					{ id: "nbsp", codePoint: 0x00a0 },
					{ id: "ogham-space", codePoint: 0x1680 },
					{ id: "mongolian-vowel-sep-not-js-ws", codePoint: 0x180e },
					{ id: "en-quad", codePoint: 0x2000 },
					{ id: "hair-space", codePoint: 0x200a },
					{ id: "zwsp-not-js-ws", codePoint: 0x200b },
					{ id: "line-sep", codePoint: 0x2028 },
					{ id: "para-sep", codePoint: 0x2029 },
					{ id: "nnbsp", codePoint: 0x202f },
					{ id: "math-space", codePoint: 0x205f },
					{ id: "word-joiner-not-js-ws", codePoint: 0x2060 },
					{ id: "ideographic-space", codePoint: 0x3000 },
					{ id: "bom-is-js-ws", codePoint: 0xfeff },
				],
				strings: [
					{ id: "bom-and-cjk-space", text: "\uFEFF  안녕\u3000세상\u00A0\n\t끝 \uFEFF" },
					{ id: "nel-preserved", text: "\u0085hello\u0085" },
					{ id: "zwsp-preserved", text: "\u200Bhello\u200B" },
					{ id: "line-terminators-only", text: "\r\n\v\f\u2028\u2029" },
					{ id: "bom-and-nbsp-only", text: "\uFEFF\u00A0\u3000" },
					{ id: "mixed-unicode-spaces", text: "\u2000가\u2028나\u2029다\u202F라\u205F" },
				],
			},
		},
		{
			file: "locale-compare-ko.json",
			name: "js-semantics/locale-compare-ko",
			operation: "locale-compare-ko",
			evidence: [
				"app/session-view.mjs:68,71,74 (a.label.localeCompare(b.label, 'ko'))",
			],
			input: {
				// 정렬 골든은 한글·영문·숫자만.
				items: [
					"하하",
					"가나다",
					"각",
					"간",
					"나",
					"다",
					"도슨트1",
					"도슨트10",
					"도슨트2",
					"도슨트A",
					"도슨트a",
					"프로젝트",
					"힣",
					"alpha",
					"Alpha",
					"beta",
					"Beta",
					"z",
					"Z",
					"0",
					"1",
					"10",
					"2",
					"9",
				],
				pairs: [
					["가나다", "abc"],
					["하하", "a"],
					["힣", "A"],
					["0", "가"],
					["9", "가"],
					["10", "2"],
					["a", "A"],
					["Alpha", "alpha"],
					["alpha", "Beta"],
					["가", "나"],
					["도슨트1", "도슨트2"],
					["도슨트10", "도슨트2"],
					["도슨트a", "도슨트A"],
					["가나다", "가나다"],
				],
			},
		},
		{
			file: "locale-compare-root.json",
			name: "js-semantics/locale-compare-root",
			operation: "locale-compare-root",
			evidence: [
				"app/store.mjs:154 (String(a.ts).localeCompare(String(b.ts)))",
				"app/conversations.mjs:94 (String(b.lastTs ?? '').localeCompare(String(a.lastTs ?? '')) || a.thread.localeCompare(b.thread))",
				"app/learning.mjs:99,130 (b.lastSeen.localeCompare(a.lastSeen))",
				"app/wiki.mjs:75,76,84 (String(b.ts).localeCompare(String(a.ts)))",
			],
			input: {
				timestamps: [
					"2026-03-01T01:02:03.123Z",
					"2026-03-01T01:02:03.000Z",
					"2026-02-28T23:59:59.999Z",
					"2026-12-03T00:00:00.000Z",
					"undefined",
					"",
				],
				hexIds: [
					"ffffffffffffffff",
					"0000000000000000",
					"0123456789abcdef",
					"9abcdef012345678",
					"a000000000000000",
					"1a2b3c4d5e6f7081",
				],
				// 한글·영문·숫자만.
				alnum: ["0", "1", "10", "2", "a", "A", "b", "B", "z", "Z", "가", "나", "하", "undefined"],
				pairs: [
					["2026-03-01T01:02:03.000Z", "2026-03-01T01:02:03.123Z"],
					["2026-03-01T01:02:03.000Z", "undefined"],
					["", "0"],
					["0123456789abcdef", "a000000000000000"],
					["9abcdef012345678", "a000000000000000"],
					["a", "A"],
					["A", "b"],
					["a", "가"],
				],
			},
		},
		{
			file: "default-sort.json",
			name: "js-semantics/default-sort",
			operation: "default-sort",
			evidence: [
				"scripts/transcript-claude.mjs:104 (parts.sort().join('|'))",
				"scripts/transcript-claude.mjs:194 (timed.sort((a, b) => (a.at < b.at ? -1 : a.at > b.at ? 1 : 0)))",
				"app/catalog.mjs:309 (ua < ub ? 1 : ua > ub ? -1 : 0)",
				"app/ssh-aliases.mjs:41 (.sort())",
			],
			input: {
				// 정렬 골든은 한글·영문·숫자만.
				strings: [
					"프로젝트2",
					"프로젝트10",
					"프로젝트1",
					"Alpha",
					"alpha",
					"Beta",
					"beta",
					"Z",
					"z",
					"10",
					"2",
					"0",
					"가나다",
					"하하",
					"힣",
				],
				numbers: [10, 2, 1, 20, 0, 9, 100],
			},
		},
		{
			file: "mtime-iso.json",
			name: "js-semantics/mtime-iso",
			operation: "mtime-iso",
			evidence: [
				"app/catalog.mjs:157 (updated: st.mtime.toISOString() — Node fs.Stats builds st.mtime = new Date(Math.round(mtimeMs)))",
				"app/antigravity.mjs:125 (new Date(secs * 1000 + Math.floor(nanos / 1e6)).toISOString())",
				"app/antigravity.mjs:189-192 (isoOf: new Date(String(value ?? '').replace(' ', 'T')).toISOString())",
			],
			input: {
				mtimeMs: [
					{ id: "epoch-zero", ms: 0 },
					{ id: "exact-int", ms: 1772326923123 },
					{ id: "round-down-0.4", ms: 1772326923123.4 },
					{ id: "round-down-0.4999", ms: 1772326923123.4999 },
					{ id: "round-half-up-0.5", ms: 1772326923123.5 },
					{ id: "round-up-0.6", ms: 1772326923123.6 },
					{ id: "rollover-second", ms: 1772326923999.5 },
					{ id: "stay-before-rollover", ms: 1772326923999.4 },
					{ id: "rollover-year", ms: 1767225599999.5 },
					{ id: "neg-half-to-zero", ms: -0.5 },
					{ id: "neg-1.5-toward-pos-inf", ms: -1.5 },
					{ id: "neg-1.6-down", ms: -1.6 },
				],
				antigravityTimes: [
					{ id: "pg-space-micros-utc", value: "2026-03-01 01:02:03.123456+00:00" },
					{ id: "pg-offset-kst", value: "2026-03-01 10:02:03.500000+09:00" },
					{ id: "invalid-date", value: "not-a-date" },
					{ id: "null-date", value: null },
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
		console.log(`js-semantics: ${items.length} golden files up to date`);
	} else {
		console.log(`js-semantics: wrote ${items.length} golden files`);
	}
}
