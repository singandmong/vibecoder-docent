#!/usr/bin/env node
// ACP 가 없는 에이전트를 도슨트에 붙이는 연결 프로그램 예제. 규칙은 옆의 README.md.
// 이 예제가 읽는 기록: <폴더>/<세션 id>.jsonl, 한 줄에 {"role": "user"|"assistant"|"tool", "text": "...", "cwd": "..."(첫 줄)}.
// 다른 도구에 쓸 때는 sessions() 와 messages() 만 그 도구의 기록에 맞게 고친다.
//
//   docent agent add my-agent -- node bridge-example.mjs <기록 폴더>
import { readdirSync, readFileSync, statSync } from "node:fs";
import { basename, join } from "node:path";
import { createInterface } from "node:readline";

const FOLDER = process.argv[2];

const read = (id) => readFileSync(join(FOLDER, `${basename(id)}.jsonl`), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));

/** 세션 목록. 최근 것부터. */
function sessions() {
	return readdirSync(FOLDER)
		.filter((name) => name.endsWith(".jsonl"))
		.map((name) => {
			const id = basename(name, ".jsonl"), lines = read(id);
			return { sessionId: id, cwd: lines[0]?.cwd ?? "", title: lines.find((l) => l.role === "user")?.text ?? "", updatedAt: statSync(join(FOLDER, name)).mtime.toISOString() };
		})
		.sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
}

/** 대화 하나를 처음부터 차례대로. */
function messages(id) {
	return read(id).map(({ role, text, questions }, n) => role === "tool"
		? { sessionUpdate: "tool_call", toolCallId: String(n), title: text, status: "completed", ...(questions && { rawInput: { questions } }) }
		: { sessionUpdate: role === "user" ? "user_message_chunk" : "agent_message_chunk", messageId: String(n), content: { type: "text", text } });
}

const send = (frame) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...frame })}\n`);

const methods = {
	initialize: () => ({ protocolVersion: 1, agentInfo: { name: "bridge-example", version: "1" }, agentCapabilities: { loadSession: true, sessionCapabilities: { list: {} } } }),
	"session/list": () => ({ sessions: sessions() }),
	"session/load": ({ sessionId }) => {
		for (const update of messages(sessionId)) send({ method: "session/update", params: { sessionId, update } });
		return {};
	},
};

createInterface({ input: process.stdin }).on("line", (line) => {
	const { id, method, params } = JSON.parse(line);
	if (id === undefined) return;
	try {
		if (!methods[method]) return send({ id, error: { code: -32601, message: `Unknown method: ${method}` } });
		send({ id, result: methods[method](params) });
	} catch (error) {
		send({ id, error: { code: -32603, message: error.message } });
	}
});
