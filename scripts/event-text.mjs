// 라이브 이벤트 본문 다듬기. 호스트별 추출기(omp·pi·Claude Code·Codex·Gemini·Antigravity)가 같이 쓴다.
const ERROR_LINE = /error|fail|fatal|exception|rejected|denied|not found|no such|cannot|can't|unable|timed? ?out|command not found|traceback|panic/i;
const FALSE_ALARM = /\b0 (failed|errors?)\b|no errors?\b/i;
const GENERIC = /^(command exited with code \d+|wall time:)/i; // 원인이 아니라 결과 표시. 다른 단서가 없을 때만
const MAX_LINES = 4;

/**
 * 도구 실패 본문에서 실제 문제를 말하는 줄을 앞에 세운다.
 * 테스트 요약("126 passed") 뒤에 진짜 에러(git 거부 등)가 붙는 경우 카드 첫 줄이 엉뚱해지는 것을 막는다.
 * 에러 줄이 없으면 마지막 줄들(대개 원인이 끝에 온다).
 */
export function errorSummary(text, max) {
	const lines = text
		.split("\n")
		.map((l) => l.trimEnd())
		.filter((l) => l.trim());
	let picked = lines.filter((l) => ERROR_LINE.test(l) && !FALSE_ALARM.test(l) && !GENERIC.test(l));
	if (picked.length > MAX_LINES) picked = picked.slice(-MAX_LINES);
	if (!picked.length) picked = lines.filter((l) => !GENERIC.test(l)).slice(-MAX_LINES);
	const rest = lines.filter((l) => !picked.includes(l));
	return [...picked, ...rest].join("\n").slice(0, max);
}

const QUESTION_MAX = 1500;
const OPTION_DESC_MAX = 400;

/**
 * ask/AskUserQuestion 호출의 질문과 선택지를 들여쓴 줄로. 호출 줄 아래 같은 source 안에 붙는다.
 * 이게 빠지면 전사에 "→ ask(...)"만 남아 도슨트가 무엇을 물었는지 모르고 엉뚱한 답을 한다.
 */
export function askQuestionLines(questions) {
	const out = [];
	for (const q of questions ?? []) {
		if (!q || typeof q !== "object") continue;
		const head = typeof q.header === "string" && q.header ? `[${q.header}] ` : "";
		const multi = q.multi === true || q.multiSelect === true ? " (여러 개 선택)" : "";
		out.push(`  질문: ${head}${String(q.question ?? "").slice(0, QUESTION_MAX)}${multi}`);
		const recommended = Number.isSafeInteger(q.recommended) ? q.recommended : -1;
		for (const [index, o] of (q.options ?? []).entries()) {
			if (!o || typeof o !== "object") continue;
			const desc = typeof o.description === "string" && o.description ? `: ${o.description.slice(0, OPTION_DESC_MAX)}` : "";
			out.push(`    - ${String(o.label ?? "")}${desc}${index === recommended ? " (추천)" : ""}`);
		}
	}
	return out;
}

// ───────── omp ask 의 HTML 폼 ─────────
// omp 19 부터 ask 도구는 questions 배열 대신 HTML 폼 하나(`html`)를 받는다. 여기서 질문과 선택지를 다시 뽑는다.
// 화면에 그리는 브라우저가 아니므로 정해진 꼴(fieldset/legend, label 안의 input, select, booldeck/card)만 읽는다.

const ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " " };
const decode = (s) =>
	s.replace(/&(#x[0-9a-f]+|#\d+|[a-z]+);/gi, (m, e) => {
		if (e[0] !== "#") return ENTITIES[e.toLowerCase()] ?? m;
		const code = e[1] === "x" || e[1] === "X" ? Number.parseInt(e.slice(2), 16) : Number(e.slice(1));
		return Number.isInteger(code) && code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : m;
	});
/** 태그를 걷어 낸 한 줄 글. 그림과 코드 블록은 질문 글이 아니라 뺀다. */
const plain = (html) =>
	decode(String(html).replace(/<(script|style|svg|pre|select|textarea)\b[\s\S]*?<\/\1\s*>/gi, " ").replace(/<[^>]*>/g, " "))
		.replace(/\s+/g, " ")
		.trim();
const attrOf = (tag, name) => {
	const m = new RegExp(`\\s${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s>]+))`, "i").exec(tag);
	return m ? decode(m[1] ?? m[2] ?? m[3]) : null;
};
const hasFlag = (tag, name) => new RegExp(`\\s${name}(?=[\\s>=/]|$)`, "i").test(tag);
const HEAD = /<(p|legend|h[1-6])\b[^>]*>([\s\S]*?)<\/\1\s*>/gi;

/** pos 앞에서 가장 가까운 문단·제목 글. 선택지 묶음의 물음으로 쓴다. */
function textBefore(html, pos) {
	let last = null;
	for (const m of html.matchAll(HEAD)) {
		if (m.index + m[0].length > pos) break;
		const t = plain(m[2]);
		if (t) last = t;
	}
	return last;
}

/** 조각 안의 label 들을 질문으로. inFieldset 이면 고르는 입력을 legend 하나의 질문으로 묶는다. */
function questionsIn(html, base, legend) {
	const groups = new Map();
	const out = [];
	for (const m of html.matchAll(/<label\b[^>]*>([\s\S]*?)<\/label\s*>/gi)) {
		const inner = m[1];
		const pos = base + m.index;
		const select = /<select\b([^>]*)>([\s\S]*?)<\/select\s*>/i.exec(inner);
		if (select) {
			const options = [...select[2].matchAll(/<option\b([^>]*)>([\s\S]*?)<\/option\s*>/gi)].map((o) => ({ label: plain(o[2]) || attrOf(o[0], "value") || "", selected: hasFlag(o[1], "selected") }));
			const question = plain(inner) || legend || textBefore(html, m.index) || "";
			out.push({ pos, q: { question, options: options.map(({ label }) => ({ label, description: "" })), multi: hasFlag(select[1], "multiple"), recommended: options.findIndex((o) => o.selected) } });
			continue;
		}
		const input = /<input\b[^>]*>/i.exec(inner)?.[0];
		const type = (input && attrOf(input, "type"))?.toLowerCase() ?? (/<textarea\b/i.test(inner) ? "textarea" : "text");
		const label = plain(inner);
		if (type === "radio" || type === "checkbox") {
			const key = legend !== null ? "" : (attrOf(input, "name") ?? "");
			let group = groups.get(key);
			if (!group) {
				group = { pos, question: legend || textBefore(html, m.index) || attrOf(input, "name") || "", options: [], multi: false, recommended: -1 };
				groups.set(key, group);
			}
			if (type === "checkbox") group.multi = true;
			if (hasFlag(input, "checked") && group.recommended < 0) group.recommended = group.options.length;
			group.options.push({ label, description: "" });
		} else if (label) {
			out.push({ pos, q: { question: label, options: [], multi: false, recommended: -1 } });
		}
	}
	for (const { pos, ...q } of groups.values()) out.push({ pos, q });
	return out;
}

/**
 * omp ask 의 HTML 폼에서 질문들을 뽑는다. 모양은 `{question, options:[{label, description}], multi, recommended}`.
 * 읽을 꼴이 하나도 없으면 폼 글 전체를 선택지 없는 질문 하나로 돌려, 무엇을 물었는지는 남긴다.
 */
function formQuestions(html) {
	if (typeof html !== "string" || !html.trim()) return [];
	const found = [];
	const blank = (m) => " ".repeat(m.length);
	let rest = html.replace(/<booldeck\b([^>]*)>([\s\S]*?)<\/booldeck\s*>/gi, (whole, attrs, body, offset) => {
		const yes = attrOf(attrs, "yes") || "예";
		const no = attrOf(attrs, "no") || "아니오";
		for (const card of body.matchAll(/<card\b[^>]*>([\s\S]*?)<\/card\s*>/gi)) {
			const head = /<(p|h[1-6])\b[^>]*>([\s\S]*?)<\/\1\s*>/i.exec(card[1]);
			const question = plain(head ? head[2] : card[1]);
			if (question) found.push({ pos: offset + card.index, q: { question, options: [{ label: yes, description: "" }, { label: no, description: "" }], multi: false, recommended: -1 } });
		}
		return blank(whole);
	});
	rest = rest.replace(/<fieldset\b[^>]*>([\s\S]*?)<\/fieldset\s*>/gi, (whole, body, offset) => {
		const legend = /<legend\b[^>]*>([\s\S]*?)<\/legend\s*>/i.exec(body);
		found.push(...questionsIn(body, offset, legend ? plain(legend[1]) : textBefore(html, offset) ?? ""));
		return blank(whole);
	});
	found.push(...questionsIn(rest, 0, null));
	found.sort((a, b) => a.pos - b.pos);
	const questions = found.map(({ q }) => ({ ...q, question: q.question.slice(0, QUESTION_MAX) })).filter((q) => q.question || q.options.length);
	if (questions.length) return questions;
	const whole = plain(html).slice(0, QUESTION_MAX);
	return whole ? [{ question: whole, options: [], multi: false, recommended: -1 }] : [];
}

// ───────── 질문 도구 읽기 (호스트 공통) ─────────

/** 호스트별 질문 도구 이름. pi 는 omp 와 같은 어댑터를 쓴다. */
const QUESTION_TOOLS = {
	omp: ["ask"],
	pi: ["ask"],
	claude: ["AskUserQuestion"],
	codex: ["request_user_input", "request_user_input_async"],
	gemini: ["ask_user"],
	antigravity: ["ask_question"],
};
/** 질문 글을 담는 키, 앞이 먼저. Codex 는 title 이 물음이다. */
const TEXT_KEYS = { codex: ["title", "question"], antigravity: ["question", "Question", "text"] };
const DEFAULT_TEXT_KEYS = ["question"];

/** host 의 질문 도구 이름인가. */
export const isQuestionTool = (host, tool) => Object.hasOwn(QUESTION_TOOLS, host) && QUESTION_TOOLS[host].includes(tool);

const optionOf = (o) =>
	typeof o === "string"
		? { label: o, description: "" }
		: o && typeof o === "object" && !Array.isArray(o)
			? { label: String(o.label ?? o.title ?? o.text ?? ""), description: typeof o.description === "string" ? o.description : "" }
			: null;

/** 질문 하나를 `{header, question, options:[{label, description}], multi, recommended}` 로. 질문이 아니면 null. */
function normalizeQuestion(host, q) {
	if (typeof q === "string") q = { question: q };
	if (!q || typeof q !== "object" || Array.isArray(q)) return null;
	const options = [];
	const slot = new Map(); // 원래 선택지 번호 → 읽은 뒤 번호 (추천 번호를 옮긴다)
	for (const [index, raw] of (Array.isArray(q.options) ? q.options : []).entries()) {
		const o = optionOf(raw);
		if (!o || (host === "antigravity" && !o.label)) continue;
		slot.set(index, options.length);
		options.push(o);
	}
	const keys = Object.hasOwn(TEXT_KEYS, host) ? TEXT_KEYS[host] : DEFAULT_TEXT_KEYS;
	let question = keys.map((k) => q[k]).find((v) => typeof v === "string" && v.trim());
	if (question === undefined) question = host === "antigravity" ? (options.length ? "선택해 주세요" : "질문") : "";
	if (!question && !options.length) return null;
	return {
		header: typeof q.header === "string" ? q.header : "",
		question,
		options,
		multi: q.multi === true || q.multiSelect === true || q.is_multi_select === true,
		recommended: Number.isSafeInteger(q.recommended) ? (slot.get(q.recommended) ?? -1) : -1,
	};
}

/** 인자 전체를 한 줄 글로. 문자열은 그대로, 객체는 JSON. 빈 객체와 빈 값은 빈 글. */
function argText(args) {
	if (typeof args === "string") return args.replace(/\s+/g, " ").trim();
	if (args === null || args === undefined) return "";
	if (typeof args === "object" && !Array.isArray(args) && !Object.keys(args).length) return "";
	return JSON.stringify(args) ?? "";
}

/**
 * 질문 도구 호출 하나에서 질문 카드들을 읽는다. 순수 함수.
 * args 는 객체이거나 JSON 문자열이다. 읽는 순서: questions 배열, omp/pi 의 html 폼, 둘 다 아니면 인자 글 전체를 선택지 없는 질문 하나로.
 * `unrecognized` 는 질문 도구 이름인데 정해진 모양을 못 읽었거나(대체 카드 생성 포함) 질문이 비었다는 뜻이다(부른 쪽이 서버 로그에 한 번 경고한다: warnQuestionGap).
 * 질문 도구가 아닌 이름이면 `{questions: [], unrecognized: false}`.
 * @returns {{questions: {header: string, question: string, options: {label: string, description: string}[], multi: boolean, recommended: number}[], unrecognized: boolean}}
 */
export function questionsOf(host, tool, args) {
	if (!isQuestionTool(host, tool)) return { questions: [], unrecognized: false };
	let value = args;
	if (typeof args === "string") {
		try {
			value = JSON.parse(args);
		} catch {
			value = null;
		}
	}
	const obj = value && typeof value === "object" && !Array.isArray(value) ? value : null;
	let questions = [];
	let asked = false; // 읽을 수 있는 모양을 만났다(내용이 비었어도)
	if (obj && Array.isArray(obj.questions)) {
		asked = obj.questions.length === 0;
		questions = obj.questions.map((q) => normalizeQuestion(host, q)).filter(Boolean);
	} else if (obj && (host === "omp" || host === "pi") && typeof obj.html === "string") {
		questions = formQuestions(obj.html).map((q) => normalizeQuestion(host, q)).filter(Boolean);
	}
	let fallback = false;
	if (!questions.length && !asked) {
		fallback = true;
		const whole = argText(obj ?? args).slice(0, QUESTION_MAX);
		if (whole) questions = [{ header: "", question: whole, options: [], multi: false, recommended: -1 }];
	}
	return { questions, unrecognized: fallback || questions.length === 0 };
}

const warnedGaps = new Set();
/** 시험에서 한 번만 경고하는 기억을 비운다. */
export const resetQuestionGapWarnings = () => warnedGaps.clear();

/** 질문 도구인데 모양을 못 읽었거나 질문이 비었으면 서버 로그에 (host, tool) 마다 한 번만 경고한다. 쓰면 true. */
export function warnQuestionGap(host, tool, result, log = console.error) {
	if (!result?.unrecognized) return false;
	const key = `${host}\u0000${tool}`;
	if (warnedGaps.has(key)) return false;
	warnedGaps.add(key);
	log(`docent: ${host} 의 질문 도구 ${tool} 호출에서 정해진 모양의 질문을 읽지 못했어요. 도구 모양이 바뀌었을 수 있어요.`);
	return true;
}

/** questionsOf 의 질문들만, 모양을 못 읽었거나 비었으면 경고 한 번. 어댑터가 부르는 길. */
export function readQuestions(host, tool, args) {
	const result = questionsOf(host, tool, args);
	warnQuestionGap(host, tool, result);
	return result.questions;
}

/** 읽은 질문 하나 → 사건 카드. 어댑터가 `extra`(ts 등)를 뒤에 붙인다. */
export const questionEvent = (q, extra = {}) => ({ kind: "question", text: q.question, options: q.options.map((o) => ({ label: o.label, description: o.description ?? "" })), ...extra });
