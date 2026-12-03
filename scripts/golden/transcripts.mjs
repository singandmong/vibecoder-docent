#!/usr/bin/env node
// 전사 6종(omp, pi, claude, codex, gemini, antigravity) 골든 생성기 (계획 §3.4, §5.4).
// 합성 입력 → 기대 markdown(UTF-8 출력 기준), meta, events(eventsOf 경유). 질문 도구는 C 소유라 포함하지 않는다.
// CLI: node scripts/golden/transcripts.mjs [--check]
import assert from "node:assert/strict";
import { mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { claudeAdapter } from "../transcript-claude.mjs";
import { codexAdapter } from "../transcript-codex.mjs";
import { geminiAdapter } from "../transcript-gemini.mjs";
import { ompAdapter } from "../transcript-omp.mjs";
import { piAdapter } from "../transcript-pi.mjs";
import { sourceWriter } from "../transcript-source.mjs";
import { evalAntigravityTranscript } from "./antigravity.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/transcripts");

const ADAPTERS = {
	omp: ompAdapter,
	pi: piAdapter,
	claude: claudeAdapter,
	codex: codexAdapter,
	gemini: geminiAdapter,
};

const utf8RoundTrip = (s) => Buffer.from(s, "utf8").toString("utf8");
const toJsonl = (lines) => lines.map((line) => (typeof line === "string" ? line : JSON.stringify(line))).join("\n");

/** 전사 골든 한 건을 실제 0.x 구현으로 실행한다. */
export async function evalTranscriptGolden(golden) {
	const { host, input } = golden;
	if (host === "antigravity") {
		const res = await evalAntigravityTranscript(input);
		return { markdown: utf8RoundTrip(res.markdown) };
	}
	const adapter = ADAPTERS[host];
	if (!adapter) throw new Error(`unknown transcript host: ${host}`);
	const text = typeof input.jsonl === "string" ? input.jsonl : toJsonl(input.lines);

	if (input.files && Object.keys(input.files).length > 0) {
		const dir = await mkdtemp(join(tmpdir(), `docent-golden-${host}-`));
		try {
			const sessionPath = join(dir, input.sessionRelPath);
			await mkdir(dirname(sessionPath), { recursive: true });
			await writeFile(sessionPath, text, "utf8");
			for (const [rel, content] of Object.entries(input.files)) {
				const target = join(dir, rel);
				await mkdir(dirname(target), { recursive: true });
				await writeFile(target, typeof content === "string" ? content : toJsonl(content), "utf8");
			}
			const rawMd = await adapter.transcript(text, sessionPath);
			const md = utf8RoundTrip(rawMd.replace(`- 원본: ${sessionPath}\n`, `- 원본: ${input.source}\n`));
			const out = { markdown: md };
			if (input.includeMeta) out.meta = await adapter.meta(text, sessionPath, input.metaOptions ?? {});
			if (input.includeEvents) out.events = adapter.events(text);
			return out;
		} finally {
			await rm(dir, { recursive: true, force: true });
		}
	}

	const rawMd = await adapter.transcript(text, input.source);
	const out = { markdown: utf8RoundTrip(rawMd) };
	if (input.includeMeta) out.meta = await adapter.meta(text, input.source, input.metaOptions ?? {});
	if (input.includeEvents) out.events = adapter.events(text);
	return out;
}

const at = (s) => `2026-03-01T00:00:${String(s).padStart(2, "0")}.000Z`;
/** 첫 줄 정확히 60자, 평탄화 전체 정확히 140자(60 + 공백 1 + 79)가 되는 합성 발화. */
const exactTitle60First140 = (a, b) => `${a.repeat(60)}\n${b.repeat(79)}`;
/** 첫 줄 61자(제목 60+…), 평탄화 전체 141자(첫 줄 140+…)가 되는 합성 발화. */
const overTitle61First141 = (a, b) => `${a.repeat(61)}\n${b.repeat(79)}`;

/**
 * Claude 서브에이전트 블록 하나의 `block.length + 1` 이 정확히 `targetPlusOne` 이 되도록
 * assistant text 엔트리를 합성한다 (boundSourceBlocks 8000/3000/4000 경계 고정용).
 */
function makeExactSubagentEntry(mark, { uuid, timestamp, prefix, targetPlusOne }) {
	const probe = (len) => {
		const text = `${prefix}${"가".repeat(len)}`;
		const entry = { type: "assistant", uuid, timestamp, message: { content: [{ type: "text", text }] } };
		const block = mark(entry, `  │ ${text}`, { role: "assistant", part: "text:0" });
		return { entry, size: block.length + 1 };
	};
	// 1차 측정으로 고정 헤더·꼬리 길이를 계산하고 정확한 본문 길이를 구한다.
	const base = probe(100);
	const need = 100 + (targetPlusOne - base.size);
	const exact = probe(need);
	assert.equal(exact.size, targetPlusOne, `failed to synthesize subagent block of size ${targetPlusOne}`);
	return exact.entry;
}

function buildOmpSpecs() {
	const tenLines = Array.from({ length: 10 }, (_, i) => `err-line-${i + 1}`).join("\n");
	const eightLines = Array.from({ length: 8 }, (_, i) => `err-line-${i + 1}`).join("\n");
	const nineLines = Array.from({ length: 9 }, (_, i) => `err-line-${i + 1}`).join("\n");

	const basic = {
		file: "omp/basic.json",
		name: "transcripts/omp/basic",
		host: "omp",
		input: {
			source: "omp:demo/session-basic.jsonl",
			includeMeta: true,
			lines: [
				{ type: "session", id: "omp-basic-1", agentId: "worker<alpha>", cwd: "/work/demo", timestamp: at(0) },
				{ type: "title", title: "OMP 기본 전사" },
				"not-valid-json-line-skipped",
				"42",
				{ type: "message", id: "u-1", timestamp: at(1), message: { role: "user", content: [{ type: "text", text: "파일 구조를 확인해 줘" }] } },
				{
					type: "message",
					id: "a-1",
					timestamp: at(2),
					message: {
						role: "assistant",
						content: [
							{ type: "text", text: "먼저 목록을 볼게요." },
							{ type: "toolCall", id: "tc-1", name: "read", arguments: { i: "목록 읽기", path: "README.md" } },
							{ type: "toolCall", id: "tc-2", name: "bash", arguments: { command: "cat   missing.txt\n--flag" } },
							{ type: "toolCall", id: "tc-3", name: "glob", arguments: { pattern: "*.mjs" } },
						],
					},
				},
				{ type: "message", id: "r-1", timestamp: at(3), message: { role: "toolResult", toolCallId: "tc-1", toolName: "read", content: "줄1\n줄2\n줄3" } },
				{ type: "message", id: "r-2", timestamp: at(4), message: { role: "toolResult", toolCallId: "tc-2", toolName: "bash", isError: true, content: tenLines } },
				{ type: "custom_message", id: "cm-skill", timestamp: at(5), customType: "skill-prompt", content: "Skill preface\nUser: 스킬 지시 본문" },
				{ type: "custom_message", id: "cm-note", timestamp: at(6), customType: "notice", content: "시스템 알림 <tag>" },
				{ type: "custom_message", id: "cm-hidden", timestamp: at(7), customType: "notice", display: false, content: "숨겨진 메시지" },
				{ type: "compaction", id: "cp-1", timestamp: at(8) },
				{ type: "model_change", id: "mc-1", timestamp: at(9), model: "demo/model-v1" },
				{ type: "message", timestamp: "2026-03-01T00:00:10Z<meta>", message: { role: "user", content: "아이디 없는 발화" } },
				{ type: "message", id: "dup", timestamp: at(11), message: { role: "assistant", content: [{ type: "text", text: "중복 조각" }] } },
				{ type: "message", id: "dup", timestamp: at(11), message: { role: "assistant", content: [{ type: "text", text: "중복 조각" }] } },
			],
		},
	};

	const boundariesExact = {
		file: "omp/boundaries-exact.json",
		name: "transcripts/omp/boundaries-exact",
		host: "omp",
		input: {
			source: "omp:demo/session-boundaries-exact.jsonl",
			includeMeta: true,
			includeEvents: true,
			lines: [
				{ type: "session", id: "omp-exact-1", timestamp: at(0) },
				// 정확히 제목 60자, 첫 줄 140자
				{ type: "message", id: "u-title-60", timestamp: at(1), message: { role: "user", content: [{ type: "text", text: exactTitle60First140("가", "나") }] } },
				// 정확히 EVENT_HEAD 600자
				{ type: "message", id: "u-ev-600", timestamp: at(2), message: { role: "user", content: "e".repeat(600) } },
				// 정확히 USER_MAX 4000자
				{ type: "message", id: "u-4000", timestamp: at(3), message: { role: "user", content: "a".repeat(4000) } },
				// 정확히 SYSTEM_MAX 1500자
				{ type: "custom_message", id: "s-1500", timestamp: at(4), customType: "info", content: "d".repeat(1500) },
				// 정확히 도구 인자 100자, ERROR_LINES 8줄
				{ type: "message", id: "a-100", timestamp: at(5), message: { role: "assistant", content: [{ type: "toolCall", id: "arg-100", name: "run", arguments: { cmd: "x".repeat(100) } }] } },
				{ type: "message", id: "r-8", timestamp: at(6), message: { role: "toolResult", toolCallId: "arg-100", toolName: "run", isError: true, content: eightLines } },
			],
		},
	};

	const titleFromOrca = [
		"[Orca: recent chats, last 48 h]",
		"<<<",
		"quoted line",
		">>>",
		"=== TASK ===",
		"# 머리글 제목",
		`${"가".repeat(61)} 나머지`,
	].join("\n");

	const boundaries = {
		file: "omp/boundaries.json",
		name: "transcripts/omp/boundaries",
		host: "omp",
		input: {
			source: "omp:demo/session-boundaries.jsonl",
			includeMeta: true,
			includeEvents: true,
			lines: [
				{ type: "session", id: "omp-bound-1", timestamp: at(0) },
				// titleOf 61자 초과 → 60자 + …, FIRST_MAX 140자 초과 → 140자 + …
				{ type: "message", id: "u-title", timestamp: at(1), message: { role: "user", content: [{ type: "text", text: `${titleFromOrca} ${"나".repeat(120)}` }] } },
				// EVENT_HEAD 600 vs 601
				{ type: "message", id: "u-ev-600", timestamp: at(2), message: { role: "user", content: "e".repeat(600) } },
				{ type: "message", id: "u-ev-601", timestamp: at(3), message: { role: "user", content: "f".repeat(601) } },
				// USER_MAX = 4000 vs 4001 vs 서로게이트 쌍 가운데 절단(3999 + 😀 = 4001)
				{ type: "message", id: "u-4000", timestamp: at(4), message: { role: "user", content: "a".repeat(4000) } },
				{ type: "message", id: "u-4001", timestamp: at(5), message: { role: "user", content: "b".repeat(4001) } },
				{ type: "message", id: "u-surrogate", timestamp: at(6), message: { role: "user", content: `${"c".repeat(3999)}😀` } },
				// SYSTEM_MAX = 1500 vs 1501
				{ type: "custom_message", id: "s-1500", timestamp: at(7), customType: "info", content: "d".repeat(1500) },
				{ type: "custom_message", id: "s-1501", timestamp: at(8), customType: "info", content: "e".repeat(1501) },
				// 도구 인자 100 vs 101, ERROR_LINES 9줄
				{
					type: "message",
					id: "a-args",
					timestamp: at(9),
					message: {
						role: "assistant",
						content: [
							{ type: "toolCall", id: "arg-100", name: "run", arguments: { cmd: "x".repeat(100) } },
							{ type: "toolCall", id: "arg-101", name: "run", arguments: { cmd: "y".repeat(101) } },
						],
					},
				},
				{ type: "message", id: "r-9", timestamp: at(10), message: { role: "toolResult", toolCallId: "arg-101", toolName: "run", isError: true, content: nineLines } },
			],
		},
	};

	return [basic, boundariesExact, boundaries];
}

function buildPiSpecs() {
	const eightLines = Array.from({ length: 8 }, (_, i) => `pi-err-${i + 1}`).join("\n");
	const nineLines = Array.from({ length: 9 }, (_, i) => `pi-err-${i + 1}`).join("\n");

	const basic = {
		file: "pi/basic.json",
		name: "transcripts/pi/basic",
		host: "pi",
		input: {
			source: "pi:demo/session-basic.jsonl",
			includeMeta: true,
			lines: [
				{ type: "session", version: 3, id: "pi-basic-1", timestamp: at(0), cwd: "/work/pi-demo" },
				{ type: "session_info", id: "si-1", parentId: null, timestamp: at(1), name: "인증 흐름 점검" },
				{ type: "message", id: "m-1", parentId: null, timestamp: at(2), message: { role: "user", content: [{ type: "text", text: "토큰 만료 처리를 봐 줘" }] } },
				{
					type: "message",
					id: "m-2",
					parentId: "m-1",
					timestamp: "2026-03-01T00:00:03Z<tag>",
					message: {
						role: "assistant",
						content: [
							{ type: "text", text: "관련 코드를 확인해 볼게요." },
							{ type: "toolCall", id: "tc-1", name: "bash", arguments: { command: "grep -rn refresh src/" } },
							{ type: "toolCall", id: "tc-2", name: "read", arguments: { path: "src/missing.ts" } },
							{ type: "toolCall", id: "tc-3", name: "edit", arguments: { path: "src/auth.ts" } },
						],
					},
				},
				{ type: "message", id: "m-3", parentId: "m-2", timestamp: at(4), message: { role: "toolResult", toolCallId: "tc-1", toolName: "bash", content: [{ type: "text", text: "src/auth.ts:10\nsrc/auth.ts:20" }], isError: false } },
				{ type: "message", id: "m-4", parentId: "m-3", timestamp: at(5), message: { role: "toolResult", toolCallId: "tc-2", toolName: "read", content: [{ type: "text", text: "ENOENT: file not found" }], isError: true } },
				{ type: "model_change", id: "mc-1", parentId: "m-4", timestamp: at(6), provider: "demo-provider", modelId: "model-alpha" },
				{ type: "model_change", id: "mc-2", parentId: "mc-1", timestamp: at(7) },
				{ type: "compaction", id: "cp-1", parentId: "mc-2", timestamp: at(8), summary: "압축 요약" },
			],
		},
	};

	const boundariesExact = {
		file: "pi/boundaries-exact.json",
		name: "transcripts/pi/boundaries-exact",
		host: "pi",
		input: {
			source: "pi:demo/session-boundaries-exact.jsonl",
			includeMeta: true,
			includeEvents: true,
			lines: [
				{ type: "session", version: 3, id: "pi-exact-1" },
				// 정확히 제목 60자, 첫 줄 140자
				{ type: "message", id: "u-1", timestamp: at(1), message: { role: "user", content: exactTitle60First140("가", "나") } },
				// 정확히 EVENT_HEAD 600자
				{ type: "message", id: "u-ev-600", timestamp: at(2), message: { role: "user", content: "e".repeat(600) } },
				{ type: "message", id: "a-1", timestamp: at(3), message: { role: "assistant", content: [{ type: "toolCall", id: "tc-8", name: "bash", arguments: { command: "m".repeat(100) } }] } },
				{ type: "message", id: "r-8", timestamp: at(4), message: { role: "toolResult", toolCallId: "tc-8", toolName: "bash", isError: true, content: eightLines } },
			],
		},
	};

	const boundaries = {
		file: "pi/boundaries.json",
		name: "transcripts/pi/boundaries",
		host: "pi",
		input: {
			source: "pi:demo/session-boundaries.jsonl",
			includeMeta: true,
			includeEvents: true,
			lines: [
				{ type: "session", version: 3, id: "pi-bound-1" },
				// 제목 61자(60+…), 첫 줄 141자(140+…)
				{ type: "message", id: "u-1", timestamp: at(1), message: { role: "user", content: overTitle61First141("가", "나") } },
				{ type: "message", id: "u-ev-601", timestamp: at(2), message: { role: "user", content: "f".repeat(601) } },
				{ type: "message", id: "u-4000", timestamp: at(3), message: { role: "user", content: "a".repeat(4000) } },
				{ type: "message", id: "u-4001", timestamp: at(4), message: { role: "user", content: "b".repeat(4001) } },
				{ type: "custom_message", id: "s-1501", timestamp: at(5), customType: "hook", content: "s".repeat(1501) },
				{
					type: "message",
					id: "a-1",
					timestamp: at(6),
					message: {
						role: "assistant",
						content: [
							{ type: "toolCall", id: "tc-arg100", name: "bash", arguments: { command: "m".repeat(100) } },
							{ type: "toolCall", id: "tc-arg101", name: "bash", arguments: { command: "n".repeat(101) } },
						],
					},
				},
				{ type: "message", id: "r-err", timestamp: at(7), message: { role: "toolResult", toolCallId: "tc-arg100", toolName: "bash", isError: true, content: nineLines } },
			],
		},
	};

	const noUserMeta = {
		file: "pi/no-user-meta.json",
		name: "transcripts/pi/no-user-meta",
		host: "pi",
		input: {
			source: "pi:demo/session-empty.jsonl",
			includeMeta: true,
			lines: [
				{ type: "session", version: 3, id: "pi-empty-1", timestamp: at(0), cwd: "/work/pi-demo" },
				{ type: "session_info", id: "si-1", timestamp: at(1), name: "빈 세션" },
			],
		},
	};

	return [basic, boundariesExact, boundaries, noUserMeta];
}

function buildClaudeSpecs() {
	const tenErrors = Array.from({ length: 10 }, (_, i) => `claude-err-${i + 1}`).join("\n");
	const basic = {
		file: "claude/basic.json",
		name: "transcripts/claude/basic",
		host: "claude",
		input: {
			source: "claude:demo/session-basic.jsonl",
			includeMeta: true,
			lines: [
				{ type: "user", uuid: "meta-1", sessionId: "cl-basic-1", isMeta: true, cwd: "/work/claude-demo", timestamp: at(0), message: { content: "<local-command-stdout>ignored</local-command-stdout>" } },
				{ type: "user", uuid: "u-1", sessionId: "cl-basic-1", cwd: "/work/claude-demo", timestamp: at(1), message: { content: "<command-name>/review</command-name> 나머지 인자" } },
				{
					type: "assistant",
					uuid: "a-1",
					sessionId: "cl-basic-1",
					timestamp: "2026-03-01T00:00:02Z<xml>",
					message: {
						model: "demo-claude-1",
						content: [
							{ type: "text", text: "검토를 시작할게요." },
							{ type: "tool_use", id: "tu-1", name: "Bash", input: { description: "테스트 실행", command: "npm test" } },
							{ type: "tool_use", id: "tu-2", name: "Read", input: { file_path: "/work/claude-demo/app.mjs" } },
							{ type: "tool_use", id: "tu-3", name: "Grep", input: { pattern: "TODO" } },
						],
					},
				},
				{
					type: "user",
					uuid: "tr-1",
					sessionId: "cl-basic-1",
					timestamp: at(3),
					message: {
						content: [
							{ type: "tool_result", tool_use_id: "tu-1", content: "ok-1\nok-2" },
							{ type: "tool_result", tool_use_id: "tu-2", is_error: true, content: tenErrors },
						],
					},
				},
				{ type: "assistant", uuid: "sc-1", sessionId: "cl-basic-1", isSidechain: true, timestamp: at(4), message: { content: [{ type: "text", text: "사이드체인 제외" }] } },
				{ type: "assistant", uuid: "err-1", sessionId: "cl-basic-1", isApiErrorMessage: true, apiErrorStatus: 529, timestamp: at(5), message: { model: "demo-claude-1", content: [] } },
				{ type: "assistant", uuid: "a-2", sessionId: "cl-basic-1", timestamp: at(6), message: { model: "demo-claude-2", content: [{ type: "text", text: "다시 이어서 설명합니다." }] } },
			],
		},
	};

	// 정확 경계(boundaries-exact): 제목 60, 첫 줄 140, EVENT_HEAD 600, SUB_PROMPT_MAX 300, SUB_TEXT_MAX 400, SUB_MAX 8000 정확(줄임 없음)
	const exactSubMark = sourceWriter("claude:cl-exact-1:agent:agent-exact.jsonl", "scout (exact)");
	const exactMaxBlocksEntries = [];
	for (let i = 0; i < 16; i++) {
		exactMaxBlocksEntries.push(
			makeExactSubagentEntry(exactSubMark, {
				uuid: `ex-${String(i).padStart(2, "0")}`,
				timestamp: at(2 + i),
				prefix: `B${String(i).padStart(2, "0")}-`,
				targetPlusOne: 500, // 16 * 500 = 8000 정확
			}),
		);
	}
	const exactPromptTextEntries = [
		{ type: "user", uuid: "ep-u0", timestamp: at(2), message: { content: "지".repeat(300) } },
		{ type: "user", uuid: "ep-u1", timestamp: at(3), message: { content: "후".repeat(400) } },
		{ type: "assistant", uuid: "ep-a0", timestamp: at(4), message: { content: [{ type: "text", text: "답".repeat(400) }] } },
	];

	const boundariesExact = {
		file: "claude/boundaries-exact.json",
		name: "transcripts/claude/boundaries-exact",
		host: "claude",
		input: {
			source: "claude:demo/session-exact.jsonl",
			sessionRelPath: "demo/session-exact.jsonl",
			includeMeta: true,
			includeEvents: true,
			lines: [
				{ type: "user", uuid: "u-0", sessionId: "cl-exact-1", cwd: "/work/claude-exact", timestamp: at(0), message: { content: exactTitle60First140("한", "글") } },
				{ type: "user", uuid: "u-ev-600", sessionId: "cl-exact-1", timestamp: at(1), message: { content: "e".repeat(600) } },
				{
					type: "assistant",
					uuid: "a-spawn",
					sessionId: "cl-exact-1",
					timestamp: at(2),
					message: {
						model: "demo-claude-1",
						content: [
							{ type: "tool_use", id: "spawn-exact-8000", name: "Agent", input: { description: "정확 8000" } },
							{ type: "tool_use", id: "spawn-exact-text", name: "Agent", input: { description: "정확 300과 400" } },
						],
					},
				},
			],
			files: {
				"demo/session-exact/subagents/agent-exact.jsonl": exactMaxBlocksEntries,
				"demo/session-exact/subagents/agent-exact.meta.json": JSON.stringify({
					toolUseId: "spawn-exact-8000",
					agentType: "scout",
					description: "정확 8000",
				}),
				"demo/session-exact/subagents/agent-text.jsonl": exactPromptTextEntries,
				"demo/session-exact/subagents/agent-text.meta.json": JSON.stringify({
					toolUseId: "spawn-exact-text",
					agentType: "reader",
					description: "정확 300과 400",
				}),
			},
		},
	};

	// 상한 초과 경계(subagents-and-boundaries):
	// 제목 61, 첫 줄 141, EVENT_HEAD 601, SUB_PROMPT_MAX 301, SUB_TEXT_MAX 401,
	// SUB_MAX 8001 (head = 6*500 = 3000 정확, middle = 500+501 = 1001 2개 생략, tail = 8*500 = 4000 정확)
	const overSubMark = sourceWriter("claude:cl-sub-1:agent:agent-over.jsonl", "scout<v1> (over)");
	const overSizes = [
		...Array(6).fill(500), // head 3000 정확 (6개 유지)
		500, 501, // middle 1001 (2개 줄임)
		...Array(8).fill(500), // tail 4000 정확 (8개 유지) → 총합 8001
	];
	assert.equal(overSizes.reduce((s, n) => s + n, 0), 8001);
	const overChildEntries = overSizes.map((targetPlusOne, i) =>
		makeExactSubagentEntry(overSubMark, {
			uuid: `ov-${String(i).padStart(2, "0")}`,
			timestamp: at(4 + i),
			prefix: `M${String(i).padStart(2, "0")}-`,
			targetPlusOne,
		}),
	);

	const clipChildEntries = [
		{ type: "user", uuid: "cp-u0", timestamp: at(2), message: { content: "지".repeat(301) } },
		{ type: "user", uuid: "cp-u1", timestamp: at(3), message: { content: "후".repeat(401) } },
		{ type: "assistant", uuid: "cp-a0", timestamp: at(4), message: { content: [{ type: "text", text: "답".repeat(401) }] } },
	];

	const timedChildEntries = [
		{ type: "user", uuid: "tc-u0", timestamp: at(1), message: { content: "시간순 서브에이전트 지시" } },
		{ type: "assistant", uuid: "tc-dup", timestamp: at(2), message: { content: [{ type: "text", text: "첫 번째 조각" }] } },
		{ type: "assistant", uuid: "tc-dup", timestamp: at(2), message: { content: [{ type: "text", text: "두 번째 조각" }] } },
	];

	const subagentsAndBoundaries = {
		file: "claude/subagents-and-boundaries.json",
		name: "transcripts/claude/subagents-and-boundaries",
		host: "claude",
		input: {
			source: "claude:demo/session-sub.jsonl",
			sessionRelPath: "demo/session-sub.jsonl",
			includeMeta: true,
			includeEvents: true,
			lines: [
				{ type: "user", uuid: "u-0", sessionId: "cl-sub-1", cwd: "/work/claude-sub", timestamp: at(0), message: { content: overTitle61First141("한", "글") } },
				{ type: "user", uuid: "u-ev-601", sessionId: "cl-sub-1", timestamp: at(1), message: { content: "f".repeat(601) } },
				{
					type: "assistant",
					uuid: "a-spawn",
					sessionId: "cl-sub-1",
					timestamp: at(2),
					message: {
						model: "demo-claude-1",
						content: [
							{ type: "tool_use", id: "spawn-over-8001", name: "Agent", input: { description: "8001 경계 조사" } },
							{ type: "tool_use", id: "spawn-clip-301", name: "Agent", input: { description: "301과 401 잘림" } },
							{ type: "tool_use", id: "arg-100", name: "Bash", input: { cmd: "p".repeat(100) } },
							{ type: "tool_use", id: "arg-101", name: "Bash", input: { cmd: "q".repeat(101) } },
						],
					},
				},
				{ type: "user", uuid: "u-4000", sessionId: "cl-sub-1", timestamp: at(40), message: { content: "a".repeat(4000) } },
				{ type: "user", uuid: "u-4001", sessionId: "cl-sub-1", timestamp: at(41), message: { content: "b".repeat(4001) } },
			],
			files: {
				"demo/session-sub/subagents/agent-over.jsonl": overChildEntries,
				"demo/session-sub/subagents/agent-over.meta.json": JSON.stringify({
					toolUseId: "spawn-over-8001",
					agentType: "scout<v1>",
					description: "8001 경계 조사",
					model: "mini-1",
				}),
				"demo/session-sub/subagents/agent-clip.jsonl": clipChildEntries,
				"demo/session-sub/subagents/agent-clip.meta.json": JSON.stringify({
					toolUseId: "spawn-clip-301",
					agentType: "reader",
					description: "301과 401 잘림",
				}),
				"demo/session-sub/subagents/agent-timed.jsonl": timedChildEntries,
				"demo/session-sub/subagents/agent-timed.meta.json": JSON.stringify({
					agentType: "observer",
					description: "시간순 작업",
				}),
			},
		},
	};

	return [basic, boundariesExact, subagentsAndBoundaries];
}

function buildCodexSpecs() {
	const eightErrors = Array.from({ length: 8 }, (_, i) => `codex-err-${i + 1}`).join("\n");
	const nineErrors = Array.from({ length: 9 }, (_, i) => `codex-err-${i + 1}`).join("\n");
	const tenErrors = Array.from({ length: 10 }, (_, i) => `codex-err-${i + 1}`).join("\n");

	const basic = {
		file: "codex/basic.json",
		name: "transcripts/codex/basic",
		host: "codex",
		input: {
			source: "codex:2026/03/01/rollout-basic.jsonl",
			includeMeta: true,
			lines: [
				{ type: "session_meta", timestamp: at(0), payload: { session_id: "cx-basic-1", timestamp: at(0), cwd: "/work/codex-demo" } },
				{ type: "turn_context", ordinal: 1, timestamp: at(1), payload: { turn_id: "t-1", model: "demo-gpt-1" } },
				{ type: "turn_context", ordinal: 2, timestamp: at(1), payload: { turn_id: "t-2", model: "demo-gpt-1" } },
				{ type: "response_item", timestamp: at(2), payload: { type: "message", id: "u-env", role: "user", content: [{ type: "input_text", text: "<environment_context><cwd>/work/codex-demo</cwd></environment_context>" }] } },
				{ type: "response_item", timestamp: at(2), payload: { type: "message", id: "dev-1", role: "developer", content: [{ type: "input_text", text: "developer prompt" }] } },
				{
					type: "response_item",
					timestamp: at(3),
					payload: {
						type: "message",
						id: "u-1",
						role: "user",
						content: [
							{
								type: "input_text",
								text: '<external_codex_apps_open_page>{"page":1}</external_codex_apps_open_page>\n# Files mentioned by the user:\n## a.mjs\n## My request:\n에러 원인을 찾아 줘',
							},
						],
					},
				},
				{ type: "response_item", timestamp: at(4), payload: { type: "reasoning", summary: [] } },
				{ type: "response_item", timestamp: "2026-03-01T00:00:05Z<cx>", payload: { type: "message", id: "a-1", role: "assistant", content: [{ type: "output_text", text: "로그를 확인해 볼게요." }] } },
				{
					type: "response_item",
					timestamp: at(6),
					payload: {
						type: "custom_tool_call",
						id: "ctc-1",
						call_id: "call-1",
						name: "exec",
						input: 'const r = await tools.exec_command({ cmd: "ls -la" });\n',
					},
				},
				{ type: "response_item", timestamp: at(7), payload: { type: "custom_tool_call_output", id: "ctco-1", call_id: "call-1", output: [{ type: "input_text", text: "file1\nfile2" }] } },
				{
					type: "response_item",
					timestamp: at(8),
					payload: {
						type: "function_call",
						id: "fc-2",
						call_id: "call-2",
						name: "shell",
						arguments: JSON.stringify({ secret: "gAAAAA_encrypted", command: "cat missing.txt" }),
					},
				},
				{ type: "response_item", timestamp: at(9), payload: { type: "function_call_output", id: "fco-2", call_id: "call-2", output: `Script failed\n${tenErrors}` } },
				{
					type: "response_item",
					timestamp: at(10),
					payload: {
						type: "function_call",
						id: "fc-3",
						call_id: "call-3",
						name: "shell",
						arguments: JSON.stringify({ command: "exit 2" }),
					},
				},
				{ type: "response_item", timestamp: at(11), payload: { type: "function_call_output", id: "fco-3", call_id: "call-3", output: '{"exit_code": 2, "stderr": "bad arg"}' } },
				{
					type: "response_item",
					timestamp: at(12),
					payload: { type: "custom_tool_call", id: "ctc-4", call_id: "call-4", name: "exec", input: 'const c = "git status | head -n 5"; run(c);' },
				},
				{ type: "compacted", ordinal: 10, timestamp: at(13), payload: { message: "" } },
				{ type: "event_msg", ordinal: 11, timestamp: at(14), payload: { type: "turn_aborted", turn_id: "t-2", reason: "interrupted" } },
			],
		},
	};

	const boundariesExact = {
		file: "codex/boundaries-exact.json",
		name: "transcripts/codex/boundaries-exact",
		host: "codex",
		input: {
			source: "codex:2026/03/01/rollout-boundaries-exact.jsonl",
			includeMeta: true,
			includeEvents: true,
			lines: [
				{ type: "session_meta", timestamp: at(0), payload: { session_id: "cx-exact-1", timestamp: at(0) } },
				// 정확히 제목 60자, 첫 줄 140자
				{ type: "response_item", timestamp: at(1), payload: { type: "message", id: "u-1", role: "user", content: [{ type: "input_text", text: exactTitle60First140("다", "라") }] } },
				// 정확히 EVENT_HEAD 600자
				{ type: "response_item", timestamp: at(2), payload: { type: "message", id: "u-ev-600", role: "user", content: [{ type: "input_text", text: "e".repeat(600) }] } },
				// 정확히 ERROR_LINES 8줄 (Script failed 포함 총 8줄)
				{ type: "response_item", timestamp: at(3), payload: { type: "function_call", id: "fc-8", call_id: "c-8", name: "shell", arguments: JSON.stringify({ cmd: "x".repeat(100) }) } },
				{ type: "response_item", timestamp: at(4), payload: { type: "function_call_output", id: "fco-8", call_id: "c-8", output: `Script failed\n${eightErrors.split("\n").slice(0, 7).join("\n")}` } },
			],
		},
	};

	const boundaries = {
		file: "codex/boundaries.json",
		name: "transcripts/codex/boundaries",
		host: "codex",
		input: {
			source: "codex:2026/03/01/rollout-boundaries.jsonl",
			includeMeta: true,
			includeEvents: true,
			lines: [
				{ type: "session_meta", timestamp: at(0), payload: { session_id: "cx-bound-1", timestamp: at(0) } },
				// 제목 61자(60+…), 첫 줄 141자(140+…)
				{ type: "response_item", timestamp: at(1), payload: { type: "message", id: "u-1", role: "user", content: [{ type: "input_text", text: overTitle61First141("다", "라") }] } },
				{ type: "response_item", timestamp: at(2), payload: { type: "message", id: "u-ev-601", role: "user", content: [{ type: "input_text", text: "f".repeat(601) }] } },
				// USER_MAX 4000 vs 4001
				{ type: "response_item", timestamp: at(3), payload: { type: "message", id: "u-4000", role: "user", content: [{ type: "input_text", text: "a".repeat(4000) }] } },
				{ type: "response_item", timestamp: at(4), payload: { type: "message", id: "u-4001", role: "user", content: [{ type: "input_text", text: "b".repeat(4001) }] } },
				// tool arg 100 vs 101, ERROR_LINES 9줄 초과
				{ type: "response_item", timestamp: at(5), payload: { type: "function_call", id: "fc-100", call_id: "c-100", name: "shell", arguments: JSON.stringify({ cmd: "x".repeat(100) }) } },
				{ type: "response_item", timestamp: at(6), payload: { type: "function_call", id: "fc-101", call_id: "c-101", name: "shell", arguments: JSON.stringify({ cmd: "y".repeat(101) }) } },
				{ type: "response_item", timestamp: at(7), payload: { type: "function_call_output", id: "fco-9", call_id: "c-101", output: `Script failed\n${nineErrors}` } },
			],
		},
	};

	return [basic, boundariesExact, boundaries];
}

function buildGeminiSpecs() {
	const eightErrors = Array.from({ length: 8 }, (_, i) => `gem-err-${i + 1}`).join("\n");
	const nineErrors = Array.from({ length: 9 }, (_, i) => `gem-err-${i + 1}`).join("\n");
	const tenErrors = Array.from({ length: 10 }, (_, i) => `gem-err-${i + 1}`).join("\n");

	const basic = {
		file: "gemini/basic.json",
		name: "transcripts/gemini/basic",
		host: "gemini",
		input: {
			source: "gemini:demo/chats/session-basic.jsonl",
			sessionRelPath: "demo/chats/session-basic.jsonl",
			includeMeta: true,
			lines: [
				{ sessionId: "gm-basic-1", projectHash: "abcd1234", startTime: at(0), lastUpdated: at(0), kind: "main" },
				{ id: "ctx-1", timestamp: at(0), type: "user", content: [{ text: "<session_context>ignored</session_context>" }] },
				{ id: "ctx-2", timestamp: at(0), type: "user", content: [{ text: "<hook_context>ignored</hook_context>" }] },
				{ id: "u-1", timestamp: at(1), type: "user", content: [{ text: "버그 원인을 알려 줘" }] },
				{
					id: "g-1",
					timestamp: "2026-03-01T00:00:02Z<gm>",
					type: "gemini",
					content: [{ text: "속으로 생각하는 글", thought: true }, { text: "코드를 먼저 볼게요." }],
					toolCalls: [
						{ id: "c-1", name: "read_file", args: { path: "/work/gem/a.mjs" }, status: "success", resultDisplay: { fileContent: "line1\nline2" } },
						{ id: "c-2", name: "run_shell", args: { command: "npm test" }, status: "error", result: [{ text: tenErrors }] },
						{ id: "c-3", name: "edit", args: { path: "b.mjs" }, status: "cancelled" },
						{ id: "c-4", name: "glob", args: { pattern: "*.mjs" }, status: "executing" },
					],
				},
				{
					id: "g-2",
					timestamp: at(3),
					type: "gemini",
					content: [{ functionCall: { name: "search", args: { query: "needle" } } }],
				},
				{ id: "i-1", timestamp: at(4), type: "info", content: "정보 알림" },
				{ id: "w-1", timestamp: at(5), type: "warning", content: "경고 알림" },
				{ id: "u-drop", timestamp: at(6), type: "user", content: "되돌릴 질문" },
				{ $rewindTo: "u-drop" },
				{ $set: { summary: "제미니 기본 전사" } },
			],
			files: {
				"demo/.project_root": "/work/gemini-project-root\n",
			},
		},
	};

	const boundariesExact = {
		file: "gemini/boundaries-exact.json",
		name: "transcripts/gemini/boundaries-exact",
		host: "gemini",
		input: {
			source: "gemini:demo/chats/session-boundaries-exact.jsonl",
			includeMeta: true,
			includeEvents: true,
			lines: [
				{ sessionId: "gm-exact-1", startTime: at(0), directories: ["/work/gem-exact"], summary: "제미니 정확 경계" },
				// 정확히 FIRST_MAX 140자
				{ id: "u-first-140", timestamp: at(1), type: "user", content: "라".repeat(140) },
				// 정확히 EVENT_HEAD 600자
				{ id: "u-ev-600", timestamp: at(2), type: "user", content: "e".repeat(600) },
				{ id: "u-4000", timestamp: at(3), type: "user", content: "a".repeat(4000) },
				{ id: "e-1500", timestamp: at(4), type: "info", content: "c".repeat(1500) },
				{
					id: "g-exact",
					timestamp: at(5),
					type: "gemini",
					content: "",
					toolCalls: [
						{ id: "c-100", name: "run", args: { cmd: "x".repeat(100) }, status: "error", result: [{ text: eightErrors }] },
					],
				},
			],
		},
	};

	const boundaries = {
		file: "gemini/boundaries.json",
		name: "transcripts/gemini/boundaries",
		host: "gemini",
		input: {
			source: "gemini:demo/chats/session-boundaries.jsonl",
			includeMeta: true,
			includeEvents: true,
			lines: [
				{ sessionId: "gm-bound-1", startTime: at(0), directories: ["/work/gem-bound"] },
				{ id: "u-old", timestamp: at(0), type: "user", content: "체크포인트로 교체될 질문" },
				{
					$set: {
						summary: "제미니 경계값",
						messages: [
							{ id: "u-slash", timestamp: at(1), type: "user", content: "/help" },
							// FIRST_MAX 141자 → 140 + …
							{ id: "u-first", timestamp: at(2), type: "user", content: "라".repeat(141) },
							// EVENT_HEAD 600 vs 601
							{ id: "u-ev-600", timestamp: at(3), type: "user", content: "e".repeat(600) },
							{ id: "u-ev-601", timestamp: at(4), type: "user", content: "f".repeat(601) },
							{ id: "u-4000", timestamp: at(5), type: "user", content: "a".repeat(4000) },
							{ id: "u-4001", timestamp: at(6), type: "user", content: "b".repeat(4001) },
							{ id: "e-1500", timestamp: at(7), type: "error", content: "c".repeat(1500) },
							{ id: "e-1501", timestamp: at(8), type: "error", content: "d".repeat(1501) },
							{
								id: "g-args",
								timestamp: at(9),
								type: "gemini",
								content: "",
								toolCalls: [
									{ id: "c-100", name: "run", args: { cmd: "x".repeat(100) }, status: "success", result: [{ text: "ok" }] },
									{ id: "c-101", name: "run", args: { cmd: "y".repeat(101) }, status: "error", result: [{ text: nineErrors }] },
								],
							},
						],
					},
				},
			],
		},
	};

	return [basic, boundariesExact, boundaries];
}

function buildAntigravitySpecs() {
	const basic = {
		file: "antigravity/basic.json",
		name: "transcripts/antigravity/basic",
		host: "antigravity",
		input: {
			now: 1772326923000,
			summary: {
				source: "cli",
				id: "00000000-0000-4000-8000-000000000201",
				title: "Antigravity 기본 <전사>",
				uris: ["/fixture-home/work/agy-demo"],
				time: "2026-03-01 00:00:00.000000+00:00",
			},
			steps: [
				{ kind: "ignored", stepType: 101, bytes: [1, 2, 3] },
				{ kind: "user", text: "저장소 상태를 봐 줘\n두 번째 줄", ts: at(0) },
				{ kind: "agent", answer: "초안", fixed: "정리된 답입니다.", thought: "숨길 생각", ts: at(1) },
				// call id 에 < 가 들어가는 사례 (c<1>)
				{ kind: "agent", calls: [{ id: "c<1>", name: "run_command", args: { cmd: "git status" } }], ts: at(2) },
				// 본문 역슬래시 보존 검증(Windows 경로 정규화가 본문을 망가뜨리지 않음)
				{ kind: "result", body: "M app/server.mjs\nwin\\path\\sample.txt", ts: at(3) },
				{ kind: "result", body: "", ts: at(4) },
				{ kind: "raw", stepType: 15, hex: "ffffff" },
				{ kind: "agent", answer: "모두 확인했어요.", ts: at(5) },
			],
		},
	};

	const boundariesExact = {
		file: "antigravity/boundaries-exact.json",
		name: "transcripts/antigravity/boundaries-exact",
		host: "antigravity",
		input: {
			now: 1772326923000,
			summary: {
				source: "ide",
				id: "00000000-0000-4000-8000-000000000203",
				// TITLE_MAX = 80 정확 (말줄임표 없음)
				title: "마".repeat(80),
				uris: ["/fixture-home/work/agy-exact"],
				time: "2026-03-01 00:00:00.000000+00:00",
			},
			steps: [
				{ kind: "user", text: "a".repeat(4000), ts: at(0) },
				{ kind: "agent", calls: [{ id: "c<1>", name: "run", args: { cmd: "x".repeat(100) } }], ts: at(1) },
				{ kind: "result", body: "r".repeat(300), ts: at(2) },
			],
		},
	};

	const boundaries = {
		file: "antigravity/boundaries.json",
		name: "transcripts/antigravity/boundaries",
		host: "antigravity",
		input: {
			now: 1772326923000,
			summary: {
				source: "ide",
				id: "00000000-0000-4000-8000-000000000202",
				// TITLE_MAX = 80 초과 → 79자 + …
				title: "마".repeat(81),
				uris: ["/fixture-home/work/agy-bound"],
				time: "2026-03-01 00:00:00.000000+00:00",
			},
			steps: [
				{ kind: "user", text: "a".repeat(4000), ts: at(0) },
				{ kind: "user", text: "b".repeat(4001), ts: at(1) },
				{
					kind: "agent",
					calls: [
						{ id: "c<1>", name: "run", args: { cmd: "x".repeat(100) } },
						{ id: "arg-101", name: "run", args: { cmd: "y".repeat(101) } },
					],
					ts: at(2),
				},
				{ kind: "result", body: "r".repeat(300), ts: at(3) },
				{ kind: "result", body: "s".repeat(301), ts: at(4) },
			],
		},
	};

	return [basic, boundariesExact, boundaries];
}

export async function buildGoldens() {
	const specs = [
		...buildOmpSpecs(),
		...buildPiSpecs(),
		...buildClaudeSpecs(),
		...buildCodexSpecs(),
		...buildGeminiSpecs(),
		...buildAntigravitySpecs(),
	];
	const out = [];
	for (const { file, ...rest } of specs) {
		const expected = await evalTranscriptGolden(rest);
		out.push({ file, doc: { ...rest, expected } });
	}
	return out;
}

async function listJsonFiles(dir, prefix = "") {
	const entries = await readdir(dir, { withFileTypes: true }).catch(() => []);
	const found = [];
	for (const entry of entries) {
		const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
		if (entry.isDirectory()) found.push(...(await listJsonFiles(join(dir, entry.name), rel)));
		else if (entry.name.endsWith(".json")) found.push(rel);
	}
	return found.sort();
}

async function syncFiles(outDir, items, check) {
	const expectedFiles = new Set(items.map((item) => item.file));
	const diffs = [];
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
		for (const rel of await listJsonFiles(outDir)) {
			if (!expectedFiles.has(rel)) diffs.push(`extra: ${relative(ROOT, join(outDir, rel))}`);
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
		console.log(`transcripts: ${items.length} golden files up to date`);
	} else {
		console.log(`transcripts: wrote ${items.length} golden files`);
	}
}
