#!/usr/bin/env node
// live 골든 생성기 (계획 §3.1, §3.4, §5.4): 키 없는 차례 끝 카드(turnEnds)와, 세션당 24개 재생 기록과 늦은 구독자(catalog 의 watch).
// 기대값은 app/live.mjs 의 turnEnds, app/catalog.mjs 의 sessionCatalog().watch 실제 0.x 호출 결과다. 가짜 제공자는 감시 시작과 멈춤만 기록한다.
// 순수하지 않아 이 생성기에 넣지 않은 것: watchSource, watchSession (setInterval 1초 폴링, 현재 시각 `at`, 15초 조용함 플러시, 파일 꼬리 재생 창),
// Jev 분류 경로(filterEvent 는 export 가 아니고 전역 fetch 가 필요), 재생 장수(REPLAY_MAX 5, REPLAY_JUDGE_MAX 8).
// CLI: node scripts/golden/live.mjs [--check]
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { sessionCatalog } from "../../app/catalog.mjs";
import { turnEnds } from "../../app/live.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OUT_DIR = join(ROOT, "tests/golden/live");

const plain = (value) => JSON.parse(JSON.stringify(value ?? null));
const batch = (fn) => (input) => plain({ cases: input.cases.map((c) => ({ id: c.id, result: fn(c) })) });

/** 세션 id 가 `fake:` 로 시작하는 가짜 제공자. `bad` 가 들어간 id 는 check 에서 400. */
function fakeProvider(started, stopped, senders) {
	return {
		id: "fake",
		host: null,
		owns: (sessionId) => sessionId.startsWith("fake:"),
		check(sessionId) {
			if (sessionId.includes("bad")) throw Object.assign(new Error("bad id"), { status: 400 });
		},
		list: async () => [],
		watch(sessionId, send) {
			started.push(sessionId);
			senders.set(sessionId, send);
			return () => {
				stopped.push(sessionId);
				senders.delete(sessionId);
			};
		},
	};
}

/** 감시 시나리오를 실제 세션 목록 module 로 돌린다. 구독마다 받은 사건, 열 때의 오류, 감시 시작과 멈춤 순서를 돌려준다. */
export function evalWatchScenario(steps) {
	const started = [], stopped = [], senders = new Map();
	const catalog = sessionCatalog([fakeProvider(started, stopped, senders)]);
	const received = {};
	const stops = new Map();
	const errors = [];
	const subscribe = (step, session, name) => {
		received[name] = [];
		try {
			stops.set(name, catalog.watch(session, (event) => received[name].push(event)));
		} catch (error) {
			errors.push({ step, name, status: error.status ?? null, message: error.message });
		}
	};
	steps.forEach((s, step) => {
		if (s.op === "subscribe") subscribe(step, s.session, s.name);
		else if (s.op === "subscribe-many") for (let i = 0; i < s.count; i++) subscribe(step, s.session, `${s.prefix}${i}`);
		else if (s.op === "unsubscribe") stops.get(s.name)?.();
		else if (s.op === "emit") senders.get(s.session)(s.event);
		else throw new Error(`unknown step ${s.op}`);
	});
	return { received, errors, started, stopped };
}

export const EVALUATORS = {
	"turn-ends": batch((c) => turnEnds(c.events)),
	"watch-history": (input) => plain({ scenarios: input.scenarios.map((s) => ({ id: s.id, result: evalWatchScenario(s.steps) })) }),
};

const sec = (n) => `2026-12-02T00:00:${String(n).padStart(2, "0")}.000Z`;
const ev = (kind, text, extra = {}) => ({ kind, text, ...extra });
const A = (text, extra) => ev("assistant", text, extra);
const U = (text, extra) => ev("user", text, extra);
const Q = (text, extra) => ev("question", text, { options: [], ...extra });

function buildSpecs() {
	const turnCases = [
		["empty", []],
		["users-only", [U("하나"), U("둘")]],
		["questions-only", [Q("어느 쪽?"), Q("다음 질문?", { options: [{ label: "진행", description: "변경을 시작해요" }] })]],
		["assistant-only-pending-sent-at-end", [A("지금 쓰는 답")]],
		["assistant-then-user-sent", [A("답"), U("다음 요청")]],
		["user-then-assistant", [U("요청"), A("답")]],
		["only-last-assistant-of-turn", [U("요청"), A("읽는 중"), A("쓰는 중"), A("끝")]],
		["tests-replay-scenario", [U("첫 요청"), A("읽는 중"), A("첫 차례 끝"), U("둘째 요청"), Q("어느 쪽?"), A("지금 쓰는 답")]],
		["question-before-pending-result-order", [U("요청"), A("답 먼저"), Q("중간 질문?"), U("다음 요청")]],
		["question-after-assistant-no-user-after", [A("답"), Q("질문?")]],
		["questions-between-assistants", [A("하나"), Q("질문 하나?"), A("둘"), Q("질문 둘?"), U("끝")]],
		["consecutive-users-do-not-flush-empty", [U("a"), U("b"), A("답"), U("c"), U("d")]],
		["noncandidate-kinds-ignored", [A("답"), ev("error", "도구 오류"), ev("done", "세션 종료"), ev("record", "기록"), ev("warn", "경고"), ev("hello", "안녕"), U("다음")]],
		["noncandidate-kinds-alone", [ev("error", "x"), ev("done", "y"), ev("record", "z")]],
		["kind-missing-ignored", [{ text: "종류 없음" }, A("답")]],
		["extra-fields-preserved", [A("답", { id: "a1", at: sec(1), ts: sec(2), extra: { n: 1 } }), Q("질문?", { id: "q1", ref: "r", at: sec(3) })]],
		["sub-and-by-and-past-overridden", [A("답", { sub: "plan", by: "jev", p: 0.9, past: true }), Q("질문?", { sub: "result", by: "jev" })]],
		["question-sub-forced", [Q("질문?", { sub: "plan" }), Q("다른 질문?", { sub: undefined })]],
		["question-text-kept-options-kept", [Q("진행할까요?", { options: [{ label: "진행", description: "" }, { label: "중단", description: "그만" }] })]],
		["assistant-same-text-twice-both-turns", [A("같은 글"), U("다음"), A("같은 글")]],
		["assistant-empty-text-still-card", [A("")]],
		["eight-turns-24-events", Array.from({ length: 8 }, (_, i) => [U(`요청 ${i}`, { at: sec(i * 3) }), A(`읽는 중 ${i}`, { at: sec(i * 3 + 1) }), A(`끝 ${i}`, { at: sec(i * 3 + 2) })]).flat()],
		["pending-survives-question-and-error", [U("요청"), A("마지막 답"), ev("error", "오류"), Q("질문?"), ev("done", "끝")]],
	].map(([id, events]) => ({ id, events }));

	const hello = ev("hello", "이 세션을 지켜보고 있어요", { at: sec(0) });
	const warn = ev("warn", "경고예요", { at: sec(1), code: "classifier-unavailable" });
	const numbered = (n, from = 0) => Array.from({ length: n }, (_, i) => A(`사건 ${from + i}`, { sub: "result", at: sec(from + i) }));
	const emit = (session, event) => ({ op: "emit", session, event });
	const emits = (session, events) => events.map((event) => emit(session, event));
	const S1 = "fake:s1", S2 = "fake:s2";

	const scenarios = [
		{ id: "late-subscriber-gets-past-except-hello-and-warn", steps: [
			{ op: "subscribe", session: S1, name: "early" },
			...emits(S1, [hello, A("첫 답", { sub: "result", at: sec(2) }), Q("질문?", { at: sec(3) }), warn, ev("record", "기록", { at: sec(4) })]),
			{ op: "subscribe", session: S1, name: "late" },
			emit(S1, A("그 뒤 새 사건", { sub: "plan", at: sec(5) })),
		] },
		{ id: "history-under-cap-replayed-in-order", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			...emits(S1, numbered(3)),
			{ op: "subscribe", session: S1, name: "b" },
		] },
		{ id: "history-exactly-24-all-replayed", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			...emits(S1, numbered(24)),
			{ op: "subscribe", session: S1, name: "b" },
		] },
		{ id: "history-25-drops-oldest", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			...emits(S1, numbered(25)),
			{ op: "subscribe", session: S1, name: "b" },
		] },
		{ id: "history-30-with-hello-first-hello-dropped", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			emit(S1, hello),
			...emits(S1, numbered(29, 1)),
			{ op: "subscribe", session: S1, name: "b" },
		] },
		{ id: "history-24-with-hello-first-hello-kept-unmarked", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			emit(S1, hello),
			...emits(S1, numbered(23, 1)),
			{ op: "subscribe", session: S1, name: "b" },
		] },
		{ id: "history-warn-in-middle-unmarked", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			...emits(S1, [A("앞", { at: sec(1) }), warn, A("뒤", { at: sec(2) })]),
			{ op: "subscribe", session: S1, name: "b" },
		] },
		{ id: "past-flag-overridden-to-true-for-late", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			...emits(S1, [A("거짓", { past: false, at: sec(1) }), A("참", { past: true, at: sec(2) }), A("없음", { at: sec(3) })]),
			{ op: "subscribe", session: S1, name: "b" },
		] },
		{ id: "late-copy-does-not-mutate-live-or-history", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			emit(S1, A("하나", { at: sec(1) })),
			{ op: "subscribe", session: S1, name: "b" },
			{ op: "subscribe", session: S1, name: "c" },
			emit(S1, A("둘", { at: sec(2) })),
		] },
		{ id: "first-subscriber-gets-no-replay", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			emit(S1, A("첫 사건", { at: sec(1) })),
		] },
		{ id: "sessions-have-independent-history", steps: [
			{ op: "subscribe", session: S1, name: "a1" },
			{ op: "subscribe", session: S2, name: "a2" },
			emit(S1, A("S1 사건", { at: sec(1) })),
			emit(S2, A("S2 사건", { at: sec(2) })),
			{ op: "subscribe", session: S1, name: "b1" },
			{ op: "subscribe", session: S2, name: "b2" },
		] },
		{ id: "unsubscribe-one-keeps-watch-and-history", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			{ op: "subscribe", session: S1, name: "b" },
			emit(S1, A("사건 하나", { at: sec(1) })),
			{ op: "unsubscribe", name: "a" },
			emit(S1, A("사건 둘", { at: sec(2) })),
			{ op: "subscribe", session: S1, name: "c" },
		] },
		{ id: "last-unsubscribe-stops-and-restart-has-empty-history", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			emit(S1, A("사건 하나", { at: sec(1) })),
			{ op: "unsubscribe", name: "a" },
			{ op: "subscribe", session: S1, name: "b" },
			emit(S1, A("사건 둘", { at: sec(2) })),
			{ op: "subscribe", session: S1, name: "c" },
		] },
		{ id: "unsubscribe-twice-stops-once", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			{ op: "unsubscribe", name: "a" },
			{ op: "unsubscribe", name: "a" },
			{ op: "subscribe", session: S1, name: "b" },
		] },
		{ id: "unsubscribed-stops-receiving", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			{ op: "subscribe", session: S1, name: "b" },
			{ op: "unsubscribe", name: "b" },
			emit(S1, A("b 는 못 받아요", { at: sec(1) })),
		] },
		{ id: "subscribers-receive-in-subscription-order-same-event", steps: [
			{ op: "subscribe", session: S1, name: "a" },
			{ op: "subscribe", session: S1, name: "b" },
			{ op: "subscribe", session: S1, name: "c" },
			emit(S1, A("한 번에", { at: sec(1) })),
		] },
		{ id: "unknown-provider-400", steps: [{ op: "subscribe", session: "nope:x", name: "a" }] },
		{ id: "provider-check-400", steps: [{ op: "subscribe", session: "fake:bad-id", name: "a" }] },
		{ id: "rejected-subscribe-does-not-start-watch", steps: [
			{ op: "subscribe", session: "fake:bad-id", name: "a" },
			{ op: "subscribe", session: S1, name: "b" },
		] },
		{ id: "per-session-limit-16", steps: [
			{ op: "subscribe-many", session: S1, prefix: "a", count: 16 },
			{ op: "subscribe", session: S1, name: "over" },
			{ op: "subscribe", session: S2, name: "other-session-ok" },
			{ op: "unsubscribe", name: "a0" },
			{ op: "subscribe", session: S1, name: "after-free" },
		] },
		{ id: "per-session-rejected-late-gets-no-replay", steps: [
			{ op: "subscribe", session: S1, name: "first" },
			emit(S1, A("기록돼요", { at: sec(1) })),
			{ op: "subscribe-many", session: S1, prefix: "f", count: 15 },
			{ op: "subscribe", session: S1, name: "over" },
		] },
		{ id: "total-limit-128", steps: [
			...Array.from({ length: 8 }, (_, i) => ({ op: "subscribe-many", session: `fake:t${i}`, prefix: `t${i}-`, count: 16 })),
			{ op: "subscribe", session: "fake:t8", name: "over" },
			{ op: "unsubscribe", name: "t0-0" },
			{ op: "subscribe", session: "fake:t8", name: "after-free" },
		] },
		{ id: "total-limit-double-unsubscribe-frees-one-slot", steps: [
			...Array.from({ length: 8 }, (_, i) => ({ op: "subscribe-many", session: `fake:t${i}`, prefix: `t${i}-`, count: 16 })),
			{ op: "unsubscribe", name: "t0-0" },
			{ op: "unsubscribe", name: "t0-0" },
			{ op: "subscribe", session: "fake:t8", name: "first-after-free" },
			{ op: "subscribe", session: "fake:t8", name: "second-over" },
		] },
		{ id: "total-limit-existing-session-also-rejected", steps: [
			...Array.from({ length: 8 }, (_, i) => ({ op: "subscribe-many", session: `fake:t${i}`, prefix: `t${i}-`, count: i === 7 ? 15 : 16 })),
			{ op: "subscribe", session: "fake:t7", name: "last-slot" },
			{ op: "subscribe", session: "fake:t7", name: "over-total-not-per-session" },
		] },
	];

	return [
		{ file: "turn-ends.json", name: "live/turn-ends", operation: "turn-ends", input: { cases: turnCases } },
		{ file: "watch-history.json", name: "live/watch-history", operation: "watch-history", input: { scenarios } },
	];
}

export function buildGoldens() {
	return buildSpecs().map(({ file, ...rest }) => {
		const input = plain(rest.input);
		return { file, doc: { ...rest, input, expected: EVALUATORS[rest.operation](input) } };
	});
}

async function syncFiles(outDir, items, check) {
	const want = new Set(items.map((item) => item.file));
	const diffs = [];
	for (const { file, doc } of items) {
		const path = join(outDir, file);
		const text = `${JSON.stringify(doc, null, 2)}\n`;
		if (check) {
			const got = await readFile(path, "utf8").catch(() => null);
			if (got !== text) diffs.push(`${got === null ? "missing" : "changed"}: ${relative(ROOT, path)}`);
		} else {
			await mkdir(dirname(path), { recursive: true });
			await writeFile(path, text, "utf8");
		}
	}
	if (check) for (const name of await readdir(outDir).catch(() => [])) if (name.endsWith(".json") && !want.has(name)) diffs.push(`extra: ${relative(ROOT, join(outDir, name))}`);
	return diffs;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
	const check = process.argv.includes("--check");
	const items = buildGoldens();
	const diffs = await syncFiles(OUT_DIR, items, check);
	if (diffs.length) {
		for (const line of diffs) console.error(line);
		process.exit(1);
	}
	console.log(`live: ${check ? "" : "wrote "}${items.length} golden files${check ? " up to date" : ""}`);
}
