// 세션이 사람 세션인지 자동 실행(봇, 워커, 오케스트레이션, 짧은 시험)인지 경로와 크기만으로 판정한다 (ADR 0085).
// 파일을 읽거나 git 을 조회하지 않는 순수 함수라 목록을 자르기 전에 부를 수 있다. 서버만 쓴다.
import { AUTO_KINDS } from "./session-view.mjs";

/** 짧은 시험으로 보는 크기(미만)와 조용한 시간(초과). Codex 는 세션 머리(지시문, 도구 정의)만 170KB 안팎이라 따로 둔다. */
export const PROBE_MAX_BYTES = { default: 32 * 1024, codex: 256 * 1024 };
export const PROBE_IDLE_MS = 10 * 60 * 1000;

// 위에서부터 먼저 맞는 것. probe 는 경로가 맞아도 크기와 조용한 시간 조건을 모두 채워야 한다.
const DEFAULT_RULES = [
	...["~/.orca/bots/**", "~/orca/workspaces/**", "~/Library/Application Support/orca/bots/**", "~/.hermes/**", "~/.grokbot/**"].map((path) => ({ path, auto: "bot" })),
	{ path: "/var/folders/**", auto: "worker" },
	...["/tmp/**", "~/tmp/**", "~", "~/Documents/CODEX/*/**", "~/Library/Application Support/Claude/scratch-workspaces/**"].map((path) => ({ path, auto: "probe" })),
];

const validRule = (rule) => Boolean(rule)
	&& typeof rule.path === "string" && /^(~($|[\\/])|[\\/]|\*\*|[A-Za-z]:[\\/])/.test(rule.path)
	&& (rule.auto === null || AUTO_KINDS.includes(rule.auto));

/** config.json 의 `sessionRules` 에서 쓸 수 있는 항목만 남긴다. 버린 것이 있으면 로그 한 줄. */
export function cleanSessionRules(value, { log = console.error } = {}) {
	if (value === undefined || value === null) return [];
	if (!Array.isArray(value)) {
		log("docent: config.json 의 sessionRules 는 배열이어야 해요. 무시하고 계속해요.");
		return [];
	}
	const rules = value.filter(validRule);
	if (rules.length < value.length) log(`docent: config.json 의 sessionRules 중 형식이 틀린 ${value.length - rules.length}개를 버렸어요. 항목은 { "path": "~/폴더/**", "auto": "bot" 또는 null } 모양이에요.`);
	return rules;
}

/** 비교용 경로 조각: `~` 는 HOME, 구분자는 `/`, 끝 `/` 없음, macOS 의 /private/var 와 /private/tmp 는 /var, /tmp 와 같다. */
function segments(path, home, fold) {
	let text = String(path).replaceAll("\\", "/");
	if (text === "~" || text.startsWith("~/")) text = `${String(home ?? "").replaceAll("\\", "/")}${text.slice(1)}`;
	text = text.replace(/\/{2,}/g, "/").replace(/(.)\/+$/, "$1").replace(/^\/private(?=\/(var|tmp)(\/|$))/i, "");
	return (fold ? text.toLowerCase() : text).split("/");
}

/** 조각 단위 비교. `*` 는 조각 하나, `**` 는 조각 0개 이상. */
function matches(pattern, parts, i = 0, j = 0) {
	if (i === pattern.length) return j === parts.length;
	if (pattern[i] === "**") return matches(pattern, parts, i + 1, j) || (j < parts.length && matches(pattern, parts, i, j + 1));
	return j < parts.length && (pattern[i] === "*" || pattern[i] === parts[j]) && matches(pattern, parts, i + 1, j + 1);
}

/**
 * 자동 실행 종류. 사람 세션이면 null.
 * 제공자가 이미 붙인 `auto` 가 먼저, 그다음 Herdr 창에 열린 세션은 사람, 그다음 사용자 규칙(`auto: null` 은 사람), 마지막이 기본 규칙이다.
 * @param {{ cwd?: string, bytes?: number, updated?: string, herdr?: object, auto?: string, provider?: string }} session
 * @param {{ home: string, rules?: { path: string, auto: string|null }[], now?: number, platform?: string }} options `rules` 는 `cleanSessionRules` 결과
 * @returns {"bot"|"worker"|"orchestration"|"probe"|null}
 */
export function autoKindOf(session, { home, rules = [], now = Date.now(), platform = process.platform }) {
	if (AUTO_KINDS.includes(session.auto)) return session.auto;
	if (session.herdr || !session.cwd) return null;
	const fold = platform === "darwin" || platform === "win32";
	const parts = segments(session.cwd, home, fold);
	const hit = (rule) => matches(segments(rule.path, home, fold), parts);
	// 사용자 규칙의 probe 도 기본 규칙과 같은 크기·조용함 조건을 거친다. auto: null 은 바로 사람 세션이다.
	const own = rules.find(hit);
	const kind = own ? own.auto : DEFAULT_RULES.find(hit)?.auto ?? null;
	if (kind !== "probe") return kind;
	const idle = now - Date.parse(session.updated ?? "");
	return session.bytes < (PROBE_MAX_BYTES[session.provider] ?? PROBE_MAX_BYTES.default) && idle > PROBE_IDLE_MS ? "probe" : null;
}
