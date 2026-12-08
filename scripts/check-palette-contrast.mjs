#!/usr/bin/env node
// 팔레트 대비 검사(ADR 0106, 0107): app/index.html 의 색 토큰(:root, html[data-palette])을 읽어 색 테마 8종 x 라이트와 다크 16조합의 대비를 WCAG 식으로 계산한다.
// 브라우저 없이 돈다. light-dark(), color-mix(in srgb), var(), linear-gradient(), rgb(r g b / 알파), 16진 색만 푼다.
// 그라데이션 바탕(--glass-bg)이 있는 팔레트(sunset)는 면 토큰이 반투명이라, 바탕의 양 끝, 중간 정지점과 그 사이 중간색 표본 위에 사이드바 면, 그 위에 카드 면 순으로 합성해서 전 구간을 잰다.
// 글자는 4.5 이상(칩 안 글자와 오류 칩 글자는 7 이상), 아이콘과 점은 3 이상, 칩 면과 둘러싼 면의 색 차이(deltaE)는 5.5 이상, 글래스의 1px 선은 면과 4 이상 떨어져야 하고, 하나라도 모자라면 1로 끝난다.
// 실행: npm run check:palette
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const html = readFileSync(join(root, "app/index.html"), "utf8").split("</style>")[0];
// light-dark() 를 모르는 브라우저용 16진 폴백 블록은 건너뛰고 본 토큰 블록부터 읽는다.
const css = html.slice(html.indexOf("@supports (color:light-dark("));
const PALETTES = ["warm", "sunset", "duo-violet", "duo-teal", "catppuccin", "neon", "tokyo", "rose-pine"];

const blocks = { root: [] };
for (const p of PALETTES) blocks[p] = [];
for (const m of css.matchAll(/(?:^|\n)\s*(:root|html\[data-palette="([\w-]+)"\])\s*\{([^}]*)\}/g)) (m[2] ? blocks[m[2]] : blocks.root).push(m[3]);

const split = (text, sep) => {
	const out = []; let depth = 0, start = 0;
	for (let i = 0; i < text.length; i++) {
		if (text[i] === "(") depth++;
		else if (text[i] === ")") depth--;
		else if (text[i] === sep && depth === 0) { out.push(text.slice(start, i).trim()); start = i + 1; }
	}
	out.push(text.slice(start).trim());
	return out.filter(Boolean);
};
const declarations = (palette) => {
	const env = {};
	for (const body of [...blocks.root, ...(palette === "warm" ? [] : blocks[palette])]) for (const d of split(body, ";")) { const i = d.indexOf(":"); if (d.startsWith("--") && i > 0) env[d.slice(0, i).trim()] = d.slice(i + 1).trim(); }
	return env;
};

function resolve(expr, env, dark) {
	expr = expr.trim();
	let m;
	if ((m = expr.match(/^var\((--[\w-]+)\)$/))) return resolve(env[m[1]], env, dark);
	if ((m = expr.match(/^light-dark\((.*)\)$/s))) { const [light, night] = split(m[1], ","); return resolve(dark ? night : light, env, dark); }
	if ((m = expr.match(/^color-mix\(in srgb,(.*)\)$/s))) {
		const parts = split(m[1], ",").map((p) => { const q = p.match(/^(.*?)\s+([\d.]+)%$/); return q ? { c: resolve(q[1], env, dark), w: Number(q[2]) / 100 } : { c: resolve(p, env, dark), w: null }; });
		const [a, b] = parts, wa = a.w ?? 1 - b.w, wb = b.w ?? 1 - a.w, alpha = a.c.a * wa + b.c.a * wb;
		const mix = (k) => (alpha === 0 ? 0 : (a.c[k] * a.c.a * wa + b.c[k] * b.c.a * wb) / alpha);
		return { r: mix("r"), g: mix("g"), b: mix("b"), a: alpha };
	}
	if ((m = expr.match(/^rgb\(\s*(\d+)\s+(\d+)\s+(\d+)\s*(?:\/\s*([\d.]+))?\s*\)$/))) return { r: Number(m[1]), g: Number(m[2]), b: Number(m[3]), a: m[4] === undefined ? 1 : Number(m[4]) };
	if (expr === "transparent") return { r: 0, g: 0, b: 0, a: 0 };
	if ((m = expr.match(/^#([0-9a-f]{3}|[0-9a-f]{6})$/i))) {
		const h = m[1].length === 3 ? [...m[1]].map((c) => c + c).join("") : m[1];
		return { r: parseInt(h.slice(0, 2), 16), g: parseInt(h.slice(2, 4), 16), b: parseInt(h.slice(4), 16), a: 1 };
	}
	throw new Error(`풀 수 없는 색: ${expr}`);
}
const mid = (a, b) => ({ r: (a.r + b.r) / 2, g: (a.g + b.g) / 2, b: (a.b + b.b) / 2, a: 1 });
/** 면 하나의 색 표본들. 단색은 하나, 그라데이션은 정지점과 정지점 사이 중간색. */
function faces(expr, env, dark) {
	expr = expr.trim();
	let m;
	if ((m = expr.match(/^var\((--[\w-]+)\)$/))) return faces(env[m[1]], env, dark);
	if ((m = expr.match(/^linear-gradient\((.*)\)$/s))) {
		const args = split(m[1], ",");
		if (/^(\d+deg|to )/.test(args[0])) args.shift();
		const stops = args.map((a) => resolve(a.replace(/\s+[\d.]+%$/, ""), env, dark));
		return stops.flatMap((c, i) => (i ? [mid(stops[i - 1], c), c] : [c]));
	}
	return [resolve(expr, env, dark)];
}
const over = (fg, bg) => ({ r: fg.r * fg.a + bg.r * (1 - fg.a), g: fg.g * fg.a + bg.g * (1 - fg.a), b: fg.b * fg.a + bg.b * (1 - fg.a), a: 1 });
const lum = (c) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b); };
const ratio = (a, b) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
const lab = (c) => { const f = (v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }, r = f(c.r), g = f(c.g), b = f(c.b); const x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047, y = 0.2126 * r + 0.7152 * g + 0.0722 * b, z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883; const t = (v) => (v > 0.008856 ? Math.cbrt(v) : 7.787 * v + 16 / 116); return { L: 116 * t(y) - 16, A: 500 * (t(x) - t(y)), B: 200 * (t(y) - t(z)) }; };
const deltaE = (a, b) => { const p = lab(a), q = lab(b); return Math.hypot(p.L - q.L, p.A - q.A, p.B - q.B); };
const hue = (c) => { const r = c.r / 255, g = c.g / 255, b = c.b / 255, max = Math.max(r, g, b), d = max - Math.min(r, g, b); if (!d) return 0; const h = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4; return (h * 60 + 360) % 360; };

const failures = [], rows = [];
for (const palette of PALETTES) for (const mode of ["light", "dark"]) {
	const env = declarations(palette), dark = mode === "dark", label = `${palette}/${mode}`;
	const one = (token) => resolve(`var(--${token})`, env, dark);
	// 그라데이션 바탕이 있으면 면 토큰은 반투명이다: surface 와 pane-work(사이드바, 작업 내용, 대화 칸)는 바탕 표본 위에, 나머지 카드와 부품 면은 그 칸 위에 얹는다.
	const rawFace = (token) => faces(`var(--${token})`, env, dark), back = env["--glass-bg"] ? faces("var(--glass-bg)", env, dark) : null;
	const panes = back ? rawFace("surface").flatMap((c) => back.map((b) => over(c, b))) : null;
	const face = (token) => (!back ? rawFace(token) : ["surface", "pane-work"].includes(token) ? rawFace(token).flatMap((c) => back.map((b) => over(c, b))) : rawFace(token).flatMap((c) => panes.map((p) => over(c, p))));
	let worst = Infinity, chipInk = Infinity, chipSep = Infinity;
	/** 글자(fg) 하나가 면(bgs 의 모든 표본) 위에서 need 이상인가. 반환은 가장 나쁜 값. */
	const text = (name, fg, bgs, need) => {
		let min = Infinity;
		for (const bg of bgs) min = Math.min(min, ratio(over(fg, bg), bg));
		worst = Math.min(worst, min / need);
		if (min < need) failures.push(`${label} ${name}: ${min.toFixed(2)} (필요 ${need})`);
		return min;
	};
	const flat = ["bg", "panel", "surface", "pane-work", "work-bed", "bubble-face", "card-in", "btn-face", "btn-in", "hover", "soft", "pop-face", "sel-face", "hover-face", "err-face"];
	for (const token of flat) { text(`ink on ${token}`, one("ink"), face(token), 4.5); text(`ink-soft on ${token}`, one("ink-soft"), face(token), 4.5); }
	for (const token of ["bg", "panel", "surface", "pane-work", "work-bed", "card-in", "pop-face", "bubble-face", "hover-face"]) text(`mute on ${token}`, one("mute"), face(token), 4.5);
	for (const token of ["panel", "surface", "bg", "hover", "soft", "pop-face", "pane-work"]) { text(`accent-ink on ${token}`, one("accent-ink"), face(token), 4.5); text(`activity on ${token}`, one("activity"), face(token), 4.5); }
	for (const token of ["panel", "surface"]) { text(`done on ${token}`, one("done"), face(token), 4.5); text(`run on ${token}`, one("run"), face(token), 4.5); }
	text("accent-ink-bubble on bubble-face", one("accent-ink-bubble"), face("bubble-face"), 4.5);
	text("ink-soft(.q 안 --mute) on soft", one("ink-soft"), face("soft"), 4.5);
	text("on-accent on accent", one("on-accent"), face("accent"), 4.5);
	text("on-accent on accent-strong", one("on-accent"), face("accent-strong"), 4.5);
	// 칩 글자: 옅은 면(다크는 어두운 틴트) 위 깊은 글자는 7 이상
	for (const [kind, ink] of [["plan", "cp-ink"], ["result", "cr-ink"], ["question", "cq-ink"], ["current", "cc-ink"]]) chipInk = Math.min(chipInk, text(`${ink} on cat-${kind}`, one(ink), face(`cat-${kind}`), 7));
	chipInk = Math.min(chipInk, text("errink on errfill", one("errink"), face("errfill"), 7));
	for (const token of ["panel", "bg", "work-bed"]) text(`blk on ${token}`, one("blk"), face(token), 4.5);
	// 칩 면이 얹히는 면과 구분되는가: 옅은 면끼리라 밝기비 대신 색 차이(CIE76 deltaE 5.5 이상). 글래스 바탕은 모든 표본과 맞댄다.
	const sepCheck = (name, chipTok, bgToks, need = 5.5) => {
		for (const bgTok of bgToks) for (const a of face(chipTok)) for (const b of face(bgTok)) {
			const d = deltaE(a, b); chipSep = Math.min(chipSep, d);
			if (d < need) failures.push(`${label} ${name}: ${chipTok} 대 ${bgTok} 색 차이 ${d.toFixed(1)} (필요 ${need})`);
		}
	};
	for (const k of ["plan", "result", "question"]) sepCheck(`칩 ${k}`, `cat-${k}`, ["panel", "hover-face", "sel-face"]);
	sepCheck("현재 세션 칩", "cat-current", ["panel"]);
	sepCheck("오류 칩", "errfill", ["panel", "err-face", "hover-face"]);
	// 칩 4종 대 오류 칩: 경고 기호만으로 갈리지 않게 면 색이 12 이상 떨어져야 한다.
	for (const k of ["plan", "result", "question", "current"]) sepCheck(`오류 칩 대 ${k} 칩`, "errfill", [`cat-${k}`], 12);
	// 글래스는 구분을 면색이 아니라 1px 선이 맡으므로 선이 카드 면과 구분되는지 잰다.
	if (back) for (const p of face("panel")) { const d = deltaE(over(one("line"), p), p); chipSep = Math.min(chipSep, d); if (d < 4) failures.push(`${label} 글래스 선(--line)이 카드 면과 색 차이 ${d.toFixed(1)} (필요 4)`); }
	// 세션 정보 버튼과 세션 코드 같은 낮은 면 위 글자(현재 세션 카드 면 위)
	const veilOverCard = face("panel").map((bg) => over(one("veil"), bg));
	text("ink on 칩 면(현재 세션 카드)", one("ink"), veilOverCard, 4.5);
	text("ink on 세션 코드(현재 세션 카드)", one("ink"), face("panel").map((bg) => over(resolve("color-mix(in srgb, var(--ink) 16%, transparent)", env, dark), bg)), 4.5);
	// 구동환경 점과 마크: 경로 칩(현재 세션 카드 위), 목록 칩과 목록 줄 아이콘(목록 면, 호버 줄, 선택 줄)
	const chip8 = resolve("color-mix(in srgb, var(--ink) 8%, transparent)", env, dark);
	const spots = { "경로 칩": veilOverCard, "목록 칩": face("surface").map((b) => over(chip8, b)), "목록 칩 호버": face("hover").map((b) => over(chip8, b)), "목록 칩 선택": face("soft").map((b) => over(chip8, b)), "줄 아이콘": face("surface"), "줄 아이콘 호버": face("hover"), "줄 아이콘 선택": face("soft") };
	for (const icon of ["agent-claude", "agent-codex", "agent-antigravity", "agent-gemini", "omp-a", "omp-b", "omp-c", "pi-a", "pi-b", "pi-c", "ink-soft"]) for (const [spot, bgs] of Object.entries(spots)) text(`${icon} on ${spot}`, one(icon), bgs, 3);
	// 의미색: 오류는 어느 팔레트에서나 빨강(색상각 350~8도)
	for (const token of ["errfill", "errink", "blk"]) { const h = hue(one(token)); if (h > 8 && h < 350) failures.push(`${label} ${token} 색상각 ${h.toFixed(1)} (350~8도여야 함)`); }
	rows.push(`${label.padEnd(18)} 최소 여유 x${worst.toFixed(2)}  칩 글자 최소 ${chipInk.toFixed(1)}  칩 면 색 차이 최소 ${chipSep.toFixed(1)}  오류 색상각 ${hue(one("errink")).toFixed(0)}도`);
}
// 반투명 면은 바탕 위에 --surface 한 겹을 깔고 카드 면을 얹는다고 가정하고 잰다. 바탕 위에 카드 면이 바로 얹히는 칸(작은 창 PiP, 복습)은 대비가 무너지므로 그 칸에 --surface 를 까는 규칙이 있어야 한다.
if (!/html\[data-palette="sunset"\] :is\(aside, \.pip-head, \.pip-chat, #review\) \{ background:var\(--surface\) \}/.test(html)) failures.push("sunset: aside, .pip-head, .pip-chat, #review 에 --surface 를 까는 규칙이 없음(바탕 위에 카드 면이 바로 얹혀 대비가 무너짐)");
console.log(rows.join("\n"));
if (failures.length) { console.error(`\n실패 ${failures.length}건:\n${failures.join("\n")}`); process.exit(1); }
console.log(`\n색 테마 ${PALETTES.length}종 x 라이트와 다크 ${PALETTES.length * 2}조합 대비 통과`);
