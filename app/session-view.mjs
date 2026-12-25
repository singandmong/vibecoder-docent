// 세션 목록을 보는 규칙 (ADR 0085). 웹, 텔레그램 봇, 터미널, 서버가 함께 쓴다.
// 웹이 /session-view.mjs 정적 파일로 불러오므로 node: module 을 쓰지 않는다.
//
// 위계: 기기 → 구동환경(코딩 에이전트, 세션의 provider) → 프로젝트(git 저장소 이름, 세션의 repo) → 세션.
// 자동 실행 세션(봇, 워커, 오케스트레이션, 짧은 시험)은 서버가 `auto` 를 붙여 보낸다. 사람 세션에는 `auto` 가 없다.

/** 세션 목록 단계. 이 순서로 골라 들어간다. */
export const LEVELS = ["host", "agent", "project"];
export const LEVEL_LABEL = { host: "기기", agent: "구동환경", project: "프로젝트" };

/** 자동 실행 종류와 화면 이름. 서버와 다른 컴퓨터가 보낸 값은 이 넷만 받는다. */
export const AUTO_LABEL = { bot: "봇", worker: "워커", orchestration: "오케스트레이션", probe: "짧은 시험" };
export const AUTO_KINDS = Object.keys(AUTO_LABEL);

/** 구동환경 순서. 많이 쓰는 코딩 에이전트가 먼저, 나머지는 이름순. */
export const AGENT_ORDER = ["omp", "claude", "codex", "antigravity", "gemini", "pi"];
const AGENT_LABEL = { omp: "OMP", claude: "Claude Code", codex: "Codex", antigravity: "Antigravity", gemini: "Gemini", pi: "pi", opencode: "OpenCode", goose: "Goose", qwen: "Qwen Code", kimi: "Kimi", copilot: "GitHub Copilot", cursor: "Cursor", cline: "Cline", kiro: "Kiro", vibe: "Mistral Vibe", auggie: "Auggie", kilo: "Kilo Code", amp: "Amp", junie: "Junie", devin: "Devin" };
export const agentLabel = (id) => AGENT_LABEL[id] ?? String(id ?? "");

export const LOCAL_HOST_LABEL = "이 컴퓨터";
export const NO_PROJECT_LABEL = "프로젝트 없음";

// 화면 글 묶음(ADR 0095). 함수의 마지막 인자 `ui` 는 `{ lang, t }` 이고, 웹은 지금 언어의 것을 넘긴다. 없으면 ko.
// 값은 `app/i18n/ko.json` 과 같아야 한다(`crates/docent-core/tests/i18n.rs` 가 대조한다).
const KO = {
	"session.local_host": "이 컴퓨터",
	"session.no_project": "프로젝트 없음",
};
export const KO_UI = { lang: "ko", t: (key) => KO[key] };
/** 이름 정렬 로캘: ko `ko`, en `en`, zh-CN `zh`. */
const COLLATION = { ko: "ko", en: "en", "zh-CN": "zh" };

/** 열림을 알 수 없는 세션을 "작업 중"으로 보는 시간. 마지막 출력이 이 안이어야 한다. */
export const WORKING_MS = 2 * 60 * 1000;

export const isAuto = (s) => Boolean(s?.auto);

const time = (value) => {
	const t = Date.parse(value ?? "");
	return Number.isFinite(t) ? t : 0;
};

/**
 * 작업 중인가. 자동 실행은 아니다. 끝났거나(closed) 열려 있지 않다고 알려진(open === false) 세션도 아니다.
 * 에이전트가 세션을 열어 둔 것으로 알려지면(open === true) 조용히 기다리는 중이어도 작업 중이다(ADR 0100).
 * 열림을 알 수 없는 세션(lsof 를 못 쓰는 컴퓨터, 옛 서버)은 마지막 출력이 2분 안이면 작업 중으로 본다.
 */
export function isWorking(s, now = Date.now()) {
	if (!s || isAuto(s) || s.closed === true || s.open === false) return false;
	if (s.open === true) return true;
	return now - time(s.updated) <= WORKING_MS;
}

export const hostKey = (s) => s?.host ?? "";
export const hostLabel = (key, ui = KO_UI) => key || ui.t("session.local_host");
export const agentKey = (s) => s?.provider ?? "";
export const projectKey = (s) => s?.repo ?? "";
export const projectLabel = (key, ui = KO_UI) => key || ui.t("session.no_project");

const KEY = { host: hostKey, agent: agentKey, project: projectKey };
const LABEL = { host: hostLabel, agent: agentLabel, project: projectLabel };

/** 단계 값으로 세션 하나의 열쇠. */
export const levelKey = (level, s) => KEY[level](s);
export const levelValueLabel = (level, key, ui = KO_UI) => LABEL[level](key, ui);

/** 경로를 `~` 로 줄인다. 서버가 붙인 `home`(그 세션을 가진 컴퓨터의 HOME)을 쓴다. Windows 구분자도 `/` 로 본다. */
export function shortPath(s) {
	const cwd = String(s?.cwd ?? "").replaceAll("\\", "/");
	const home = String(s?.home ?? "").replaceAll("\\", "/").replace(/\/+$/, "");
	if (!cwd || !home) return cwd;
	if (cwd === home) return "~";
	return cwd.startsWith(`${home}/`) ? `~${cwd.slice(home.length)}` : cwd;
}

/** 다른 컴퓨터 세션이 하나라도 있는가. 없으면 기기 단계와 기기 표시를 뺀다. */
export const hasOtherHosts = (sessions) => sessions.some((s) => Boolean(s?.host));

function order(level, a, b, ui) {
	const byLabel = () => a.label.localeCompare(b.label, COLLATION[ui.lang] ?? "ko");
	if (level === "host") return Number(Boolean(a.key)) - Number(Boolean(b.key)) || byLabel();
	if (level === "agent") {
		const rank = (key) => { const i = AGENT_ORDER.indexOf(key); return i < 0 ? AGENT_ORDER.length : i; };
		return rank(a.key) - rank(b.key) || byLabel();
	}
	// 프로젝트: 작업 중이 있는 것, 최근 활동 순. "프로젝트 없음"은 맨 뒤.
	return Number(!a.key) - Number(!b.key) || Number(b.working > 0) - Number(a.working > 0) || b.latest - a.latest || byLabel();
}

/** 한 단계의 선택지: 열쇠, 이름, 세션 수, 작업 중 수, 최근 활동 시각(ms). */
export function choicesAt(level, sessions, now = Date.now(), ui = KO_UI) {
	const map = new Map();
	for (const s of sessions) {
		const key = levelKey(level, s);
		const entry = map.get(key) ?? { key, label: levelValueLabel(level, key, ui), count: 0, working: 0, latest: 0 };
		entry.count++;
		if (isWorking(s, now)) entry.working++;
		entry.latest = Math.max(entry.latest, time(s.updated));
		map.set(key, entry);
	}
	return [...map.values()].sort((a, b) => order(level, a, b, ui));
}

/**
 * 드릴다운 한 번 계산. `scope` 는 고른 값({host, agent, project}, 없으면 null), `enabled` 는 켠 단계.
 * 단계마다: 고른 값이 있고 목록에 있으면 거르고 다음 단계로, 목록에서 사라졌으면 그 단계부터 고른 값을 지운다.
 * 고르지 않았고 선택지가 하나뿐이면 저절로 들어간다(skipped). 둘 이상이면 그 단계가 지금 고를 단계다.
 * 다른 컴퓨터 세션이 없으면 기기 단계는 늘 건너뛴다.
 * @returns {{ steps: {level: string, key: string, label: string, skipped: boolean}[], level: string|null, choices: object[], sessions: object[], scope: object }}
 *   level 이 null 이면 모든 단계를 지났고 sessions 가 보여 줄 세션이다.
 */
export function drill(sessions, { scope = {}, enabled = {}, now = Date.now() } = {}, ui = KO_UI) {
	const next = { host: null, agent: null, project: null };
	const steps = [];
	let rest = sessions;
	let cleared = false;
	for (const level of LEVELS) {
		if (enabled[level] === false || (level === "host" && !hasOtherHosts(sessions))) continue;
		const choices = choicesAt(level, rest, now, ui);
		const picked = cleared ? null : scope[level] ?? null;
		const found = picked !== null ? choices.find((c) => c.key === picked) : null;
		if (picked !== null && !found) cleared = true;
		if (found) {
			next[level] = found.key;
			steps.push({ level, key: found.key, label: found.label, skipped: false });
			rest = rest.filter((s) => levelKey(level, s) === found.key);
			continue;
		}
		if (choices.length === 1) {
			steps.push({ level, key: choices[0].key, label: choices[0].label, skipped: true });
			rest = rest.filter((s) => levelKey(level, s) === choices[0].key);
			continue;
		}
		return { steps, level, choices, sessions: rest, scope: next };
	}
	return { steps, level: null, choices: [], sessions: rest, scope: next };
}

/** 세션 정보 한 줄 조각: 기기(다른 컴퓨터가 있을 때만), 구동환경, 프로젝트, 브랜치. 빈 칸은 뺀다. */
export function sessionPlace(s, { showHost = true } = {}, ui = KO_UI) {
	return [showHost ? hostLabel(hostKey(s), ui) : "", agentLabel(agentKey(s)), s?.repo ?? "", s?.branch ?? ""].filter(Boolean);
}

/**
 * 세션 제목을 말머리(세션 코드)와 제목으로 나눈다. Rust `docent_core::session_view::split_title` 과 같은 규칙.
 * 사설 영역 글자(Nerd Font 글리프)와 겹친 공백을 지운 뒤 `CODE: 나머지` 이고 CODE 가 `[A-Z][A-Z0-9-]{1,11}` 이며
 * (원래 제목에 사설 영역 글자가 있었거나 CODE 에 숫자가 있으면) 코드로 뗀다. `API: 정리` 같은 평범한 말은 떼지 않는다.
 */
export function splitTitle(title) {
	const raw = String(title ?? "");
	const clean = raw.replace(/[\uE000-\uF8FF\u{F0000}-\u{10FFFF}]/gu, "").replace(/\s+/g, " ").trim();
	const m = /^([A-Z][A-Z0-9-]{1,11}): (.+)$/.exec(clean);
	if (m && (clean !== raw.replace(/\s+/g, " ").trim() || /\d/.test(m[1]))) return { code: m[1], title: m[2] };
	return { code: null, title: clean };
}
