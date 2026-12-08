#!/usr/bin/env node
// 팔레트 대비 검사(ADR 0106): app/index.html 의 색 토큰(:root, html[data-palette])을 읽어 팔레트 4종 x 라이트와 다크 8조합의 대비를 WCAG 식으로 계산한다.
// 브라우저 없이 돈다. light-dark(), color-mix(in srgb), var(), 16진 색만 푼다. 글자는 4.5 이상, 아이콘과 점은 3 이상이어야 하고, 하나라도 모자라면 1로 끝난다.
// 실행: npm run check:palette
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const css = readFileSync(join(root, "app/index.html"), "utf8").split("</style>")[0];
const PALETTES = ["amber", "violet", "blue", "mono"];

const blocks = { root: [], amber: [], violet: [], blue: [], mono: [] };
for (const m of css.matchAll(/(?:^|\n)\s*(:root|html\[data-palette="(\w+)"\])\s*\{([^}]*)\}/g)) (m[2] ? blocks[m[2]] : blocks.root).push(m[3]);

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
	for (const body of [...blocks.root, ...blocks[palette]]) for (const d of split(body, ";")) { const i = d.indexOf(":"); if (d.startsWith("--") && i > 0) env[d.slice(0, i).trim()] = d.slice(i + 1).trim(); }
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
	if (expr === "transparent") return { r: 0, g: 0, b: 0, a: 0 };
	if ((m = expr.match(/^#([0-9a-f]{3}|[0-9a-f]{6})$/i))) {
		const h = m[1].length === 3 ? [...m[1]].map((c) => c + c).join("") : m[1];
		return { r: parseInt(h.slice(0, 2), 16), g: parseInt(h.slice(2, 4), 16), b: parseInt(h.slice(4), 16), a: 1 };
	}
	throw new Error(`풀 수 없는 색: ${expr}`);
}
const over = (fg, bg) => ({ r: fg.r * fg.a + bg.r * (1 - fg.a), g: fg.g * fg.a + bg.g * (1 - fg.a), b: fg.b * fg.a + bg.b * (1 - fg.a), a: 1 });
const lum = (c) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b); };
const ratio = (a, b) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
const hue = (c) => { const r = c.r / 255, g = c.g / 255, b = c.b / 255, max = Math.max(r, g, b), d = max - Math.min(r, g, b); if (!d) return 0; const h = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4; return (h * 60 + 360) % 360; };

const failures = [], rows = [];
for (const palette of PALETTES) for (const mode of ["light", "dark"]) {
	const env = declarations(palette), dark = mode === "dark", c = (token) => resolve(`var(--${token})`, env, dark);
	const face = (token) => over(c(token), c("surface"));
	const label = `${palette}/${mode}`;
	let min = Infinity;
	const check = (name, fg, bg, need) => {
		const r = ratio(over(fg, bg), bg);
		min = Math.min(min, r / need);
		if (r < need) failures.push(`${label} ${name}: ${r.toFixed(2)} (필요 ${need})`);
	};
	// 면 위의 글자
	const flat = ["bg", "panel", "surface", "pane-work", "work-bed", "bubble-face", "card-in", "btn-face", "btn-in", "hover", "soft", "pop-face", "cur-face", "cur-band", "sel-face", "hover-face", "err-face"];
	for (const token of flat) { check(`ink on ${token}`, c("ink"), c(token), 4.5); check(`ink-soft on ${token}`, c("ink-soft"), c(token), 4.5); }
	for (const token of ["bg", "panel", "surface", "pane-work", "work-bed", "card-in", "pop-face"]) check(`mute on ${token}`, c("mute"), c(token), 4.5);
	for (const token of ["panel", "surface", "bg", "hover", "soft", "pop-face", "pane-work"]) { check(`accent-ink on ${token}`, c("accent-ink"), c(token), 4.5); check(`activity on ${token}`, c("activity"), c(token), 4.5); }
	check("accent-ink-bubble on bubble-face", c("accent-ink-bubble"), c("bubble-face"), 4.5);
	check("on-accent on accent", c("on-accent"), c("accent"), 4.5);
	check("on-accent on accent-strong", c("on-accent"), c("accent-strong"), 4.5);
	for (const [kind, ink] of [["plan", "cp-ink"], ["result", "cr-ink"], ["question", "cq-ink"], ["current", "cc-ink"]]) check(`${ink} on cat-${kind}`, c(ink), c(`cat-${kind}`), 4.5);
	check("cp-ink on cat-plan-on", c("cp-ink"), c("cat-plan-on"), 4.5);
	check("errink on errfill", c("errink"), c("errfill"), 4.5);
	for (const token of ["panel", "bg", "work-bed"]) check(`blk on ${token}`, c("blk"), c(token), 4.5);
	for (const token of ["panel", "surface"]) { check(`done on ${token}`, c("done"), c(token), 4.5); check(`run on ${token}`, c("run"), c(token), 4.5); }
	check("ink on 칩 면(현재 세션 띠)", c("ink"), over(c("veil"), c("cur-band")), 4.5);
	check("ink on 세션 코드(현재 세션 띠)", c("ink"), over(resolve("color-mix(in srgb, var(--ink) 16%, transparent)", env, dark), c("cur-band")), 4.5);
	// 구동환경 아이콘: 경로 칩(현재 세션 띠 위), 목록 칩과 목록 줄 아이콘(목록 면, 호버 줄, 선택 줄), 고르기 줄(목록 면, 호버 줄)
	const chip8 = resolve("color-mix(in srgb, var(--ink) 8%, transparent)", env, dark);
	const spots = { "경로 칩": over(c("veil"), c("cur-band")), "목록 칩": over(chip8, c("surface")), "목록 칩 호버": over(chip8, c("hover")), "목록 칩 선택": over(chip8, c("soft")), "줄 아이콘": c("surface"), "줄 아이콘 호버": c("hover"), "줄 아이콘 선택": c("soft") };
	const icons = ["agent-claude", "agent-codex", "agent-antigravity", "agent-gemini", "omp-a", "omp-b", "omp-c", "pi-a", "pi-b", "pi-c", "ink-soft"];
	for (const icon of icons) for (const [spot, bg] of Object.entries(spots)) check(`${icon} on ${spot}`, c(icon), bg, 3);
	// 의미색: 오류는 어느 팔레트에서나 빨강
	for (const token of ["errfill", "blk"]) { const h = hue(c(token)); if (h > 5 && h < 355) failures.push(`${label} ${token} 색상각 ${h.toFixed(1)} (0~5도여야 함)`); }
	// 오류 칩은 다른 채운 칩과 명도비 2.0 이상 또는 색상각 60도 이상(무채색 칩은 빨강과 색상으로 갈린다)이어야 한다. 어느 쪽이든 앞의 경고 기호가 함께 붙는다.
	for (const kind of ["plan", "result", "question", "current"]) {
		const chip = c(`cat-${kind}`), r = ratio(chip, c("errfill")), dh = Math.abs(hue(chip) - hue(c("errfill"))), gray = Math.max(chip.r, chip.g, chip.b) - Math.min(chip.r, chip.g, chip.b) < 24;
		if (r < 2 && Math.min(dh, 360 - dh) < 60 && !gray) failures.push(`${label} 오류 칩 대 ${kind} 칩: 명도비 ${r.toFixed(2)}, 색상각 차 ${Math.min(dh, 360 - dh).toFixed(0)}도`);
	}
	// 칩 4종: 인접 명도비(낮을수록 구분이 약함)
	const ladder = ["plan", "result", "question", "current"].map((k) => ({ k, l: lum(c(`cat-${k}`)) })).sort((a, b) => b.l - a.l);
	const gaps = ladder.slice(1).map((e, i) => ((ladder[i].l + 0.05) / (e.l + 0.05)).toFixed(2));
	rows.push(`${label.padEnd(13)} 최소 여유 x${min.toFixed(2)}  칩 사다리 ${ladder.map((e) => e.k).join(">")} 인접비 ${gaps.join(", ")}  오류 채움 ${hue(c("errfill")).toFixed(0)}도`);
}
console.log(rows.join("\n"));
if (failures.length) { console.error(`\n실패 ${failures.length}건:\n${failures.join("\n")}`); process.exit(1); }
console.log("\n팔레트 8조합 대비 통과");
