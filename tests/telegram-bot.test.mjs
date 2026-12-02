import assert from "node:assert/strict";
import { chmod, mkdtemp, readFile, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { after } from "node:test";
import { FOLLOWUP_ACTIONS } from "../app/conversations.mjs";
import { EVENT_REQUEST } from "../app/dialogue.mjs";
import { httpError } from "../app/errors.mjs";
import { TelegramError } from "../app/telegram-api.mjs";
import { createTelegramBot } from "../app/telegram-bot.mjs";

const TOKEN = "123456:SECRET-token_abc";
const OWNER = 42;
const T0 = 1_700_000_000_000;
const CODE = "pair-code_ABC123";
const RAW = "✅ 결론이에요\n\n쉬운 설명이에요.";

// 전역 감시: 어떤 시험에서도 놓친 거부가 있으면 안 된다.
const rejections = [];
const onRejection = (reason) => rejections.push(reason);
process.on("unhandledRejection", onRejection);
after(() => {
	process.off("unhandledRejection", onRejection);
	assert.deepEqual(rejections, []);
});

const S1 = { id: "claude:a", title: "첫 세션", updated: new Date(T0).toISOString(), host: null };
const S2 = { id: "claude:b", title: "둘째 세션", updated: new Date(T0).toISOString(), host: null };
const S3 = { id: "@book:c", title: "셋째 세션", updated: new Date(T0).toISOString(), host: "book" };

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function until(fn, label, ms = 3000) {
	const end = Date.now() + ms;
	while (Date.now() < end) {
		const value = await fn();
		if (value) return value;
		await sleep(5);
	}
	assert.fail(`시간 안에 되지 않았어요: ${label}`);
}

function fakeApi() {
	const calls = [];
	const updates = [];
	const handlers = {};
	let mid = 100;
	const api = {
		calls,
		handlers,
		push: (batch) => updates.push(batch),
		of: (method) => calls.filter((c) => c.method === method),
		texts: () => calls.filter((c) => c.method === "sendMessage").map((c) => c.params.text),
		async call(method, params = {}, { signal } = {}) {
			const entry = { method, params, at: Date.now() };
			calls.push(entry);
			if (handlers[method]) {
				const count = calls.filter((c) => c.method === method).length;
				const result = await handlers[method](params, count);
				if (result !== undefined) return result;
			}
			if (method === "getMe") return { username: "docent_bot" };
			if (method === "getUpdates") {
				if (updates.length) {
					const next = updates.shift();
					if (next instanceof Error) throw next;
					return next;
				}
				await new Promise((resolve) => {
					const done = () => { clearTimeout(timer); signal?.removeEventListener("abort", done); resolve(); };
					const timer = setTimeout(done, 15);
					signal?.addEventListener("abort", done, { once: true });
				});
				if (signal?.aborted) throw Object.assign(new Error("aborted"), { name: "AbortError" });
				return [];
			}
			if (method === "sendMessage") {
				entry.result = ++mid;
				return { message_id: entry.result };
			}
			return true;
		},
	};
	return api;
}

function fakeJob(requestId) {
	const subs = new Set();
	const job = {
		requestId,
		terminal: null,
		emit(line) {
			if (job.terminal) return;
			if (["answer", "error", "cancelled"].includes(line.type)) job.terminal = line;
			for (const fn of subs) fn(line);
		},
		subscribe(fn) {
			if (job.terminal) {
				fn(job.terminal);
				return () => {};
			}
			fn({ type: "queued" });
			subs.add(fn);
			return () => subs.delete(fn);
		},
		cancel() {
			job.emit({ type: "cancelled" });
			return true;
		},
	};
	return job;
}

function fakePorts() {
	const p = {
		sessions: [S1],
		subscribes: [],
		stops: 0,
		opens: [],
		jobs: [],
		cancels: [],
		steers: [],
		saved: [],
		evidences: [],
		rows: [],
		listSessions: async () => p.sessions.map((s) => ({ ...s })),
		async subscribe(arg) {
			p.subscribes.push(arg);
			await p.subscribeImpl?.(arg, p.subscribes.length);
			return () => { p.stops++; };
		},
		async open(input) {
			p.opens.push(input);
			if (p.openImpl) return p.openImpl(input);
			const job = fakeJob(input.requestId);
			p.jobs.push(job);
			return job;
		},
		async cancel(arg) {
			p.cancels.push(arg);
			return p.jobs.find((job) => job.requestId === arg.requestId)?.cancel() ?? false;
		},
		async steer(arg) { p.steers.push(arg); },
		history: async () => p.rows,
		async evidence(...args) {
			p.evidences.push(args);
			return { selected: { text: "원문 본문" } };
		},
		profile: async () => ({ name: "기본", autoExplain: true }),
		async saveOwner(id) { p.saved.push(id); },
		version: "0.33.0",
		updateInfo: { current: "0.33.0", latest: "0.33.0", available: false, installable: true },
		checks: [],
		installs: [],
		peers: [],
		async checkUpdate(arg) {
			p.checks.push(arg);
			if (p.checkImpl) return p.checkImpl(arg);
			return { ...p.updateInfo };
		},
		async installUpdate(arg) {
			p.installs.push(arg);
			if (p.installImpl) return p.installImpl(arg);
			return { updated: true, from: p.version, to: arg.expect, restart: "scheduled" };
		},
		async peerVersions() {
			if (p.peersImpl) return p.peersImpl();
			return p.peers;
		},
		host: { tailscale: false, url: null },
		tailscaleCalls: [],
		peerStatusRows: [],
		peerCalls: [],
		discovered: [],
		async hostStatus() { return { ...p.host }; },
		async setTailscale(on) {
			p.tailscaleCalls.push(on);
			p.host = { tailscale: Boolean(on), url: on ? "http://100.1.2.3:4747" : null };
			return { ...p.host };
		},
		async peerStatus() { return { editable: true, peers: p.peerStatusRows }; },
		async setPeer(input) {
			p.peerCalls.push(input);
			return { editable: true, peers: p.peerStatusRows };
		},
		async discoverPeers() { return p.discovered; },
	};
	return p;
}

async function setup(t, { owner = OWNER, timing = {}, dir: given, state, pair, blocked = false } = {}) {
	const dir = given ?? (await mkdtemp(join(tmpdir(), "tgbot-")));
	const cleanups = [];
	t.after(async () => {
		for (const fn of cleanups) await fn();
		await rm(dir, { recursive: true, force: true });
	});
	const statePath = blocked ? join(dir, "blocker", "telegram.json") : join(dir, "telegram.json");
	const pairPath = join(dir, "telegram-pair.json");
	if (blocked) await writeFile(join(dir, "blocker"), "파일이에요");
	if (state !== undefined) await writeFile(statePath, typeof state === "string" ? state : JSON.stringify(state));
	if (pair) await writeFile(pairPath, JSON.stringify(pair));
	const api = fakeApi();
	const ports = fakePorts();
	const clock = { t: T0 };
	const logs = [];
	const bot = createTelegramBot({
		api,
		config: { owner, profileId: "default", token: TOKEN },
		statePath,
		pairPath,
		ports,
		now: () => clock.t,
		log: (...args) => logs.push(args.join(" ")),
		timing: { followMs: 40, chunkGapMs: 5, draftMs: 10, backoffMs: [10, 10, 10], conflictMs: 60, retryUnitMs: 10, pollTimeout: 1, updateFirstMs: 3_600_000, updateMs: 3_600_000, ...timing },
	});
	cleanups.push(() => bot.stop());
	let uid = 0;
	let mid = 1000;
	const h = {
		dir, statePath, pairPath, api, ports, clock, logs, bot,
		msg: (text, extra = {}, from = OWNER) => ({ update_id: ++uid, message: { message_id: ++mid, from: { id: from }, chat: { id: from, type: "private" }, text, ...extra } }),
		cb: (data, messageId = 1, from = OWNER) => ({ update_id: ++uid, callback_query: { id: `cb${uid}`, from: { id: from }, data, message: { message_id: messageId, chat: { id: from, type: "private" } } } }),
		stopped: (draftId) => ({ update_id: ++uid, stopped_message_generation: { chat: { id: OWNER, type: "private" }, draft_id: draftId } }),
		get lastId() { return uid; },
		/** 이 id 까지의 업데이트가 처리돼 다음 getUpdates 가 나갈 때까지. */
		processed: (id) => until(() => api.of("getUpdates").some((c) => c.params.offset > id), `update ${id} 처리`),
		send: async (update) => {
			api.push([update]);
			await h.processed(update.update_id);
		},
		text: (needle) => until(() => api.texts().find((x) => x.includes(needle)), `메시지 ${needle}`),
		/** 보낸 카드 알림 메시지(사건 종류 문구가 든 것). */
		cards: () => api.of("sendMessage").filter((c) => buttonsOf(c).some((b) => b.text === "쉽게 정리하기")),
		async startBot() {
			await bot.start();
			return h;
		},
		subscribed: (n = 1) => until(() => ports.subscribes.length >= n, `subscribe ${n}회`),
	};
	return h;
}

/** 진행 중인 설명이 모두 끝날 때까지(상태 문구가 진행 중 0개). */
async function idle(h) {
	await until(async () => {
		const before = h.api.texts().length;
		await h.send(h.msg("/status"));
		return h.api.texts().slice(before).some((x) => x.includes("진행 중 0개") && x.includes("대기 0개"));
	}, "설명이 끝나기");
}

const card = (n, extra = {}) => ({ kind: "assistant", sub: "question", text: `질문 ${n}`, thread: n.toString(16).padStart(16, "0"), focus: { label: `카드 ${n}`, text: `카드 ${n} 전문` }, ...extra });
const buttonsOf = (call) => (call.params.reply_markup?.inline_keyboard ?? []).flat();
const dataOf = (call, textPart) => buttonsOf(call).find((b) => b.text.includes(textPart))?.callback_data;
const answerOf = (extra = {}) => ({ raw: RAW, thread: "", citations: [], ...extra });

test("시작하면 getMe 로 이름을 얻고 명령을 영어 소문자 이름으로 등록한다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	assert.equal(h.bot.status().username, "docent_bot");
	const commands = h.api.of("setMyCommands")[0].params.commands;
	assert.deepEqual(commands.map((c) => c.command), ["start", "session", "cards", "style", "stop", "steer", "status", "settings", "help", "update"]);
	assert.ok(commands.every((c) => /^[a-z]+$/.test(c.command) && c.description));
});

test("주인이 아닌 사람과 그룹 채팅은 아무 일도 일으키지 않는다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	h.api.push([
		h.msg("질문이에요", {}, 7),
		{ update_id: 900, message: { message_id: 1, from: { id: OWNER }, chat: { id: -100, type: "group" }, text: "질문이에요" } },
		h.msg("/help", {}, 7),
	]);
	await h.processed(900);
	assert.equal(h.ports.opens.length, 0);
	assert.equal(h.api.of("sendMessage").length, 0);
});

test("주인이 아닌 계정의 콜백 버튼은 open 도 답도 만들지 않는다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	await h.send(h.cb("e:1", 1, 7));
	assert.equal(h.ports.opens.length, 0);
	assert.equal(h.api.of("sendMessage").length, 0);
	assert.equal(h.api.of("answerCallbackQuery").length, 0);
});

test("맞는 코드로 /start 하면 주인이 저장되고 파일이 지워지고 답 하나와 구독 하나가 생긴다", async (t) => {
	const h = await setup(t, { owner: null, pair: { code: CODE, expiresAt: T0 + 600_000 } });
	await h.startBot();
	assert.equal(h.bot.status().paired, false);
	assert.equal(h.ports.subscribes.length, 0);
	await h.send(h.msg(`/start ${CODE}`, {}, 99));
	assert.deepEqual(h.ports.saved, [99]);
	await assert.rejects(stat(h.pairPath), { code: "ENOENT" });
	const replies = h.api.of("sendMessage");
	assert.equal(replies.length, 1);
	assert.ok(replies[0].params.text.includes("연결했어요") && replies[0].params.text.includes("첫 세션"));
	await h.subscribed();
	assert.equal(h.ports.subscribes.length, 1);
	assert.equal(h.ports.subscribes[0].sessionId, S1.id);
	assert.equal(h.bot.status().paired, true);
});

test("틀린 코드와 만료된 코드에는 아무 호출도 하지 않는다", async (t) => {
	const h = await setup(t, { owner: null, pair: { code: CODE, expiresAt: T0 + 1000 } });
	await h.startBot();
	await h.send(h.msg("/start wrong-code", {}, 99));
	h.clock.t = T0 + 5000;
	await h.send(h.msg(`/start ${CODE}`, {}, 99));
	assert.deepEqual(h.ports.saved, []);
	assert.equal(h.api.of("sendMessage").length, 0);
	assert.equal(h.ports.subscribes.length, 0);
});

test("주인이 코드 없이 /start 하면 도움말 하나를 받는다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	await h.send(h.msg("/start"));
	const texts = h.api.texts();
	assert.equal(texts.length, 1);
	assert.ok(texts[0].includes("/session") && texts[0].includes("/stop"));
});

test("다시 짝짓기: 새 주인의 글만 처리되고 이전 주인의 글은 무시된다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	await writeFile(h.pairPath, JSON.stringify({ code: CODE, expiresAt: T0 + 600_000 }));
	await h.send(h.msg(`/start ${CODE}`, {}, 99));
	assert.deepEqual(h.ports.saved, [99]);
	await h.send(h.msg("이전 주인의 질문", {}, OWNER));
	assert.equal(h.ports.opens.length, 0);
	await h.send(h.msg("새 주인의 질문", {}, 99));
	await until(() => h.ports.opens.length === 1, "새 주인 질문");
	assert.equal(h.ports.opens[0].question, "새 주인의 질문");
});

test("다른 계정으로 다시 짝짓기하면 진행 중인 설명을 멈추고 그 출력이 새 계정에 가지 않는다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	await h.send(h.msg("42번의 비밀 질문"));
	await until(() => h.ports.opens.length === 1, "open");
	const job = h.ports.jobs[0];
	const requestId = h.ports.opens[0].requestId;
	job.emit({ type: "delta", text: "42번 전용 초안" });
	await until(() => h.api.of("sendMessageDraft").length >= 1, "초안");
	await h.send(h.msg("대기 질문", {}, OWNER));
	await writeFile(h.pairPath, JSON.stringify({ code: CODE, expiresAt: T0 + 600_000 }));
	const before = h.api.calls.length;
	await h.send(h.msg(`/start ${CODE}`, {}, 99));
	assert.deepEqual(h.ports.saved, [99]);
	assert.deepEqual(h.ports.cancels, [{ profileId: "default", requestId }]);
	job.emit({ type: "delta", text: "계속 오는 글" });
	job.emit({ type: "answer", answer: answerOf({ raw: "✅ 42번 전용 답이에요\n\n비밀 설명" }) });
	await sleep(80);
	const after = h.api.calls.slice(before).filter((c) => ["sendMessage", "sendMessageDraft"].includes(c.method));
	assert.ok(after.every((c) => !JSON.stringify(c.params).includes("42번 전용") && !JSON.stringify(c.params).includes("멈췄어요")));
	assert.ok(after.some((c) => c.params.text.includes("연결했어요")));
	assert.equal(h.ports.opens.length, 1);
	await h.send(h.msg("99번의 질문", {}, 99));
	await until(() => h.ports.opens.length === 2, "99 질문");
	assert.equal(h.ports.opens[1].question, "99번의 질문");
	h.ports.jobs[1].emit({ type: "answer", answer: answerOf() });
	const final = await until(() => h.api.of("sendMessage").find((c) => c.params.parse_mode === "HTML" && c.params.chat_id === 99), "99 답");
	assert.ok(final.params.text.includes("결론이에요"));
});

test("다른 계정으로 다시 짝짓기한 뒤 늦게 끝난 open 의 오류와 던진 오류는 아무도 받지 못한다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	const gates = [];
	h.ports.openImpl = () => new Promise((resolve, reject) => gates.push({ resolve, reject }));
	await h.send(h.msg("42번의 늦는 질문"));
	await until(() => gates.length === 1, "첫 open 대기");
	await writeFile(h.pairPath, JSON.stringify({ code: CODE, expiresAt: T0 + 600_000 }));
	await h.send(h.msg(`/start ${CODE}`, {}, 99));
	const before = h.api.calls.length;
	gates[0].resolve({ error: new Error("42번 전용 오류") });
	await sleep(60);
	h.ports.openImpl = () => new Promise((resolve, reject) => gates.push({ resolve, reject }));
	await h.send(h.msg("99번의 질문", {}, 99));
	await until(() => gates.length === 2, "둘째 open 대기");
	await writeFile(h.pairPath, JSON.stringify({ code: CODE, expiresAt: T0 + 600_000 }));
	await h.send(h.msg(`/start ${CODE}`, {}, 42));
	const mid = h.api.calls.length;
	gates[1].reject(httpError(400, "99번 전용 던진 오류"));
	await sleep(60);
	const leaked = h.api.calls.slice(before).filter((c) => c.method === "sendMessage" && /전용/.test(JSON.stringify(c.params)));
	assert.deepEqual(leaked, []);
	assert.deepEqual(h.api.calls.slice(mid).filter((c) => c.method === "sendMessage" && /전용/.test(JSON.stringify(c.params))), []);
});

test("자동 따라가기: 시작하면 첫 세션을 구독하고 첫 항목이 바뀌면 옮기며 안내한다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	assert.equal(h.ports.opens.length, 0);
	assert.equal(h.ports.subscribes.length, 1);
	assert.equal(h.ports.subscribes[0].sessionId, S1.id);
	h.ports.sessions = [S2, S1];
	await h.subscribed(2);
	assert.equal(h.ports.subscribes[1].sessionId, S2.id);
	assert.equal(h.ports.stops, 1);
	const notice = await h.text("옮겨 따라가요");
	assert.ok(notice.includes("둘째 세션"));
	await sleep(150);
	assert.equal(h.api.texts().filter((x) => x.includes("옮겨 따라가요")).length, 1);
});

test("옛 s: 버튼은 계속 동작하고, 직접 고르면 고정되어 옮기지 않는다", async (t) => {
	const state = { offset: 0, following: null, lastCardAt: {}, messages: [], focuses: {}, buttons: { 1: { kind: "s", sessionId: S1.id } }, next: 2 };
	const h = await setup(t, { state });
	h.ports.sessions = [S2, S1];
	await h.startBot();
	await h.send(h.cb("s:1"));
	await h.subscribed(2);
	assert.equal(h.ports.subscribes[1].sessionId, S1.id);
	await h.text("첫 세션 세션을 따라가요.");
	h.ports.sessions = [S3, S2, S1];
	await sleep(200);
	assert.equal(h.ports.subscribes.length, 2);
	assert.equal(h.ports.stops, 1);
	const saved = JSON.parse(await readFile(h.statePath, "utf8"));
	assert.deepEqual(saved.following, { sessionId: S1.id, explicit: true });
});

// 세션 위계와 자동 실행 (ADR 0085) ----------------------------------------------
const human = (id, extra = {}) => ({ id, title: `세션 ${id}`, updated: new Date(T0).toISOString(), host: null, provider: "omp", repo: "shop", branch: "main", ...extra });
const BOT = human("bot", { auto: "bot", title: "봇 세션" });

test("자동 따라가기와 첫 연결은 자동 실행 세션을 건너뛴다", async (t) => {
	const h = await setup(t, { owner: null, pair: { code: CODE, expiresAt: T0 + 600_000 } });
	h.ports.sessions = [BOT, human("a")];
	await h.startBot();
	await h.send(h.msg(`/start ${CODE}`, {}, 99));
	assert.ok(h.api.texts()[0].includes("세션 a") && !h.api.texts()[0].includes("봇 세션"));
	await h.subscribed();
	h.ports.sessions = [BOT, human("b"), human("a")];
	await h.subscribed(2);
	h.ports.sessions = [BOT];
	await sleep(150);
	assert.deepEqual(h.ports.subscribes.map((s) => s.sessionId), ["a", "b"]);
});

const lastEdit = (h) => h.api.of("editMessageText").at(-1);
async function openMenu(h, text = "/세션") {
	const before = h.api.of("sendMessage").length;
	await h.send(h.msg(text));
	return h.api.of("sendMessage")[before];
}
/** 메뉴 메시지(id)의 지금 화면에서 글이 든 버튼을 누른다. */
async function press(h, menu, label) {
	const screen = lastEdit(h)?.params.message_id === menu.result ? lastEdit(h) : menu;
	const data = dataOf(screen, label);
	assert.ok(data, `버튼 ${label}: ${buttonsOf(screen).map((b) => b.text).join(", ")}`);
	await h.send(h.cb(data, menu.result));
	return lastEdit(h);
}

test("메뉴: 단계를 내려가고 뒤로, 자동 실행 보기, 제자리 갱신, 고르면 키보드를 없앤다", async (t) => {
	// 자동 따라가기 주기가 목록을 바꾼 뒤 끼어들면 "새 세션으로 옮겨" 알림이 더 나간다. 이 시험은 메뉴만 보므로 주기를 멀리 둔다.
	const h = await setup(t, { timing: { followMs: 3_600_000 } });
	const recent = new Date(T0).toISOString();
	h.ports.sessions = [
		human("a", { updated: recent }),
		human("b", { provider: "claude", repo: "blog" }),
		human("c", { provider: "claude", repo: "shop" }),
		human("r", { host: "book" }),
		BOT,
	];
	await h.startBot();
	const menu = await openMenu(h);
	assert.match(menu.params.text, /기기부터 골라 주세요/);
	assert.ok(buttonsOf(menu).every((b) => /^m:\d+:[abcfps]:\d+$/.test(b.callback_data)));
	assert.ok(dataOf(menu, "이 컴퓨터 (3개 ●3)"));
	assert.ok(!dataOf(menu, "뒤로"));
	const agents = await press(h, menu, "이 컴퓨터");
	assert.match(agents.params.text, /구동환경부터/);
	assert.ok(dataOf(agents, "OMP (1개 ●1)") && dataOf(agents, "Claude Code (2개 ●2)"));
	const projects = await press(h, menu, "Claude Code");
	assert.match(projects.params.text, /프로젝트부터/);
	const leaf = await press(h, menu, "blog");
	assert.ok(dataOf(leaf, "세션 b (0분 전)"));
	assert.match((await press(h, menu, "뒤로")).params.text, /프로젝트부터/);
	assert.match((await press(h, menu, "뒤로")).params.text, /구동환경부터/);
	// 선택지가 하나뿐인 단계(OMP 의 프로젝트)는 건너뛴다.
	assert.ok(dataOf(await press(h, menu, "OMP"), "세션 a"));
	const withAuto = await press(h, menu, "자동 실행 보기");
	assert.ok(dataOf(withAuto, "봇 세션 (봇, 0분 전)"));
	assert.ok(dataOf(withAuto, "자동 실행 숨기기"));
	// 목록이 바뀌어도 화면에 그린 세션이 골라진다.
	h.ports.sessions = [human("new"), ...h.ports.sessions];
	const done = await press(h, menu, "세션 a");
	assert.equal(done.params.text, "세션 a 세션을 따라가요.");
	assert.equal(done.params.reply_markup, undefined);
	assert.equal(h.ports.subscribes.at(-1).sessionId, "a");
	assert.equal(h.api.of("sendMessage").length, 1);
	assert.ok(h.api.of("editMessageText").every((c) => c.params.message_id === menu.result));
});

test("메뉴: 8개씩 쪽을 넘기고, 기기가 하나면 단계를 생략하며, 카드 버튼은 만료되지 않는다", async (t) => {
	const h = await setup(t);
	h.ports.sessions = Array.from({ length: 11 }, (_, i) => human(`n${i}`));
	await h.startBot();
	h.ports.subscribes[0].send(card(1));
	const first = await until(() => h.cards()[0], "카드");
	const menu = await openMenu(h);
	assert.match(menu.params.text, /1\/2쪽/);
	assert.equal(buttonsOf(menu).filter((b) => b.text.includes("세션 n")).length, 8);
	for (let i = 0; i < 20; i++) {
		const next = await press(h, menu, "다음");
		assert.equal(buttonsOf(next).filter((b) => b.text.includes("세션 n")).length, 3);
		await press(h, menu, "이전");
	}
	const saved = JSON.parse(await readFile(h.statePath, "utf8"));
	assert.equal(Object.keys(saved.buttons).length, 3);
	await h.send(h.cb(dataOf(first, "쉽게"), first.result));
	await until(() => h.ports.opens.length === 1, "카드 버튼");
});

test("메뉴: 상태가 없는 옛 메뉴는 안내하고, 같은 내용은 넘기며, 고칠 수 없으면 새로 보낸다", async (t) => {
	const h = await setup(t);
	h.ports.sessions = [human("a"), BOT];
	await h.startBot();
	await h.send(h.cb("m:999:a:0", 5));
	assert.equal(h.api.of("answerCallbackQuery").at(-1).params.text, "오래된 메뉴예요. /세션 으로 다시 열어 주세요.");
	const menu = await openMenu(h);
	h.api.handlers.editMessageText = () => { throw new TelegramError("Bad Request: message is not modified", { status: 400, method: "editMessageText" }); };
	await h.send(h.cb(dataOf(menu, "자동 실행 보기"), menu.result));
	assert.equal(h.api.of("sendMessage").length, 1);
	h.api.handlers.editMessageText = () => { throw new TelegramError("Bad Request: message to edit not found", { status: 400, method: "editMessageText" }); };
	await h.send(h.cb(dataOf(menu, "자동 실행 보기"), menu.result));
	const resent = h.api.of("sendMessage")[1];
	assert.match(resent.params.text, /어떤 세션/);
	delete h.api.handlers.editMessageText;
	await h.send(h.cb(dataOf(resent, "자동으로 따라가기"), resent.result));
	assert.match(lastEdit(h).params.text, /자동으로 따라가요/);
});

test("메뉴: 자동 실행 개수는 지금 범위 기준이고, 범위 안에 없으면 토글을 숨긴다", async (t) => {
	const h = await setup(t);
	h.ports.sessions = [human("a"), human("b", { provider: "claude", repo: "blog" }), human("c", { provider: "claude", repo: "shop" }), BOT];
	await h.startBot();
	const menu = await openMenu(h);
	assert.ok(dataOf(menu, "자동 실행 보기 (1개)"));
	const projects = await press(h, menu, "Claude Code");
	assert.match(projects.params.text, /프로젝트부터/);
	assert.ok(!dataOf(projects, "자동 실행"));
});

test("메뉴: 사람 세션이 없으면 안내하고, 그사이 목록이 비면 열려 있는 세션이 없다고 한다", async (t) => {
	const h = await setup(t);
	h.ports.sessions = [BOT];
	await h.startBot();
	const menu = await openMenu(h);
	assert.match(menu.params.text, /사람이 연 세션이 없어요/);
	h.ports.sessions = [];
	const empty = await press(h, menu, "자동 실행 보기 (1개)");
	assert.match(empty.params.text, /열려 있는 세션이 없어요/);
});

test("메뉴: 목록을 읽지 못하면 짧게 안내하고, 열 개를 넘게 열면 가장 오래된 메뉴는 만료된다", async (t) => {
	const h = await setup(t);
	h.ports.sessions = [human("a"), human("b")];
	await h.startBot();
	const first = await openMenu(h);
	h.ports.listSessions = async () => { throw httpError(503, "목록 실패"); };
	await h.send(h.cb(dataOf(first, "세션 a"), first.result));
	await h.text("세션 목록을 읽지 못했어요");
	h.ports.listSessions = async () => [human("a"), human("b")];
	for (let i = 0; i < 10; i++) await openMenu(h);
	const calls = h.api.of("answerCallbackQuery").length;
	await h.send(h.cb(dataOf(first, "세션 a"), first.result));
	assert.equal(h.api.of("answerCallbackQuery")[calls].params.text, "오래된 메뉴예요. /세션 으로 다시 열어 주세요.");
});

test("카드의 세션 정보 세 줄은 미리 설명 뒤와 /cards 다시 보기에도 같고, /지금 과 /설정이 세션 정보를 보인다", async (t) => {
	const h = await setup(t);
	h.ports.sessions = [human("a"), human("r", { host: "book" })];
	await h.startBot();
	const ts = new Date(T0).toISOString();
	h.ports.subscribes[0].send(card(1, { ts, ask: { requestId: "p1", question: EVENT_REQUEST.question, difficulty: "EASY" } }));
	await until(() => h.ports.opens.length === 1, "open");
	const first = h.cards()[0].params.text.split("\n");
	assert.deepEqual(first.slice(0, 2), ["<b>세션 a</b>", "이 컴퓨터 / OMP / shop / main"]);
	assert.match(first[2], /^질문 \d\d:\d\d$/);
	h.ports.jobs[0].emit({ type: "answer", answer: answerOf() });
	const edit = await until(() => h.api.of("editMessageText")[0], "카드 고치기");
	assert.deepEqual(edit.params.text.split("\n"), [...first.slice(0, 3), "결론이에요", "쉬운 설명이에요."]);
	await h.send(h.msg("/cards"));
	const list = h.api.of("sendMessage").at(-1);
	await h.send(h.cb(dataOf(list, "카드 1"), list.result));
	await until(() => h.cards().length === 2, "다시 보기");
	assert.deepEqual(h.cards()[1].params.text.split("\n").slice(0, 3), first.slice(0, 3));
	for (const command of ["/지금", "/설정"]) {
		await h.send(h.msg(command));
		assert.ok(h.api.texts().at(-1).includes("세션 정보: 이 컴퓨터 / OMP / shop / main"), command);
	}
});

test("모든 메뉴와 카드 출력에 가운뎃점과 엠 대시가 없다", async (t) => {
	const h = await setup(t);
	h.ports.sessions = [human("a"), human("b", { provider: "claude", repo: null }), human("r", { host: "book" }), BOT];
	await h.startBot();
	h.ports.subscribes[0].send(card(1, { focus: { label: "고를까요?", text: "고를까요?\n\n선택지:\nA — 가\nB — 나" } }));
	await until(() => h.cards().length === 1, "카드");
	const menu = await openMenu(h);
	for (const label of ["자동 실행 보기", "이 컴퓨터", "뒤로", "자동으로 따라가기"]) await press(h, menu, label);
	await h.send(h.msg("/지금"));
	const calls = h.api.calls.filter((c) => ["sendMessage", "editMessageText"].includes(c.method));
	const all = calls.flatMap((c) => [c.params.text, ...buttonsOf(c).map((b) => b.text)]);
	assert.ok(all.every((x) => !x.includes("·") && !x.includes("—")));
});

test("subscribe 가 던지면 안내 하나만 보내고 예외 없이 계속한다", async (t) => {
	const h = await setup(t);
	h.ports.subscribeImpl = () => { throw httpError(503, "구독이 너무 많아요"); };
	await h.startBot();
	await h.text("따라갈 수 없어요");
	await sleep(150);
	assert.equal(h.api.texts().filter((x) => x.includes("따라갈 수 없어요")).length, 1);
	assert.equal(h.bot.status().following, false);
});

test("status().following 은 subscribe 가 돌아온 뒤에만 참이다", async (t) => {
	const h = await setup(t);
	let release;
	h.ports.subscribeImpl = () => new Promise((resolve) => { release = resolve; });
	const started = h.bot.start();
	await h.subscribed();
	assert.equal(h.bot.status().following, false);
	release();
	await started;
	assert.equal(h.bot.status().following, true);
});

test("질문은 작업을 열고 초안을 여러 번 보낸 뒤 HTML 최종 메시지를 보내고 표에 남긴다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	const question = h.msg("이게 뭐예요?");
	await h.send(question);
	await until(() => h.ports.opens.length === 1, "open");
	const input = h.ports.opens[0];
	assert.equal(input.id, S1.id);
	assert.equal(input.question, "이게 뭐예요?");
	assert.equal(typeof input.requestId, "string");
	assert.equal(input.focus, undefined);
	const job = h.ports.jobs[0];
	job.emit({ type: "stage", stage: "explain" });
	await until(() => h.api.of("sendMessageDraft").length >= 1, "첫 초안");
	for (const piece of ["안녕", "하세요", "요"]) {
		job.emit({ type: "delta", text: piece });
		await sleep(25);
	}
	await until(() => h.api.of("sendMessageDraft").length >= 2, "여러 초안");
	const drafts = h.api.of("sendMessageDraft");
	assert.ok(drafts.every((c) => c.params.can_stop === true && Number.isInteger(c.params.draft_id) && c.params.draft_id !== 0));
	assert.ok(drafts.at(-1).params.text.includes("안녕"));
	job.emit({ type: "answer", answer: answerOf({ thread: "abcdef0123456789" }) });
	const finalCall = await until(() => h.api.of("sendMessage").find((c) => c.params.parse_mode === "HTML"), "최종 메시지");
	assert.ok(finalCall.params.text.includes("결론이에요"));
	assert.equal(finalCall.params.reply_parameters.message_id, question.message.message_id);
	assert.deepEqual(finalCall.params.link_preview_options, { is_disabled: true });
	assert.deepEqual(buttonsOf(finalCall).map((b) => b.text), FOLLOWUP_ACTIONS.map((a) => a.name));
	await h.bot.stop();
	const saved = JSON.parse(await readFile(h.statePath, "utf8"));
	assert.ok(saved.messages.some(([id, ref]) => id === finalCall.result && ref.sessionId === S1.id && ref.thread === "abcdef0123456789"));
});

test("open 이 저장된 답을 주면 초안 없이 최종 메시지, 저장된 오류와 던진 오류는 오류 문구", async (t) => {
	const h = await setup(t);
	await h.startBot();
	h.ports.openImpl = async () => ({ answer: answerOf() });
	await h.send(h.msg("저장된 답"));
	await h.text("결론이에요");
	await idle(h);
	assert.equal(h.api.of("sendMessageDraft").length, 0);
	h.ports.openImpl = async () => ({ error: httpError(409, "이 요청은 이전 실행에서 중단되었어요") });
	await h.send(h.msg("저장된 오류"));
	await h.text("설명하지 못했어요: 이 요청은 이전 실행에서 중단되었어요");
	await idle(h);
	h.ports.openImpl = async () => { throw httpError(400, "질문이 너무 길어요"); };
	await h.send(h.msg("던지는 질문"));
	await h.text("설명하지 못했어요: 질문이 너무 길어요");
	assert.equal(h.api.of("sendMessageDraft").length, 0);
});

test("카드 알림은 세션명과 종류, 요약과 버튼 셋이 붙고 같은 thread 는 한 번만 알린다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	const send = h.ports.subscribes[0].send;
	send(card(1));
	send({ kind: "record", recordId: "r", thread: card(1).thread });
	send({ kind: "hello", text: "안녕" });
	send({ kind: "warn", text: "경고" });
	send(card(1, { text: "다른 본문" }));
	await until(() => h.cards().length === 1, "카드 알림");
	await sleep(60);
	assert.equal(h.cards().length, 1);
	assert.equal(h.api.of("sendMessage").length, 1);
	const call = h.cards()[0];
	assert.equal(call.params.parse_mode, "HTML");
	assert.deepEqual(call.params.text.split("\n"), ["<b>첫 세션</b>", "질문", "카드 1", "카드 1 전문"]);
	const rows = call.params.reply_markup.inline_keyboard;
	assert.deepEqual(rows.map((row) => row.map((b) => b.text)), [["쉽게 정리하기", "맥락과 함께 보기"], ["세션 변경하기"]]);
	assert.match(dataOf(call, "쉽게"), /^e:\d+$/);
	assert.match(dataOf(call, "맥락"), /^x:\d+$/);
	assert.match(dataOf(call, "세션"), /^v:\d+$/);
});

test("쉽게 정리하기는 미리 설명한 답이 없으면 요청문과 EASY 와 카드 focus 로 open 한다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	h.ports.subscribes[0].send(card(1));
	const call = await until(() => h.cards()[0], "카드");
	await h.send(h.cb(dataOf(call, "쉽게"), call.result));
	assert.equal(h.api.of("answerCallbackQuery").length, 1);
	await until(() => h.ports.opens.length === 1, "open");
	const input = h.ports.opens[0];
	assert.equal(input.question, EVENT_REQUEST.question);
	assert.equal(input.difficulty, "EASY");
	assert.equal(input.style, undefined);
	assert.deepEqual(input.focus, card(1).focus);
	assert.equal(input.id, S1.id);
});

test("쉽게 정리하기는 미리 설명한 답이 있으면 모델을 부르지 않고 그 답을 카드에 답장으로 보낸다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	h.ports.rows = [
		{ thread: card(1).thread, auto: true, answer: answerOf({ raw: "✅ 오래된 결론이에요\n\n오래된 설명이에요." }) },
		{ thread: card(2).thread, auto: true, answer: answerOf({ raw: "✅ 다른 카드 결론이에요\n\n다른 설명이에요." }) },
		{ thread: card(1).thread, auto: true, answer: answerOf({ raw: "✅ 미리 설명한 결론이에요\n\n미리 설명한 내용이에요." }) },
		{ thread: card(1).thread, auto: false, answer: answerOf({ raw: "✅ 직접 물은 결론이에요\n\n직접 물은 내용이에요." }) },
	];
	h.ports.subscribes[0].send(card(1));
	const call = await until(() => h.cards()[0], "카드");
	await h.send(h.cb(dataOf(call, "쉽게"), call.result));
	const reply = await until(() => h.api.of("sendMessage").find((c) => c.params.text.includes("미리 설명한 결론이에요")), "저장된 답");
	assert.equal(h.ports.opens.length, 0);
	assert.equal(reply.params.reply_parameters.message_id, call.result);
	assert.deepEqual(buttonsOf(reply).map((b) => b.text), FOLLOWUP_ACTIONS.map((a) => a.name));
	// 보낸 답에 답장하면 같은 카드 focus 로 이어 묻는다
	await h.send(h.msg("더 알려줘", { reply_to_message: { message_id: reply.result } }));
	await until(() => h.ports.opens.length === 1, "이어 묻기 open");
	assert.deepEqual(h.ports.opens[0].focus, card(1).focus);
});

test("맥락과 함께 보기는 요청문과 EASY 와 context 방식으로 open 한다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	h.ports.subscribes[0].send(card(1, { sub: "result" }));
	const call = await until(() => h.api.of("sendMessage")[0], "카드");
	await h.send(h.cb(dataOf(call, "맥락"), call.result));
	await until(() => h.ports.opens.length === 1, "open");
	const input = h.ports.opens[0];
	assert.equal(input.question, EVENT_REQUEST.result);
	assert.equal(input.difficulty, "EASY");
	assert.equal(input.style, "context");
	assert.deepEqual(input.focus, card(1).focus);
});

test("세션 변경하기는 세션 메뉴를 보여 준다", async (t) => {
	const h = await setup(t);
	h.ports.sessions = [S1, S2];
	await h.startBot();
	h.ports.subscribes[0].send(card(1));
	const call = await until(() => h.cards()[0], "카드");
	await h.send(h.cb(dataOf(call, "세션"), call.result));
	const menu = await until(() => h.api.of("sendMessage").find((c) => c.params.text.includes("어떤 세션")), "세션 메뉴");
	assert.ok(buttonsOf(menu).some((b) => b.text.includes("둘째 세션")));
	assert.equal(h.ports.opens.length, 0);
});

test("이미 보낸 카드의 옛 원문 보기 버튼은 계속 전문을 보낸다", async (t) => {
	const thread = card(1).thread;
	const state = { offset: 0, following: null, lastCardAt: {}, messages: [], focuses: { [thread]: card(1).focus }, buttons: { 1: { kind: "o", sessionId: S1.id, thread } }, next: 2 };
	const h = await setup(t, { state });
	await h.startBot();
	await h.send(h.cb("o:1"));
	const source = await h.text("카드 1 전문");
	assert.ok(source.includes("<blockquote"));
});

test("r 버튼은 evidence 를 불러 원문을 보내고 f 버튼은 방금 답에 이어 묻는다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	h.ports.openImpl = async () => ({ answer: answerOf({ thread: "abcdef0123456789", citations: [{ id: `s_${"a".repeat(40)}` }] }) });
	await h.send(h.msg("근거가 있는 질문"));
	const final = await until(() => h.api.of("sendMessage").find((c) => c.params.parse_mode === "HTML"), "최종 메시지");
	assert.deepEqual(buttonsOf(final).map((b) => b.text), [...FOLLOWUP_ACTIONS.map((a) => a.name), "원문"]);
	await h.send(h.cb(dataOf(final, "원문"), final.result));
	await h.text("원문 본문");
	assert.deepEqual(h.ports.evidences[0], [S1.id, `s_${"a".repeat(40)}`, "default"]);
	// 질문에 focus 가 없어도 thread 가 있는 답은 history 가 없으면 오래된 카드로 안내한다
	await h.send(h.cb(dataOf(final, "요약하기"), final.result));
	await h.text("오래된 카드라 이어 묻지 못해요");
	h.ports.rows = [{ thread: "abcdef0123456789", focus: { label: "라벨", text: "본문" } }];
	await h.send(h.cb(dataOf(final, "앞뒤 맥락도"), final.result));
	await until(() => h.ports.opens.length === 2, "맥락 open");
	const context = FOLLOWUP_ACTIONS.find((a) => a.name === "앞뒤 맥락도");
	assert.equal(h.ports.opens[1].question, context.prompt);
	assert.deepEqual(h.ports.opens[1].focus, { label: "라벨", text: "본문" });
	assert.equal(h.ports.opens[1].style, undefined);
});

test("/style 로 고른 설명 방식은 설명 전에 질문과 카드 설명에 붙고 이어 묻기에는 붙지 않는다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	await h.send(h.msg("/방식"));
	const menu = await until(() => h.api.of("sendMessage").find((c) => c.params.text.startsWith("설명이 나오기 전에")), "방식 메뉴");
	assert.deepEqual(buttonsOf(menu).map((b) => b.text), ["✓ 기본", "쉽게", "10초", "맥락"]);
	await h.send(h.cb(dataOf(menu, "10초"), menu.result));
	await h.text("앞으로 설명은 10초 방식으로 해요");
	await h.send(h.msg("이게 뭐예요?"));
	await until(() => h.ports.opens.length === 1, "질문 open");
	assert.equal(h.ports.opens[0].question, "이게 뭐예요?");
	assert.equal(h.ports.opens[0].style, "quick");
	assert.equal(h.ports.opens[0].difficulty, "EASY");
	h.ports.jobs[0].emit({ type: "answer", answer: answerOf() });
	const final = await until(() => h.api.of("sendMessage").find((c) => c.params.parse_mode === "HTML" && c.params.text.includes("결론이에요")), "최종 메시지");
	await h.send(h.cb(dataOf(final, "더 쉽게"), final.result));
	await until(() => h.ports.opens.length === 2, "더 쉽게 open");
	assert.equal(h.ports.opens[1].question, FOLLOWUP_ACTIONS[0].prompt);
	assert.equal(h.ports.opens[1].style, undefined);
	h.ports.jobs[1].emit({ type: "answer", answer: answerOf() });
	await h.send(h.msg("/status"));
	await h.text("설명 방식: 10초");
	await h.bot.stop();
	assert.equal(JSON.parse(await readFile(h.statePath, "utf8")).style, "quick");
});

test("오래된 버튼 번호는 안내 문구로만 답한다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	await h.send(h.cb("e:9999"));
	const answered = h.api.of("answerCallbackQuery");
	assert.equal(answered.length, 1);
	assert.ok(answered[0].params.text.includes("오래된 버튼이에요"));
	assert.equal(h.ports.opens.length, 0);
});

test("카드 알림에 답장하면 그 카드의 focus 로 이어 묻는다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	h.ports.subscribes[0].send(card(2));
	const call = await until(() => h.cards()[0], "카드");
	await h.send(h.msg("더 알려줘", { reply_to_message: { message_id: call.result } }));
	await until(() => h.ports.opens.length === 1, "open");
	assert.deepEqual(h.ports.opens[0].focus, card(2).focus);
	assert.equal(h.ports.opens[0].question, "더 알려줘");
	assert.equal(h.ports.opens[0].id, S1.id);
});

test("focus 가 표에 없으면 기록에서 찾고, 기록에도 없으면 오래된 카드라고 안내한다", async (t) => {
	const thread = "0123456789abcdef";
	const lost = "fedcba9876543210";
	const state = { offset: 0, following: null, lastCardAt: {}, messages: [[500, { sessionId: S1.id, thread }], [501, { sessionId: S1.id, thread: lost }]], focuses: {}, buttons: {}, next: 1 };
	const h = await setup(t, { state });
	h.ports.rows = [{ thread, focus: { label: "기록 라벨", text: "기록 본문" } }];
	await h.startBot();
	await h.send(h.msg("이어서", { reply_to_message: { message_id: 500 } }));
	await until(() => h.ports.opens.length === 1, "open");
	assert.deepEqual(h.ports.opens[0].focus, { label: "기록 라벨", text: "기록 본문" });
	await h.send(h.msg("또 이어서", { reply_to_message: { message_id: 501 } }));
	await h.text("오래된 카드라 이어 묻지 못해요");
	assert.equal(h.ports.opens.length, 1);
});

test("진행 중에 온 질문은 대기열에 들어가 순서대로 보내지고 다섯을 넘으면 거절된다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	await h.send(h.msg("첫째"));
	await until(() => h.ports.opens.length === 1, "첫째 open");
	await h.send(h.msg("둘째"));
	await h.send(h.msg("셋째"));
	await h.text("대기 질문으로 받았어요 (1번째)");
	await h.text("대기 질문으로 받았어요 (2번째)");
	assert.equal(h.ports.opens.length, 1);
	h.ports.jobs[0].emit({ type: "answer", answer: answerOf() });
	await until(() => h.ports.opens.length === 2, "둘째 open");
	assert.equal(h.ports.opens[1].question, "둘째");
	h.ports.jobs[1].emit({ type: "answer", answer: answerOf() });
	await until(() => h.ports.opens.length === 3, "셋째 open");
	assert.equal(h.ports.opens[2].question, "셋째");
	for (const n of [4, 5, 6, 7, 8]) await h.send(h.msg(`질문${n}`));
	await h.text("(5번째)");
	await h.send(h.msg("넘치는 질문"));
	await h.text("대기 질문이 많아요");
});

test("설명 중 도착한 stopped_message_generation 은 draft_id 가 맞을 때만 cancel 하고 멈췄어요를 보낸다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	await h.send(h.msg("오래 걸리는 질문"));
	await until(() => h.ports.opens.length === 1, "open");
	const draft = await until(() => h.api.of("sendMessageDraft")[0], "초안");
	await h.send(h.stopped(draft.params.draft_id + 99));
	assert.equal(h.ports.cancels.length, 0);
	await h.send(h.stopped(draft.params.draft_id));
	assert.equal(h.ports.cancels.length, 1);
	assert.equal(h.ports.cancels[0].requestId, h.ports.opens[0].requestId);
	await h.text("멈췄어요.");
});

test("/stop 과 한글 별칭 /중단 은 진행 중인 설명을 멈추고 없으면 안내한다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	await h.send(h.msg("/중단"));
	await h.text("지금 진행 중인 설명이 없어요.");
	await h.send(h.msg("질문"));
	await until(() => h.ports.opens.length === 1, "open");
	await h.send(h.msg("/stop"));
	await until(() => h.ports.cancels.length === 1, "cancel");
	await h.text("멈췄어요.");
});

test("/steer 는 진행 중이면 steer 를 부르고 없으면 안내한다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	await h.send(h.msg("/steer 더 짧게"));
	await h.text("지금 진행 중인 설명이 없어요.");
	assert.equal(h.ports.steers.length, 0);
	await h.send(h.msg("질문"));
	await until(() => h.ports.opens.length === 1, "open");
	await h.send(h.msg("/바로잡기 더 짧게"));
	assert.deepEqual(h.ports.steers, [{ profileId: "default", requestId: h.ports.opens[0].requestId, message: "더 짧게" }]);
});

test("미리 설명이 없는 카드는 open 을 부르지 않고, ask 가 붙은 카드는 같은 requestId 로 붙어 답이 오면 카드 메시지를 고친다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	const send = h.ports.subscribes[0].send;
	send(card(1));
	await until(() => h.cards().length === 1, "첫 카드");
	await sleep(40);
	assert.equal(h.ports.opens.length, 0);
	send(card(2, { ask: { requestId: "prefetch-2", question: EVENT_REQUEST.question, difficulty: "EASY", display: "쉽게 설명해줘" } }));
	await until(() => h.cards().length === 2, "둘째 카드");
	await until(() => h.ports.opens.length === 1, "붙는 open");
	assert.deepEqual(h.ports.opens[0], { id: S1.id, profileId: "default", question: EVENT_REQUEST.question, focus: card(2).focus, auto: true, difficulty: "EASY", requestId: "prefetch-2" });
	h.ports.jobs[0].emit({ type: "delta", text: "초안 글" });
	h.ports.jobs[0].emit({ type: "answer", answer: answerOf() });
	const edit = await until(() => h.api.of("editMessageText")[0], "카드 고치기");
	const cardCall = h.cards()[1];
	assert.equal(edit.params.message_id, cardCall.result);
	assert.equal(edit.params.chat_id, OWNER);
	assert.equal(edit.params.parse_mode, "HTML");
	assert.deepEqual(edit.params.reply_markup, cardCall.params.reply_markup);
	const lines = edit.params.text.split("\n");
	assert.deepEqual(lines, ["<b>첫 세션</b>", "질문", "결론이에요", "쉬운 설명이에요."]);
	// 미리 설명은 새 메시지로 오지 않는다: 보낸 메시지는 카드 둘뿐
	await sleep(40);
	assert.equal(h.api.of("sendMessage").length, 2);
	assert.equal(h.api.of("editMessageText").length, 1);
	assert.equal(h.api.of("sendMessageDraft").length, 0);
});

test("카드 고치기가 실패하거나 미리 설명이 실패해도 로그만 남기고 메시지를 더 보내지 않는다", async (t) => {
	const h = await setup(t);
	h.api.handlers.editMessageText = () => { throw new TelegramError("Bad Request: message is not modified", { status: 400, method: "editMessageText" }); };
	await h.startBot();
	const send = h.ports.subscribes[0].send;
	const ask = (n) => ({ ask: { requestId: `prefetch-${n}`, question: EVENT_REQUEST.question, difficulty: "EASY" } });
	send(card(1, ask(1)));
	await until(() => h.ports.opens.length === 1, "첫 open");
	h.ports.jobs[0].emit({ type: "answer", answer: answerOf() });
	await until(() => h.api.of("editMessageText").length === 1, "고치기 시도");
	send(card(2, ask(2)));
	await until(() => h.ports.opens.length === 2, "둘째 open");
	h.ports.jobs[1].emit({ type: "error", error: "실패했어요" });
	await sleep(60);
	assert.equal(h.api.of("sendMessage").length, 2);
	assert.ok(h.logs.some((x) => x.includes("editMessageText 실패")));
	assert.ok(h.logs.some((x) => x.includes("미리 설명이 실패했어요")));
});

test("past 카드: 기준 시각 뒤의 ts 만 알리고 at 은 보지 않으며 ts 없는 카드는 알리지 않는다", async (t) => {
	const h = await setup(t);
	h.ports.subscribeImpl = ({ send }) => {
		send({ ...card(1), past: true, ts: new Date(T0 - 5000).toISOString(), at: new Date(T0 + 9000).toISOString() });
		send({ ...card(2), past: true, at: new Date(T0 + 9000).toISOString() });
		send({ ...card(3), past: true, ts: new Date(T0 + 1000).toISOString() });
	};
	await h.startBot();
	await until(() => h.cards().length === 1, "새 past 카드");
	await sleep(60);
	assert.equal(h.cards().length, 1);
	assert.match(h.cards()[0].params.text, /\n카드 3(\n|$)/);
});

test("past 카드: 자동 이동 직전 60초 안에 새 세션이 낸 카드는 이동 뒤 알린다", async (t) => {
	const h = await setup(t);
	h.ports.subscribeImpl = ({ sessionId, send }) => {
		if (sessionId !== S2.id) return;
		send({ ...card(1), past: true, ts: new Date(T0 - 5000).toISOString() });
		send({ ...card(2), past: true, ts: new Date(T0 + 10_000).toISOString() });
	};
	await h.startBot();
	h.clock.t = T0 + 30_000;
	h.ports.sessions = [S2, S1];
	await h.subscribed(2);
	await until(() => h.cards().length === 1, "이동 뒤 알림");
	await sleep(60);
	assert.equal(h.cards().length, 1);
	assert.match(h.cards()[0].params.text, /\n카드 2(\n|$)/);
});

test("past 카드가 5개 몰리면 알림 3개와 더 있어요 한 줄만 보낸다", async (t) => {
	const h = await setup(t);
	h.ports.subscribeImpl = ({ send }) => {
		for (const n of [1, 2, 3, 4, 5]) send({ ...card(n), past: true, ts: new Date(T0 + n * 1000).toISOString() });
	};
	await h.startBot();
	await h.text("카드가 2개 더 있어요");
	assert.equal(h.cards().length, 3);
	assert.equal(h.api.texts().filter((x) => x.includes("더 있어요")).length, 1);
	assert.ok(h.api.texts().find((x) => x.includes("더 있어요")).includes("/cards"));
});

test("재시작 때 explicit 세션을 다시 구독하고 lastCardAt 이 없으면 봇 시작 시각이 기준이다", async (t) => {
	const state = { offset: 5, following: { sessionId: S1.id, explicit: true }, lastCardAt: {}, messages: [], focuses: {}, buttons: {}, next: 1 };
	const h = await setup(t, { state });
	h.ports.sessions = [S2, S1];
	h.ports.subscribeImpl = ({ send }) => {
		send({ ...card(1), past: true, ts: new Date(T0 - 1000).toISOString() });
		send({ ...card(2), past: true, ts: new Date(T0 + 1000).toISOString() });
	};
	await h.startBot();
	assert.deepEqual(h.ports.subscribes.map((s) => s.sessionId), [S1.id]);
	await until(() => h.cards().length === 1, "알림");
	assert.match(h.cards()[0].params.text, /\n카드 2(\n|$)/);
	assert.equal(h.api.of("getUpdates")[0].params.offset, 5);
	await sleep(120);
	assert.equal(h.ports.subscribes.length, 1);
});

test("lastCardAt 이 있으면 그 시각 뒤 카드만 알린다", async (t) => {
	const state = { offset: 0, following: { sessionId: S1.id, explicit: true }, lastCardAt: { [S1.id]: new Date(T0 - 10_000).toISOString() }, messages: [], focuses: {}, buttons: {}, next: 1 };
	const h = await setup(t, { state });
	h.ports.subscribeImpl = ({ send }) => {
		send({ ...card(1), past: true, ts: new Date(T0 - 20_000).toISOString() });
		send({ ...card(2), past: true, ts: new Date(T0 - 5000).toISOString() });
	};
	await h.startBot();
	await until(() => h.cards().length === 1, "알림");
	assert.match(h.cards()[0].params.text, /\n카드 2(\n|$)/);
});

test("저장된 explicit 세션이 목록에 없으면 안내하고 자동 모드로 간다", async (t) => {
	const state = { offset: 0, following: { sessionId: "claude:gone", explicit: true }, lastCardAt: {}, messages: [], focuses: {}, buttons: {}, next: 1 };
	const h = await setup(t, { state });
	await h.startBot();
	await h.text("이 세션을 찾지 못했어요");
	assert.deepEqual(h.ports.subscribes.map((s) => s.sessionId), [S1.id]);
});

test("429 는 retry_after 만큼 기다린 뒤 같은 sendMessage 를 한 번 다시 보낸다", async (t) => {
	const h = await setup(t);
	h.api.handlers.sendMessage = (params, count) => {
		if (count === 1) throw new TelegramError("제한", { status: 429, method: "sendMessage", retryAfter: 2 });
	};
	await h.startBot();
	h.api.push([h.msg("/help")]);
	const sends = await until(() => (h.api.of("sendMessage").length >= 2 ? h.api.of("sendMessage") : null), "재시도");
	assert.deepEqual(sends[0].params, sends[1].params);
	assert.ok(sends[1].at - sends[0].at >= 10);
	await until(() => h.api.of("getUpdates").some((c) => c.at > sends[1].at), "루프 계속");
	assert.equal(h.api.of("sendMessage").length, 2);
});

test("스트리밍 중 sendMessage 와 초안이 거부돼도 놓친 거부가 없고 로그에 토큰이 없다", async (t) => {
	const seen = [];
	const watch = (reason) => seen.push(reason);
	process.on("unhandledRejection", watch);
	t.after(() => process.off("unhandledRejection", watch));
	const h = await setup(t);
	h.api.handlers.sendMessage = () => { throw new Error(`sendMessage 실패 ${TOKEN}`); };
	h.api.handlers.sendMessageDraft = () => { throw new Error(`draft 실패 ${TOKEN}`); };
	await h.startBot();
	await h.send(h.msg("질문"));
	await until(() => h.ports.opens.length === 1, "open");
	h.ports.jobs[0].emit({ type: "delta", text: "글" });
	await sleep(40);
	h.ports.jobs[0].emit({ type: "answer", answer: answerOf() });
	await until(() => h.logs.some((line) => line.includes("sendMessage 실패")), "로그");
	await sleep(80);
	assert.deepEqual(seen, []);
	assert.ok(h.logs.every((line) => !line.includes(TOKEN)));
	assert.ok(h.logs.some((line) => line.includes("<token>")));
});

test("getUpdates 가 토큰 든 메시지로 실패해도 로그와 상태에 토큰이 없고 다시 받는다", async (t) => {
	const h = await setup(t);
	h.api.push(new Error(`fetch failed http://x/bot${TOKEN}/getUpdates`));
	await h.startBot();
	await until(() => h.logs.length > 0, "로그");
	await until(() => h.api.of("getUpdates").length >= 3, "재시도");
	assert.ok(h.logs.every((line) => !line.includes(TOKEN)));
	assert.ok(h.logs.some((line) => line.includes("<token>")));
	assert.ok(!JSON.stringify(h.bot.status()).includes(TOKEN));
	assert.equal(h.bot.status().lastError, null);
});

test("409 는 로그 한 줄을 남기고 conflictMs 만큼 쉰 뒤 다시 받는다", async (t) => {
	const h = await setup(t);
	h.api.push(new TelegramError("충돌", { status: 409, method: "getUpdates" }));
	await h.startBot();
	await until(() => h.api.of("getUpdates").length >= 2, "재시도");
	const [first, second] = h.api.of("getUpdates");
	assert.ok(second.at - first.at >= 40);
	assert.ok(h.logs.some((line) => line.includes("409")));
});

test("토큰이 틀리면(401) lastError 만 설정하고 서버 쪽으로 예외를 내보내지 않는다", async (t) => {
	const h = await setup(t);
	h.api.handlers.getMe = () => { throw new TelegramError("권한 없음", { status: 401, method: "getMe" }); };
	await h.bot.start();
	assert.match(h.bot.status().lastError, /토큰이 올바르지 않아요/);
	assert.equal(h.api.of("getUpdates").length, 0);
	await h.bot.stop();
});

test("stop() 은 429 대기 중이어도 1초 안에 끝난다", async (t) => {
	const h = await setup(t, { timing: { retryUnitMs: 1000 } });
	h.api.push(new TelegramError("제한", { status: 429, method: "getUpdates", retryAfter: 30 }));
	await h.startBot();
	await until(() => h.api.of("getUpdates").length >= 1, "429 발생");
	await sleep(30);
	const t0 = Date.now();
	await h.bot.stop();
	assert.ok(Date.now() - t0 < 1000);
});

test("stop() 은 보내기 429 재시도 대기 중이어도 1초 안에 끝난다", async (t) => {
	const h = await setup(t, { timing: { retryUnitMs: 1000 } });
	h.api.handlers.sendMessage = () => { throw new TelegramError("제한", { status: 429, method: "sendMessage", retryAfter: 30 }); };
	await h.startBot();
	h.api.push([h.msg("/help")]);
	await until(() => h.api.of("sendMessage").length >= 1, "429 발생");
	await sleep(30);
	const t0 = Date.now();
	await h.bot.stop();
	assert.ok(Date.now() - t0 < 1000);
});

test("상태 파일: offset 이 재시작 뒤 이어지고 모양이 계획과 같다", async (t) => {
	const a = await setup(t);
	await a.startBot();
	a.ports.subscribes[0].send(card(1));
	await until(() => a.cards().length === 1, "카드");
	await a.send(a.msg("질문"));
	await a.bot.stop();
	const saved = JSON.parse(await readFile(a.statePath, "utf8"));
	assert.deepEqual(Object.keys(saved).sort(), ["buttons", "focuses", "following", "lastCardAt", "messages", "next", "notifiedVersion", "offset", "style", "update", "version"]);
	assert.equal(saved.offset, a.lastId + 1);
	assert.deepEqual(saved.following, { sessionId: S1.id, explicit: false });
	assert.equal(typeof saved.lastCardAt[S1.id], "string");
	assert.deepEqual(saved.focuses[card(1).thread], card(1).focus);
	assert.ok(saved.messages.some(([, ref]) => ref.sessionId === S1.id && ref.thread === card(1).thread));
	assert.ok(Object.values(saved.buttons).some((b) => b.kind === "e" && b.sub === "question" && b.thread === card(1).thread));
	assert.ok(saved.next > 2);
	const b = await setup(t, { dir: a.dir });
	await b.startBot();
	assert.equal(b.api.of("getUpdates")[0].params.offset, a.lastId + 1);
});

test("상태 파일이 망가져 있으면 빈 상태로 시작하고 로그 한 줄을 남긴다", async (t) => {
	const h = await setup(t, { state: "{not json" });
	await h.startBot();
	assert.ok(h.logs.some((line) => line.includes("망가져")));
	assert.equal(h.api.of("getUpdates")[0].params.offset, 0);
	assert.equal(h.bot.status().following, true);
});

test("한글 별칭과 글이 아닌 메시지, /status, /cards 가 동작한다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	await h.send(h.msg("/도움말"));
	await h.text("/session");
	await h.send(h.msg("", { photo: [{}], text: undefined }));
	await h.text("글로 물어봐 주세요.");
	await h.send(h.msg("/상태"));
	const status = await h.text("따라가는 세션: 첫 세션");
	assert.ok(status.includes("미리 설명 켜짐") && status.includes("진행 중 0개"));
	const send = h.ports.subscribes[0].send;
	send(card(1));
	send(card(2));
	await until(() => h.cards().length === 2, "카드 둘");
	await h.send(h.msg("/카드"));
	const list = await until(() => h.api.of("sendMessage").find((c) => c.params.text.includes("받은 카드예요")), "카드 목록");
	assert.deepEqual(buttonsOf(list).map((b) => b.text), ["카드 2", "카드 1"]);
	await h.send(h.cb(dataOf(list, "카드 1"), list.result));
	await until(() => h.cards().length === 3, "카드 다시 보기");
	assert.match(h.cards()[2].params.text, /\n카드 1(\n|$)/);
});

test("봇이 보내는 문구에 가운뎃점과 엠 대시가 없다", async (t) => {
	const h = await setup(t);
	h.ports.sessions = [S2, S1, S3];
	await h.startBot();
	for (const text of ["/start", "/session", "/stop", "/steer", "/status", "/cards"]) await h.send(h.msg(text));
	await h.send(h.cb("e:9999"));
	const all = [...h.api.texts(), ...h.api.of("answerCallbackQuery").map((c) => c.params.text ?? ""), ...h.api.of("sendMessage").flatMap((c) => buttonsOf(c).map((b) => b.text))];
	assert.ok(all.length > 5);
	assert.ok(all.every((x) => !x.includes("·") && !x.includes("—")));
});

// 업데이트 (ADR 0077) ----------------------------------------------------------
const NEW = { current: "0.33.0", latest: "0.34.0", available: true, installable: true };
const FAST = { updateFirstMs: 15, updateMs: 40 };
const noticesOf = (h) => h.api.of("sendMessage").filter((c) => c.params.text.includes("새 버전 v"));
const readState = async (h) => JSON.parse(await readFile(h.statePath, "utf8"));

/** /update 로 알림 하나를 받아 그 호출을 돌려준다. */
async function noticeVia(h) {
	const before = noticesOf(h).length;
	await h.send(h.msg("/update"));
	return until(() => noticesOf(h)[before], "업데이트 알림");
}

test("업데이트 확인 루프: 버전당 알림 1개, 같은 버전은 다시 알리지 않고 재시작해도 유지되며 더 새 버전은 알린다", async (t) => {
	const h = await setup(t, { timing: FAST });
	h.ports.updateInfo = { ...NEW };
	h.ports.peers = [{ name: "맥북", version: "0.33.0" }];
	await h.startBot();
	const first = await until(() => noticesOf(h)[0], "첫 알림");
	assert.ok(first.params.text.includes("새 버전 v0.34.0이 나왔어요. 지금은 v0.33.0이에요."));
	assert.ok(first.params.text.includes("맥북: v0.33.0"));
	assert.equal(buttonsOf(first).length, 1);
	assert.match(dataOf(first, "설치하고 다시 시작"), /^u:\d+$/);
	assert.deepEqual(h.ports.checks[0], { fresh: false });
	const seen = h.ports.checks.length;
	await until(() => h.ports.checks.length >= seen + 2, "다음 주기 확인");
	assert.equal(noticesOf(h).length, 1);
	h.ports.updateInfo = { ...NEW, latest: "0.35.0" };
	await until(() => noticesOf(h).length === 2, "더 새 버전 알림");
	assert.ok(noticesOf(h)[1].params.text.includes("v0.35.0"));
	await h.bot.stop();

	const again = await setup(t, { dir: h.dir, timing: FAST });
	again.ports.updateInfo = { ...NEW, latest: "0.35.0" };
	await again.startBot();
	await until(() => again.ports.checks.length >= 2, "재시작 뒤 확인");
	assert.equal(noticesOf(again).length, 0);
});

test("주인이 없으면 업데이트 확인도 알림도 하지 않는다", async (t) => {
	const h = await setup(t, { owner: null, timing: FAST });
	h.ports.updateInfo = { ...NEW };
	await h.startBot();
	await sleep(150);
	assert.equal(noticesOf(h).length, 0);
	assert.equal(h.api.of("sendMessage").length, 0);
	assert.equal(h.ports.checks.length, 0);
});

test("checkUpdate 가 실패해도 메시지는 없고 루프는 계속 돈다", async (t) => {
	const h = await setup(t, { timing: FAST });
	h.ports.checkImpl = async () => { throw httpError(502, `확인 실패 ${TOKEN}`); };
	await h.startBot();
	await until(() => h.ports.checks.length >= 3, "확인 3회");
	assert.equal(h.api.of("sendMessage").length, 0);
	assert.ok(h.logs.some((line) => line.includes("업데이트 확인")));
	assert.ok(h.logs.every((line) => !line.includes(TOKEN)));
});

test("올릴 수 없는 설치면 이유가 있고 버튼이 없다", async (t) => {
	const h = await setup(t, { timing: FAST });
	h.ports.updateInfo = { ...NEW, installable: false, reason: "npm 전역 설치가 아니라서 올릴 수 없어요" };
	await h.startBot();
	const notice = await until(() => noticesOf(h)[0], "알림");
	assert.ok(notice.params.text.includes("여기서는 올릴 수 없어요: npm 전역 설치가 아니라서 올릴 수 없어요"));
	assert.deepEqual(buttonsOf(notice), []);
});

test("/update 와 /업데이트: 최신이면 안내와 peers 줄(확인 실패와 낮은 버전 안내 포함)을 보낸다", async (t) => {
	const h = await setup(t);
	h.ports.peers = [{ name: "맥북", version: null }, { name: "미니", version: "0.32.0" }, { name: "서버", version: "0.33.0" }];
	await h.startBot();
	for (const word of ["/update", "/업데이트"]) {
		const before = h.api.texts().length;
		await h.send(h.msg(word));
		const text = await until(() => h.api.texts().slice(before)[0], `${word} 답`);
		assert.ok(text.includes("최신 버전이에요 (v0.33.0)."));
		assert.ok(text.includes("맥북: 버전을 확인하지 못했어요"));
		assert.ok(text.includes("미니: v0.32.0, 미니에서 docent update 로 올려 주세요"));
		assert.ok(text.includes("서버: v0.33.0") && !text.includes("서버에서 docent update"));
	}
	assert.deepEqual(h.ports.checks, [{ fresh: true }, { fresh: true }]);
});

test("/update 가 새 버전을 알리면 같은 버전을 하루 확인이 다시 알리지 않는다", async (t) => {
	const h = await setup(t, { timing: { updateFirstMs: 120, updateMs: 40 } });
	h.ports.updateInfo = { ...NEW };
	await h.startBot();
	await noticeVia(h);
	await until(() => h.ports.checks.some((c) => c.fresh === false), "루프 확인");
	await until(() => h.ports.checks.filter((c) => c.fresh === false).length >= 2, "루프 두 번째 확인");
	assert.equal(noticesOf(h).length, 1);
	assert.equal((await readState(h)).notifiedVersion, "0.34.0");
});

test("/update 확인 실패는 안내하고 토큰을 가린다", async (t) => {
	const h = await setup(t);
	h.ports.checkImpl = async () => { throw httpError(502, `GitHub 실패 ${TOKEN}`); };
	await h.startBot();
	await h.send(h.msg("/update"));
	const text = await h.text("새 버전을 확인하지 못했어요");
	assert.ok(!text.includes(TOKEN) && !text.includes("SECRET-token"));
});

test("버튼 설치: 상태를 먼저 저장하고 시작 메시지를 보낸 뒤 installUpdate 를 정확히 1번 부른다", async (t) => {
	const h = await setup(t);
	h.ports.updateInfo = { ...NEW };
	await h.startBot();
	const notice = await noticeVia(h);
	let atCall = null;
	h.ports.installImpl = async () => {
		atCall = { state: await readState(h), texts: h.api.texts() };
		return { updated: true, from: "0.33.0", to: "0.34.0", restart: "scheduled" };
	};
	await h.send(h.cb(dataOf(notice, "설치"), 1));
	await until(() => h.ports.installs.length === 1 && atCall, "installUpdate 호출");
	assert.deepEqual(h.ports.installs, [{ expect: "0.34.0" }]);
	assert.deepEqual(atCall.state.update, { from: "0.33.0", to: "0.34.0", at: T0 });
	assert.ok(atCall.texts.some((x) => x.includes("v0.34.0 설치를 시작해요")));
	assert.ok(atCall.texts.some((x) => x.includes("docent doctor")));
	await sleep(30);
	assert.equal(h.ports.installs.length, 1);
	assert.ok(!h.api.texts().some((x) => x.includes("올리지 못했어요")));
});

test("설치가 끝나기 전 두 번째 누름은 막히고 일반 질문은 그대로 처리된다", async (t) => {
	const h = await setup(t);
	h.ports.updateInfo = { ...NEW };
	await h.startBot();
	const notice = await noticeVia(h);
	let finish;
	h.ports.installImpl = () => new Promise((resolve) => { finish = resolve; });
	const data = dataOf(notice, "설치");
	await h.send(h.cb(data, 1));
	await until(() => h.ports.installs.length === 1, "설치 시작");
	await h.send(h.cb(data, 1));
	await h.text("이미 올리는 중이에요");
	assert.equal(h.ports.installs.length, 1);
	await h.subscribed();
	await h.send(h.msg("이건 뭐예요?"));
	await until(() => h.ports.opens.length === 1, "설치 중에도 질문 처리");
	finish({ updated: true, from: "0.33.0", to: "0.34.0", restart: "scheduled" });
	await sleep(20);
	assert.equal(h.ports.installs.length, 1);
});

test("누를 때 최신이 버튼과 다르면 설치하지 않고 새 버튼을 보낸다", async (t) => {
	const h = await setup(t);
	h.ports.updateInfo = { ...NEW };
	await h.startBot();
	const notice = await noticeVia(h);
	h.ports.updateInfo = { ...NEW, latest: "0.35.0" };
	await h.send(h.cb(dataOf(notice, "설치"), 1));
	const next = await until(() => noticesOf(h).find((c) => c.params.text.includes("더 새 버전이 있어요")), "새 알림");
	assert.ok(next.params.text.includes("v0.35.0"));
	assert.equal(h.ports.installs.length, 0);
	assert.match(dataOf(next, "설치"), /^u:\d+$/);
	assert.notEqual(dataOf(next, "설치"), dataOf(notice, "설치"));
});

test("installUpdate 가 실패하면 토큰을 가려 알리고 상태의 update 를 지운다", async (t) => {
	const h = await setup(t);
	h.ports.updateInfo = { ...NEW };
	await h.startBot();
	const notice = await noticeVia(h);
	h.ports.installImpl = async () => { throw new Error(`npm 실패 ${TOKEN}`); };
	await h.send(h.cb(dataOf(notice, "설치"), 1));
	const text = await h.text("올리지 못했어요");
	assert.ok(!text.includes(TOKEN) && !text.includes("SECRET-token"));
	assert.equal((await readState(h)).update, null);
	// 실패 뒤에는 다시 시도할 수 있다.
	h.ports.installImpl = async () => ({ updated: true, from: "0.33.0", to: "0.34.0", restart: "scheduled" });
	await h.send(h.cb(dataOf(notice, "설치"), 1));
	await until(() => h.ports.installs.length === 2, "재시도");
});

test("installUpdate 가 updated:false 를 돌려주면 update 를 지우고 최신이라고 알린다", async (t) => {
	const h = await setup(t);
	h.ports.updateInfo = { ...NEW };
	await h.startBot();
	const notice = await noticeVia(h);
	h.ports.installImpl = async () => ({ updated: false, current: "0.34.0", latest: "0.34.0" });
	await h.send(h.cb(dataOf(notice, "설치"), 1));
	await h.text("이미 최신 버전이에요 (v0.34.0)");
	assert.equal((await readState(h)).update, null);
});

test("주인이 아닌 계정의 u 콜백은 설치하지 않는다", async (t) => {
	const h = await setup(t);
	h.ports.updateInfo = { ...NEW };
	await h.startBot();
	const notice = await noticeVia(h);
	const checks = h.ports.checks.length;
	await h.send(h.cb(dataOf(notice, "설치"), 1, 7));
	assert.equal(h.ports.installs.length, 0);
	assert.equal(h.ports.checks.length, checks);
});

test("시작 보고: 버전이 바뀌면 1개, 설치가 끝나지 않았으면 1개, 기록이 없으면 0개", async (t) => {
	const changed = await setup(t, { state: { version: "0.32.0" } });
	await changed.startBot();
	await changed.text("도슨트 버전이 바뀌었어요: v0.32.0 → v0.33.0");
	assert.equal(changed.api.texts().length, 1);
	assert.equal((await readState(changed)).version, "0.33.0");

	const stuck = await setup(t, { state: { version: "0.33.0", update: { from: "0.33.0", to: "0.34.0", at: T0 } } });
	await stuck.startBot();
	await stuck.text("v0.34.0 설치가 끝나지 않았어요");
	assert.equal(stuck.api.texts().length, 1);
	const saved = await readState(stuck);
	assert.equal(saved.update, null);
	assert.equal(saved.version, "0.33.0");

	const fresh = await setup(t);
	await fresh.startBot();
	assert.equal(fresh.api.texts().length, 0);
	assert.equal((await readState(fresh)).version, "0.33.0");
});

test("버전이 바뀐 뒤 시작하면 끝난 설치 기록은 알림 없이 정리된다", async (t) => {
	const h = await setup(t, { state: { version: "0.33.0", update: { from: "0.33.0", to: "0.34.0", at: T0 } } });
	h.ports.version = "0.34.0";
	await h.startBot();
	await h.text("도슨트 버전이 바뀌었어요: v0.33.0 → v0.34.0");
	assert.equal(h.api.texts().length, 1);
	assert.equal((await readState(h)).update, null);
});

test("/status 는 버전과 peers 줄을 보이고 peerVersions 가 실패해도 상태는 온다", async (t) => {
	const h = await setup(t);
	h.ports.peers = [{ name: "맥북", version: "0.32.0" }, { name: "미니", version: null }];
	await h.startBot();
	await h.send(h.msg("/status"));
	const text = await h.text("버전: v0.33.0");
	assert.ok(text.startsWith("버전: v0.33.0"));
	assert.ok(text.includes("맥북: v0.32.0") && text.includes("미니: 버전을 확인하지 못했어요"));
	h.ports.peersImpl = async () => { throw new Error("peers 실패"); };
	const before = h.api.texts().length;
	await h.send(h.msg("/status"));
	const next = await until(() => h.api.texts().slice(before)[0], "peers 실패 뒤 상태");
	assert.ok(next.includes("버전: v0.33.0") && next.includes("진행 중 0개"));
});

test("손상된 상태 필드는 버리고 시작한다", async (t) => {
	const h = await setup(t, { state: { offset: 7, version: 5, notifiedVersion: 3, update: "x" } });
	await h.startBot();
	assert.equal(h.api.texts().length, 0);
	assert.ok(h.logs.every((line) => !line.includes("망가져")));
	const saved = await readState(h);
	assert.equal(saved.offset, 7);
	assert.equal(saved.version, "0.33.0");
	assert.equal(saved.notifiedVersion, null);
	assert.equal(saved.update, null);

	const odd = await setup(t, { state: { version: "1.2", notifiedVersion: "v1.2.3", update: { from: "1", to: "2.0.0", at: 1 } } });
	await odd.startBot();
	const state = await readState(odd);
	assert.equal(state.version, "0.33.0");
	assert.equal(state.notifiedVersion, null);
	assert.equal(state.update, null);
	assert.equal(odd.api.texts().length, 0);
});

test("시작 보고를 보내지 못하면 기록을 바꾸지 않고 다음 시작이 한 번 알린다", async (t) => {
	const h = await setup(t, { state: { version: "0.32.0" } });
	h.api.handlers.sendMessage = async () => { throw Object.assign(new Error("보내기 실패"), { status: 500 }); };
	await h.startBot();
	assert.ok(h.api.of("sendMessage").length >= 1);
	assert.equal((await readState(h)).version, "0.32.0");
	await h.bot.stop();

	const again = await setup(t, { dir: h.dir });
	await again.startBot();
	await again.text("도슨트 버전이 바뀌었어요: v0.32.0 → v0.33.0");
	assert.equal(again.api.texts().filter((x) => x.includes("바뀌었어요")).length, 1);
	assert.equal((await readState(again)).version, "0.33.0");
});

test("설치 표식을 저장하지 못하면 installUpdate 를 부르지 않고 알린다", async (t) => {
	// 상태 파일의 부모가 일반 파일이라 처음부터 모든 쓰기가 실패한다(읽기는 빈 상태로 시작).
	const h = await setup(t, { blocked: true });
	h.ports.updateInfo = { ...NEW };
	await h.startBot();
	const notice = await noticeVia(h);
	await h.send(h.cb(dataOf(notice, "설치"), 1));
	await h.text("상태를 저장하지 못해 설치하지 않았어요");
	assert.equal(h.ports.installs.length, 0);
	assert.ok(!h.api.texts().some((x) => x.includes("설치를 시작해요")));
});

test("더 새 버전을 알린 뒤에는 하루 확인이 그 버전을 다시 알리지 않는다", async (t) => {
	const h = await setup(t);
	h.ports.updateInfo = { ...NEW };
	await h.startBot();
	const notice = await noticeVia(h);
	h.ports.updateInfo = { ...NEW, latest: "0.35.0" };
	await h.send(h.cb(dataOf(notice, "설치"), 1));
	await until(() => noticesOf(h).find((c) => c.params.text.includes("더 새 버전이 있어요")), "새 알림");
	await until(async () => (await readState(h)).notifiedVersion === "0.35.0", "notifiedVersion 저장");
	await h.bot.stop();

	const again = await setup(t, { dir: h.dir, timing: FAST });
	again.ports.updateInfo = { ...NEW, latest: "0.35.0" };
	await again.startBot();
	await until(() => again.ports.checks.length >= 2, "재시작 뒤 확인");
	assert.equal(noticesOf(again).length, 0);
});

test("표식을 쓰지 못해도 이전 표식은 지워지지 않는다", { skip: (process.platform === "win32" && "Windows 는 폴더 권한으로 쓰기를 막지 못한다") || (process.getuid?.() === 0 && "root 는 읽기 전용 디렉터리에도 쓴다") }, async (t) => {
	const previous = { from: "0.33.0", to: "0.34.0", at: T0 };
	const h = await setup(t, { state: { version: "0.33.0", update: previous } });
	h.ports.updateInfo = { ...NEW };
	// 시작 보고를 못 보내면 표식이 메모리에 남는다. 디렉터리를 읽기 전용으로 두어 처음부터 모든 쓰기를 막는다.
	h.api.handlers.sendMessage = async (_params, count) => {
		if (count === 1) throw Object.assign(new Error("보내기 실패"), { status: 500 });
	};
	await chmod(h.dir, 0o500);
	try {
		await h.startBot();
		const notice = await noticeVia(h);
		await h.send(h.cb(dataOf(notice, "설치"), 1));
		await h.text("상태를 저장하지 못해 설치하지 않았어요");
		assert.equal(h.ports.installs.length, 0);
	} finally {
		await chmod(h.dir, 0o700);
	}
	// 쓰기가 되살아난 뒤 다음 저장에 이전 표식이 그대로 실려야 한다.
	await h.send(h.msg("/status"));
	await until(async () => (await readState(h)).offset > 0, "상태 저장");
	assert.deepEqual((await readState(h)).update, previous);
});

test("/설정은 다른 기기에서 열기와 컴퓨터 연결을 버튼으로 다룬다", async (t) => {
	const h = await setup(t);
	await h.startBot();
	h.ports.peerStatusRows = [{ name: "book", url: "http://q-book.tail:4747", version: "0.36.1", online: true, sessions: 200, error: null, source: "config" }];

	await h.send(h.msg("/설정"));
	const settings = (await h.api.of("sendMessage")).at(-1);
	assert.match(settings.params.text, /다른 기기에서 열기: 꺼짐/);
	assert.match(settings.params.text, /붙인 컴퓨터: 1대 book/);

	await h.send(h.cb(dataOf(settings, "다른 기기에서 열기")));
	await h.text("다른 기기에서 열기를 켰어요.");
	assert.deepEqual(h.ports.tailscaleCalls, [true]);
	const opened = (await h.api.of("sendMessage")).at(-1);
	assert.match(opened.params.text, /다른 기기에서 열기: 켜짐 \(http:\/\/100\.1\.2\.3:4747\)/);

	await h.send(h.cb(dataOf(opened, "다른 컴퓨터 연결")));
	const peers = (await h.api.of("sendMessage")).at(-1);
	assert.match(peers.params.text, /book: 연결됨 v0\.36\.1, 세션 200개/);
	await h.send(h.cb(dataOf(peers, "book 해제")));
	await h.text("book 연결을 해제했어요.");
	assert.deepEqual(h.ports.peerCalls, [{ name: "book", url: null }]);

	h.ports.discovered = [{ host: "q-book", name: "q-book", url: "http://q-book.tail:4747", version: "0.36.1", connected: false, ips: ["100.119.191.83"] }];
	const peersAgain = (await h.api.of("sendMessage")).at(-1);
	await h.send(h.cb(dataOf(peersAgain, "Tailscale에서 찾기")));
	const found = (await h.api.of("sendMessage")).at(-1);
	assert.match(found.params.text, /q-book: v0\.36\.1/);
	await h.send(h.cb(dataOf(found, "q-book 연결")));
	await h.text("q-book 연결했어요.");
	assert.deepEqual(h.ports.peerCalls.at(-1), { name: "q-book", url: "http://q-book.tail:4747" });
});

test("옛 서버와 묶인 봇은 /설정 대신 웹앱을 안내한다", async (t) => {
	const h = await setup(t);
	delete h.ports.hostStatus;
	delete h.ports.setTailscale;
	delete h.ports.peerStatus;
	await h.startBot();
	await h.send(h.msg("/설정"));
	await h.text("웹앱 설정 > 연결을 써 주세요");
});
