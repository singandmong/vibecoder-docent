import assert from "node:assert/strict";
import test from "node:test";
import { icon } from "../app/icons.mjs";

const REQUIRED_ICONS = [
	// 기존 아이콘
	"arrow-down", "arrow-up", "book-open", "chevron-down", "chevron-left",
	"chevron-right", "chevron-up", "circle-check", "circle-dot", "circle-help",
	"folder", "git-branch", "info", "laptop", "list", "pin", "plus", "search",
	"settings", "sidebar", "square", "square-terminal", "star", "sync", "x",
	// 모바일 탐색 푸터 및 iOS/Android 설정 행 전용 아이콘
	"align-left", "arrow-down-to-line", "arrow-up-down", "bot", "calendar",
	"chevrons-up-down", "clipboard-list", "code", "compass", "languages",
	"layout-list", "link-2", "message-circle", "message-square-quote",
	"palette", "qr-code", "rows", "sliders", "smartphone",
	"sun-moon", "text-size", "user-round", "wifi", "zap",
	// 배운 내용 다시보기의 탭과 폴더 담기(ADR 0143)
	"book-a", "message-circle-question", "folder-check", "folder-minus", "folder-plus",
	// 세션 칸의 처음으로 버튼과 화면 움직임 설정(ADR 0145)
	"house", "layers",
];

test("app/icons.mjs renders all required webapp and settings Lucide icons with 1.5px visual stroke", () => {
	for (const name of REQUIRED_ICONS) {
		const svg16 = icon(name, 16);
		assert.match(svg16, /^<svg\b/, `missing svg output for ${name}`);
		assert.match(svg16, new RegExp(`data-icon="${name}"`), `missing data-icon for ${name}`);
		assert.match(svg16, /stroke-width="2\.25"/, `16px icon ${name} should have 2.25 viewBox stroke (1.5px visual)`);
	}
	assert.match(icon("more-horizontal", 18), /data-icon="more-horizontal"/);
	assert.match(icon("square", 12, { variant: "fill" }), /fill="currentColor"/);
	assert.throws(() => icon("no-such-icon"));
	const svg20 = icon("message-circle", 20);
	assert.match(svg20, /stroke-width="1\.8"/, "20px nav icon should have 1.8 viewBox stroke (1.5px visual)");
});
