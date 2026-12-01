// 세션 파일을 폴링해 새 줄만 읽고 사건 카드로 바꾼다. SSE 연결 하나당 watcher 하나.
// 바이트 읽기는 session-file.mjs, 줄 해석은 호스트 adapter 의 events 가 맡는다.
import { EVENT_QUESTIONS, jevEnabled, judge } from "./jev.mjs";
import { followFile, readTail } from "./session-file.mjs";

const POLL_MS = 1000;
// 구독할 때 꼬리에서 다시 보여 줄 범위. 도구 결과가 커서 좁으면 사건이 거의 안 잡히므로, 후보가 모자라면 넓혀 가며 다시 읽는다.
const REPLAY_WINDOWS = [512 * 1024, 2 * 1024 * 1024, 8 * 1024 * 1024];
const REPLAY_MAX = 5;
// 한 번에 의미를 물어볼 후보 수 상한. 긴 꼬리에 사건 후보가 많아도 분류 API 호출이 늘지 않게 하고, 한꺼번에 물어 기다리는 시간을 줄인다.
const REPLAY_JUDGE_MAX = 8;
const EVENT_STATE_MAX = 12_000;
const OMITTED = "\n\n[중간 기록 생략]\n\n";
const EVENT_EDGE = Math.floor((EVENT_STATE_MAX - OMITTED.length) / 2);

/** 재생과 새 이벤트에 같은 의미 필터를 적용한다. 원문은 설명의 근거로 보존한다. */
async function filterEvent(ev, warnReduced) {
	if (ev.kind === "question") return { ...ev, sub: "question" };
	if (ev.kind !== "assistant") return null;
	const state = ev.text.length > EVENT_STATE_MAX ? `${ev.text.slice(0, EVENT_EDGE)}${OMITTED}${ev.text.slice(-EVENT_EDGE)}` : ev.text;
	const answer = await judge(state, EVENT_QUESTIONS);
	const probability = answer?.notable?.noul;
	const category = answer?.kind?.choice;
	if (!Number.isFinite(probability) || probability < 0 || probability > 1 || !["question", "result", "plan", "routine"].includes(category)) {
		warnReduced();
		return null;
	}
	if (probability < 0.6 || category === "routine") return null;
	return { ...ev, sub: category, by: "jev", p: probability };
}

/** 사건 카드 후보인가. 원격 판정은 사람이 답해야 하는 질문과 AI 글에만 한다. */
const candidate = (ev) => ev.kind === "question" || ev.kind === "assistant";

/**
 * 파일 꼬리의 최근 사건 카드를 past 표시로 먼저 보낸다 (ADR 0012).
 * 꼬리가 도구 출력뿐이면(긴 세션) 창을 넓혀 가며 다시 찾고, 최신 후보를 한꺼번에 물어 REPLAY_MAX 장까지만 남긴다 (ADR 0083).
 * `size` 는 감시 시작점이다. 그 뒤에 붙은 줄은 다음 폴링에서 새 사건으로 한 번만 보낸다.
 */
async function replayEvents(path, firstTail, size, adapter) {
	let events = adapter.events(firstTail).filter(candidate);
	// 좁은 창이 파일 처음까지 닿았으면 더 넓혀도 같은 내용이라 멈춘다.
	let reachedStart = REPLAY_WINDOWS[0] >= size;
	for (const bytes of REPLAY_WINDOWS.slice(1)) {
		if (events.length >= REPLAY_MAX || reachedStart) break;
		// 넓히다 읽지 못하면 좁은 창에서 찾은 후보를 버리지 않는다.
		const wider = await readTail(path, bytes, size).catch(() => null);
		if (wider === null) break;
		events = adapter.events(wider).filter(candidate);
		reachedStart = bytes >= size;
	}
	return events;
}

/** 재생 후보 중 질문은 모두, AI 글은 최신 8개만 분류해 REPLAY_MAX 장까지 past 표시로 보낸다. */
async function sendReplay(events, send, warnReduced) {
	// 질문은 분류 비용이 없어 더 넓게 본다. AI 글만 8개로 제한하고, 원래 순서로 다시 늘어놓는다.
	const window = events.filter(candidate).slice(-(REPLAY_JUDGE_MAX * 4));
	const order = new Map(window.map((ev, index) => [ev, index]));
	const assistants = window.filter((ev) => ev.kind === "assistant").slice(-REPLAY_JUDGE_MAX);
	const judged = await Promise.all(assistants.map((ev) => filterEvent(ev, warnReduced).catch(() => null)));
	const kept = window.filter((ev) => ev.kind === "question").map((ev) => ({ index: order.get(ev), event: { ...ev, sub: "question" } }));
	judged.forEach((event, i) => { if (event) kept.push({ index: order.get(assistants[i]), event }); });
	kept.sort((a, b) => a.index - b.index);
	const at = new Date().toISOString();
	for (const { event } of kept.slice(-REPLAY_MAX)) send({ ...event, past: true, at });
}

/**
 * 사건 출처 하나를 SSE 로 흘린다. 재생 판정, 의미 필터, hello, warn 은 파일 꼬리와 같은 규칙이다.
 * @param {{start:()=>Promise<{events:object[]}|null>, next:()=>Promise<object[]>}} source
 *   `start()` 는 재생용 최근 사건 후보(없는 출처면 null: 다음 폴링에 다시 시도), `next()` 는 그 뒤 새 사건들.
 * @param {(ev:object)=>void} send
 * @returns {() => void} stop
 */
export function watchSource(source, send) {
	let started = false; // 첫 읽기에서 최근 사건을 재생하고 그 뒤부터 이어 읽는다
	let stopped = false;
	let busy = false;
	let reducedReported = false;
	const warnReduced = () => {
		if (reducedReported || stopped) return;
		reducedReported = true;
		send({
			kind: "warn",
			code: "classifier-unavailable",
			text: "의미 분류를 사용할 수 없어 분류하지 못한 메시지는 건너뛰어요. 명시적인 질문 도구로 보낸 질문은 계속 보이지만, 일반 문장의 질문, 작업 결과, 계획은 빠질 수 있어요.",
			at: new Date().toISOString(),
		});
	};

	const tick = async () => {
		if (stopped || busy) return;
		busy = true;
		if (!jevEnabled) warnReduced();
		try {
			if (!started) {
				const opened = await source.start();
				if (opened === null) return;
				started = true;
				await sendReplay(opened.events, send, warnReduced);
				send({ kind: "hello", text: "이 세션을 지켜보고 있어요", at: new Date().toISOString() });
				return;
			}
			for (const ev of await source.next()) {
				const selected = await filterEvent(ev, warnReduced);
				if (selected) send({ ...selected, at: new Date().toISOString() });
			}
		} catch (e) {
			send({ kind: "warn", text: String(e.message ?? e), at: new Date().toISOString() });
		} finally {
			busy = false;
		}
	};

	const timer = setInterval(tick, POLL_MS);
	tick();
	return () => {
		stopped = true;
		clearInterval(timer);
	};
}

/**
 * @param {string} path 세션 jsonl
 * @param {{events:(chunk:string)=>object[]}} adapter 새로 끝난 줄들 → 사건 카드 후보
 * @param {(ev:object)=>void} send
 * @returns {() => void} stop
 */
export function watchSession(path, adapter, send) {
	const file = followFile(path);
	return watchSource({
		async start() {
			const opened = await file.start(REPLAY_WINDOWS[0]);
			if (opened === null) return null;
			return { events: await replayEvents(path, opened.tail, opened.size, adapter) };
		},
		async next() {
			const complete = await file.next();
			return complete ? adapter.events(complete) : [];
		},
	}, send);
}
