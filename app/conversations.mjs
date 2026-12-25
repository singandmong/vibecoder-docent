// 대화 목록과 스레드 소속 (ADR 0022·0038·0053). 서버, 웹, 터미널이 같은 규칙을 쓴다.
// 웹이 정적 파일로 불러오므로 node: module 을 쓰지 않는다. 스레드 식별자는 계산하지 않고 서버가 붙인 `thread` 만 본다.

/** 질문 대상 내용의 상한. 서버 입력 상한(8000자) 안쪽이다. */
export const FOCUS_MAX = 7800;
const LABEL_MAX = 200;
const CARDS_MAX = 40;
const THREAD_ID = /^[a-f0-9]{16}$/;

// 화면 글 묶음(ADR 0095). 함수의 마지막 인자 `ui` 는 `{ lang, t }` 이고, 웹은 지금 언어의 것을 넘긴다. 없으면 ko.
// 값은 `app/i18n/ko.json` 과 같아야 한다(`crates/docent-core/tests/i18n.rs` 가 대조한다).
const KO = {
	"conv.all": "세션 전체 대화",
	"conv.focus": "질문 대상",
	"conv.recent": "최근 설명",
	"conv.untitled": "주제 없는 저장 대화",
	"meta.depth.domain": "영역별 설정",
	"meta.depth.profile": "기본값",
	"meta.depth.question": "바로 질문",
	"meta.mode": "도슨트 모드 {difficulty}",
	"meta.mode_source": "도슨트 모드 {difficulty} ({source})",
	"meta.model": "요청 모델: {model}",
	"meta.model.default": "기본 모델",
	"meta.model.default_unknown": "기본 모델 (세션 모델을 알 수 없음)",
	"meta.model.session": "{model} (세션 모델)",
	"meta.took": "{seconds}초 걸림",
	"punct.list_sep": ", ",
	"source.role.assistant": "에이전트가 쓴 메시지",
	"source.role.record": "기록",
	"source.role.system": "시스템 기록",
	"source.role.tool": "도구 실행 결과",
	"source.role.user": "사용자가 보낸 메시지",
	"source.subagent": "서브에이전트 {agent}의 {role}",
	"source.with_time": "{who} ({time})",
};
export const KO_UI = { lang: "ko", t: (key, vars = {}) => KO[key].replace(/\{(\w+)\}/g, (whole, name) => (Object.hasOwn(vars, name) ? String(vars[name]) : whole)) };

/** `{표}[key]` 처럼 읽되 값 자리가 카탈로그 키다. 표에 없는 이름은 0.x 처럼 Object.prototype 멤버가 그대로 나온다. */
const lookupT = (table, key, ui) => (Object.hasOwn(table, String(key)) ? ui.t(table[key]) : table[key]);

/** 글의 첫 의미 있는 줄. 카드와 답의 제목으로 쓴다. */
export function blockTitle(text) {
	const lines = String(text ?? "").split("\n").map((line) => line.replace(/^\s*(?:[#>*+-]+\s*|\d+[.)]\s+)*/, "").replace(/[*_`]/g, "").replace(/^\s*[✅⏳⛔]\s*/u, "").trim()).filter(Boolean);
	const line = lines.find((entry) => entry.length > 8) || lines[0] || "";
	return line.length > 100 ? `${line.slice(0, 100)}…` : line;
}

/** 카드에는 설명의 앞부분만 평문 3문장 이내로 둔다. 전문은 대화에서 본다 (ADR 0018). */
export function summarySentences(text, max = 3) {
	const lines = String(text ?? "").replace(/```[\s\S]*?```/g, "").split("\n")
		.filter((line) => !/^\s*\|/.test(line))
		.map((line) => line.replace(/^\s*(?:[#>*+-]+\s*|\d+[.)]\s+)*/, "").replace(/\[([^\]]*)\]\([^)]*\)/g, "$1").replace(/\*\*|__|`/g, "").trim())
		.filter(Boolean);
	return lines.flatMap((line) => line.split(/(?<=[.!?。])\s+/)).filter(Boolean).slice(0, max).join(" ");
}

/**
 * 카드 한 장에 보이는 제목과 요약. 답이 있으면 답에서 만들고, 없으면 질문 대상 제목만 있다.
 * 서버에 보내는 질문 대상은 사건 원문 그대로이고 이 제목은 화면용이다.
 * @param {{title?: string, headline?: string, explain?: string, details?: string[]}|null|undefined} answer
 * @param {string} label 사건의 질문 대상 제목
 */
export function cardDisplay(answer, label) {
	if (!answer) return { title: label, summary: "" };
	const title = answer.title || blockTitle(answer.headline) || label;
	const conclusion = answer.title ? blockTitle(answer.headline) : "";
	return { title, summary: summarySentences([conclusion, answer.explain || answer.details?.[0]].filter(Boolean).join("\n")) };
}

/** 긴 내용은 앞뒤를 남기고 가운데를 줄인다. 카드의 질문 대상이 이 모양이라 표시를 바꾸면 스레드가 달라진다. */
export function excerpt(text, max = FOCUS_MAX) {
	const value = String(text ?? "");
	if (value.length <= max) return value;
	const half = Math.floor((max - 48) / 2);
	return `${value.slice(0, half)}\n\n[중간 생략 — 전체 내용은 세션 전사에서 확인]\n\n${value.slice(-half)}`;
}

/** 답 하나를 질문 대상으로 삼을 때(설명 방식 메뉴로 다시 설명)의 모양. 서버는 이 내용으로 원래 답이 있던 스레드를 찾는다. */
export function answerFocus(answer, ui = KO_UI) {
	const details = Array.isArray(answer?.details) ? answer.details : [];
	return { label: blockTitle(answer?.headline) || ui.t("conv.recent"), text: excerpt([answer?.headline, answer?.explain, ...details].filter(Boolean).join("\n\n")) };
}

/** 문답이 이 스레드에 속하는지. "" 는 세션 전체 대화. */
export const inThread = (row, thread) => (row?.thread || "") === (thread || "");

/** 한 스레드에 보이는 문답. 순서는 받은 그대로(시간순). */
export const threadRows = (rows, thread) => rows.filter((row) => inThread(row, thread));

/**
 * 세션의 대화 목록. 세션 전체 대화, 사건 카드(받은 순서, 같은 스레드는 처음 카드 하나),
 * 카드가 목록에 없는 저장 스레드(마지막 문답이 최근인 순)다.
 * @param {{thread?: string, ts?: string, focus?: {label?: string, text?: string}}[]} rows 서버 history() 문답(시간순)
 * @param {{thread?: string, focus?: {label: string, text: string}}[]} cards 서버가 질문 대상과 스레드를 붙인 카드
 * @returns {{kind: "all"|"card"|"saved", thread: string, focus: {label: string, text: string}|null, card: object|null, label: string, count: number, lastTs: string|null, answer: object|null}[]} answer 는 그 스레드의 마지막 문답의 답
 */
export function conversationList(rows, cards, ui = KO_UI) {
	const byThread = new Map();
	for (const row of rows) {
		const thread = row.thread || "";
		if (!byThread.has(thread)) byThread.set(thread, []);
		byThread.get(thread).push(row);
	}
	const activity = (thread) => {
		const own = byThread.get(thread) ?? [];
		return { count: own.length, lastTs: own.at(-1)?.ts ?? null, answer: own.at(-1)?.answer ?? null };
	};
	const list = [{ kind: "all", thread: "", focus: null, card: null, label: ui.t("conv.all"), ...activity("") }];
	const seen = new Set([""]);
	for (const card of cards) {
		if (!card?.thread || !card.focus?.text || seen.has(card.thread)) continue;
		seen.add(card.thread);
		list.push({ kind: "card", thread: card.thread, focus: { label: card.focus.label, text: card.focus.text }, card, label: card.focus.label, ...activity(card.thread) });
	}
	const saved = [...byThread.keys()].filter((thread) => !seen.has(thread)).map((thread) => {
		const last = byThread.get(thread).at(-1);
		return {
			kind: "saved", thread,
			focus: last?.focus?.text ? { label: last.focus.label || ui.t("conv.focus"), text: last.focus.text } : null,
			card: null,
			label: last?.focus?.label || ui.t("conv.untitled"),
			...activity(thread),
		};
	});
	saved.sort((a, b) => String(b.lastTs ?? "").localeCompare(String(a.lastTs ?? "")) || a.thread.localeCompare(b.thread));
	return [...list, ...saved];
}

/** 설명 요청에 같이 보내는 카드 목록. 서버가 준 스레드만, 같은 스레드는 한 번, 제목은 200자, 최근 40개. */
export function cardsPayload(cards) {
	const byThread = new Map();
	for (const card of cards) {
		const thread = card?.thread;
		const label = String(card?.label ?? "").trim().slice(0, LABEL_MAX).trim();
		if (typeof thread !== "string" || !THREAD_ID.test(thread) || !label || byThread.has(thread)) continue;
		byThread.set(thread, { thread, label });
	}
	return [...byThread.values()].slice(-CARDS_MAX);
}

/** 분야별 설명 깊이의 분야 이름(서버 depth.mjs 의 DOMAINS 와 같은 키). */
export const DOMAINS = { frontend: "프론트엔드", backend: "백엔드", server: "서버", database: "데이터베이스", design: "디자인", service: "서비스", other: "기타" };

/** 바로 질문: 요청문을 입력창에 채우기만 하고 사람이 보내야 설명을 요청한다. name 은 터미널 명령 이름(한글, 영문). */
export const EXPLAIN_ACTIONS = [
	{ label: "초등학생도 이해할 수 있는 설명", name: ["쉽게", "simple"], prompt: "초등학생도 이해할 수 있게 쉬운 단어와 친숙한 예시로 설명해줘. 사용자를 어린이로 취급하지 말고 정확한 의미와 중요한 조건은 유지해줘.", difficulty: "EASY" },
	{ label: "10초 안에 이해가능하게 설명", name: ["10초", "quick"], prompt: "10초 안에 읽고 핵심을 이해할 수 있도록 중요한 결론과 이유를 2~3개의 짧은 문장으로 설명해줘. 생성 시간을 약속하는 뜻은 아니고, 읽는 분량을 짧게 해줘.", difficulty: "EASY" },
	{ label: "앞뒤 맥락이랑 같이 설명", name: ["맥락", "context"], prompt: "이 내용 앞에 무슨 일이 있었고 왜 지금 이 이야기가 나왔는지, 다음 단계와 어떻게 이어지는지 쉬운 말로 설명해줘. 현재 전사로 확인한 사실과 추측을 구분해줘.", difficulty: "EASY" },
];

/** 설명 방식(ADR 0078): 설명이 나오기 전에 고르는 설정. 값은 `EXPLAIN_ACTIONS` 의 영문 이름(simple, quick, context)이다. 모르는 값이면 undefined. */
export const explainStyle = (id) => EXPLAIN_ACTIONS.find((action) => action.name[1] === id);

/** 답을 읽은 뒤 덧붙여 묻기(ADR 0078). 방금 답을 바탕으로 같은 스레드에서 묻는다. 설명 방식 설정은 붙이지 않는다. */
export const FOLLOWUP_ACTIONS = [
	{ name: "더 쉽게", prompt: "방금 설명이 아직 어려워요. 방금 답을 더 쉬운 단어와 친숙한 비유로 다시 설명해줘. 정확한 의미와 중요한 조건은 유지해줘.", difficulty: "EASY" },
	{ name: "요약하기", prompt: "방금 설명을 핵심 결론과 이유만 2~3개의 짧은 문장으로 요약해줘.", difficulty: "EASY" },
	{ name: "앞뒤 맥락도", prompt: "방금 설명한 내용 앞에 무슨 일이 있었고 왜 이 이야기가 나왔는지, 다음 단계와 어떻게 이어지는지 덧붙여 설명해줘. 현재 전사로 확인한 사실과 추측을 구분해줘.", difficulty: "EASY" },
];

// 미리 설명 요청문(`dialogue.mjs` 의 `EVENT_REQUEST` 값과 같은 글). dialogue.mjs 가 이 파일을 불러서 거꾸로 불러오지 못한다.
const EVENT_REQUESTS = [
	"AI가 나에게 무엇을 물어보는지 쉬운 말로 설명해줘. 선택지가 있다면 뜻과 선택에 따른 차이, 내가 결정할 점을 알려줘.",
	"이 작업 결과가 무엇을 바꿨고 나에게 어떤 의미인지 쉽게 설명해줘. 실제로 끝난 것과 아직 안 된 것을 구분해줘.",
	"AI가 앞으로 무엇을 왜 하려는지, 어떤 순서이고 내가 확인할 점은 무엇인지 쉽게 설명해줘.",
	"AI가 쓴 이 명령이나 연 파일이 무엇이고 왜 그랬는지 쉽게 설명해줘. 무엇이 없어졌거나 드러났을 수 있는지, 내가 확인할 점을 알려줘.",
];
// `FOLLOWUP_ACTIONS` 차례의 행동 id. 0.x 골든이 상수를 통째로 떠서 상수에 칸을 더하지 않는다.
const FOLLOWUP_IDS = ["simpler", "summarize", "background"];
const ACTION_OF = new Map([
	...EVENT_REQUESTS.map((prompt) => [prompt, "explain"]),
	...EXPLAIN_ACTIONS.map((action) => [action.prompt, action.name[1]]),
	...FOLLOWUP_ACTIONS.map((action, i) => [action.prompt, FOLLOWUP_IDS[i]]),
]);

/** 앱이 만든 요청문이면 행동 id(`action.<id>` 카탈로그 키, Rust `dialogue::action_of` 와 같다). 아니면 undefined. */
export const actionOf = (question) => ACTION_OF.get(String(question ?? "").trim());

const SOURCE_ROLE = { user: "source.role.user", assistant: "source.role.assistant", tool: "source.role.tool", system: "source.role.system" };
const SOURCE_TIME = new Intl.DateTimeFormat("ko-KR", { month: "long", day: "numeric", hour: "numeric", minute: "2-digit" });
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** 짧은 시각. ko 는 Intl 그대로 "9월 26일 오전 11:30", en "Sep 26, 11:30 AM", zh-CN "9月26日 上午11:30"(Rust `i18n::short_time` 과 같은 손 표). */
function shortTime(time, lang) {
	if (lang !== "en" && lang !== "zh-CN") return SOURCE_TIME.format(time);
	const hour = time.getHours(), h12 = hour % 12 || 12, minute = String(time.getMinutes()).padStart(2, "0");
	return lang === "en"
		? `${MONTHS[time.getMonth()]} ${time.getDate()}, ${h12}:${minute} ${hour < 12 ? "AM" : "PM"}`
		: `${time.getMonth() + 1}月${time.getDate()}日 ${hour < 12 ? "上午" : "下午"}${h12}:${minute}`;
}

/** 원문 출처를 사람이 읽는 말로. 예: "에이전트가 쓴 메시지 (9월 26일 오전 11:30)". 서브에이전트면 이름을 앞에 붙인다. */
export function sourceLabel(entry, ui = KO_UI) {
	const role = lookupT(SOURCE_ROLE, entry.role, ui) ?? ui.t("source.role.record");
	const who = entry.agent ? ui.t("source.subagent", { agent: entry.agent, role }) : `${role}`;
	const time = entry.timestamp ? new Date(entry.timestamp) : null;
	return time && Number.isFinite(time.getTime()) ? ui.t("source.with_time", { who, time: shortTime(time, ui.lang) }) : who;
}

const DEPTH_SOURCE = { question: "meta.depth.question", domain: "meta.depth.domain", profile: "meta.depth.profile" };

/** 답 아래 메타 줄: 설명 모드(어디서 정했는지), 요청 모델(어디서 왔는지), 걸린 시간 (ADR 0069). */
export function answerMeta(r, ui = KO_UI) {
	const depthSource = lookupT(DEPTH_SOURCE, r?.difficultySource, ui);
	const model = typeof r?.model === "string" ? (r.modelSource === "session" ? ui.t("meta.model.session", { model: r.model }) : r.model) : r?.model === null ? ui.t(r.modelSource === "default" ? "meta.model.default_unknown" : "meta.model.default") : null;
	return [
		r?.difficulty ? (depthSource ? ui.t("meta.mode_source", { difficulty: r.difficulty, source: depthSource }) : ui.t("meta.mode", { difficulty: r.difficulty })) : "",
		model ? ui.t("meta.model", { model }) : "",
		Number.isFinite(r?.ms) ? ui.t("meta.took", { seconds: Math.round(r.ms / 1000) }) : "",
	].filter(Boolean).join(ui.t("punct.list_sep"));
}
