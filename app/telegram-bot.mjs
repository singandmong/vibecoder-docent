// 도슨트 봇 (ADR 0076). 주인의 텔레그램 개인 채팅에서 같은 서버의 설명을 주고받는다.
// 모델은 부르지 않는다. 설명은 ports.open(= asks.open)으로만 만들고, 카드와 스레드는 서버가 준 값만 쓴다.
// 서버에는 전역 unhandledRejection 처리기가 없다. 따로 도는 promise 는 모두 detach() 로 잡아 로그한다.
import { randomUUID, timingSafeEqual } from "node:crypto";
import { readFile, rm } from "node:fs/promises";
import { EXPLAIN_ACTIONS, FOLLOWUP_ACTIONS, explainStyle } from "./conversations.mjs";
import { EVENT_REQUEST } from "./dialogue.mjs";
import { writeJsonAtomic } from "./store.mjs";
import { redactToken } from "./telegram-api.mjs";
import { isNewer } from "./update.mjs";
import { AUTO_LABEL, LEVEL_LABEL, drill, hasOtherHosts, isAuto, isWorking, sessionPlace } from "./session-view.mjs";
import { answerMessages, answerSummary, cardText, sourceText } from "./telegram-format.mjs";

const MESSAGES_MAX = 300;
const FOCUSES_MAX = 50;
const BUTTONS_MAX = 300;
const QUEUE_MAX = 5;
const PAST_MAX = 3;
const MENU_PAGE = 8;
const MENUS_MAX = 10;
const CARD_BUTTONS = 8;
const ALLOWED_UPDATES = ["message", "callback_query", "stopped_message_generation"];

/**
 * 시험용으로 줄일 수 있는 시간 값. 기본값이 운영 값이다.
 * @typedef {object} Timing
 * @property {number} [followMs=60000] 따라가는 세션 다시 보기 간격
 * @property {number} [chunkGapMs=1100] 긴 답을 나눠 보낼 때 조각 사이 간격
 * @property {number} [draftMs=1500] 초안 갱신 최소 간격
 * @property {number[]} [backoffMs=[1000,2000,5000,10000,30000]] 일반 오류 뒤 대기
 * @property {number} [conflictMs=60000] 409(다른 소비자나 웹훅) 뒤 대기
 * @property {number} [retryUnitMs=1000] 429 의 retry_after 한 단위(초)가 몇 ms 인지
 * @property {number} [pollTimeout=50] getUpdates 긴 대기 시간(초)
 * @property {number} [requestTimeoutMs=65000] getUpdates 요청 시간 제한
 */
const TIMING = { followMs: 60_000, chunkGapMs: 1100, draftMs: 1500, backoffMs: [1000, 2000, 5000, 10_000, 30_000], conflictMs: 60_000, retryUnitMs: 1000, pollTimeout: 50, requestTimeoutMs: 65_000, updateFirstMs: 60_000, updateMs: 86_400_000 };

const ALIASES = { 시작: "start", 세션: "session", 카드: "cards", 방식: "style", 중단: "stop", 바로잡기: "steer", 상태: "status", 지금: "status", 도움말: "help", 업데이트: "update", 설정: "settings", 컴퓨터: "settings" };
const COMMANDS = [
	{ command: "start", description: "시작하기" },
	{ command: "session", description: "따라갈 세션 고르기" },
	{ command: "cards", description: "받은 카드 다시 보기" },
	{ command: "style", description: "설명 방식 고르기" },
	{ command: "stop", description: "지금 설명 멈추기" },
	{ command: "steer", description: "지금 설명 바로잡기" },
	{ command: "status", description: "지금 상태 보기" },
	{ command: "settings", description: "설정, 다른 기기에서 열기, 컴퓨터 연결" },
	{ command: "help", description: "쓰는 방법 보기" },
	{ command: "update", description: "새 버전 확인하고 올리기" },
];
const HELP = `도슨트 봇이에요. 글로 물어보면 따라가는 세션을 설명해 드려요.
설명 방식(쉽게, 10초, 맥락)은 /style 로 미리 골라 두면 물어보는 설명에 모두 써요.
답이 어려우면 답 아래 버튼(더 쉽게, 요약하기, 앞뒤 맥락도)으로 이어서 물어요.
카드 알림의 답장이나 버튼으로 그 카드에 대해 이어서 물을 수 있어요.

/session 따라갈 세션 고르기
/cards 받은 카드 다시 보기
/style 설명 방식 고르기
/stop 지금 설명 멈추기
/steer 문장: 지금 설명 바로잡기
/status 지금 상태 보기
/settings 설정: 다른 기기에서 열기, 다른 컴퓨터 연결, 세션, 설명 방식
/help 이 안내
/update 새 버전 확인하고 올리기`;
const BUTTON_KINDS = new Set(["s", "e", "x", "v", "f", "o", "r", "u", "c", "y", "t", "p", "g", "a", "d", "w"]);

const clip = (text, max) => {
	const chars = [...String(text ?? "")];
	return chars.length > max ? `${chars.slice(0, max).join("")}…` : chars.join("");
};
const validMs = (value) => {
	const ms = typeof value === "number" ? value : Date.parse(value);
	return Number.isFinite(ms) ? ms : null;
};
const VERSION = { test: (value) => typeof value === "string" && /^\d+\.\d+\.\d+$/.test(value) };

function emptyState() {
	return { offset: 0, following: null, style: null, lastCardAt: {}, messages: [], focuses: {}, buttons: {}, next: 1, version: undefined, notifiedVersion: null, update: null };
}

/** 설명 방식의 이름. 고르지 않았으면 기본이다. */
const styleName = (style) => explainStyle(style)?.name[0] ?? "기본";

function sameCode(a, b) {
	const x = Buffer.from(String(a));
	const y = Buffer.from(String(b));
	return x.length === y.length && timingSafeEqual(x, y);
}

/**
 * @param {object} options
 * @param {{call: (method: string, params?: object, options?: {signal?: AbortSignal, timeoutMs?: number}) => Promise<any>}} options.api
 * @param {{owner: number|null, profileId: string, token?: string}} options.config token 은 로그에서 지울 값이다. 없으면 DOCENT_TELEGRAM_TOKEN 환경변수를 쓴다.
 * @param {string} options.statePath
 * @param {string} options.pairPath
 * @param {object} options.ports 서버가 채우는 기능 모음(listSessions, subscribe, open, cancel, steer, history, evidence, profile, saveOwner)
 * @param {() => number} [options.now]
 * @param {(line: string) => void} [options.log]
 * @param {Timing} [options.timing]
 */
export function createTelegramBot({ api, config, statePath, pairPath, ports, now = Date.now, log = console.error, timing = {} }) {
	const T = { ...TIMING, ...timing };
	const profileId = config.profileId ?? "default";
	const secret = () => config.token ?? process.env.DOCENT_TELEGRAM_TOKEN ?? "";
	const abort = new AbortController();
	const signal = abort.signal;

	let state = emptyState();
	let owner = Number.isSafeInteger(config.owner) ? config.owner : null;
	let username = null;
	let lastError = null;
	let started = false;
	let stopped = false;
	let startedAt = 0;
	let lastCheckAt = 0;
	let sub = null; // 지금 구독 중인 세션 {sessionId, title, host, provider, repo, branch, alive, stop, ...}
	let active = null; // 진행 중인 사용자 질문
	let queue = [];
	let draftSeq = 0;
	let epoch = 0; // 주인이 바뀔 때마다 올린다. 이전 주인의 작업 출력은 epoch 가 달라 버려진다.
	let saving = Promise.resolve();
	let installing = false; // 메모리 플래그. 설치가 성공하면 서버가 곧 끝나므로 되돌리지 않는다.
	let followLock = Promise.resolve();
	const seen = new Set(); // 이미 알린 thread
	const received = []; // 이번 실행에서 받은 카드
	const menus = new Map(); // 열린 세션 고르기 메뉴(토큰 → 상태). 카드 버튼(state.buttons)과 따로 센다.
	let multiHost = false; // 마지막 세션 목록에 다른 컴퓨터가 있었는가
	const failedAuto = new Set();
	const inflight = new Set();
	const loops = [];

	const logError = (what, error) => {
		try {
			log(`docent: 텔레그램 ${what}: ${redactToken(error?.message ?? error, secret())}`);
		} catch {
			// 로그 실패가 봇을 멈추게 하지 않는다.
		}
	};
	const logLine = (text) => {
		try {
			log(redactToken(text, secret()));
		} catch {
			// 위와 같다.
		}
	};

	/** 따로 도는 promise 는 반드시 여기를 거친다. */
	function detach(promise, what) {
		const p = Promise.resolve(promise).catch((error) => logError(what, error));
		inflight.add(p);
		p.finally(() => inflight.delete(p));
		return p;
	}

	function sleep(ms, { unref = false } = {}) {
		return new Promise((resolve) => {
			if (signal.aborted) return resolve();
			const done = () => {
				clearTimeout(timer);
				signal.removeEventListener("abort", done);
				resolve();
			};
			const timer = setTimeout(done, ms);
			if (unref) timer.unref?.();
			signal.addEventListener("abort", done, { once: true });
		});
	}

	// 상태 파일 -------------------------------------------------------------
	async function loadState() {
		let text;
		try {
			text = await readFile(statePath, "utf8");
		} catch (error) {
			if (error.code !== "ENOENT") logError("상태 파일을 읽지 못해 빈 상태로 시작해요", error);
			return;
		}
		try {
			const raw = JSON.parse(text);
			const base = emptyState();
			if (!raw || typeof raw !== "object" || Array.isArray(raw)) throw new Error("객체가 아니에요");
			state = {
				version: VERSION.test(raw.version) ? raw.version : undefined,
				notifiedVersion: VERSION.test(raw.notifiedVersion) ? raw.notifiedVersion : null,
				update: raw.update && VERSION.test(raw.update.from) && VERSION.test(raw.update.to) && Number.isFinite(raw.update.at) ? { from: raw.update.from, to: raw.update.to, at: raw.update.at } : null,
				offset: Number.isSafeInteger(raw.offset) ? raw.offset : 0,
				following: raw.following && typeof raw.following.sessionId === "string" ? { sessionId: raw.following.sessionId, explicit: raw.following.explicit === true } : null,
				style: explainStyle(raw.style) ? raw.style : null,
				lastCardAt: raw.lastCardAt && typeof raw.lastCardAt === "object" && !Array.isArray(raw.lastCardAt) ? raw.lastCardAt : base.lastCardAt,
				messages: Array.isArray(raw.messages) ? raw.messages.filter((m) => Array.isArray(m) && m[1] && typeof m[1].sessionId === "string") : [],
				focuses: raw.focuses && typeof raw.focuses === "object" && !Array.isArray(raw.focuses) ? raw.focuses : base.focuses,
				buttons: raw.buttons && typeof raw.buttons === "object" && !Array.isArray(raw.buttons) ? raw.buttons : base.buttons,
				next: Number.isSafeInteger(raw.next) && raw.next > 0 ? raw.next : 1,
			};
		} catch (error) {
			state = emptyState();
			logError("상태 파일이 망가져 빈 상태로 시작해요", error);
		}
	}

	function save() {
		saving = saving.then(() => writeJsonAtomic(statePath, state)).catch((error) => logError("상태 파일을 저장하지 못했어요", error));
		return saving;
	}

	function remember(messageId, sessionId, thread) {
		if (!Number.isSafeInteger(messageId)) return;
		state.messages = state.messages.filter(([id]) => id !== messageId);
		state.messages.push([messageId, { sessionId, thread: thread ?? "" }]);
		if (state.messages.length > MESSAGES_MAX) state.messages = state.messages.slice(-MESSAGES_MAX);
	}
	const messageRef = (messageId) => state.messages.find(([id]) => id === messageId)?.[1] ?? null;

	function setFocus(thread, focus) {
		if (!thread || !focus) return;
		delete state.focuses[thread];
		state.focuses[thread] = { label: focus.label, text: focus.text };
		const keys = Object.keys(state.focuses);
		for (const key of keys.slice(0, Math.max(0, keys.length - FOCUSES_MAX))) delete state.focuses[key];
	}

	function addButton(record) {
		const n = state.next++;
		state.buttons[n] = record;
		const keys = Object.keys(state.buttons).sort((a, b) => a - b);
		for (const key of keys.slice(0, Math.max(0, keys.length - BUTTONS_MAX))) delete state.buttons[key];
		return n;
	}

	// 보내기 ----------------------------------------------------------------
	/** 429 면 retry_after 만큼 기다려 같은 호출을 한 번 더 한다. 실패는 로그만 하고 null 을 돌려준다. */
	async function send(method, params) {
		for (let attempt = 0; attempt < 2; attempt++) {
			if (stopped) return null;
			try {
				return await api.call(method, params, { signal });
			} catch (error) {
				if (error?.status === 429 && attempt === 0 && !stopped) {
					await sleep((Number.isFinite(error.retryAfter) ? error.retryAfter : 1) * T.retryUnitMs);
					continue;
				}
				if (!stopped) logError(`${method} 실패`, error);
				return null;
			}
		}
		return null;
	}
	const sendText = (text, extra = {}, chatId = owner) => send("sendMessage", { chat_id: chatId, text, ...extra });
	const keyboard = (rows) => ({ reply_markup: { inline_keyboard: rows } });

	async function sendParts(parts, { replyTo, buttons, sessionId, thread, epoch: bound }) {
		for (let i = 0; i < parts.length; i++) {
			if (i > 0) await sleep(T.chunkGapMs);
			if (stopped || (bound !== undefined && bound !== epoch)) return;
			const params = { chat_id: owner, text: parts[i], parse_mode: "HTML", link_preview_options: { is_disabled: true } };
			if (replyTo) params.reply_parameters = { message_id: replyTo, allow_sending_without_reply: true };
			if (buttons && i === parts.length - 1) params.reply_markup = { inline_keyboard: buttons };
			const sent = await send("sendMessage", params);
			if (sent?.message_id !== undefined && sessionId) remember(sent.message_id, sessionId, thread);
		}
	}

	/** 미리 설명한 답은 새 메시지로 보내지 않고 카드 메시지를 그 자리에서 고친다. 고치지 못해도 로그만 한다. */
	async function editCard(answer, ctx) {
		if (!Number.isSafeInteger(ctx.cardMessageId)) return;
		const lines = answerSummary(answer);
		if (!lines.length) return;
		await send("editMessageText", { chat_id: owner, message_id: ctx.cardMessageId, text: cardText(ctx.card, lines, ctx.session, { showHost: ctx.showHost }), parse_mode: "HTML", reply_markup: ctx.markup });
	}

	async function sendAnswer(answer, ctx) {
		if (ctx.epoch !== epoch) return;
		if (ctx.auto) return editCard(answer, ctx);
		const thread = typeof answer.thread === "string" ? answer.thread : "";
		if (thread && ctx.focus) setFocus(thread, ctx.focus);
		// 답을 읽은 뒤 덧붙여 묻기. 설명 방식은 설명 전에 /style 로 고른다 (ADR 0078).
		const rows = [FOLLOWUP_ACTIONS.map((action, index) => ({ text: action.name, callback_data: `f:${addButton({ kind: "f", sessionId: ctx.sessionId, thread, action: index })}` }))];
		const ref = answer.citations?.find?.((citation) => typeof citation?.id === "string")?.id;
		if (ref) rows.push([{ text: "원문", callback_data: `r:${addButton({ kind: "r", sessionId: ctx.sessionId, thread, ref })}` }]);
		const raw = typeof answer.raw === "string" ? answer.raw : [answer.headline, answer.explain].filter(Boolean).join("\n\n");
		await sendParts(answerMessages(raw), { replyTo: ctx.replyTo, buttons: rows, sessionId: ctx.sessionId, thread, epoch: ctx.epoch });
		await save();
	}

	// 설명 스트림 -----------------------------------------------------------
	/** 작업의 줄을 받아 초안(수동 질문만)과 최종 메시지로 보낸다. 끝나거나 stop() 이면 풀린다. */
	function followJob(job, ctx) {
		return new Promise((resolve) => {
			let text = "";
			let settled = false;
			let chain = Promise.resolve();
			let timer = null;
			let lastDraft = 0;
			let unsubscribe = null;
			const finish = () => {
				if (settled) return;
				settled = true;
				clearTimeout(timer);
				signal.removeEventListener("abort", finish);
				unsubscribe?.();
				resolve();
			};
			const sendDraft = async () => {
				timer = null;
				if (ctx.epoch !== epoch) return;
				lastDraft = Date.now();
				const ok = await send("sendMessageDraft", { chat_id: owner, draft_id: ctx.draftId, text: text.slice(0, 4000), can_stop: true });
				if (ok === null) ctx.draft = false;
			};
			const scheduleDraft = () => {
				if (!ctx.draft || timer || settled) return;
				const wait = Math.max(0, lastDraft + T.draftMs - Date.now());
				timer = setTimeout(() => detach(sendDraft(), "초안"), wait);
			};
			const handle = async (line) => {
				if (ctx.epoch !== epoch) return;
				if (line.type === "answer") await sendAnswer(line.answer, ctx);
				else if (line.type === "error") {
					if (ctx.auto) logError("미리 설명이 실패했어요", line.error);
					else await sendText(`설명하지 못했어요: ${line.error}`);
				}
				else if (line.type === "cancelled") await sendText("멈췄어요.");
			};
			const onLine = (line) => {
				if (settled || !line || typeof line !== "object") return;
				if (line.type === "delta" && typeof line.text === "string") {
					text += line.text;
					scheduleDraft();
				} else if (line.type === "reset") text = "";
				else if (line.type === "queued" || line.type === "stage") scheduleDraft();
				else if (["answer", "error", "cancelled"].includes(line.type)) {
					clearTimeout(timer);
					timer = null;
					chain = chain.then(() => handle(line)).catch((error) => logError("설명 결과를 보내지 못했어요", error)).then(finish);
					return;
				}
			};
			signal.addEventListener("abort", finish, { once: true });
			try {
				unsubscribe = job.subscribe(onLine);
			} catch (error) {
				logError("설명 작업에 붙지 못했어요", error);
				finish();
				return;
			}
			if (settled) unsubscribe?.();
		});
	}

	async function runResult(res, ctx) {
		if (ctx.epoch !== epoch) return; // 주인이 바뀐 뒤 늦게 온 결과는 보내지 않는다
		if (res?.subscribe) await followJob(res, ctx);
		else if (res?.answer) await sendAnswer(res.answer, ctx);
		else if (res?.error) {
			if (res.error.cancelled) await sendText("멈췄어요.");
			else if (ctx.auto) logError("미리 설명이 실패했어요", res.error);
			else await sendText(`설명하지 못했어요: ${res.error.message ?? res.error}`);
		}
	}

	// 질문 ------------------------------------------------------------------
	async function runItem(item) {
		const run = { requestId: randomUUID(), draftId: ++draftSeq, cancelRequested: false, opened: false, epoch };
		active = run;
		const ctx = { sessionId: item.sessionId, focus: item.focus ?? null, replyTo: item.replyTo, draft: true, draftId: run.draftId, auto: false, epoch: run.epoch };
		try {
			let res;
			try {
				res = await ports.open({
					id: item.sessionId,
					profileId,
					question: item.question,
					requestId: run.requestId,
					...(item.focus ? { focus: item.focus } : {}),
					...(item.difficulty ? { difficulty: item.difficulty } : {}),
					...(item.style ? { style: item.style } : {}),
				});
			} catch (error) {
				if (run.epoch === epoch) await sendText(`설명하지 못했어요: ${error?.message ?? error}`);
				return;
			}
			run.opened = true;
			if (run.cancelRequested) await cancelJob(run.requestId);
			await runResult(res, ctx);
		} finally {
			if (active === run) active = null;
		}
	}

	function launch(item) {
		detach(runItem(item), "질문 처리").finally(() => {
			if (!stopped && !active && queue.length) launch(queue.shift());
		});
	}

	/** 진행 중이면 대기 질문으로, 아니면 바로 시작한다. */
	async function ask(item) {
		if (!active) return launch(item);
		if (queue.length >= QUEUE_MAX) return void (await sendText("대기 질문이 많아요. 지금 설명이 끝난 뒤 다시 보내 주세요."));
		queue.push(item);
		await sendText(`대기 질문으로 받았어요 (${queue.length}번째)`);
	}

	async function focusFor(sessionId, thread) {
		if (!thread) return { ok: true, focus: null };
		const known = state.focuses[thread];
		if (known) return { ok: true, focus: known };
		try {
			const rows = await ports.history(sessionId, profileId);
			const row = [...(rows ?? [])].reverse().find((entry) => entry.thread === thread && entry.focus?.text);
			if (row) {
				setFocus(thread, row.focus);
				return { ok: true, focus: state.focuses[thread] };
			}
		} catch (error) {
			logError("기록에서 질문 대상을 찾지 못했어요", error);
		}
		await sendText("오래된 카드라 이어 묻지 못해요. /cards 로 다시 골라 주세요.");
		return { ok: false };
	}

	async function askAbout({ sessionId, thread, question, difficulty, style, replyTo }) {
		const target = await focusFor(sessionId, thread);
		if (!target.ok) return;
		await ask({ sessionId, question, focus: target.focus, difficulty, style, replyTo });
	}

	/** "쉽게 정리하기". 서버가 이 카드를 미리 설명해 둔 답이 있으면 모델을 부르지 않고 그대로 보여 주고, 없으면 쉬운 설명을 묻는다. */
	async function explainEasy(button, replyTo) {
		const { sessionId, thread } = button;
		let stored = null;
		try {
			const rows = await ports.history(sessionId, profileId);
			stored = [...(rows ?? [])].reverse().find((row) => row.thread === thread && row.auto && row.answer?.raw) ?? null;
		} catch (error) {
			logError("기록에서 미리 설명을 찾지 못했어요", error);
		}
		if (stored) return sendAnswer({ ...stored.answer, thread }, { sessionId, focus: state.focuses[thread] ?? null, replyTo, auto: false, epoch });
		return askAbout({ sessionId, thread, question: EVENT_REQUEST[button.sub] ?? EVENT_REQUEST.question, difficulty: "EASY", replyTo });
	}

	/** 고른 설명 방식을 질문에 붙인다. 방식은 설명이 나오기 전에 정해 둔 설정이다 (ADR 0078). */
	function styled() {
		const action = explainStyle(state.style);
		return action ? { style: action.name[1], difficulty: action.difficulty } : {};
	}

	// 카드 알림 -------------------------------------------------------------
	const baselineOf = (s) => validMs(state.lastCardAt[s.sessionId]) ?? s.baselineMs;

	async function notifyCard(s, card, { fresh }) {
		const { thread, focus } = card;
		setFocus(thread, focus);
		const button = (text, kind) => ({ text, callback_data: `${kind}:${addButton({ kind, sessionId: s.sessionId, thread, sub: card.sub })}` });
		const markup = keyboard([[button("쉽게 정리하기", "e"), button("맥락과 함께 보기", "x")], [button("세션 변경하기", "v")]]);
		const session = infoOf(s);
		const showHost = multiHost;
		const sent = await sendText(cardText(card, undefined, session, { showHost }), { parse_mode: "HTML", ...markup });
		if (sent?.message_id !== undefined) remember(sent.message_id, s.sessionId, thread);
		if (fresh) {
			const ts = validMs(card.ts);
			const stamp = new Date(ts ?? now()).toISOString();
			const previous = validMs(state.lastCardAt[s.sessionId]);
			if (previous === null || Date.parse(stamp) > previous) state.lastCardAt[s.sessionId] = stamp;
		}
		await save();
		const ask = card.ask;
		if (fresh && ask?.requestId && ask.question) detach(runAuto(card, ask, sent?.message_id, markup.reply_markup, session, showHost), "미리 설명");
	}

	function register(s, card) {
		received.push({ sessionId: s.sessionId, sub: card.sub, thread: card.thread, focus: card.focus, ts: card.ts, at: card.at, session: infoOf(s) });
		if (received.length > 100) received.shift();
	}

	async function runAuto(card, ask, cardMessageId, markup, session, showHost) {
		const bound = epoch;
		let res;
		try {
			res = await ports.open({ id: session.sessionId, profileId, question: ask.question, focus: card.focus, auto: true, difficulty: ask.difficulty, requestId: ask.requestId });
		} catch (error) {
			logError("미리 설명에 붙지 못했어요", error);
			return;
		}
		await runResult(res, { sessionId: session.sessionId, focus: card.focus, card, cardMessageId, markup, session, showHost, draft: false, auto: true, epoch: bound });
	}

	const enqueue = (s, fn, what) => {
		s.chain = s.chain.then(fn).catch((error) => logError(what, error));
	};

	function onEvent(s, ev) {
		if (!s.alive || stopped || !ev || typeof ev !== "object") return;
		if (!["question", "assistant"].includes(ev.kind) || !ev.sub || typeof ev.thread !== "string" || !ev.thread || typeof ev.focus?.text !== "string" || !ev.focus.text.trim()) return;
		if (seen.has(ev.thread)) return;
		if (ev.past) {
			s.pending.push(ev);
			if (!s.flushing) {
				s.flushing = true;
				queueMicrotask(() => {
					s.flushing = false;
					enqueue(s, () => flushPast(s), "지난 카드 알림");
				});
			}
			return;
		}
		seen.add(ev.thread);
		register(s, ev);
		enqueue(s, () => notifyCard(s, ev, { fresh: true }), "카드 알림");
	}

	async function flushPast(s) {
		const batch = s.pending.splice(0).filter((ev) => !seen.has(ev.thread));
		if (!batch.length || !s.alive) return;
		const baseline = baselineOf(s);
		const fresh = [];
		for (const ev of batch) {
			if (seen.has(ev.thread)) continue;
			seen.add(ev.thread);
			register(s, ev);
			setFocus(ev.thread, ev.focus);
			const ts = validMs(ev.ts);
			if (ts !== null && ts > baseline) fresh.push(ev);
		}
		const shown = fresh.slice(-PAST_MAX);
		for (const ev of shown) {
			if (!s.alive || stopped) return;
			await notifyCard(s, ev, { fresh: true });
		}
		const more = fresh.length - shown.length;
		if (more > 0) await sendText(`그사이 카드가 ${more}개 더 있어요. /cards 로 볼 수 있어요.`);
		await save();
	}

	// 따라가는 세션 ---------------------------------------------------------
	const locked = (fn) => {
		const run = followLock.then(fn, fn);
		followLock = run.catch(() => {});
		return run;
	};

	function release(s) {
		if (!s) return;
		s.alive = false;
		try {
			s.stop?.();
		} catch (error) {
			logError("구독을 끝내지 못했어요", error);
		}
	}

	/** 세션 정보 스냅샷. 카드의 1~3줄을 같은 값으로 그리려고 구독, 카드 기록, 미리 설명에 함께 둔다. */
	function infoOf(value) {
		const { host, provider, repo, branch } = value;
		return { sessionId: value.sessionId ?? value.id, title: value.title || value.id, host, provider, repo, branch };
	}

	/** 세션 목록. 읽지 못하면 null. 다른 컴퓨터가 있는지와 따라가는 세션의 정보를 함께 새로 담는다. */
	async function readSessions() {
		let list;
		try {
			list = await ports.listSessions();
		} catch (error) {
			logError("세션 목록을 읽지 못했어요", error);
			return null;
		}
		if (!Array.isArray(list)) return [];
		multiHost = hasOtherHosts(list);
		const current = sub && list.find((entry) => entry.id === sub.sessionId);
		if (current) Object.assign(sub, infoOf(current));
		return list;
	}

	/** 따라가는 세션의 기기, 구동환경, 프로젝트, 브랜치 줄. 없으면 빈 배열. */
	function placeLine() {
		const parts = sub ? sessionPlace(sub, { showHost: multiHost }) : [];
		return parts.length ? [`세션 정보: ${parts.join(" / ")}`] : [];
	}

	async function attach(info, baselineMs) {
		const s = { ...info, baselineMs, alive: true, stop: null, pending: [], flushing: false, chain: Promise.resolve() };
		s.stop = await ports.subscribe({ sessionId: s.sessionId, profileId, send: (ev) => onEvent(s, ev) });
		if (stopped) {
			release(s);
			return null;
		}
		return s;
	}

	/** 이전 구독을 끝내고 새 세션을 구독한다. 실패하면 이전 세션을 되살리고 거짓을 돌려준다. */
	async function switchTo(session, { explicit, baselineMs }) {
		const previous = sub;
		const keep = previous && state.following ? infoOf(previous) : null;
		release(previous);
		sub = null;
		try {
			sub = await attach(infoOf(session), baselineMs);
		} catch (error) {
			logError("세션을 구독하지 못했어요", error);
			if (keep) {
				try {
					sub = await attach(keep, now());
				} catch (again) {
					logError("이전 세션을 다시 구독하지 못했어요", again);
				}
			}
			return false;
		}
		if (!sub) return false;
		state.following = { sessionId: session.id, explicit: Boolean(explicit) };
		await save();
		return true;
	}

	const unfollowable = "이 세션을 지금 따라갈 수 없어요. 잠시 뒤 다시 골라 주세요.";

	/** 사람이 연 첫 세션(자동 실행 제외)을 따라간다. initial 이면 봇 시작 시각이, 아니면 직전 확인 시각이 지난 카드의 기준이다. */
	async function autoFollow({ initial, announce, list: given }) {
		const list = given ?? (await readSessions());
		if (!list) return null;
		const checkedAt = now();
		const baseline = initial ? startedAt : lastCheckAt;
		const top = list.find((s) => !isAuto(s)) ?? null;
		lastCheckAt = checkedAt;
		if (stopped) return top;
		if (!top) {
			// 직접 골랐던 자동 실행 세션은 자동 모드에서 계속 붙들지 않는다.
			if (sub && list.some((s) => s.id === sub.sessionId && isAuto(s))) {
				release(sub);
				sub = null;
				state.following = null;
				await save();
			}
			return null;
		}
		if (sub?.alive && sub.sessionId === top.id) {
			if (!state.following) {
				state.following = { sessionId: top.id, explicit: false };
				await save();
			}
			return top;
		}
		if (await switchTo(top, { explicit: false, baselineMs: baseline })) {
			failedAuto.delete(top.id);
			if (announce && !initial && owner !== null) await sendText(`${sub.title} 세션으로 옮겨 따라가요`);
		} else if (!failedAuto.has(top.id)) {
			failedAuto.add(top.id);
			if (owner !== null) await sendText(unfollowable);
		}
		return top;
	}

	/** 시작 때와 페어링한 직후. explicit 로 저장된 세션이 있으면 그것을 되살린다. */
	async function resumeFollow() {
		if (owner === null || stopped) return;
		const saved = state.following;
		if (saved?.explicit) {
			const list = (await readSessions()) ?? [];
			const session = list.find((entry) => entry.id === saved.sessionId);
			if (session && (await switchTo(session, { explicit: true, baselineMs: startedAt }))) return;
			state.following = null;
			await sendText("이 세션을 찾지 못했어요. /session 으로 다시 골라 주세요.");
			await autoFollow({ initial: true, announce: false, list });
			return;
		}
		await autoFollow({ initial: true, announce: false });
	}

	async function followLoop() {
		while (!stopped) {
			await sleep(T.followMs, { unref: true });
			if (stopped) break;
			if (owner === null || state.following?.explicit) continue;
			await locked(() => autoFollow({ initial: false, announce: true })).catch((error) => logError("세션 다시 보기 실패", error));
		}
	}

	// 명령 ------------------------------------------------------------------
	function parseCommand(text) {
		const m = typeof text === "string" ? /^\/([^\s@]+)(?:@\S+)?(?:\s+([\s\S]*))?$/.exec(text.trim()) : null;
		if (!m) return null;
		return { name: ALIASES[m[1]] ?? m[1].toLowerCase(), arg: (m[2] ?? "").trim() };
	}

	async function readPair() {
		try {
			const raw = JSON.parse(await readFile(pairPath, "utf8"));
			if (typeof raw?.code === "string" && raw.code && typeof raw.expiresAt === "number") return raw;
		} catch {
			// 없거나 망가진 파일은 코드가 없는 것이다.
		}
		return null;
	}

	/** `/start <코드>`. 맞으면 보낸 사람을 주인으로 저장한다. 틀리면 아무 답도 하지 않는다. */
	async function tryPair(message, code) {
		const pair = await readPair();
		if (!pair || !sameCode(pair.code, code) || !(now() < pair.expiresAt)) return false;
		const id = message.from.id;
		if (!Number.isSafeInteger(id)) return false;
		await ports.saveOwner(id);
		await rm(pairPath, { force: true }).catch((error) => logError("페어링 파일을 지우지 못했어요", error));
		if (owner !== id) {
			// 이전 주인의 작업은 멈추고, 그 출력은 epoch 가 달라 새 주인에게 가지 않는다.
			const old = active;
			epoch++;
			active = null;
			queue = [];
			received.length = 0;
			menus.clear();
			state.messages = [];
			state.buttons = {};
			state.focuses = {};
			state.lastCardAt = state.lastCardAt ?? {};
			if (old) {
				old.cancelRequested = true;
				if (old.opened) await cancelJob(old.requestId);
			}
		}
		owner = id;
		state.following = null;
		const list = (await readSessions()) ?? [];
		const top = list.find((s) => !isAuto(s));
		await sendText(top ? `연결했어요. 지금 ${top.title || top.id} 세션을 따라가요. /session 으로 바꿀 수 있어요.` : "연결했어요. 아직 따라갈 세션이 없어요. 세션이 생기면 자동으로 따라가요. /session 으로 바꿀 수 있어요.", {}, message.chat.id);
		await locked(() => autoFollow({ initial: true, announce: false, list }));
		await save();
		return true;
	}

	// 세션 고르기 (ADR 0085) --------------------------------------------------
	const minutesAgo = (session) => Math.max(0, Math.round((now() - (validMs(session.updated) ?? now())) / 60_000));

	/** 메뉴 상태로 지금 화면(글, 버튼)을 만든다. 그린 선택지 열쇠와 세션 id 는 menu 에 남긴다. */
	function renderMenu(menu, list, note) {
		// 범위(고른 단계) 안의 자동 실행 수. 화면에 그릴 목록은 자동 실행 보기에 따라 거른다.
		const autos = drill(list, { scope: menu.scope, now: now() }).sessions.filter(isAuto).length;
		const visible = menu.showAuto ? list : list.filter((s) => !isAuto(s));
		const view = drill(visible, { scope: menu.scope, now: now() });
		menu.scope = view.scope;
		menu.level = view.level;
		menu.back = view.steps.findLast((step) => !step.skipped)?.level ?? null;
		const entries = view.level ? view.choices : [...view.sessions].sort((a, b) => Number(isAuto(a)) - Number(isAuto(b)));
		const pages = Math.max(1, Math.ceil(entries.length / MENU_PAGE));
		menu.page = Math.min(Math.max(menu.page, 0), pages - 1);
		const shown = entries.slice(menu.page * MENU_PAGE, (menu.page + 1) * MENU_PAGE);
		menu.items = shown.map((entry) => (view.level ? entry.key : entry.id));
		const data = (action, n = 0) => `m:${menu.token}:${action}:${n}`;
		const rows = shown.map((entry, i) => {
			if (view.level) {
				const working = entry.working ? ` ●${entry.working}` : "";
				return [{ text: `${clip(entry.label, 30)} (${entry.count}개${working})`, callback_data: data("c", i) }];
			}
			const info = [isAuto(entry) ? AUTO_LABEL[entry.auto] ?? "자동 실행" : "", `${minutesAgo(entry)}분 전`].filter(Boolean).join(", ");
			return [{ text: `${isWorking(entry, now()) ? "● " : ""}${clip(entry.title || entry.id, 40)} (${info})`, callback_data: data("s", i) }];
		});
		const turn = [];
		if (menu.page > 0) turn.push({ text: "이전", callback_data: data("p", menu.page - 1) });
		if (menu.page < pages - 1) turn.push({ text: "다음", callback_data: data("p", menu.page + 1) });
		if (turn.length) rows.push(turn);
		if (menu.back) rows.push([{ text: "뒤로", callback_data: data("b") }]);
		if (menu.showAuto || view.steps.length === 0 || autos) rows.push([{ text: menu.showAuto ? "자동 실행 숨기기" : `자동 실행 보기 (${autos}개)`, callback_data: data("a") }]);
		rows.push([{ text: "자동으로 따라가기", callback_data: data("f") }]);
		const path = view.steps.map((step) => step.label).join(" / ");
		const lines = [
			...(note ? [note] : []),
			"어떤 세션을 따라갈까요?",
			...(path ? [path] : []),
			...(!entries.length ? [menu.showAuto ? "열려 있는 세션이 없어요." : "사람이 연 세션이 없어요."] : view.level ? [`${LEVEL_LABEL[view.level]}부터 골라 주세요.`] : []),
			...(pages > 1 ? [`${menu.page + 1}/${pages}쪽`] : []),
		];
		return { text: lines.join("\n"), markup: keyboard(rows) };
	}

	async function showSessions() {
		const list = (await readSessions()) ?? [];
		if (!list.length) return void (await sendText("열려 있는 세션이 없어요."));
		// 토큰은 보내기 전에 정해야 버튼에 넣을 수 있다. 저장되는 번호라 재시작 전 메뉴와 겹치지 않는다.
		const menu = { token: state.next++, messageId: null, scope: {}, page: 0, showAuto: false, level: null, back: null, items: [] };
		const { text, markup } = renderMenu(menu, list);
		menus.set(menu.token, menu);
		for (const token of [...menus.keys()].slice(0, Math.max(0, menus.size - MENUS_MAX))) menus.delete(token);
		const sent = await sendText(text, markup);
		menu.messageId = sent?.message_id ?? null;
		await save();
	}

	/** 메뉴 메시지를 제자리에서 고친다. 같은 내용이면 넘기고, 고칠 수 없는 메시지(지움, 너무 오래됨)면 새로 보낸다. */
	async function editMenu(menu, messageId, text, markup = {}) {
		for (let attempt = 0; attempt < 2; attempt++) {
			if (stopped) return;
			try {
				await api.call("editMessageText", { chat_id: owner, message_id: messageId, text, ...markup }, { signal });
				return;
			} catch (error) {
				if (error?.status === 429 && attempt === 0 && !stopped) {
					await sleep((Number.isFinite(error.retryAfter) ? error.retryAfter : 1) * T.retryUnitMs);
					continue;
				}
				if (stopped || /not modified/i.test(error?.message ?? "")) return;
				if (error?.status !== 400) return void logError("editMessageText 실패", error);
				const sent = await sendText(text, markup);
				menu.messageId = sent?.message_id ?? null;
				return;
			}
		}
	}

	/** `m:<토큰>:<동작>:<번호>`. 번호는 그 화면에 그려 둔 항목의 자리다. */
	async function handleMenu(query, data) {
		const match = /^m:(\d+):([abcfps]):(\d+)$/.exec(data);
		const menu = match ? menus.get(Number(match[1])) : null;
		const messageId = query.message?.message_id;
		if (!menu || (menu.messageId !== null && menu.messageId !== messageId)) {
			await send("answerCallbackQuery", { callback_query_id: query.id, text: "오래된 메뉴예요. /세션 으로 다시 열어 주세요." });
			return;
		}
		await send("answerCallbackQuery", { callback_query_id: query.id });
		const action = match[2];
		const n = Number(match[3]);
		if (action === "f") {
			menus.delete(menu.token);
			return editMenu(menu, messageId, await followAutomatically());
		}
		const list = await readSessions();
		if (!list) return void (await sendText("세션 목록을 읽지 못했어요. 잠시 뒤 다시 열어 주세요."));
		let note;
		if (action === "s") {
			if (menu.level !== null || menu.items[n] === undefined) return;
			const session = list.find((entry) => entry.id === menu.items[n]);
			if (session) {
				menus.delete(menu.token);
				const ok = await locked(() => switchTo(session, { explicit: true, baselineMs: now() }));
				return editMenu(menu, messageId, ok ? `${sub.title} 세션을 따라가요.` : unfollowable);
			}
			note = "이 세션을 찾지 못했어요. 다시 골라 주세요.";
		} else if (action === "c") {
			if (menu.level === null || menu.items[n] === undefined) return;
			menu.scope = { ...menu.scope, [menu.level]: menu.items[n] };
			menu.page = 0;
		} else if (action === "b") {
			if (menu.back) menu.scope = { ...menu.scope, [menu.back]: null };
			menu.page = 0;
		} else if (action === "p") menu.page = n;
		else if (action === "a") {
			menu.showAuto = !menu.showAuto;
			menu.page = 0;
		}
		const { text, markup } = renderMenu(menu, list, note);
		await editMenu(menu, messageId, text, markup);
	}

	async function showCards() {
		if (!sub) return void (await sendText("따라가는 세션이 없어요. /session 으로 골라 주세요."));
		const mine = received.filter((card) => card.sessionId === sub.sessionId).slice(-CARD_BUTTONS);
		if (!mine.length) return void (await sendText("아직 받은 카드가 없어요."));
		const rows = mine.reverse().map((card) => [{ text: clip(card.focus.label, 40), callback_data: `c:${addButton({ kind: "c", sessionId: card.sessionId, thread: card.thread, sub: card.sub, session: card.session, ts: card.ts, at: card.at })}` }]);
		await sendText("받은 카드예요. 누르면 다시 보여 드려요.", keyboard(rows));
		await save();
	}

	// 설정 (ADR 0084) --------------------------------------------------------
	/** 이 서버가 설정 화면을 지원하는가. 옛 서버와 묶인 봇이면 웹앱을 안내한다. */
	const canSettings = () => typeof ports.hostStatus === "function" && typeof ports.setTailscale === "function" && typeof ports.peerStatus === "function";
	const needSettings = async () => {
		if (canSettings()) return true;
		await sendText("이 서버 버전에서는 아직 봇에서 설정을 바꿀 수 없어요. 웹앱 설정 > 연결을 써 주세요.");
		return false;
	};
	async function settingsInfo() {
		try { return await ports.hostStatus(); } catch (error) { logError("다른 기기에서 열기 상태를 읽지 못했어요", error); return { tailscale: false, url: null }; }
	}
	async function peerList() {
		try {
			const info = await ports.peerStatus();
			return Array.isArray(info?.peers) ? info.peers : [];
		} catch (error) {
			logError("다른 컴퓨터 목록을 읽지 못했어요", error);
			return [];
		}
	}
	function peerLine(peer) {
		if (!peer.online) return `${peer.name}: 응답 없음${peer.error ? ` (${clip(peer.error, 40)})` : ""}`;
		return `${peer.name}: 연결됨 v${peer.version}${peer.sessions != null ? `, 세션 ${peer.sessions}개` : ""}${peer.source === "env" ? ", 환경변수로 정함" : ""}`;
	}
	/** 설정 첫 화면. 버튼으로 다른 기기에서 열기, 컴퓨터 연결, 세션, 설명 방식을 고른다. */
	async function showSettings(note) {
		if (!(await needSettings())) return;
		await readSessions();
		const info = await settingsInfo(), peers = await peerList();
		const lines = [
			...note ? [note, ""] : [],
			"설정",
			`다른 기기에서 열기: ${info.tailscale ? `켜짐${info.url ? ` (${info.url})` : ""}` : "꺼짐"}`,
			`붙인 컴퓨터: ${peers.length ? `${peers.length}대 ${peers.map((peer) => peer.name).join(", ")}` : "없어요"}`,
			`따라가는 세션: ${sub ? clip(sub.title, 60) : "없어요"}`,
			...placeLine(),
		];
		const rows = [
			[{ text: `다른 기기에서 열기 ${info.tailscale ? "끄기" : "켜기"}`, callback_data: `t:${addButton({ kind: "t" })}` }],
			[{ text: "다른 컴퓨터 연결", callback_data: `p:${addButton({ kind: "p" })}` }, { text: "세션 고르기", callback_data: `v:${addButton({ kind: "v" })}` }],
			[{ text: "설명 방식", callback_data: `w:${addButton({ kind: "w" })}` }],
		];
		await sendText(lines.join("\n"), keyboard(rows));
	}
	/** 붙인 컴퓨터 목록. 컴퓨터마다 해제 버튼, 아래에 Tailscale에서 찾기. */
	async function showPeers(note) {
		if (!(await needSettings())) return;
		const peers = await peerList();
		const lines = [...note ? [note, ""] : [], "다른 컴퓨터 연결", ...(peers.length ? peers.map(peerLine) : ["붙인 컴퓨터가 없어요."])];
		const rows = peers.filter((peer) => peer.source !== "env").map((peer) => [{ text: `${peer.name} 해제`, callback_data: `d:${addButton({ kind: "d", name: peer.name })}` }]);
		rows.push([{ text: "Tailscale에서 찾기", callback_data: `g:${addButton({ kind: "g" })}` }]);
		await sendText(lines.join("\n"), keyboard(rows));
	}
	/** Tailscale에서 도슨트가 켜진 컴퓨터를 찾아 연결 버튼으로 보여 준다. */
	async function showFound() {
		if (!(await needSettings()) || typeof ports.discoverPeers !== "function") return;
		let found = [];
		let failure = null;
		try { found = await ports.discoverPeers(); } catch (error) { failure = error?.message ?? String(error); }
		if (failure) return void (await sendText(`찾지 못했어요: ${failure}\n그 컴퓨터에서 도슨트를 켜고 설정의 '다른 기기에서 열기'를 켜 두세요.`));
		if (!Array.isArray(found) || !found.length) return void (await sendText("도슨트가 켜진 Tailscale 기기를 찾지 못했어요. 그 컴퓨터에서 '다른 기기에서 열기'를 켜 두세요."));
		const lines = ["Tailscale에서 찾은 도슨트", ...found.map((peer) => `${peer.host}: v${peer.version}${peer.connected ? ", 연결됨" : ""}`)];
		const rows = found.filter((peer) => !peer.connected).map((peer) => [{ text: `${peer.host} 연결`, callback_data: `a:${addButton({ kind: "a", name: peer.name, url: peer.url })}` }]);
		await sendText(lines.join("\n"), rows.length ? keyboard(rows) : {});
	}
	async function showStatus() {
		let profile = null;
		try {
			profile = await ports.profile(profileId);
		} catch (error) {
			logError("프로필을 읽지 못했어요", error);
		}
		await readSessions();
		const mode = state.following?.explicit ? "직접 고름" : "자동";
		const lines = [
			sub ? `따라가는 세션: ${sub.title} (${mode})` : "따라가는 세션: 없어요",
			...placeLine(),
			`프로필: ${profile?.name ?? profileId}, 미리 설명 ${profile?.autoExplain ? "켜짐" : "꺼짐"}`,
			`설명 방식: ${styleName(state.style)}`,
			`진행 중 ${active ? 1 : 0}개, 대기 ${queue.length}개`,
		];
		const peers = await peerLines(null);
		await sendText([`버전: v${ports.version}`, ...lines, ...peers].join("\n"));
	}

	/** 설명 방식 고르기. 고른 방식은 이후 모든 질문에 쓰고, 지금 고른 것에 표시를 붙인다. */
	async function showStyles() {
		const choices = [{ id: null, label: "기본" }, ...EXPLAIN_ACTIONS.map((action) => ({ id: action.name[1], label: action.name[0] }))];
		const row = choices.map(({ id, label }) => ({ text: (state.style ?? null) === id ? `✓ ${label}` : label, callback_data: `y:${addButton({ kind: "y", style: id })}` }));
		const lines = ["설명이 나오기 전에 쓸 방식을 골라 주세요.", ...EXPLAIN_ACTIONS.map((action) => `${action.name[0]}: ${action.label}`), "기본: 프로필의 설명 깊이 그대로", `지금: ${styleName(state.style)}`];
		await sendText(lines.join("\n"), keyboard([row]));
		await save();
	}

	async function cancelJob(requestId) {
		try {
			await ports.cancel({ profileId, requestId });
		} catch (error) {
			logError("중단하지 못했어요", error);
		}
	}

	async function stopCurrent() {
		if (!active) return false;
		active.cancelRequested = true;
		if (active.opened) await cancelJob(active.requestId);
		return true;
	}

	async function command(message, cmd) {
		switch (cmd.name) {
			case "session":
				return showSessions();
			case "cards":
				return showCards();
			case "style":
				return showStyles();
			case "stop":
				if (!(await stopCurrent())) await sendText("지금 진행 중인 설명이 없어요.");
				return;
			case "steer": {
				if (!active) return void (await sendText("지금 진행 중인 설명이 없어요."));
				if (!cmd.arg) return void (await sendText("/steer 뒤에 바로잡을 문장을 함께 보내 주세요."));
				try {
					await ports.steer({ profileId, requestId: active.requestId, message: cmd.arg });
					await sendText("바로잡기를 보냈어요.");
				} catch (error) {
					await sendText(`바로잡지 못했어요: ${error?.message ?? error}`);
				}
				return;
			}
			case "update":
				return updateCommand();
			case "status":
				return showStatus();
			case "settings":
				return showSettings();
			default:
				return void (await sendText(HELP));
		}
	}

	// 수신 ------------------------------------------------------------------
	async function handleMessage(message) {
		const from = message?.from;
		if (!from || message.chat?.type !== "private") return;
		const cmd = parseCommand(message.text);
		if (cmd?.name === "start" && cmd.arg) {
			await tryPair(message, cmd.arg);
			return;
		}
		if (owner === null || from.id !== owner) return;
		if (cmd) return command(message, cmd);
		if (typeof message.text !== "string" || !message.text.trim()) return void (await sendText("글로 물어봐 주세요."));
		const question = message.text.trim();
		const replied = message.reply_to_message?.message_id;
		const ref = replied !== undefined ? messageRef(replied) : null;
		if (ref) return askAbout({ sessionId: ref.sessionId, thread: ref.thread, question, ...styled(), replyTo: message.message_id });
		if (!sub) return void (await sendText("따라가는 세션이 없어요. /session 으로 골라 주세요."));
		return ask({ sessionId: sub.sessionId, question, focus: null, ...styled(), replyTo: message.message_id });
	}

	/** 자동 따라가기로 돌아가고 안내할 문구를 돌려준다. */
	async function followAutomatically() {
		state.following = state.following ? { ...state.following, explicit: false } : null;
		await locked(() => autoFollow({ initial: false, announce: false }));
		await save();
		return sub ? `자동으로 따라가요. 지금은 ${sub.title} 세션이에요.` : "자동으로 따라가요. 세션이 생기면 알려 드릴게요.";
	}

	/** 이미 보낸 옛 `s:` 버튼. */
	async function pick(button) {
		if (button.action === "auto") return void (await sendText(await followAutomatically()));
		const list = (await readSessions()) ?? [];
		const session = list.find((entry) => entry.id === button.sessionId);
		if (!session) return void (await sendText("이 세션을 찾지 못했어요. /session 으로 다시 골라 주세요."));
		const ok = await locked(() => switchTo(session, { explicit: true, baselineMs: now() }));
		await sendText(ok ? `${sub.title} 세션을 따라가요.` : unfollowable);
	}

	async function handleCallback(query) {
		const from = query?.from;
		const chat = query?.message?.chat;
		if (owner === null || !from || from.id !== owner || chat?.type !== "private") return;
		const data = String(query.data ?? "");
		if (data.startsWith("m:")) return handleMenu(query, data);
		const match = /^([a-z]):(\d+)$/.exec(data);
		const button = match ? state.buttons[match[2]] : null;
		if (!button || button.kind !== match[1] || !BUTTON_KINDS.has(button.kind)) {
			await send("answerCallbackQuery", { callback_query_id: query.id, text: "오래된 버튼이에요. 다시 물어봐 주세요." });
			return;
		}
		await send("answerCallbackQuery", { callback_query_id: query.id });
		const replyTo = query.message?.message_id;
		switch (button.kind) {
			case "s":
				return pick(button);
			case "e":
				return explainEasy(button, replyTo);
			case "x":
				return askAbout({ sessionId: button.sessionId, thread: button.thread, question: EVENT_REQUEST[button.sub] ?? EVENT_REQUEST.question, difficulty: "EASY", style: "context", replyTo });
			case "v":
				return showSessions();
			case "f": {
				const action = FOLLOWUP_ACTIONS[button.action];
				if (!action) return;
				return askAbout({ sessionId: button.sessionId, thread: button.thread, question: action.prompt, difficulty: action.difficulty, replyTo });
			}
			case "y":
				state.style = explainStyle(button.style) ? button.style : null;
				await save();
				return void (await sendText(`앞으로 설명은 ${styleName(state.style)} 방식으로 해요. 답이 어려우면 답 아래 버튼으로 더 쉽게 물어보세요.`));
			case "w":
				return showStyles();
			case "p":
				return showPeers();
			case "g":
				return showFound();
			case "t": {
				const info = await settingsInfo();
				try { await ports.setTailscale(!info.tailscale); } catch (error) { return void (await sendText(`바꾸지 못했어요: ${error?.message ?? error}`)); }
				return showSettings(`다른 기기에서 열기를 ${info.tailscale ? "껐어요" : "켰어요"}.`);
			}
			case "a": {
				try { await ports.setPeer({ name: button.name, url: button.url }); } catch (error) { return void (await sendText(`연결하지 못했어요: ${error?.message ?? error}`)); }
				return showPeers(`${button.name} 연결했어요.`);
			}
			case "d": {
				try { await ports.setPeer({ name: button.name, url: null }); } catch (error) { return void (await sendText(`해제하지 못했어요: ${error?.message ?? error}`)); }
				return showPeers(`${button.name} 연결을 해제했어요.`);
			}
			case "o": {
				const target = await focusFor(button.sessionId, button.thread);
				if (!target.ok) return;
				return sendParts(sourceText(target.focus.text), { replyTo, sessionId: button.sessionId, thread: button.thread });
			}
			case "r": {
				let result = null;
				try {
					result = await ports.evidence(button.sessionId, button.ref, profileId);
				} catch (error) {
					await sendText(`원문을 열지 못했어요: ${error?.message ?? error}`);
					return;
				}
				const text = result?.selected?.text;
				if (typeof text !== "string" || !text.trim()) return void (await sendText("원문을 찾지 못했어요."));
				return sendParts(sourceText(text), { replyTo });
			}
			case "u":
				return void detach(installFromButton(button), "업데이트 설치");
			case "c": {
				const focus = state.focuses[button.thread];
				if (!focus) return void (await sendText("오래된 카드라 다시 보여 드리지 못해요."));
				// 재시작 전에 만든 버튼에 세션 정보가 없으면 있는 줄만 그린다.
				const target = { ...button.session, sessionId: button.sessionId };
				return notifyCard(target, { sub: button.sub, thread: button.thread, focus, ts: button.ts, at: button.at }, { fresh: false });
			}
			default:
		}
	}

	async function handleStopped(info) {
		if (owner === null || info?.chat?.type !== "private" || info.chat.id !== owner) return;
		if (active && info.draft_id === active.draftId) await stopCurrent();
	}

	async function handleUpdate(update) {
		if (update.callback_query) return handleCallback(update.callback_query);
		if (update.stopped_message_generation) return handleStopped(update.stopped_message_generation);
		if (update.message) return handleMessage(update.message);
	}

	async function pollLoop() {
		let failures = 0;
		while (!stopped) {
			let updates;
			try {
				updates = await api.call("getUpdates", { offset: state.offset, timeout: T.pollTimeout, allowed_updates: ALLOWED_UPDATES }, { signal, timeoutMs: T.requestTimeoutMs });
				failures = 0;
				lastError = null;
			} catch (error) {
				if (stopped) break;
				lastError = redactToken(error?.message ?? "알 수 없는 오류", secret());
				if (error?.status === 401) {
					lastError = "토큰이 올바르지 않아요";
					logLine(`docent: 텔레그램 ${lastError}`);
					return;
				}
				let wait;
				if (error?.status === 429) wait = (Number.isFinite(error.retryAfter) ? error.retryAfter : 1) * T.retryUnitMs;
				else if (error?.status === 409) {
					logLine("docent: 텔레그램 다른 곳에서도 업데이트를 받고 있어요 (409). 60초 뒤 다시 해요");
					wait = T.conflictMs;
				} else wait = T.backoffMs[Math.min(failures, T.backoffMs.length - 1)];
				failures++;
				logError("업데이트를 받지 못했어요", error);
				await sleep(wait);
				continue;
			}
			if (!Array.isArray(updates)) {
				await sleep(T.backoffMs[0]);
				continue;
			}
			for (const update of updates) {
				if (stopped) break;
				try {
					await handleUpdate(update);
				} catch (error) {
					logError("업데이트를 처리하지 못했어요", error);
				}
				if (Number.isSafeInteger(update?.update_id)) state.offset = Math.max(state.offset, update.update_id + 1);
			}
			if (updates.length) save();
		}
	}

	// 업데이트 --------------------------------------------------------------
	/** 설정된 peers 의 버전 줄. 읽기에 실패해도 빈 목록을 돌려준다. */
	async function peerLines(latest) {
		let peers = [];
		try {
			peers = await ports.peerVersions();
		} catch (error) {
			logError("peers 버전을 읽지 못했어요", error);
		}
		if (!Array.isArray(peers)) return [];
		return peers.map(({ name, version }) => {
			if (typeof version !== "string") return `${name}: 버전을 확인하지 못했어요`;
			if (latest && isNewer(latest, version)) return `${name}: v${version}, ${name}에서 docent update 로 올려 주세요`;
			return `${name}: v${version}`;
		});
	}

	async function sendUpdateNotice(info, { prefix } = {}) {
		const lines = [`${prefix ? `${prefix} ` : ""}새 버전 v${info.latest}이 나왔어요. 지금은 v${info.current}이에요.`];
		let extra = {};
		if (info.installable) {
			lines.push("누르면 이 컴퓨터의 도슨트를 올리고 다시 켜요. 진행 중인 설명은 멈춰요.");
			extra = keyboard([[{ text: "설치하고 다시 시작", callback_data: `u:${addButton({ kind: "u", version: info.latest })}` }]]);
		} else lines.push(`여기서는 올릴 수 없어요: ${info.reason}`);
		lines.push(...(await peerLines(info.latest)));
		const sent = await sendText(lines.join("\n"), extra);
		if (sent !== null) state.notifiedVersion = info.latest; // 보냈을 때만 같은 버전을 다시 알리지 않는다
		await save();
		return sent;
	}

	async function checkAndNotify() {
		let info;
		try {
			info = await ports.checkUpdate({ fresh: false });
		} catch (error) {
			logError("업데이트 확인", error);
			return;
		}
		if (!info?.available || state.notifiedVersion === info.latest) return;
		await sendUpdateNotice(info);
	}

	async function updateLoop() {
		await sleep(T.updateFirstMs, { unref: true });
		while (!stopped) {
			if (owner !== null) await checkAndNotify().catch((error) => logError("업데이트 확인", error));
			await sleep(T.updateMs, { unref: true });
		}
	}

	async function updateCommand() {
		let info;
		try {
			info = await ports.checkUpdate({ fresh: true });
		} catch (error) {
			return void (await sendText(`새 버전을 확인하지 못했어요: ${redactToken(error?.message ?? error, secret())}`));
		}
		if (!info.available) return void (await sendText([`최신 버전이에요 (v${info.current}).`, ...(await peerLines(info.current))].join("\n")));
		await sendUpdateNotice(info);
	}

	async function installFromButton(button) {
		if (installing) return void (await sendText("이미 올리는 중이에요."));
		installing = true;
		let handedOff = false;
		try {
			let info;
			try {
				info = await ports.checkUpdate({ fresh: true });
			} catch (error) {
				return void (await sendText(`새 버전을 확인하지 못했어요: ${redactToken(error?.message ?? error, secret())}`));
			}
			if (!info.available) return void (await sendText(`이미 최신 버전이에요 (v${info.current}).`));
			if (info.latest !== button.version) return void (await sendUpdateNotice(info, { prefix: "더 새 버전이 있어요." }));
			if (!info.installable) return void (await sendText(`여기서는 올릴 수 없어요: ${info.reason}`));
			// 표식은 실패를 삼키는 save() 가 아니라 직접 쓴다. 못 쓰면 설치하지 않는다.
			const previous = state.update;
			state.update = { from: ports.version, to: info.latest, at: now() };
			try {
				const written = saving.then(() => writeJsonAtomic(statePath, state));
				saving = written.catch(() => {});
				await written;
			} catch (error) {
				state.update = previous; // 이전 표식(예: 시작 보고를 못 보내 남은 것)을 지우지 않는다
				logError("설치 표식을 저장하지 못했어요", error);
				return void (await sendText("상태를 저장하지 못해 설치하지 않았어요. 맥에서 docent doctor 로 확인해 주세요."));
			}
			await sendText(`v${info.latest} 설치를 시작해요. 다시 켜지면 결과를 알려 드려요. 5분이 지나도 소식이 없으면 맥에서 docent doctor 로 확인해 주세요.`);
			let result;
			try {
				result = await ports.installUpdate({ expect: info.latest });
			} catch (error) {
				state.update = null;
				await save();
				return void (await sendText(`올리지 못했어요: ${redactToken(error?.message ?? error, secret())}`));
			}
			if (result?.updated === false) {
				state.update = null;
				await save();
				if (result.latest !== info.latest) {
					const again = await ports.checkUpdate({ fresh: false }).catch(() => null);
					if (again?.available) return void (await sendUpdateNotice(again, { prefix: "더 새 버전이 있어요." }));
				}
				return void (await sendText(`이미 최신 버전이에요 (v${result.current ?? info.current}).`));
			}
			handedOff = true; // 성공하면 서버가 곧 끝난다. 플래그는 되돌리지 않는다.
		} finally {
			if (!handedOff) installing = false;
		}
	}

	/** 시작할 때 한 번: 버전이 바뀌었는지, 설치가 끝나지 않았는지 알린다. */
	async function reportVersion() {
		const prev = state.version;
		const pending = state.update;
		let text = null;
		if (prev && prev !== ports.version) text = `도슨트 버전이 바뀌었어요: v${prev} → v${ports.version}`;
		else if (pending && pending.from === ports.version) text = `v${pending.to} 설치가 끝나지 않았어요. 지금 버전: v${ports.version}. 맥에서 docent doctor 로 확인해 주세요.`;
		// 알릴 말이 있으면 보내기에 성공했을 때만 기록한다. 실패하면 다음 시작이 다시 알린다.
		if (text && owner !== null && (await sendText(text)) === null) return;
		state.version = ports.version;
		state.update = null;
		await save();
	}

	// 수명 ------------------------------------------------------------------
	async function start() {
		if (started) return;
		started = true;
		startedAt = now();
		lastCheckAt = startedAt;
		await loadState();
		let failures = 0;
		while (!stopped) {
			try {
				const me = await api.call("getMe", {}, { signal });
				username = typeof me?.username === "string" ? me.username : null;
				lastError = null;
				break;
			} catch (error) {
				if (stopped) return;
				if (error?.status === 401) {
					lastError = "토큰이 올바르지 않아요";
					logLine(`docent: 텔레그램 ${lastError}`);
					return;
				}
				lastError = redactToken(error?.message ?? "알 수 없는 오류", secret());
				logError("getMe 실패", error);
				await sleep(T.backoffMs[Math.min(failures++, T.backoffMs.length - 1)]);
			}
		}
		if (stopped) return;
		await api.call("setMyCommands", { commands: COMMANDS }, { signal }).catch((error) => logError("명령 등록 실패", error));
		await reportVersion();
		loops.push(detach(pollLoop(), "수신 루프"));
		loops.push(detach(followLoop(), "세션 따라가기 루프"));
		loops.push(detach(updateLoop(), "업데이트 확인 루프"));
		if (owner !== null) await locked(resumeFollow).catch((error) => logError("세션 따라가기를 시작하지 못했어요", error));
	}

	async function stop() {
		if (stopped) return;
		stopped = true;
		abort.abort();
		release(sub);
		// 어떤 이유로든 정리가 멈추지 않도록 기다림에 상한을 둔다.
		let guard;
		const limit = new Promise((resolve) => { guard = setTimeout(resolve, 3000); });
		await Promise.race([Promise.allSettled([...loops, ...inflight]), limit]);
		clearTimeout(guard);
		await saving;
		if (started) await save();
	}

	return {
		start,
		stop,
		status: () => ({ enabled: true, username, paired: owner !== null, following: Boolean(sub?.alive), lastError }),
	};
}
