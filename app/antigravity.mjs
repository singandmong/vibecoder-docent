// Antigravity(IDE, CLI agy) 세션 제공자 (ADR 0056 interface, ADR 0085 결정 1).
// 세션 목록은 `conversation_summaries.db`, 본문은 `conversations/<id>.db` 의 steps 표(step_payload 는 protobuf)에서 읽는다.
// 저장소는 파일 꼬리가 아니라 SQLite 라서 목록, 전사, 라이브 사건을 이 모듈이 직접 만든다. 대화 내용은 어디에도 남기지 않는다.
// `node:sqlite` 가 없는 node 에서는 제공자를 만들지 않고(null) 로그 한 줄만 남긴다.
import { stat } from "node:fs/promises";
import { basename, isAbsolute, join } from "node:path";
import { fileURLToPath } from "node:url";
import { askQuestionLines } from "../scripts/event-text.mjs";
import { transcriptHeader } from "../scripts/transcript-jsonl.mjs";
import { sourceWriter } from "../scripts/transcript-source.mjs";
import { httpError } from "./errors.mjs";
import { herdrEntryForId } from "./herdr-workspaces.mjs";
import { watchSource } from "./live.mjs";
import { headOf } from "./repo.mjs";
import { autoKindOf } from "./session-place.mjs";
import { firstSentence } from "./session-recent.mjs";
import { isAuto } from "./session-view.mjs";

const DatabaseSync = await import("node:sqlite").then((m) => m.DatabaseSync, () => null);

const ID = "antigravity";
const SOURCES = { ide: ".gemini/antigravity", cli: ".gemini/antigravity-cli" };
const SID = /^antigravity:(ide|cli)\/([A-Za-z0-9_-]{8,64})$/;
const TITLE_MAX = 80;
const FIRST_MAX = 140;
const USER_MAX = 4000;
const TOOL_ARG_MAX = 100;
const TOOL_RESULT_MAX = 300;
const MAX_SESSION_BYTES = 80 * 1024 * 1024;
const TRANSCRIPT_CACHE = 8;
const REPLAY_STEPS = 400;
const RECENT_STEPS = 40;
const NO_BODY = "이 Antigravity 대화는 본문 파일이 없어 읽을 수 없어요.";

// ───────── protobuf (스키마 없는 wire 형식. 아래 경로의 필드만 해석한다) ─────────

function varint(buf, pos) {
	let value = 0, scale = 1;
	for (let i = 0; i < 10; i++) {
		if (pos >= buf.length) throw new Error("truncated varint");
		const byte = buf[pos++];
		value += (byte & 0x7f) * scale;
		if (!(byte & 0x80)) return [value, pos];
		scale *= 128;
	}
	throw new Error("varint too long");
}

/** 메시지 하나의 필드를 `번호 → 값들` 로. wire 0 은 숫자, 1/2/5 는 Buffer. 틀린 바이트면 던진다. */
function fieldsOf(buf) {
	const out = new Map();
	let pos = 0;
	while (pos < buf.length) {
		let tag;
		[tag, pos] = varint(buf, pos);
		const field = Math.floor(tag / 8), wire = tag % 8;
		let value;
		if (wire === 0) [value, pos] = varint(buf, pos);
		else if (wire === 1 || wire === 5) {
			const size = wire === 1 ? 8 : 4;
			if (pos + size > buf.length) throw new Error("truncated fixed");
			value = buf.subarray(pos, pos += size);
		} else if (wire === 2) {
			let size;
			[size, pos] = varint(buf, pos);
			if (pos + size > buf.length) throw new Error("truncated length");
			value = buf.subarray(pos, pos += size);
		} else throw new Error(`unsupported wire type ${wire}`);
		if (field === 0) throw new Error("field 0");
		const list = out.get(field);
		if (list) list.push(value);
		else out.set(field, [value]);
	}
	return out;
}

/** 경로(필드 번호들)의 마지막 값들. 중간은 길이 필드를 메시지로 읽는다. */
function walk(fields, path) {
	let level = [fields];
	for (const [i, field] of path.entries()) {
		const next = [];
		for (const f of level) for (const v of f.get(field) ?? []) {
			if (i === path.length - 1) next.push(v);
			else if (Buffer.isBuffer(v)) next.push(fieldsOf(v));
		}
		level = next;
		if (i === path.length - 1) return level;
	}
	return [];
}
const text = (fields, ...path) => {
	const v = walk(fields, path)[0];
	return Buffer.isBuffer(v) ? v.toString("utf8") : "";
};
const number = (fields, ...path) => {
	const v = walk(fields, path)[0];
	return typeof v === "number" ? v : null;
};

const clip = (s, max) => (s.length > max ? `${s.slice(0, max)}\n…(잘림)` : s);
const flat = (s) => s.replace(/\s+/g, " ").trim();

/** 질문 도구 인자(JSON)에서 `[{ text, options:[label…], multi }]`. 키 이름은 방어적으로 읽는다. 모양이 아니면 빈 배열. */
function questionsOf(args) {
	let parsed;
	try { parsed = JSON.parse(args); } catch { return []; }
	const list = Array.isArray(parsed?.questions) ? parsed.questions : [];
	return list.filter((q) => q && typeof q === "object").map((q) => {
		const options = (Array.isArray(q.options) ? q.options : []).map((o) => (typeof o === "string" ? o : String(o?.label ?? o?.text ?? ""))).filter(Boolean);
		const asked = [q.question, q.Question, q.text].find((v) => typeof v === "string" && v.trim());
		return { text: asked ?? (options.length ? "선택해 주세요" : "질문"), options, multi: q.is_multi_select === true };
	});
}

/**
 * 단계 하나 → `{ idx, ts, items }`. items: user, assistant, call(id, name, args, questions), result(args, text).
 * 해석하지 못하는 단계는 null(그 단계만 건너뛴다).
 */
function decodeStep(idx, type, payload) {
	try {
		if (type !== 14 && type !== 15 && type !== 132) return null;
		const top = fieldsOf(Buffer.from(payload));
		const secs = number(top, 5, 1, 1);
		const nanos = number(top, 5, 1, 2) ?? 0;
		const ts = secs ? new Date(secs * 1000 + Math.floor(nanos / 1e6)).toISOString() : null;
		const items = [];
		if (type === 14) {
			const t = text(top, 19, 2);
			if (t.trim()) items.push({ k: "user", text: t });
		} else if (type === 15) {
			const t = text(top, 20, 8) || text(top, 20, 1);
			if (t.trim()) items.push({ k: "assistant", text: t });
			for (const call of walk(top, [20, 7])) {
				if (!Buffer.isBuffer(call)) continue;
				const f = fieldsOf(call);
				const name = text(f, 2), args = text(f, 3);
				items.push({ k: "call", id: text(f, 1) || String(items.length), name, args, questions: name === "ask_question" ? questionsOf(args) : [] });
			}
		} else {
			const args = walk(top, [140, 1]).filter(Buffer.isBuffer).map((b) => { const f = fieldsOf(b); return [text(f, 1), text(f, 2)]; });
			items.push({ k: "result", args, text: text(top, 140, 2, 1) });
		}
		return { idx, ts, items };
	} catch {
		return null;
	}
}

/** 단계들 → 사건 카드 후보(다른 adapter 의 events 와 같은 모양). */
function eventsOf(steps) {
	const out = [];
	for (const step of steps) {
		for (const item of step?.items ?? []) {
			const base = step.ts ? { ts: step.ts } : {};
			if (item.k === "user") out.push({ kind: "user", text: item.text, ...base });
			else if (item.k === "assistant") out.push({ kind: "assistant", text: item.text, ...base });
			else if (item.k === "call") {
				for (const q of item.questions) out.push({ kind: "question", text: q.text, options: q.options.map((label) => ({ label, description: "" })), ...base });
			}
		}
	}
	return out;
}

// ───────── SQLite ─────────

/** 읽기 전용으로 열어 `fn(db)` 를 돌리고 닫는다. immutable 로 열면 WAL 의 최근 쓰기를 놓친다. */
function withDb(path, fn) {
	const db = new DatabaseSync(path, { readOnly: true });
	try {
		return fn(db);
	} finally {
		db.close();
	}
}

/** db 파일과 -wal 의 (수정 시각, 크기). 파일이 없으면 null. */
async function versionOf(path) {
	const main = await stat(path).catch(() => null);
	if (!main?.isFile()) return null;
	const wal = await stat(`${path}-wal`).catch(() => null);
	return { stamp: `${main.mtimeMs}:${main.size}:${wal?.mtimeMs ?? 0}:${wal?.size ?? 0}`, size: main.size };
}

const readSteps = (path, sql, ...params) =>
	withDb(path, (db) => db.prepare(sql).all(...params).map((row) => decodeStep(Number(row.idx), Number(row.step_type), row.step_payload)));
const STEP_COLUMNS = "SELECT idx, step_type, step_payload FROM steps";

function isoOf(value) {
	const date = new Date(String(value ?? "").replace(" ", "T"));
	return Number.isNaN(date.getTime()) ? new Date(0).toISOString() : date.toISOString();
}

function cwdOf(uris) {
	try {
		const list = JSON.parse(uris);
		const uri = Array.isArray(list) ? list.find((u) => typeof u === "string" && u.startsWith("file://")) : null;
		return uri ? fileURLToPath(uri) : null;
	} catch {
		return null;
	}
}

function titleOf(row) {
	const line = (s) => String(s ?? "").split("\n").map(flat).find(Boolean) ?? "";
	const title = line(row.title) || line(row.preview) || "Antigravity 대화";
	return title.length > TITLE_MAX ? `${title.slice(0, TITLE_MAX - 1)}…` : title;
}

/**
 * Antigravity 제공자. 세션 id 는 `antigravity:ide/<uuid>`, `antigravity:cli/<uuid>`.
 * `herdr` 는 herdrWorkspaces() 로, agy 창이 대화 id 를 알리면 항목에 `herdr` 를 붙이고 열림으로 본다.
 * node:sqlite 가 없으면 null(제공자만 꺼진다).
 */
export function antigravityProvider({ home, placeOf, rules = [], herdr = null, now = Date.now }) {
	if (!DatabaseSync) {
		console.error("antigravity: node:sqlite 를 불러올 수 없어 Antigravity 세션을 건너뛰어요.");
		return null;
	}
	const rootOf = (source) => join(home, SOURCES[source]);
	const dbOf = (source, uuid) => join(rootOf(source), "conversations", `${uuid}.db`);
	const parse = (sid) => {
		const m = SID.exec(sid);
		if (!m) throw httpError(400, "bad session id");
		return { source: m[1], uuid: m[2] };
	};
	const summaries = new Map(); // source → { stamp, rows }
	const digests = new Map(); // db 경로 → { stamp, started, first, recent }
	const transcripts = new Map();

	/** 한 출처의 요약 행들. db 와 -wal 이 같으면 기억한 것을 쓴다. 못 읽으면 지난 결과(없으면 빈 목록). */
	const rowsOf = async (source) => {
		const path = join(rootOf(source), "conversation_summaries.db");
		const version = await versionOf(path);
		if (!version) { summaries.delete(source); return []; }
		const cached = summaries.get(source);
		if (cached?.stamp === version.stamp) return cached.rows;
		try {
			const rows = withDb(path, (db) => db.prepare("SELECT * FROM conversation_summaries").all().map((r) => ({ ...r })));
			summaries.set(source, { stamp: version.stamp, rows });
			return rows;
		} catch (e) {
			console.error(`antigravity: ${source} 요약 db 를 읽지 못했어요 (${e.message})`);
			return cached?.rows ?? [];
		}
	};

	/** 대화 db 에서 목록 꾸미기에 쓰는 것(시작 시각, 첫 사용자 글, 마지막 답). 파일이 바뀐 것만 다시 읽는다. */
	const digestOf = async (source, uuid) => {
		const path = dbOf(source, uuid);
		const version = await versionOf(path);
		if (!version) return null;
		const cached = digests.get(path);
		if (cached?.stamp === version.stamp) return cached;
		const digest = { stamp: version.stamp, started: null, first: null, recent: "" };
		try {
			const head = readSteps(path, `${STEP_COLUMNS} WHERE step_type IN (14, 15, 132) ORDER BY idx LIMIT 1`)[0];
			digest.started = head?.ts ?? null;
			const user = readSteps(path, `${STEP_COLUMNS} WHERE step_type = 14 ORDER BY idx LIMIT 1`)[0]?.items.find((i) => i.k === "user");
			const line = user ? flat(user.text) : "";
			digest.first = line ? (line.length > FIRST_MAX ? `${line.slice(0, FIRST_MAX)}…` : line) : null;
			const tail = readSteps(path, `${STEP_COLUMNS} WHERE step_type = 15 ORDER BY idx DESC LIMIT ${RECENT_STEPS}`);
			for (const step of tail) {
				const answer = step?.items.find((i) => i.k === "assistant");
				const sentence = answer ? firstSentence(answer.text) : "";
				if (sentence) { digest.recent = sentence; break; }
			}
		} catch { /* 못 읽은 부분은 비워 둔다 */ }
		digests.set(path, digest);
		return digest;
	};

	const rowFor = async (source, uuid) => (await rowsOf(source)).find((r) => r.conversation_id === uuid) ?? null;

	return {
		id: ID,
		host: null,
		owns: (sid) => sid.startsWith(`${ID}:`),
		check: (sid) => void parse(sid),
		async list() {
			const openList = (await herdr?.sessions()) ?? new Map();
			const at = typeof now === "function" ? now() : now;
			const out = [];
			for (const source of Object.keys(SOURCES)) {
				const rows = await rowsOf(source);
				const built = await Promise.all(rows.map(async (row) => {
					const uuid = String(row.conversation_id ?? "");
					if (!SID.test(`${ID}:${source}/${uuid}`)) return null;
					const cwd = cwdOf(row.workspace_uris);
					const version = await versionOf(dbOf(source, uuid));
					const place = herdrEntryForId(openList, uuid);
					const session = {
						id: `${ID}:${source}/${uuid}`,
						provider: ID,
						title: titleOf(row),
						project: cwd ? basename(cwd) : ID,
						cwd,
						started: null,
						updated: isoOf(row.last_modified_time),
						// 본문 db 가 없는 옛 대화는 크기를 모른다. 0 으로 두면 홈 폴더 대화가 짧은 시험으로 숨는다.
						...(version ? { bytes: version.size } : {}),
						first: null,
						host: null,
						home,
						...(place ? { herdr: place } : {}),
					};
					const open = place || Number(row.not_fully_idle) === 1 ? true : Number(row.killed) === 1 ? false : undefined;
					const auto = autoKindOf({ ...session, auto: Number(row.nesting_depth) > 0 ? "worker" : undefined }, { home, rules, now: at });
					return { ...session, ...(open === undefined ? {} : { open }), ...(auto ? { auto } : {}) };
				}));
				out.push(...built.filter(Boolean));
			}
			return out;
		},
		/** 브랜치는 바뀌므로 매번 HEAD 를 읽는다. 같은 gitdir 은 한 번만 읽는다. */
		async describe(sessions) {
			const heads = new Map(), gone = new Map();
			const missing = async (cwd) => {
				if (!cwd || !isAbsolute(cwd)) return false;
				if (!gone.has(cwd)) {
					const error = await stat(cwd).then(() => null, (e) => e);
					gone.set(cwd, error?.code === "ENOENT" || error?.code === "ENOTDIR");
				}
				return gone.get(cwd);
			};
			return Promise.all(sessions.map(async (session) => {
				const place = await placeOf(session.cwd);
				if (place?.gitdir && !heads.has(place.gitdir)) heads.set(place.gitdir, headOf(place.gitdir));
				const head = place?.gitdir ? await heads.get(place.gitdir) : null;
				const { source, uuid } = parse(session.id);
				const digest = await digestOf(source, uuid).catch(() => null);
				const line = isAuto(session) ? "" : digest?.recent ?? "";
				const closed = await missing(session.cwd);
				return {
					...session,
					...(digest?.started ? { started: digest.started } : {}),
					...(digest?.first ? { first: digest.first } : {}),
					...(session.cwd ? { repo: place?.repo ?? null } : {}),
					...(place?.worktree ? { worktree: place.worktree } : {}),
					...head,
					...(line ? { recent: line } : {}),
					...(closed ? { closed: true } : {}),
				};
			}));
		},
		/** 대화 db 의 (수정 시각, 크기, -wal) 이 같으면 정규화 결과를 다시 쓴다. */
		async transcript(sid) {
			const { source, uuid } = parse(sid);
			const path = dbOf(source, uuid);
			const version = await versionOf(path);
			if (!version) throw httpError(422, NO_BODY);
			if (version.size > MAX_SESSION_BYTES) throw httpError(413, "session too large");
			const cached = transcripts.get(path);
			if (cached?.stamp === version.stamp) return cached.md;
			let steps;
			try {
				steps = readSteps(path, `${STEP_COLUMNS} ORDER BY idx`);
			} catch {
				throw httpError(422, NO_BODY);
			}
			const row = await rowFor(source, uuid);
			const md = transcriptOf(steps.filter(Boolean), { sid, title: row ? titleOf(row) : "Antigravity 대화", cwd: row ? cwdOf(row.workspace_uris) : null });
			transcripts.delete(path);
			transcripts.set(path, { stamp: version.stamp, md });
			while (transcripts.size > TRANSCRIPT_CACHE) transcripts.delete(transcripts.keys().next().value);
			return md;
		},
		/** 대화 db 와 -wal 이 바뀌었을 때만 새 단계를 읽는다. */
		watch(sid, send) {
			const { source, uuid } = parse(sid);
			const path = dbOf(source, uuid);
			let lastIdx = -1, lastStamp = null;
			return watchSource({
				async start() {
					const version = await versionOf(path);
					if (!version) return null;
					const steps = readSteps(path, `${STEP_COLUMNS} ORDER BY idx DESC LIMIT ${REPLAY_STEPS}`).reverse();
					lastIdx = steps.reduce((max, s) => Math.max(max, s?.idx ?? -1), -1);
					if (lastIdx < 0) lastIdx = withDb(path, (db) => Number(db.prepare("SELECT COALESCE(MAX(idx), -1) AS idx FROM steps").get().idx));
					lastStamp = version.stamp;
					return { events: eventsOf(steps) };
				},
				async next() {
					const version = await versionOf(path);
					if (!version || version.stamp === lastStamp) return [];
					const steps = readSteps(path, `${STEP_COLUMNS} WHERE idx > ? ORDER BY idx`, lastIdx);
					lastStamp = version.stamp;
					for (const s of steps) if (s) lastIdx = Math.max(lastIdx, s.idx);
					return eventsOf(steps);
				},
			}, send);
		},
		idOf: () => null,
	};
}

/** 단계들 → 전사 markdown. 다른 adapter 와 같은 머리말, `## role` 구역, source 표식. */
function transcriptOf(steps, { sid, title, cwd }) {
	const mark = sourceWriter(sid);
	const out = transcriptHeader({ title, source: "Antigravity", cwd, started: steps.find((s) => s.ts)?.ts ?? null });
	let lastRole = null;
	const section = (role) => {
		if (role !== lastRole) out.push("", `## ${role}`, "");
		lastRole = role;
	};
	for (const step of steps) {
		for (const [n, item] of step.items.entries()) {
			const e = { id: `step-${step.idx}`, timestamp: step.ts ?? undefined };
			if (item.k === "user") {
				section("user");
				out.push(mark(e, clip(item.text.trim(), USER_MAX), { role: "user", part: `text:${n}`, original: { idx: step.idx, n, text: item.text } }));
			} else if (item.k === "assistant") {
				section("assistant");
				out.push(mark(e, item.text.trim(), { role: "assistant", part: `text:${n}`, original: { idx: step.idx, n, text: item.text } }));
			} else if (item.k === "call") {
				section("assistant");
				let first = "";
				try { first = Object.values(JSON.parse(item.args) ?? {}).find((v) => typeof v === "string") ?? ""; } catch { /* 인자가 JSON 이 아니면 비운다 */ }
				const questions = item.questions.map((q) => ({ question: q.text, multi: q.multi, options: q.options.map((label) => ({ label })) }));
				out.push(mark(e, [`→ ${item.name}(${clip(flat(first), TOOL_ARG_MAX)})`, ...askQuestionLines(questions)].join("\n"), { role: "assistant", part: `tool:${item.id}`, original: { idx: step.idx, n, name: item.name, args: item.args } }));
			} else if (item.k === "result") {
				const body = item.text.split("\n").filter((l) => !/^Created At:/.test(l)).join("\n").trim();
				if (!body) continue;
				section("tool");
				out.push(mark(e, `⇒ ${clip(body, TOOL_RESULT_MAX).split("\n").join("\n  ")}`, { role: "tool", part: `result:${n}`, original: { idx: step.idx, n, text: item.text } }));
			}
		}
	}
	return `${out.join("\n")}\n`;
}
