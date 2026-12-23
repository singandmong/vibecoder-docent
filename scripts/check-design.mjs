#!/usr/bin/env node
// 디자인 검사: 실제 Chrome에서 대화 화면을 띄워 글자 크기, 여백, 정렬을 재고 규칙마다 통과 여부를 판정한다.
// 수치 기준은 항상 검사한다. TYPESAFE_API_KEY가 있으면 같은 규칙을 Jev로도 판정하고, 둘 다 통과해야 성공이다.
// 기준 출처: KRDS 타이포그래피와 레이아웃, 토스 TDS, 당근 SEED, WCAG 1.4.8 (CHANGELOG 0.16.6 참고).
// 실행: cargo build -p docent 뒤 DOCENT_BIN=target/debug/docent npm run check:design (ADR 0095 5절). 언어는 DOCENT_LANGUAGE(ko, en, zh-CN, 기본 ko).
// Chrome 경로는 CHROME_BIN, DESIGN_SHOTS=<경로 앞부분> 이면 크기마다 화면을 <앞부분><언어>-<폭>x<높이>.webp 로 남긴다.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";
import { jevEnabled, judge } from "../app/jev.mjs";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const CHROME = [
	process.env.CHROME_BIN,
	"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
	"/Applications/Chromium.app/Contents/MacOS/Chromium",
	"/usr/bin/google-chrome",
	"/usr/bin/chromium",
	"/usr/bin/chromium-browser",
].find((path) => path && existsSync(path));
const VIEWPORT = { width: 1440, height: 900 };
/** 기하 검사 크기(ADR 0095 5절 4): 데스크톱, 태블릿 세로, 휴대폰. */
const LAYOUT_SIZES = [[1280, 800], [820, 1180], [390, 844]];

// 언어팩 이후 Node 서버(app/server.mjs)는 {{t:}} 와 카탈로그를 몰라 화면이 깨진다. Rust 바이너리로만 잰다.
if (!process.env.DOCENT_BIN) {
	console.error("언어팩 이후 디자인 검사는 Rust 바이너리로만 해요. `cargo build -p docent` 뒤 `DOCENT_BIN=target/debug/docent` 를 붙여 주세요.");
	process.exit(1);
}
const LANGUAGE = process.env.DOCENT_LANGUAGE || "ko";
if (!["ko", "en", "zh-CN"].includes(LANGUAGE)) {
	console.error(`DOCENT_LANGUAGE 는 ko, en, zh-CN 중 하나예요: ${LANGUAGE}`);
	process.exit(1);
}

/**
 * 언어별 표본 답과 한 줄 글자 수 상한(ADR 0095 5절 3). 문단 너비(42em)는 세 언어가 같다.
 * ko, zh-CN 은 전각 글자 수(문단 너비 / 글자 크기), en 은 라틴 글자 수(문단 너비 / 표본 문단의 글자 평균 너비)로 잰다.
 */
const SAMPLES = {
	ko: {
		charsPerLine: 44, script: "한글",
		badge: "끝남",
		headline: "두 선택지 모두 준비 작업은 같고, 공개 버튼을 누가 누르는지만 달라요.",
		explain: "이 질문에서 정할 일은 공개 전환을 누가, 언제 하느냐예요. 두 선택지 모두 준비 작업과 릴리스는 똑같이 진행해요.\n\n차이는 마지막 단계인 공개 버튼을 AI가 바로 누르는지, 사용자가 직접 확인하고 누르는지예요.\n\n### 1. 바로 공개 전환\n이 선택지를 고르면 정리 작업이 끝난 뒤 AI가 두 가지를 먼저 확인해요. 둘 다 통과하면 AI가 곧바로 저장소를 공개로 바꿔요.\n\n이 방식의 장점은 사용자가 따로 손대지 않아도 끝난다는 점이에요.\n\n**확인하는 것**\n\n- 원격 CI가 통과했는지\n- 릴리스 파일이 만들어졌는지\n- 설명과 토픽이 들어갔는지\n\n### 2. 비공개로 두고 확인 후 전환\n이 선택지를 고르면 AI는 릴리스까지만 하고 멈춰요.",
		details: "자세히 보기",
		detail: "**비교**\n\n| 항목 | 바로 공개 | 확인 후 공개 |\n|---|---|---|\n| 손 | 없음 | 한 번 |",
		actions: ["용어 뜻 찾기", "원문 보기: 에이전트가 쓴 메시지 (9월 24일 오전 9:11)", "‘공개 전환을 누가 할지 정해야 해요’ 카드 대화로 옮기기"],
		meta: "도슨트 모드 NORMAL (기본값), 요청 모델: 기본 모델, 19초 걸림",
		cardTitle: "공개 전환을 누가 할지 정해야 해요",
		multi: "첫 줄\n둘째 줄\n셋째 줄",
	},
	en: {
		charsPerLine: 90, script: "Latin",
		badge: "Done",
		headline: "Both options need the same prep work; they differ only in who presses the publish button.",
		explain: "What this question decides is who switches the repository to public, and when. Both options run the same prep work and release.\n\nThe difference is whether the AI presses the final publish button right away, or you check first and press it yourself.\n\n### 1. Publish right away\nWith this option, the AI checks two things once cleanup is done. If both pass, it switches the repository to public at once.\n\nThe upside is that it finishes without you touching anything.\n\n**What it checks**\n\n- Whether remote CI passed\n- Whether the release files were built\n- Whether the description and topics are set\n\n### 2. Keep it private and switch after checking\nWith this option, the AI stops after the release.",
		details: "More details",
		detail: "**Comparison**\n\n| Item | Publish now | Publish after check |\n|---|---|---|\n| Your steps | None | One |",
		actions: ["Look up a term", "View original: Agent message (Sep 24, 9:11 AM)", "Move to the 'Decide who publishes' card chat"],
		meta: "Docent mode NORMAL (Default), Requested model: omp default model, took 19s",
		cardTitle: "Decide who switches the repository to public",
		multi: "First line\nSecond line\nThird line",
	},
	"zh-CN": {
		charsPerLine: 44, script: "汉字",
		badge: "完成",
		headline: "两个选项的准备工作相同，区别只在于由谁按下公开按钮。",
		explain: "这个问题要决定的是由谁、在什么时候把仓库切换为公开。两个选项的准备工作和发布流程完全相同。\n\n区别在于最后一步的公开按钮是由 AI 直接按下，还是由你确认后自己按下。\n\n### 1. 立即公开\n选择这个选项后，整理工作完成时 AI 会先确认两件事。两项都通过后，AI 会立即把仓库切换为公开。\n\n这种方式的好处是你不需要另外操作就能完成。\n\n**确认的内容**\n\n- 远程 CI 是否通过\n- 发布文件是否已生成\n- 说明和主题是否已填写\n\n### 2. 保持私有，确认后再切换\n选择这个选项后，AI 只做到发布就停下。",
		details: "更多细节",
		detail: "**比较**\n\n| 项目 | 立即公开 | 确认后公开 |\n|---|---|---|\n| 操作 | 无 | 一次 |",
		actions: ["查找术语释义", "查看原文：智能体消息（9月24日 上午9:11）", "移到“决定由谁公开”卡片对话"],
		meta: "讲解员模式 NORMAL（默认值），请求模型：omp 默认模型，用时 19 秒",
		cardTitle: "需要决定由谁把仓库切换为公开",
		multi: "第一行\n第二行\n第三行",
	},
};
const SAMPLE = SAMPLES[LANGUAGE];

const spread = (values) => Math.max(...values) - Math.min(...values);
const rgb = (text) => (String(text).match(/\d+(?:\.\d+)?/g) ?? []).map(Number);
const luminance = ([r, g, b]) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
const contrast = (a, b) => { const [x, y] = [luminance(rgb(a)), luminance(rgb(b))].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
const zero = (value) => value === "normal" || parseFloat(value) === 0;
const issues = (list) => (list.length ? list.join("; ") : "없음");

/** 규칙 하나 = 사람과 Jev가 읽는 기준 문장(rule) + 같은 기준의 수치 판정(pass) + 보여 줄 값(show). */
const RULES = [
	{ name: "본문 크기", rule: "bodyFontPx 가 14 이상", pass: (m) => m.bodyFontPx >= 14, show: (m) => `${m.bodyFontPx}px` },
	{ name: "행간", rule: "lineHeightRatio 가 1.5 이상 1.7 이하", pass: (m) => m.lineHeightRatio >= 1.5 && m.lineHeightRatio <= 1.7, show: (m) => `${m.lineHeightRatio}` },
	{ name: "문단 사이", rule: "paragraphGapPx 가 16 이상이고, 문단 안 줄 사이 여백 bodyFontPx x (lineHeightRatio - 1) 의 1.5배 이상", pass: (m) => m.paragraphGapPx >= 16 && m.paragraphGapPx >= 1.5 * m.bodyFontPx * (m.lineHeightRatio - 1), show: (m) => `${m.paragraphGapPx}px` },
	{ name: "제목과 본문 사이", rule: "두 부등식 4 ≤ headingToBodyPx ≤ paragraphGapPx / 2, 4 ≤ boldLeadToBodyPx ≤ paragraphGapPx / 2 를 모두 만족. 양쪽 경계값 포함. 문단 간격이 16px 이면 제목 간격 4px 부터 8px 까지 통과", pass: (m) => Math.min(m.headingToBodyPx, m.boldLeadToBodyPx) >= 4 && Math.max(m.headingToBodyPx, m.boldLeadToBodyPx) <= m.paragraphGapPx / 2, show: (m) => `${m.headingToBodyPx}px, 굵은 소제목 ${m.boldLeadToBodyPx}px` },
	{ name: "묶음 사이", rule: "sectionToHeadingPx 와 sectionToBoldLeadPx 가 모두 headingToBodyPx 의 3배 이상이고 paragraphGapPx 의 1.5배 이상", pass: (m) => Math.min(m.sectionToHeadingPx, m.sectionToBoldLeadPx) >= Math.max(3 * m.headingToBodyPx, 1.5 * m.paragraphGapPx), show: (m) => `${m.sectionToHeadingPx}px, 굵은 소제목 ${m.sectionToBoldLeadPx}px` },
	{ name: "목록 항목 사이", rule: "listItemGapPx 가 8 이상 12 이하", pass: (m) => m.listItemGapPx >= 8 && m.listItemGapPx <= 12, show: (m) => `${m.listItemGapPx}px` },
	{ name: "자간", rule: "bodyLetterSpacing 과 headingLetterSpacing 이 모두 normal 또는 0px", pass: (m) => zero(m.bodyLetterSpacing) && zero(m.headingLetterSpacing), show: (m) => `본문 ${m.bodyLetterSpacing}, 소제목 ${m.headingLetterSpacing}` },
	{ name: "소제목 크기", rule: "headingFontPx 를 bodyFontPx 로 나눈 값이 1.2 이상", pass: (m) => m.headingFontPx / m.bodyFontPx >= 1.2 - 1e-9, show: (m) => `${(m.headingFontPx / m.bodyFontPx).toFixed(2)}배` },
	{ name: "한 줄 글자 수", rule: "approxCharsPerLine 이 charsPerLineLimit 이하 (ko 한글 44, zh-CN 한자 44, en 라틴 90)", pass: (m) => m.approxCharsPerLine <= m.charsPerLineLimit, show: (m) => `${m.charsPerLineScript} 약 ${m.approxCharsPerLine}자 (상한 ${m.charsPerLineLimit})` },
	{ name: "답 아래 영역", rule: "headlineToExplainPx 가 paragraphGapPx 이하이고, explainToDetailsPx 와 detailsToActionsPx 가 paragraphGapPx 보다 크고, actionsToMetaPx 가 12 이상이고, actionButtonGapPx 가 8 이상", pass: (m) => m.headlineToExplainPx <= m.paragraphGapPx && m.explainToDetailsPx > m.paragraphGapPx && m.detailsToActionsPx > m.paragraphGapPx && m.actionsToMetaPx >= 12 && m.actionButtonGapPx >= 8, show: (m) => `${m.headlineToExplainPx}, ${m.explainToDetailsPx}, ${m.detailsToActionsPx}, ${m.actionsToMetaPx}px` },
	{ name: "용어 뜻 찾기 강조", rule: "termButton.background 가 현재 색 테마의 강조색(--accent)과 같고 termButton.color 가 --on-accent 와 같으며 둘의 대비가 4.5 이상 (기본 색 테마 gray 에서는 노란 바탕에 검정에 가까운 글씨)", pass: (m) => m.termButton.background === m.termButton.accent && m.termButton.color === m.termButton.onAccent && contrast(m.termButton.background, m.termButton.color) >= 4.5, show: (m) => `${m.termButton.background} 위 ${m.termButton.color}` },
	{ name: "입력창 한 줄 정렬", rule: "composer.single 에서 textarea, quickQuestion, send 의 centerY 가 서로 1px 이내이고 composer 의 centerY 와도 1.5px 이내", pass: (m) => { const c = m.composer.single; return spread([c.textarea.centerY, c.quickQuestion.centerY, c.send.centerY]) <= 1 && spread([c.composer.centerY, c.send.centerY]) <= 1.5; }, show: (m) => { const c = m.composer.single; return [c.textarea, c.quickQuestion, c.send].map((b) => b.centerY).join(", "); } },
	{ name: "입력창 여러 줄 정렬", rule: "composer.multi 에서 quickQuestion.centerY 와 send.centerY 의 차이가 1 이하이고(여러 줄 입력이라 composer.centerY 와 textarea.centerY 는 이보다 위에 있어 비교 대상이 아님), 아래 여백 composer.bottom - send.bottom 이 3 이상 8 이하(양쪽 경계값 포함)", pass: (m) => { const c = m.composer.multi, gap = c.composer.bottom - c.send.bottom; return spread([c.quickQuestion.centerY, c.send.centerY]) <= 1 && gap >= 3 && gap <= 8; }, show: (m) => { const c = m.composer.multi; return `${c.quickQuestion.centerY}, ${c.send.centerY}, 아래 여백 ${Math.round(c.composer.bottom - c.send.bottom)}px`; } },
	{ name: "바로잡기 표시 중 정렬", rule: "composer.steer 에서 textarea, quickQuestion, steer, send 의 centerY 가 모두 1px 이내", pass: (m) => { const c = m.composer.steer; return spread([c.textarea.centerY, c.quickQuestion.centerY, c.steer.centerY, c.send.centerY]) <= 1; }, show: (m) => { const c = m.composer.steer; return [c.textarea, c.quickQuestion, c.steer, c.send].map((b) => b.centerY).join(", "); } },
	{ name: "글자 굵기", rule: "weights 에서 body, headline, cardTitle 이 400 이고 heading 이 550 이고 boldLead 가 600", pass: (m) => { const w = m.weights; return w.body === 400 && w.headline === 400 && w.cardTitle === 400 && w.heading === 550 && w.boldLead === 600; }, show: (m) => { const w = m.weights; return `본문 ${w.body}, 결론 ${w.headline}, 카드 제목 ${w.cardTitle}, 소제목 ${w.heading}, 굵은 글씨 ${w.boldLead}`; } },
	{ name: "모바일 화면 너비", rule: "mobile.samples 의 모든 항목에서 overflowPx 가 0 이하", pass: (m) => m.mobile.samples.every((s) => s.overflowPx <= 0), show: (m) => m.mobile.samples.map((s) => `${s.width}x${s.height} ${s.view}: ${s.overflowPx}px`).join(", ") },
	{ name: "모바일 터치와 입력 글자", rule: "mobile.path.composerPx 가 56 이고 mobile.path.inputFontPx 가 15", pass: (m) => m.mobile.path?.composerPx === 56 && m.mobile.path.inputFontPx === 15, show: (m) => `입력창 ${m.mobile.path?.composerPx}px, 입력 ${m.mobile.path?.inputFontPx}px` },
	{ name: "모바일 헤더 경로", rule: "mobile.samples 의 모든 항목에서 noBottomBar, topBarVisible, singleHeaderRow, topToolsOrdered, pathOk, hitOk, askOk 가 모두 true, paneBottom 이 height 와 같고 sessionSettingsVisible 이 false. mobile.path 에서 chat.steps 가 \"project sessions work\", work.steps 가 \"project sessions\", 둘 다 open, rowsOk, menuOk, titlesOk, composerFixed 가 true, overflowPx 가 0 이하, frontPx 가 60, peekOk, focusBack, escClosed, focusHome 이 true, views 가 \"chat > work > sessions\"", pass: (m) => { const p = m.mobile.path, stairOk = (s, steps) => s.steps === steps && s.open && s.rowsOk && s.menuOk && s.titlesOk && s.composerFixed && s.overflowPx <= 0 && s.frontPx === 60; return m.mobile.samples.every((s) => s.noBottomBar && s.topBarVisible && s.singleHeaderRow && s.topToolsOrdered && s.pathOk && s.hitOk && s.askOk && s.paneBottom === s.height && !s.sessionSettingsVisible) && !!p && stairOk(p.chat, "project sessions work") && stairOk(p.work, "project sessions") && p.peekOk && p.focusBack && p.escClosed && p.focusHome && p.views === "chat > work > sessions"; }, show: (m) => `${m.mobile.samples.map((s) => `${s.width}x${s.height} ${s.view} top:${s.topBarVisible} 1row:${s.singleHeaderRow} path:${s.pathOk} hit:${s.hitOk} ask:${s.askOk} ${s.paneBottom}px`).join(", ")}; 계단 ${JSON.stringify(m.mobile.path)}` },
	{ name: "모바일 키보드 높이", rule: "mobile.keyboard 에서 composerTop 이 0 이상, composerBottom 이 viewportHeight 이하, composerLeft 가 0 이상, composerRight 가 viewportWidth 이하", pass: (m) => { const k = m.mobile.keyboard; return k.composerTop >= 0 && k.composerBottom <= k.viewportHeight && k.composerLeft >= 0 && k.composerRight <= k.viewportWidth; }, show: (m) => JSON.stringify(m.mobile.keyboard) },
	{ name: "설정창 고정 높이와 아이콘", rule: "layout 의 모든 크기에서 settingsHeightSpreadPx 와 settingsTopSpreadPx 가 0.5 이하이고 settingsIconCount 가 12 이상", pass: (m) => m.layout.every((s) => s.settingsHeightSpreadPx <= 0.5 && s.settingsTopSpreadPx <= 0.5 && s.settingsIconCount >= 12), show: (m) => m.layout.map((s) => `${s.size} Δh:${s.settingsHeightSpreadPx}px Δy:${s.settingsTopSpreadPx}px icons:${s.settingsIconCount}`).join(", ") },
	{ name: "드로어 겹침", rule: "drawers 가 5개이고 모두 right 와 bottom 이 0(화면 오른쪽과 아래 끝에 붙음). 너비 761 이상은 behindPx(대화 장 위 끝에서 드로어 위 끝까지)가 12 이고 left 가 64 이상(뒤 화면이 왼쪽에 보임), 760 이하는 behindPx(헤더 앞 줄 아래 끝에서 드로어 위 끝까지)가 -3 이고 left 가 0", pass: (m) => m.drawers.length === 5 && m.drawers.every((d) => d.right === 0 && d.bottom === 0 && (d.width > 760 ? d.behindPx === 12 && d.left >= 64 : d.behindPx === -3 && d.left === 0)), show: (m) => m.drawers.map((d) => `${d.width} ${d.id} 왼쪽 ${d.left}, 위 ${d.top}, 겹침 ${d.behindPx}px`).join("; ") },
	{ name: "바이브코딩 사전 모바일 장폭", rule: "mobile.review 에서 overflowPx 가 0 이하, singleColumn 이 true(카드 한 줄), detailFullWidth 가 true(상세가 화면 전체), cardPutHidden 이 true(카드의 담기 버튼이 1개 이상 있고 모두 숨김), termSheetFullWidth 가 true, termTitleFontPx 가 16", pass: (m) => { const r = m.mobile.review; return r && r.overflowPx <= 0 && r.singleColumn && r.detailFullWidth && r.cardPutHidden && r.termSheetFullWidth && r.termTitleFontPx === 16; }, show: (m) => JSON.stringify(m.mobile.review) },
	{ name: "바이브코딩 사전 카드 격자", rule: "review 의 1280x800, 390x844 모두 cards 가 2개 이상이고 heightSpreadPx(화면에 그린 모든 카드의 높이 최대-최소, 풀이 길이가 달라도 줄 수로 맞춘 높이)가 0, gapsPx(카드 사이 가로와 세로 간격)가 모두 12, overflowPx 가 0 이하, tabsCut(탭 셋 중 잘리거나 화면 밖인 탭)이 빈 목록", pass: (m) => m.review?.length === 2 && m.review.every((r) => r.cards >= 2 && r.heightSpreadPx === 0 && r.gapsPx.length > 0 && r.gapsPx.every((g) => g === 12) && r.overflowPx <= 0 && !r.tabsCut.length), show: (m) => (m.review ?? []).map((r) => `${r.size} 카드 ${r.cards}, 카드 높이 차 ${r.heightSpreadPx}px, 간격 ${r.gapsPx.join("/")}px, 넘침 ${r.overflowPx}px, 잘린 탭 ${r.tabsCut.join(",") || "없음"}`).join("; ") },
	{ name: "설정창 좌우 여백", rule: "layout 의 모든 크기에서 settingsInsets.rows 가 20 이상이고 settingsInsets.bad 가 빈 목록(카드 바깥 좌우 여백 차이 1px 이내, 줄 안 아이콘과 오른쪽 버튼, 선택창, 스위치의 그림 끝에서 카드까지 좌우 여백 차이 1.5px 이내, 줄 끝이 알약 버튼이면 오른쪽 여백이 6px 작음)", pass: (m) => m.layout.every((s) => s.settingsInsets.rows >= 20 && !s.settingsInsets.bad.length), show: (m) => m.layout.map((s) => `${s.size} ${s.settingsInsets.rows}줄 ${issues(s.settingsInsets.bad)}`).join(", ") },
	{ name: "설정창 탭 줄", rule: "layout 의 모든 크기에서 settingsTabs 가 빈 목록(탭 이름 잘림, 고른 탭이 탭 줄 밖, 설정창이나 문서 가로 넘침이 없음)", pass: (m) => m.layout.every((s) => !s.settingsTabs.length), show: (m) => m.layout.map((s) => `${s.size} ${issues(s.settingsTabs)}`).join(", ") },
	{ name: "220px 사이드바", rule: "layout 의 각 항목에서 sidebar 가 null(390x844 처럼 한 화면 배치라 재지 않음) 이거나 빈 배열 [] 일 것", pass: (m) => m.layout.every((s) => !s.sidebar?.length), show: (m) => m.layout.map((s) => `${s.size} ${s.sidebar ? issues(s.sidebar) : "잼 없음(한 화면 배치)"}`).join(", ") },
	{ name: "목록 설정 팝오버", rule: "layout 의 모든 크기에서 listPopover 가 빈 목록(팝오버가 사이드바 안에 있고 라벨, 선택창, 단추 글이 잘리지 않음)", pass: (m) => m.layout.every((s) => !s.listPopover.length), show: (m) => m.layout.map((s) => `${s.size} ${issues(s.listPopover)}`).join(", ") },
	{ name: "호버 대비", rule: "hover.samples 가 100개 이상이고 hover.worse 가 빈 목록(모든 색 테마 x 라이트와 다크에서 마우스를 올린 버튼, 배지, 칩의 글자와 바탕 대비가 기본 상태 대비와 4.5 가운데 작은 값보다 0.05 넘게 떨어지지 않고, 강조색 호버 면 위의 아이콘과 글이 모두 버튼 글자색이며, 버튼 면이 둘러싼 면과 색 차이 2 이상)", pass: (m) => m.hover.samples >= 100 && !m.hover.worse.length, show: (m) => `${m.hover.samples}개, 호버 최소 대비 ${m.hover.min}${m.hover.worse.length ? `, 떨어짐: ${m.hover.worse.slice(0, 6).join("; ")}` : ""}` },
	{ name: "칸 이름 아이콘과 칸 머리", rule: "steps.icons 가 3개이고 sessionsTitle 은 folder, flowTitle 은 clipboard-list, chatTitle 은 message-circle 아이콘이며 모두 size 15, noNumber 와 doneOk 가 true. steps.states 가 세션 미선택 \"now - -\", 세션 선택 뒤 \"done now -\", 카드 선택 뒤 \"done done now\"", pass: (m) => { const s = m.steps, want = { sessionsTitle: "folder", flowTitle: "clipboard-list", chatTitle: "message-circle" }; return s.icons.length === 3 && s.icons.every((b) => b.icon === want[b.id] && b.size === 15 && b.noNumber && b.doneOk) && s.states.join("|") === "now - -|done now -|done done now"; }, show: (m) => `${m.steps.icons.map((b) => `${b.id} ${b.icon} ${b.size}px${b.doneOk ? "" : " 흐림"}`).join(", ")}, 상태 ${m.steps.states.join(" / ")}` },
	{ name: "세션 장 움직임", rule: "motion.startPx 와 motion.splitPx 가 1 이하(고른 카드가 누른 자리에서 출발해 목록 속 제 카드와 함께 움직임), motion.travelPx 가 1 보다 큼, motion.sheetOverlapPx 가 0 이하(장이 고른 카드를 덮지 않음), motion.listHidden 이 true, motion.leftover 가 0", pass: (m) => { const v = m.motion; return v.startPx <= 1 && v.splitPx <= 1 && v.travelPx > 1 && v.sheetOverlapPx <= 0 && v.listHidden && v.leftover === 0; }, show: (m) => `출발 ${m.motion.startPx.toFixed(1)}px, 갈라짐 ${m.motion.splitPx.toFixed(1)}px, 이동 ${m.motion.travelPx.toFixed(0)}px, 덮음 ${m.motion.sheetOverlapPx.toFixed(1)}px, 남은 움직임 ${m.motion.leftover}` },
	{ name: "버튼 줄", rule: "layout 의 모든 크기에서 buttons 가 빈 목록(머리줄, 입력창, 답 행동 버튼, 설정창 버튼의 글이 잘리지 않고 줄 밖으로 넘치지 않음)", pass: (m) => m.layout.every((s) => !s.buttons.length), show: (m) => m.layout.map((s) => `${s.size} ${issues(s.buttons)}`).join(", ") },
];

/** 페이지 안에서 실행된다. 세션 장이 올라오는 움직임(ADR 0151)을 세 때에 멈춰, 고른 카드와 목록 속 제 카드가 한 몸으로 움직이는지 잰다. 재고 나면 장이 올라온 상태다. */
async function motionMeasure() {
	const $ = (s) => document.querySelector(s), top = (e) => e.getBoundingClientRect().top, wait = (ms) => new Promise((r) => setTimeout(r, ms));
	$("#sheetBack").click(); await wait(500);
	const start = top($("#projectList .choice"));
	$("#projectList .choice").click();
	const running = document.getAnimations(), at = (ms) => { for (const a of running) { a.pause(); a.currentTime = ms; } };
	const card = $("#projectList .choice"), picked = $("#pickedProject .choice"), sheet = $("#sessionSheet");
	at(0);
	const out = { startPx: Math.abs(top(picked) - start), travelPx: 0, splitPx: 0, sheetOverlapPx: 0 };
	for (const ms of [0, 90, 200]) {
		at(ms);
		out.splitPx = Math.max(out.splitPx, Math.abs(top(card) - top(picked)));
		out.sheetOverlapPx = Math.max(out.sheetOverlapPx, picked.getBoundingClientRect().bottom - top(sheet));
	}
	for (const a of running) a.finish();
	await wait(50);
	out.travelPx = Math.abs(top(picked) - start);
	out.listHidden = getComputedStyle($("#projectPane")).visibility === "hidden";
	out.leftover = $("aside").getAnimations({ subtree: true }).length; // 대화 칸의 진행 표시처럼 끝없이 도는 것은 세지 않는다
	return out;
}

/** 페이지 안에서 실행된다. renderAnswer 와 같은 구조의 표본 답을 그려 재고, 입력창 버튼 정렬도 잰다. */
async function pageMeasure(sample) {
	const { mountMarkdown } = await import("/assets/docent-markdown.js");
	const wait = (ms) => new Promise((r) => setTimeout(r, ms));
	const md = (cls, text) => { const d = document.createElement("div"); d.className = cls; mountMarkdown(d, text); return d; };
	const a = document.createElement("div"); a.className = "a";
	const head = document.createElement("div"); head.className = "head";
	const badge = document.createElement("span"); badge.className = "badge done"; badge.textContent = sample.badge;
	head.append(badge, md("answer-headline", sample.headline));
	const ex = md("ex", sample.explain);
	const details = document.createElement("details"); details.className = "answer-details"; details.open = true;
	const summary = document.createElement("summary"); summary.textContent = sample.details;
	details.append(summary, md("answer-detail", sample.detail));
	const actions = document.createElement("div"); actions.className = "card-actions answer-actions";
	for (const [i, text] of sample.actions.entries()) { const b = document.createElement("button"); b.className = ["control term-find", "control evidence-link", "control"][i]; b.textContent = text; actions.append(b); }
	const meta = document.createElement("div"); meta.className = "meta"; meta.textContent = sample.meta;
	a.append(head, ex, details, actions, meta);
	document.querySelector("#log").append(a);
	await wait(400);
	const gap = (x, y) => Math.round(y.getBoundingClientRect().top - x.getBoundingClientRect().bottom);
	const cs = (el) => getComputedStyle(el);
	const probe = (prop, value) => { const d = document.createElement("i"); d.style[prop] = value; document.body.append(d); const v = getComputedStyle(d)[prop]; d.remove(); return v; };
	const ps = [...ex.querySelectorAll("p:not(.md-lead)")], h3 = ex.querySelector("h3"), lead = ex.querySelector(".md-lead"), lis = [...ex.querySelectorAll("li")];
	const fs = parseFloat(cs(ps[0]).fontSize), lh = parseFloat(cs(ps[0]).lineHeight);
	// 한 줄 길이는 글 줄(문단) 너비로 잰 한 줄에 들어가는 글자 수다. 표와 코드는 답 칸 전체 너비를 쓸 수 있다.
	// 전각 글(ko, zh-CN)은 문단 너비를 글자 크기로, 라틴 글(en)은 소문자 알파벳 26자 길이의 평균(타이포그래피의 알파벳 길이 셈)으로 나눈다.
	const pen = document.createElement("canvas").getContext("2d"); pen.font = `${cs(ps[0]).fontWeight} ${cs(ps[0]).fontSize} ${cs(ps[0]).fontFamily}`;
	const charWidth = sample.charsPerLine === 90 ? pen.measureText("abcdefghijklmnopqrstuvwxyz").width / 26 : fs;
	const metrics = {
		bodyFontPx: fs, lineHeightRatio: +(lh / fs).toFixed(2), bodyLetterSpacing: cs(ps[0]).letterSpacing,
		headingFontPx: parseFloat(cs(h3).fontSize), headingLetterSpacing: cs(h3).letterSpacing,
		paragraphGapPx: gap(ps[0], ps[1]),
		headingToBodyPx: gap(h3, h3.nextElementSibling), sectionToHeadingPx: gap(h3.previousElementSibling, h3),
		boldLeadToBodyPx: gap(lead, lead.nextElementSibling), sectionToBoldLeadPx: gap(lead.previousElementSibling, lead),
		listItemGapPx: gap(lis[0], lis[1]),
		headlineToExplainPx: gap(head, ex), explainToDetailsPx: gap(ex, details), detailsToActionsPx: gap(details, actions), actionsToMetaPx: gap(actions, meta),
		actionButtonGapPx: Math.round(actions.children[1].getBoundingClientRect().left - actions.children[0].getBoundingClientRect().right),
		approxCharsPerLine: Math.round(ps[0].getBoundingClientRect().width / charWidth), charsPerLineLimit: sample.charsPerLine, charsPerLineScript: sample.script,
		termButton: { background: cs(actions.children[0]).backgroundColor, color: cs(actions.children[0]).color, accent: probe("backgroundColor", "var(--accent)"), onAccent: probe("color", "var(--on-accent)") },
		weights: { headline: Number(cs(head.querySelector(".answer-headline")).fontWeight), heading: Number(cs(h3).fontWeight), boldLead: Number(cs(lead.querySelector("strong") ?? lead).fontWeight), body: Number(cs(ps[0]).fontWeight) },
	};
	const workTitle = document.createElement("div"); workTitle.className = "event-title"; workTitle.textContent = sample.cardTitle;
	document.body.append(workTitle);
	metrics.weights.cardTitle = Number(cs(workTitle).fontWeight);
	// 표본 답은 기하 검사와 스크린샷을 위해 대화에 남긴다.
	workTitle.remove();
	const box = (el) => { const r = el.getBoundingClientRect(); return { centerY: Math.round((r.top + r.height / 2) * 10) / 10, bottom: Math.round(r.bottom * 10) / 10 }; };
	const q = document.querySelector("#q"), form = document.querySelector("#form"), quick = document.querySelector("#explainMenu summary"), send = document.querySelector("#send"), steer = document.querySelector("#steer");
	const composer = () => ({ composer: box(form), textarea: box(q), quickQuestion: box(quick), send: box(send) });
	const single = composer();
	steer.hidden = false;
	const withSteer = { ...composer(), steer: box(steer) };
	steer.hidden = true;
	q.value = sample.multi;
	q.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertLineBreak" }));
	await wait(100);
	const multi = composer();
	q.value = "";
	q.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "deleteContentBackward" }));
	return { ...metrics, composer: { single, multi, steer: withSteer } };
}

/**
 * 페이지 안에서 실행된다(ADR 0095 5절 4). 한 크기에서 설정창 탭 6개, 220px 사이드바(side 가 참일 때), 목록 설정 팝오버, 버튼 줄의
 * 넘침과 잘림을 모아 사람이 읽는 문제 목록으로 돌려준다. 빈 목록이면 통과다.
 */
async function layoutMeasure(side) {
	const wait = (ms) => new Promise((r) => setTimeout(r, ms));
	const $ = (s) => document.querySelector(s);
	const name = (el) => (el.textContent.trim() || el.getAttribute("aria-label") || el.id || String(el.className.baseVal ?? el.className)).replace(/\s+/g, " ").slice(0, 32);
	const rect = (el) => el.getBoundingClientRect();
	const shown = (el) => { const r = rect(el); return r.width > 0 && r.height > 0 && getComputedStyle(el).visibility !== "hidden"; };
	const pen = document.createElement("canvas").getContext("2d");
	/** 글이 상자 안에 들어오는가. 선택창은 고른 글의 너비를 따로 잰다. */
	const clipped = (el) => {
		if (el.tagName === "SELECT") {
			const val = el.closest(".select-pick")?.querySelector(".select-val");
			if (val) return val.clientWidth > 0 && val.scrollWidth > val.clientWidth + 1;
			const cs = getComputedStyle(el); pen.font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
			const text = el.selectedOptions[0]?.textContent ?? "";
			return pen.measureText(text).width > el.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight) + 1;
		}
		// 아이콘만 있는 버튼(또는 현재 폭에서 라벨을 display:none 으로 숨긴 버튼)은 보이는 글이 없어 잘릴 것이 없다.
		return el.innerText.trim() !== "" && el.clientWidth > 0 && el.scrollWidth > el.clientWidth + 1;
	};
	const outside = (el, box) => { const r = rect(el), b = rect(box); return r.left < b.left - 0.5 || r.right > b.right + 0.5; };
	const out = { settingsTabs: [], listPopover: [], buttons: [], settingsInsets: { rows: 0, bad: [] } };
	/** 눈에 보이는 끝. 아이콘은 그림 상자 안쪽 빈칸을 빼고 선 두께의 절반(약 0.6px)을 더한다. */
	const ink = (el, side) => {
		const svg = el.tagName === "svg", ends = (svg ? [...el.querySelectorAll("path, circle, rect, line, polyline")] : [el]).map((part) => rect(part)[side]);
		return side === "left" ? Math.min(...ends) - (svg ? 0.6 : 0) : Math.max(...ends) + (svg ? 0.6 : 0);
	};
	const settingsInsets = (dialog, tab) => {
		const body = rect(dialog.querySelector(".settings-body")), gap = (label, left, right, max) => { if (Math.abs(left - right) > max) out.settingsInsets.bad.push(`${name(tab)}: ${label} ${left.toFixed(1)}/${right.toFixed(1)}`); };
		for (const card of dialog.querySelectorAll(".set-card")) {
			if (!shown(card)) continue;
			const c = rect(card);
			gap(`카드 ${name(card)}`, c.left - body.left, body.right - c.right, 1);
			for (const row of card.querySelectorAll(".set-row")) {
				const lead = row.querySelector(".set-ico svg"), ends = [...row.querySelectorAll(".select-chev svg, button, input.switch, .seg, .set-link")].filter(shown);
				if (!shown(row) || !lead || !ends.length) continue;
				out.settingsInsets.rows++;
				// 줄 끝의 알약 버튼은 면이 옅어 안으로 들어가 보이므로 6px 더 오른쪽에 선다(ADR 0150).
				const pill = row.querySelector(".set-trail > .control:last-child");
				gap(name(row), ink(lead, "left") - c.left - (pill && shown(pill) ? 6 : 0), c.right - Math.max(...ends.map((el) => ink(el, "right"))), 1.5);
			}
		}
	};
	const overflow = () => document.documentElement.scrollWidth - innerWidth;

	// 머리줄, 입력창, 답 행동 버튼(본문 화면)
	for (const el of document.querySelectorAll(".header-actions .icon-btn, #explainMenu summary, #send, .answer-actions .control, .chat-intro .pill")) {
		if (!shown(el)) continue;
		if (clipped(el)) out.buttons.push(`잘림 ${name(el)}`);
		const row = el.closest(".header-actions, .composer, .answer-actions, .chat-intro");
		if (row && outside(el, row)) out.buttons.push(`줄 밖 ${name(el)}`);
	}
	if (overflow() > 0) out.buttons.push(`문서 가로 넘침 ${overflow()}px`);

	// 대화 제목 줄(데스크톱, 대화 스레드가 열린 상태 포함): 갱신 시각과 버튼이 대화 창 안에 있고 서로, 제목과 겹치지 않고, 버튼은 눌려 찌그러지지 않고, 글은 잘리지 않는다.
	if (!matchMedia("(max-width:760px)").matches) {
		const ask = $("#sessionThreadBtn");
		if (ask && shown(ask)) { ask.click(); await wait(250); }
		const pane = $("#chatPane"), head = $("#chatPane .chat-head");
		if (!shown($("#threadClose"))) out.buttons.push("대화 제목 줄 검사: 스레드가 열린 상태를 만들지 못함");
		const items = [...head.querySelectorAll("#chatTitle, #chatSub, #threadClose, #refreshed, .header-actions .icon-btn")].filter((el) => shown(el));
		for (const el of items) {
			if (outside(el, pane)) out.buttons.push(`대화 제목 줄 밖 ${name(el)}`);
			if (el.matches(".icon-btn") && rect(el).width < 31.5) out.buttons.push(`대화 제목 줄 버튼 찌그러짐 ${name(el)} ${Math.round(rect(el).width)}px`);
			if (el.id !== "chatSub" && clipped(el)) out.buttons.push(`대화 제목 줄 글 잘림 ${name(el)}`);
		}
		items.sort((a, b) => rect(a).left - rect(b).left);
		for (let i = 1; i < items.length; i++) if (rect(items[i - 1]).right > rect(items[i]).left + 0.5) out.buttons.push(`대화 제목 줄 겹침 ${name(items[i - 1])} / ${name(items[i])}`);
		const order = items.map((el) => el.id).slice(-3).join(" ");
		if (order !== "refreshed refreshBtn threadClose") out.buttons.push(`대화 제목 줄 오른쪽 순서 ${order}`);
		// 열린 스레드는 닫지 않는다(앞뒤 검사가 같은 화면 상태를 쓴다).
	}

	// 사이드바(220px)와 목록 설정 팝오버. 한 화면 배치(760px 이하)에서는 세션 화면으로 넘어가 팝오버만 잰다.
	const mobile = matchMedia("(max-width:760px)").matches;
	// 모바일 화면 이동은 보이는 버튼만 누른다(숨은 버튼을 누르면 사용자가 못 가는 길을 재게 된다).
	const tap = (s) => { const el = $(s); if (!el?.offsetParent) throw new Error(`보이지 않는 버튼을 누르려 함: ${s}`); el.click(); };
	// 세션 화면은 헤더 제목을 눌러 연 계단의 세션 띠로 간다(ADR 0135).
	if (mobile && document.body.dataset.mobileView !== "sessions") { tap("#mobileLevel"); tap("#mobileStairs .stair.sessions"); }
	// 761~1000px 은 세션을 고른 뒤 세션 칸이 접힌 띠이고 펴면 두 장이 오른쪽으로 밀린다(ADR 0148). 사이드바와 팝오버는 편 뒤에 잰다.
	if (!mobile && document.body.classList.contains("side-collapsed")) { $("#sideToggle").click(); await wait(450); }
	if (side) {
		out.sidebar = [];
		document.body.style.setProperty("--side-size", "220px");
		await wait(150);
		const aside = $("aside");
		for (const el of aside.querySelectorAll(".filter-row .icon-btn, .filter-row > *, .search-row > *, .search-row .icon-btn, .sheet-head > *, #pickedProject .choice-name > *, .side-foot > .icon-btn, .current-head > *")) {
			if (!shown(el)) continue;
			if (outside(el, aside)) out.sidebar.push(`넘침 ${name(el)}`);
		}
		// 세션 장(ADR 0149): 고른 프로젝트 카드 바로 아래에서 시작해 왼쪽 12px 만 띄우고 목록을 끝까지 가린다. 내리면 목록이 다시 보이고 다시 고르면 올라온다.
		if (!mobile) {
			const stack = $("#sideStack"), layer = $("#sessionLayer"), sheet = $("#sessionSheet"), picked = $("#pickedProject");
			const near = (a, b) => Math.abs(a - b) <= 1;
			const covers = () => {
				const s = rect(sheet), k = rect(stack), p = rect(picked);
				if (!near(s.top, p.bottom) || !near(s.left, k.left + 12) || !near(s.right, k.right) || !near(s.bottom, k.bottom)) return `자리 위 ${s.top - p.bottom}, 왼쪽 ${s.left - k.left}, 오른쪽 ${k.right - s.right}, 아래 ${k.bottom - s.bottom}`;
				for (let y = k.top + 4; y < k.bottom - 4; y += 24) if (!layer.contains(document.elementFromPoint(k.left + k.width / 2, y))) return `목록이 y ${Math.round(y - k.top)} 에서 비침`;
				return "";
			};
			if (covers()) out.sidebar.push(`세션 장이 목록을 다 가리지 않음: ${covers()}`);
			$("#sheetBack").click(); await wait(450);
			const first = $("#projectList .choice");
			if (getComputedStyle(sheet).visibility !== "hidden" || !first || !$("#projectPane").contains(document.elementFromPoint(rect(first).left + 20, rect(first).top + 20))) out.sidebar.push("세션 장을 내려도 프로젝트 목록이 안 보임");
			first?.click(); await wait(450);
			if (covers()) out.sidebar.push(`다시 고른 뒤 세션 장이 목록을 다 가리지 않음: ${covers()}`);
			// 세 칸이 모두 창 안에 있고 대화 칸이 290px 이상이다(좁은 창은 함께 좁아진다).
			const chat = rect($("#chatPane"));
			if (chat.right > innerWidth + 0.5 || chat.width < 290) out.sidebar.push(`대화 칸이 잘림: 오른쪽 ${chat.right - innerWidth}, 너비 ${chat.width}`);
		}
		for (const el of aside.querySelectorAll(".pane-label")) if (shown(el) && clipped(el)) out.sidebar.push(`잘림 ${name(el)}`);
		// 쌓임(ADR 0148): 편 세션 칸은 어느 너비에서도 작업 장보다 아래층이고, 작업 장은 세션 칸 오른쪽 끝에서 14px 둥근 모서리로 시작한다.
		const sheet = $("#workspace"), z = (el) => Number(getComputedStyle(el).zIndex) || 0;
		if (Math.abs(rect(sheet).left - rect(aside).right) > 1 || z(sheet) <= z(aside) || getComputedStyle(sheet).borderTopLeftRadius !== "14px") out.sidebar.push(`작업 장이 세션 칸 위에 쌓이지 않음: 세션 끝 ${rect(aside).right}, 작업 시작 ${rect(sheet).left}, 층 ${z(aside)}/${z(sheet)}`);
		// 아래 줄(ADR 0147, 0149): 로고는 왼쪽 16px 선에서 시작하고, 검색, 사전, 설정, 접기는 그 순서로 오른쪽 16px 선에서 끝난다.
		const foot = ["#sideHome .logo", "#searchToggle", "#reviewBtn", "#settingsBtn", "#sideToggle"].map($);
		if (!mobile) {
			const box = rect(aside), mid = (el) => rect(el).top + rect(el).height / 2;
			if (!foot.every(shown)) out.sidebar.push("아래 줄의 로고, 검색, 사전, 설정, 접기 중 안 보이는 것이 있음");
			else if (Math.abs(rect(foot[0]).left - box.left - 16) > 1 || Math.abs(box.right - rect(foot[4]).right - 16) > 1 || foot.some((el, i) => i && rect(foot[i - 1]).right > rect(el).left)) out.sidebar.push(`아래 줄 자리 ${foot.map((el) => Math.round(rect(el).left - box.left)).join(", ")}, 접기 오른쪽 ${box.right - rect(foot[4]).right}`);
			else if (Math.max(...foot.map(mid)) - Math.min(...foot.map(mid)) > 1) out.sidebar.push("아래 줄 세로 중심이 어긋남");
		}
	}
	// 검색칸은 검색 버튼을 눌러야 보이고 목록 설정 버튼은 그 안에 있다(ADR 0128).
	$(mobile ? "#mobileSearchBtn" : "#searchToggle").click();
	$("#listMenu").open = true;
	await wait(100);
	const pop = $(".list-pop"), aside = $("aside");
	if (outside(pop, aside)) out.listPopover.push(`팝오버가 사이드바 밖 (${Math.round(rect(pop).left)}..${Math.round(rect(pop).right)} / ${Math.round(rect(aside).left)}..${Math.round(rect(aside).right)})`);
	for (const el of pop.querySelectorAll("label, select, legend, .seg label, .pop-row > span")) {
		if (!shown(el)) continue;
		if (clipped(el)) out.listPopover.push(`잘림 ${name(el)}`);
		if (outside(el, pop)) out.listPopover.push(`팝오버 밖 ${name(el)}`);
	}
	$(mobile ? "#mobileSearchBtn" : "#searchToggle").click();
	if (side) document.body.style.removeProperty("--side-size");
	// 현재 세션 카드(카드 전체가 버튼)를 누르면 열려 있던 대화로 돌아간다(ADR 0129).
	if (mobile) tap("#currentOpen");

	// 설정창 탭 6개: 이름 잘림, 고른 탭이 탭 줄 안에 보임, 설정창과 문서 가로 넘침, 칸마다 버튼과 선택창 글 잘림, 탭 전환과 펼침에도 창 외곽 높이와 위치가 고정됨
	$(mobile ? "#mobileSettings" : "#settingsBtn").click();
	await wait(200);
	const dialog = $("#settings"), bar = dialog.querySelector(".settings-tabs");
	const heights = [], tops = [];
	for (const tab of bar.querySelectorAll("[role=tab]")) {
		tab.click();
		await wait(120);
		const dr = rect(dialog);
		heights.push(Math.round(dr.height * 10) / 10);
		tops.push(Math.round(dr.top * 10) / 10);
		if (tab.id === "tabDocent") {
			const prefs = $("#preferences");
			if (prefs) { prefs.open = !prefs.open; await wait(60); heights.push(Math.round(rect(dialog).height * 10) / 10); tops.push(Math.round(rect(dialog).top * 10) / 10); prefs.open = false; }
		}
		settingsInsets(dialog, tab);
		if (clipped(tab)) out.settingsTabs.push(`잘림 ${name(tab)}`);
		if (outside(tab, bar)) out.settingsTabs.push(`탭 줄 밖 ${name(tab)}`);
		const pane = document.getElementById(tab.getAttribute("aria-controls"));
		for (const el of pane.querySelectorAll("button, .control, select, summary")) {
			if (!shown(el)) continue;
			if (clipped(el)) out.buttons.push(`잘림 ${name(tab)}: ${name(el)}`);
			if (outside(el, pane)) out.buttons.push(`칸 밖 ${name(tab)}: ${name(el)}`);
		}
	}
	out.settingsHeightSpreadPx = Math.round((Math.max(...heights) - Math.min(...heights)) * 10) / 10;
	out.settingsTopSpreadPx = Math.round((Math.max(...tops) - Math.min(...tops)) * 10) / 10;
	out.settingsIconCount = dialog.querySelectorAll(".set-ico svg[data-icon], .settings-tabs svg[data-icon]").length;
	for (const el of dialog.querySelectorAll(".profile-row > *")) if (shown(el) && (clipped(el) || outside(el, dialog))) out.buttons.push(`프로필 줄 ${name(el)}`);
	if (dialog.scrollWidth > dialog.clientWidth + 1) out.settingsTabs.push(`설정창 가로 넘침 ${dialog.scrollWidth - dialog.clientWidth}px`);
	if (overflow() > 0) out.settingsTabs.push(`문서 가로 넘침 ${overflow()}px`);
	bar.querySelector("[role=tab]").click();
	return out;
}

/** 페이지 안에서 실행된다. 세 칸 이름 앞 아이콘(ADR 0135): 보이는 칸마다 아이콘 이름과 크기, 번호(::before) 없음. 이미 고른 칸의 글자색이 --ink-soft 이고 흐리지 않음(opacity 1). */
function paneIcons() {
	const probe = document.createElement("span");
	probe.style.cssText = "position:absolute;color:var(--ink-soft)"; document.body.append(probe);
	const soft = getComputedStyle(probe).color; probe.remove();
	const icons = [];
	for (const id of ["sessionsTitle", "flowTitle", "chatTitle"]) {
		const el = document.getElementById(id), svg = el.querySelector(":scope > svg[data-icon]");
		if (!el.getBoundingClientRect().width) continue;
		const cs = getComputedStyle(el);
		icons.push({ id, icon: svg?.dataset.icon ?? null, size: svg ? Math.round(svg.getBoundingClientRect().width) : 0, noNumber: getComputedStyle(el, "::before").content === "none", doneOk: el.dataset.state !== "done" || (cs.color === soft && cs.opacity === "1") });
	}
	return icons;
}
const paneStates = `["#sessionsTitle", "#flowTitle", "#chatTitle"].map((s) => document.querySelector(s).dataset.state || "-").join(" ")`;

/** 페이지 안에서 실행된다. 지금 보이는 버튼, 배지, 칩을 모아 한가운데 좌표와 기본 상태의 글자, 바탕 대비를 낸다(바탕은 조상의 반투명 면을 겹쳐 계산). */
function hoverTargets() {
	const pen = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
	const rgba = (s) => { pen.clearRect(0, 0, 1, 1); pen.fillStyle = "#000"; pen.fillStyle = s; pen.fillRect(0, 0, 1, 1); const d = pen.getImageData(0, 0, 1, 1).data; return [d[0], d[1], d[2], d[3] / 255]; };
	const over = (t, b) => [0, 1, 2].map((i) => t[i] * t[3] + b[i] * (1 - t[3])).concat(1);
	const lum = (c) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]); };
	const ratio = (a, b) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
	window.__hoverRatio = (el) => {
		const chain = [];
		for (let n = el; n?.nodeType === 1; n = n.parentElement) { const c = rgba(getComputedStyle(n).backgroundColor); if (c[3] > 0) chain.push(c); if (c[3] >= 1) break; }
		let bg = chain.at(-1)?.[3] >= 1 ? [0, 0, 0, 1] : rgba(getComputedStyle(document.body).backgroundColor);
		for (const c of chain.reverse()) bg = over(c, bg);
		// 로고 버튼은 글이 없고 점(.logo)이 버튼과 다른 제 색이라 그 색을 잰다(ADR 0148).
		return Math.round(ratio(over(rgba(getComputedStyle(el.querySelector(":scope > .logo") ?? el).color), bg), bg) * 100) / 100;
	};
	const lab = (c) => { const [r, g, b] = c.slice(0, 3).map((v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }), f = (t) => t > 0.008856 ? Math.cbrt(t) : 7.787 * t + 16 / 116; const x = f((0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047), y = f(0.2126 * r + 0.7152 * g + 0.0722 * b), z = f((0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883); return [116 * y - 16, 500 * (x - y), 200 * (y - z)]; };
	const apart = (a, b) => Math.hypot(...lab(a).map((v, i) => v - lab(b)[i]));
	const faceOf = (el) => { const chain = []; for (let n = el; n?.nodeType === 1; n = n.parentElement) { const c = rgba(getComputedStyle(n).backgroundColor); if (c[3] > 0) chain.push(c); if (c[3] >= 1) break; } return chain.reverse().reduce((b, c) => over(c, b), [0, 0, 0, 1]); };
	/** 강조색 호버 면 위에서 제 색을 고집하는 아이콘과 글(ADR 0150). 로고는 따로 뒤집는다. */
	window.__hoverStray = (el) => {
		if (!el.matches("button, summary") || el.id === "sideHome" || el.disabled) return "";
		const cs = getComputedStyle(el), root = getComputedStyle(document.documentElement), on = rgba(cs.backgroundColor);
		if (![root.getPropertyValue("--accent"), root.getPropertyValue("--accent-strong")].some((v) => { const probe = document.createElement("i"); probe.style.color = v; document.body.append(probe); const c = rgba(getComputedStyle(probe).color); probe.remove(); return apart(c, on) < 1; })) return "";
		return [...el.querySelectorAll("svg, span")].some((n) => n.getBoundingClientRect().width && getComputedStyle(n).color !== cs.color) ? "아이콘이나 글이 호버 글자색과 다름" : "";
	};
	/** 버튼 면이 둘러싼 면에 묻혀 안 보이는 버튼(ADR 0150). 면이 없는 버튼과 테두리가 있는 버튼은 빼고 잰다. */
	const buried = (el) => {
		if (!el.matches(".icon-btn, .control, .pill, .send, .host-chip, .explain-menu summary")) return "";
		const cs = getComputedStyle(el); if (!rgba(cs.backgroundColor)[3] || rgba(cs.borderTopColor)[3] && parseFloat(cs.borderTopWidth)) return "";
		const d = apart(faceOf(el), faceOf(el.parentElement)); return d < 2 ? `면이 묻힘(색 차이 ${d.toFixed(1)})` : "";
	};
	let style = document.getElementById("hover-probe");
	if (!style) { style = document.createElement("style"); style.id = "hover-probe"; style.textContent = "*, *::before, *::after { transition:none !important; animation:none !important }"; document.head.append(style); }
	document.querySelectorAll("[data-hover-probe]").forEach((n) => delete n.dataset.hoverProbe);
	const out = [];
	for (const el of document.querySelectorAll("button, summary, a[href], [role=tab], .seg label, .chip, .crumb, .cat, .badge, .sess-code")) {
		const r = el.getBoundingClientRect();
		if (r.width < 4 || r.height < 4 || r.bottom < 0 || r.top > innerHeight || r.right < 0 || r.left > innerWidth || +getComputedStyle(el).opacity === 0) continue;
		const x = r.left + r.width / 2, y = r.top + r.height / 2, hit = document.elementFromPoint(x, y);
		if (!hit || !(el === hit || el.contains(hit))) continue;
		el.dataset.hoverProbe = String(out.length);
		out.push({ x, y, base: window.__hoverRatio(el), buried: buried(el), name: (el.id ? `#${el.id}` : `${el.tagName.toLowerCase()}.${[...el.classList].join(".")}`).slice(0, 40) });
	}
	return out;
}

/** 색 테마 x 라이트와 다크마다 지금 화면의 버튼, 배지, 칩에 실제 마우스를 올려 호버 대비가 기본보다 떨어지는지 잰다(ADR 0130). */
async function hoverMeasure(tab, where, into) {
	for (const palette of ["docent-purple", "tokyo-night", "gruvbox"]) for (const theme of ["light", "dark"]) {
		await tab.evaluate(`(() => { const d = document.documentElement; d.dataset.palette = ${JSON.stringify(palette)}; d.dataset.theme = ${JSON.stringify(theme)}; })()`);
		const targets = await tab.evaluate(`(${hoverTargets.toString()})()`);
		for (const [i, target] of targets.entries()) {
			await tab.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: target.x, y: target.y, button: "none" });
			const hover = await tab.evaluate(`(() => { const el = document.querySelector('[data-hover-probe="${i}"]'); return el ? window.__hoverRatio(el) : null; })()`);
			if (hover === null) continue;
			const stray = await tab.evaluate(`window.__hoverStray(document.querySelector('[data-hover-probe="${i}"]'))`);
			for (const bad of [stray, target.buried]) if (bad) into.worse.push(`${where} ${palette}/${theme} ${target.name} ${bad}`);
			into.samples++; into.min = Math.min(into.min, hover);
			if (hover < Math.min(target.base, 4.5) - 0.05) into.worse.push(`${where} ${palette}/${theme} ${target.name} ${target.base} > ${hover}`);
		}
		// 마우스를 칸 머리에 두면 설명 말풍선(ADR 0150)이 떠서 다음 측정의 글 너비에 섞인다. 왼쪽 아래 끝으로 치운다.
		await tab.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 1, y: 899, button: "none" });
	}
	await tab.evaluate(`(() => { const d = document.documentElement; delete d.dataset.palette; delete d.dataset.theme; document.getElementById("hover-probe")?.remove(); })()`);
}

async function until(check, label, ms = 15_000) {
	const deadline = Date.now() + ms;
	for (;;) {
		if (await check().catch(() => false)) return;
		if (Date.now() > deadline) throw new Error(`시간 안에 준비되지 않았어요: ${label}`);
		await delay(100);
	}
}

async function freePort() {
	const probe = createServer();
	probe.listen(0, "127.0.0.1");
	await once(probe, "listening");
	const { port } = probe.address();
	await new Promise((res) => probe.close(res));
	return port;
}

/** Chrome DevTools Protocol 최소 클라이언트. Node 22 의 내장 WebSocket 을 쓴다. */
async function connect(url) {
	const ws = new WebSocket(url);
	const pending = new Map();
	let seq = 0;
	ws.onmessage = (event) => {
		const message = JSON.parse(event.data);
		const waiter = pending.get(message.id);
		if (!waiter) return;
		pending.delete(message.id);
		message.error ? waiter.rej(new Error(message.error.message)) : waiter.res(message.result);
	};
	await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(new Error("Chrome 에 연결하지 못했어요.")); });
	const send = (method, params = {}) => new Promise((res, rej) => { const id = ++seq; pending.set(id, { res, rej }); ws.send(JSON.stringify({ id, method, params })); });
	// userGesture: 화면에서 누른 것처럼 사용자 동작으로 친다(휴대폰 뒤로 항목은 사용자 동작 안에서만 쌓인다, ADR 0129).
	const evaluate = async (expression) => {
		const result = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture: true });
		if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
		return result.result.value;
	};
	return { send, evaluate, close: () => ws.close() };
}

async function main() {
	if (!CHROME) throw new Error("Chrome 을 찾지 못했어요. CHROME_BIN 에 Chrome 또는 Chromium 실행 파일 경로를 넣어 주세요.");
	const home = await mkdtemp(join(tmpdir(), "docent-design-"));
	const children = [];
	try {
		const session = join(home, ".claude/projects/project/session.jsonl");
		await mkdir(dirname(session), { recursive: true });
		await mkdir(join(home, "state"));
		await writeFile(session, `${JSON.stringify({ type: "user", uuid: "u1", cwd: "/project", timestamp: "2026-01-01T00:00:00Z", message: { role: "user", content: "디자인 검사용 세션" } })}\n`);
		// 검사하는 컴퓨터의 OS 언어가 결과를 바꾸지 않게 언어를 늘 적어 둔다(ADR 0095 5절 2).
		await writeFile(join(home, "state/config.json"), `${JSON.stringify({ language: LANGUAGE })}\n`);
		const port = await freePort();
		// OMP_BIN=/usr/bin/false 라 현재 세션 머리의 이름과 설명(ADR 0104) 요청은 모델을 부르지 않고 바로 실패해 원래 제목으로 잰다.
		const server = spawn(process.env.DOCENT_BIN, ["serve"], { cwd: root, env: { ...process.env, DOCENT_NO_KEYRING: "1", HOME: home, DOCENT_HOME: join(home, "state"), DOCENT_HOST: "127.0.0.1", DOCENT_PORT: String(port), DOCENT_PEERS: "", DOCENT_ON_LISTEN: "", TYPESAFE_API_KEY: "", OMP_BIN: "/usr/bin/false", CLAUDE_BIN: "", CODEX_BIN: "" }, stdio: ["ignore", "pipe", "ignore"] });
		children.push(server);
		let log = "";
		server.stdout.on("data", (chunk) => { log += chunk; });
		await until(async () => log.includes(`docent: http://127.0.0.1:${port}/`), "도슨트 서버");
		const [{ id: sessionId }] = await (await fetch(`http://127.0.0.1:${port}/api/sessions`)).json();
		const savedRows = Array.from({ length: 6 }, (_, i) => {
			const label = i % 2 === 0 ? SAMPLE.cardTitle : SAMPLE.headline.repeat(2);
			return {
				sessionId, ts: `2026-01-02T00:00:0${i}Z`, question: `${SAMPLE.cardTitle} ${i + 1}`,
				focus: { label: `${label} ${i + 1}`, text: `${label} ${i + 1}` }, answer: { headline: SAMPLE.headline, explain: SAMPLE.explain },
			};
		});
		// 바이브코딩 사전의 단어 카드(ADR 0143): 핵심 단어가 저장된 문답 몇 개. 풀이 길이를 섞어 줄 수로 맞춘 카드 높이를 잰다.
		// 검사하는 세션의 대화 문답 수(4개, 스크롤 뒤 6개)가 바뀌지 않도록 목록에 없는 세션 id 로 둔다.
		const keywordRows = ["WebSocket", "Docker", "CI", "push", "Rust", "API"].map((term, i) => ({
			sessionId: "design-review-sample", ts: `2026-01-03T00:00:0${i}Z`, question: `${term} 이 뭐예요?`, answer: { headline: SAMPLE.headline, explain: SAMPLE.explain, raw: SAMPLE.explain },
			keywords: [{ term, gloss: i % 2 ? "짧은 풀이예요." : "브라우저와 서버가 연결을 끊지 않고 양방향으로 실시간 메시지를 주고받는 통신 방식이에요." }],
		}));
		// 단어의 쉬운 풀이(ADR 0152). 검사에서는 모델을 부르지 않아, 뜻이 둘인 풀이를 저장해 두고 상세 화면을 잰다.
		const sense = (name) => ({ name, easy: SAMPLE.headline, heard: SAMPLE.cardTitle, means: SAMPLE.headline.repeat(2), mixup: SAMPLE.headline });
		await writeFile(join(home, "state/glossary.json"), JSON.stringify(Object.fromEntries(["websocket", "docker", "ci", "push", "rust", "api"].map((key) => [`${LANGUAGE}:default:${key}`, { term: key, senses: [sense(SAMPLE.cardTitle), sense(SAMPLE.headline)], known: 1, ts: "2026-01-03T00:00:00Z" }]))));
		await writeFile(join(home, "state/questions.jsonl"), [...savedRows, ...keywordRows].map((row) => JSON.stringify(row)).join("\n") + "\n");

		const profile = join(home, "chrome");
		const chrome = spawn(CHROME, ["--headless=new", `--user-data-dir=${profile}`, "--remote-debugging-port=0", "--no-first-run", "--no-default-browser-check", `--window-size=${VIEWPORT.width},${VIEWPORT.height}`, "about:blank"], { stdio: "ignore" });
		children.push(chrome);
		const portFile = join(profile, "DevToolsActivePort");
		await until(async () => /^\d+\n/.test(await readFile(portFile, "utf8")), "Chrome");
		const devPort = (await readFile(portFile, "utf8")).split("\n")[0];
		const page = (await (await fetch(`http://127.0.0.1:${devPort}/json/list`)).json()).find((target) => target.type === "page");
		const tab = await connect(page.webSocketDebuggerUrl);
		try {
			await tab.send("Emulation.setDeviceMetricsOverride", { ...VIEWPORT, deviceScaleFactor: 1, mobile: false });
			// 표본은 오래된 세션 하나뿐이라 기본 필터(기간 30일, 끝난 세션 숨기기)에 걸려 목록이 비어 버린다. 처음 한 번 모두 보이게 저장하고 다시 연다.
			// 세션이 하나면 드릴다운의 모든 단계가 선택지 하나라 저절로 지나가 세션 카드(.sess)가 바로 보인다(ADR 0085).
			await tab.send("Page.navigate", { url: `http://127.0.0.1:${port}/` });
			await delay(1_000);
			const lang = await tab.evaluate("document.documentElement.lang");
			if (lang !== LANGUAGE) throw new Error(`화면 언어가 ${LANGUAGE} 가 아니라 ${lang} 예요.`);
			await tab.evaluate(`try { localStorage.setItem("docent.sessionHideEnded", "0"); localStorage.setItem("docent.sessionPeriod", "all"); localStorage.setItem("docent.welcomeDone", "1"); localStorage.setItem("docent.stepsGuideDone", "1"); location.reload(); } catch {}`);
			await until(() => tab.evaluate(`!!document.querySelector("#projectList .choice")`), "프로젝트 목록");
			// 칸 이름 아이콘과 칸 머리 상태(ADR 0130, 0135): 세션 미선택, 세션 선택 뒤, 대화 연 뒤.
			const steps = { icons: await tab.evaluate(`(${paneIcons.toString()})()`), states: [await tab.evaluate(paneStates)] };
			await tab.evaluate(`document.querySelector("#projectList .choice").click()`);
			await until(() => tab.evaluate(`!!document.querySelector("#sessions .sess")`), "세션 장");
			await tab.evaluate(`document.querySelector("#sessions .sess").click()`);
			await until(() => tab.evaluate(`!!document.querySelector("#sessionThreadBtn") && !document.querySelector("#sessionThreadBtn").closest("[hidden]")`), "세션 열기");
			steps.states.push(await tab.evaluate(paneStates));
			// 세션을 고르기 전에는 작업 칸이 닫혀 있어 그 아이콘은 지금 잰다. 고른 칸은 상태가 done 이라 글자색도 함께 잰다.
			for (const one of await tab.evaluate(`(${paneIcons.toString()})()`)) { const at = steps.icons.findIndex((b) => b.id === one.id); if (at < 0) steps.icons.push(one); else if (!one.doneOk) steps.icons[at] = one; }
			await tab.evaluate(`document.querySelector("#sessionThreadBtn").click()`);
			await until(() => tab.evaluate(`!document.querySelector("#q").disabled && !document.querySelector("#chatBody").closest("[hidden]")`), "대화 입력창");
			steps.states.push(await tab.evaluate(paneStates));
			// 세션을 고르면 세션 칸이 저절로 접힌다(ADR 0130). 호버는 세 칸이 다 보이게 편 뒤, 본문 화면과 설정창에서 잰다.
			await until(() => tab.evaluate(`!document.body.classList.contains("side-folding")`), "세션 칸 접힘");
			await tab.evaluate(`if (document.body.classList.contains("side-collapsed")) document.querySelector("#sideToggle").click()`);
			await delay(400);
			const motion = await tab.evaluate(`(${motionMeasure.toString()})()`);
			const hover = { samples: 0, min: Infinity, worse: [] };
			await hoverMeasure(tab, "본문", hover);
			await tab.evaluate(`document.querySelector("#settingsBtn").click()`);
			await delay(450); // 드로어가 다 들어온 뒤 잰다.
			await hoverMeasure(tab, "설정창", hover);
			await tab.evaluate(`document.querySelector("#settings").close()`);
			// 휴대폰 크기의 입력창 버튼, 더보기 메뉴, 바로 질문 메뉴(ADR 0150)
			await tab.send("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: false });
			await delay(400);
			for (const menu of ["#mobileMenu", "#explainMenu"]) {
				await tab.evaluate(`document.querySelector("${menu}").open = true`);
				await delay(100);
				await hoverMeasure(tab, `휴대폰 ${menu}`, hover);
				await tab.evaluate(`document.querySelector("${menu}").open = false`);
			}
			await tab.send("Emulation.setDeviceMetricsOverride", { ...VIEWPORT, deviceScaleFactor: 1, mobile: false });
			await delay(300);
			await tab.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
			// 넓은 창에서 세션 칸을 접어 둔 기기도 휴대폰 크기에서는 목록이 보여야 한다.
			await tab.evaluate(`localStorage.setItem("docent.side", "0")`);
			await tab.send("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: false });
			await tab.evaluate(`new Promise((r) => setTimeout(r, 100))`);
			if (await tab.evaluate(`localStorage.removeItem("docent.side"), getComputedStyle(document.querySelector("#sideStack")).display === "none"`)) throw new Error("세션 칸을 접어 둔 기기의 모바일 화면에서 세션 목록이 숨어요.");
			// 모바일 화면 이동은 보이는 버튼만 누른다(ADR 0129).
			// 윗단계로는 헤더 제목을 눌러 연 계단의 띠로 간다(ADR 0135).
			await tab.evaluate(`window.tap = (s) => { const el = document.querySelector(s); if (!el?.offsetParent) throw new Error("보이지 않는 버튼을 누르려 함: " + s + " (화면 " + document.body.dataset.mobileView + ", " + innerWidth + "x" + innerHeight + ")"); el.click(); };
				window.goStep = (step) => { if (document.body.dataset.mobileView === step) return; tap("#mobileLevel"); tap("#mobileStairs .stair." + step); }; goStep("sessions")`);
			const auxFontOk = await tab.evaluate(`(() => {
				const switches = [...document.querySelectorAll(".sess-switch")];
				return switches.length > 0 && switches.every((sw) => getComputedStyle(sw).fontSize === "12px");
			})()`);
			if (!auxFontOk) throw new Error("모바일 보조 스위치(작업 중만 보기) 글자 크기가 12px 이 아니에요.");
			if (process.env.DESIGN_SHOTS) await shot(tab, `${process.env.DESIGN_SHOTS}${LANGUAGE}-390x844-sessions.webp`);
			await tab.evaluate(`tap("#currentOpen")`);
			await until(() => tab.evaluate(`document.querySelectorAll("#log .q").length === 4 && document.querySelectorAll("#log .a .ex > *").length >= 4`), "최신순 첫 묶음 문답 4개");
			const chatFeed = await tab.evaluate(`(async () => {
				const wait = (ms) => new Promise((r) => setTimeout(r, ms));
				const noPastSection = !document.querySelector(".past-threads");
				const sortBtn = document.querySelector("#chatSortBtn");
				const sortPillOk = !!sortBtn && sortBtn.getBoundingClientRect().height <= 30 && getComputedStyle(sortBtn).fontSize === "12px";
				const qsBefore = [...document.querySelectorAll("#log .q .q-text")].map((n) => n.textContent.trim());
				const newestFirst = qsBefore.length === 4 && qsBefore[0].endsWith("6") && qsBefore[1].endsWith("5");
				// 모바일 1행 프롬프트 창: 좌측 바로 질문 아이콘 버튼, 입력칸, 전송 버튼이 한 줄에 선다.
				const cy = (el) => { const r = el.getBoundingClientRect(); return r.top + r.height / 2; };
				const quick = document.querySelector("#explainMenu summary"), q = document.querySelector("#q"), send = document.querySelector("#send");
				const ys = [cy(quick), cy(q), cy(send)];
				const singleRowComposer = quick.innerText.trim() === "" && Math.max(...ys) - Math.min(...ys) <= 1.5;
				// 스크롤하면 아래 과거 문답 나머지 2개가 추가로 생성된다.
				const log = document.querySelector("#log");
				log.scrollTop = log.scrollHeight;
				await wait(250);
				const qsAfter = [...document.querySelectorAll("#log .q .q-text")].map((n) => n.textContent.trim());
				const lazyLoaded = qsAfter.length === 6 && qsAfter[5].endsWith("1");
				log.scrollTop = 0;
				await wait(60);
				return { ok: noPastSection && sortPillOk && newestFirst && singleRowComposer && lazyLoaded, noPastSection, sortPillOk, newestFirst, singleRowComposer, ys, lazyLoaded, before: qsBefore.length, after: qsAfter.length };
			})()`);
			if (!chatFeed.ok) throw new Error(`모바일 1행 입력창, 최신순 정렬 알약, 또는 과거 대화 스크롤 지연 생성이 맞지 않아요: ${JSON.stringify(chatFeed)}`);
			if (process.env.DESIGN_SHOTS) await shot(tab, `${process.env.DESIGN_SHOTS}${LANGUAGE}-390x844-past.webp`);
			const menuOk = await tab.evaluate(`(async () => {
				const wait = (ms) => new Promise((r) => setTimeout(r, ms));
				const menu = document.querySelector("#mobileMenu");
				menu.querySelector("summary").click();
				await wait(80);
				const items = [...menu.querySelectorAll(".mobile-menu-item")];
				const ok = menu.open && items.length === 3 && items.every((b) => b.getBoundingClientRect().height >= 40 && b.scrollWidth <= b.clientWidth + 1);
				return ok;
			})()`);
			if (!menuOk) throw new Error("모바일 상단 햄버거 메뉴 항목이 보이지 않거나 잘려요.");
			await tab.evaluate(`document.querySelector("#mobileSettings").click(); document.querySelector("#tabGeneral").click()`);
			const sizes = await tab.evaluate(`(() => {
				const select = document.querySelector("#contentSize");
				const options = [...select.options].filter((o) => !o.hasAttribute("data-legacy")).map((o) => o.value).join(",");
				const mobileDefault = getComputedStyle(document.body).fontSize === "15px";
				const titleSize = getComputedStyle(document.querySelector("#settingsTitle")).fontSize === "15px";
				const valNode = select.closest(".select-pick")?.querySelector(".select-val");
				const valSize = valNode ? getComputedStyle(valNode).fontSize === "14px" : false;
				select.value = "17"; select.dispatchEvent(new Event("change"));
				const applied = options === "13,14,15,17,19" && mobileDefault && titleSize && valSize && getComputedStyle(document.body).fontSize === "17px" && getComputedStyle(document.querySelector("#settings")).fontSize === "14px" && getComputedStyle(select).fontSize === "14px";
				localStorage.removeItem("docent.contentSize");
				select.value = "15"; select.dispatchEvent(new Event("change"));
				localStorage.removeItem("docent.contentSize");
				document.querySelector("#settings").close();
				return applied;
			})()`);
			if (!sizes) throw new Error("선택한 본문 크기 프리셋 또는 모바일 설정창의 글자 단계가 맞지 않아요.");
			await tab.send("Emulation.setDeviceMetricsOverride", { ...VIEWPORT, deviceScaleFactor: 1, mobile: false });
			await tab.evaluate(`
				if (document.body.classList.contains("side-collapsed")) document.querySelector("#sideToggle").click();
				// 세션 전체 대화가 이미 열려 있으면 버튼이 숨어 있다. 보일 때만 누른다.
				if (document.querySelector("#sessionThreadBtn").offsetParent) document.querySelector("#sessionThreadBtn").click();
				document.querySelector("#log").replaceChildren();
			`);
			await delay(400);
			const metrics = await tab.evaluate(`(${pageMeasure.toString()})(${JSON.stringify(SAMPLE)})`);
			Object.assign(metrics, { steps, hover });
			metrics.motion = motion;
			metrics.layout = [];
			metrics.drawers = [];
			for (const [width, height] of LAYOUT_SIZES) {
				await tab.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
				await delay(200);
				const sizeKey = `${width}x${height}`;
				if (process.env.DESIGN_SHOTS) await shot(tab, `${process.env.DESIGN_SHOTS}${LANGUAGE}-${sizeKey}.webp`);
				metrics.layout.push({ size: sizeKey, ...(await tab.evaluate(`(${layoutMeasure.toString()})(${width > 760})`)) });
				metrics.drawers.push(await tab.evaluate(`(${drawerMeasure.toString()})("settings")`)); // layoutMeasure 가 설정창을 연 채 끝난다.
				if (process.env.DESIGN_SHOTS) {
					await tab.evaluate(`document.querySelector(${JSON.stringify(width <= 760 ? "#mobileSettings" : "#settingsBtn")}).click()`);
					await delay(200);
					await shot(tab, `${process.env.DESIGN_SHOTS}${LANGUAGE}-${sizeKey}-settings.webp`);
				}
				await tab.evaluate(`document.querySelector("#settings").close()`);
			}
			metrics.review = [];
			for (const [width, height] of [[1280, 800], [390, 844]]) {
				await tab.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
				await delay(200);
				metrics.review.push({ size: `${width}x${height}`, ...(await tab.evaluate(`(${reviewMeasure.toString()})()`)) });
				metrics.drawers.push(await tab.evaluate(`(${drawerMeasure.toString()})("review")`));
				if (process.env.DESIGN_SHOTS) await shot(tab, `${process.env.DESIGN_SHOTS}${LANGUAGE}-${width}x${height}-review.webp`);
				await tab.evaluate(`document.querySelector("#reviewClose").click()`);
				await delay(100);
			}
			// 모바일 규칙은 예전처럼 표본 답 없이 잰다.
			await tab.evaluate(`document.querySelector("#log").replaceChildren()`);
			metrics.mobile = { samples: [] };
			for (const [width, height] of [[320, 568], [390, 844], [390, 420], [700, 844]]) {
				await tab.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
				await delay(150);
				for (const view of ["sessions", "work", "chat"]) {
					// 세션은 헤더의 세션 버튼, 작업과 대화는 현재 세션 카드로 돌아간 뒤 헤더 작업 버튼이나 작업 목록 끝의 세션 전체 대화 버튼(ADR 0129). 아래 버튼 바는 없다.
					await tab.evaluate(`(() => {
						const at = () => document.body.dataset.mobileView;
						if (${JSON.stringify(view)} === "sessions") { goStep("sessions"); return; }
						if (at() === "sessions") tap("#currentOpen");
						if (${JSON.stringify(view)} === "work" && at() === "chat") goStep("work");
						if (${JSON.stringify(view)} === "chat" && at() === "work") tap("#flow .flow-all");
					})()`);
					await delay(60);
					const sample = await tab.evaluate(`(() => {
						const view = document.body.dataset.mobileView, $ = (s) => document.querySelector(s), rect = (el) => el.getBoundingClientRect();
						const pane = rect($(view === "sessions" ? "aside" : "main"));
						const topBar = $("#mobileTopBar"), menuBtn = $("#mobileMenu > summary"), barH = rect($(".mobile-front")).height;
						// 닫힌 헤더(ADR 0135, 0148): 세 화면 모두 로고와 제목 버튼(이름 15px, 부제 13px 한 줄, 아래 꺾쇠)이 더보기 왼쪽에 있다.
						const level = $("#mobileLevel"), sub = $("#mobileSub");
						const lead = [$("#mobileHomeBtn"), level];
						const leadShown = lead.every((el) => !!el.offsetParent) && $("#mobileTitle").textContent.trim() !== "";
						const pathOk = getComputedStyle($("#mobileTitle")).fontSize === "15px" && getComputedStyle(sub).fontSize === "13px" && sub.textContent.trim() !== "" && Math.round(rect(sub).height) <= 20
							&& level.getAttribute("aria-expanded") === "false" && !!level.querySelector(".mobile-down")?.getBoundingClientRect().width && $("#mobileStairs").inert && rect(level).right <= rect(menuBtn).left + 1;
						// 헤더 버튼의 누르는 자리: 제목 버튼은 높이 44px 이상, 맨 오른쪽 더보기 버튼은 가운데에서 상하좌우 21.5px(44px 정사각) 안의 점이 모두 그 버튼에 닿는다(::before 로 넓힌 자리 포함).
						// 검색 버튼은 6px 간격의 더보기와 넓힌 자리가 겹쳐(뒤에 그린 더보기가 받음) 정사각 검사에서 빠진다. 1.9.4 의 경로 버튼 검사도 이 둘은 재지 않았다.
						const hit44 = (b) => { const r = rect(b), cx = r.left + r.width / 2, cy = r.top + r.height / 2; return [[0, 0], [-21.5, 0], [21.5, 0], [0, -21.5], [0, 21.5], [-21.5, -21.5], [21.5, 21.5]].every(([dx, dy]) => document.elementFromPoint(cx + dx, cy + dy)?.closest("button, summary") === b); };
						const hitOk = rect(level).height >= 44 && hit44(menuBtn);
						const topBarVisible = barH >= 52 && (innerHeight <= 480 || Math.round(barH) === 60) && leadShown && !!menuBtn.offsetParent;
						const singleHeaderRow = !$("#flowPane > .pane-title")?.offsetParent && !$("#chatPane > .chat-head")?.offsetParent;
						const topToolsOrdered = topBarVisible && lead.every((el, i) => !i || rect(lead[i - 1]).right <= rect(el).left + 1) && rect(lead.at(-1)).right <= rect(menuBtn).left + 1 && rect(menuBtn).right <= innerWidth && Math.round(rect(topBar).height - barH) <= 35;
						// 작업 화면은 같은 입력창이 목록 아래에 붙고(세션 전체에 묻기) 카드 목록은 그 위에서 끝난다.
						const bar = $("#askBar"), flow = $("#flow");
						// 작업 목록 맨 끝에는 세션 전체 대화를 여는 보이는 알약 버튼(36px 이상)이 있다.
						const all = $("#flow .flow-all");
						const askOk = view === "sessions" || (!!bar.offsetParent && rect(bar).bottom <= innerHeight + 0.5 && bar.parentElement === $(view === "work" ? "#flowPane" : "#chatBody") && (view !== "work" || (rect(flow).bottom <= rect(bar).top + 0.5 && !!all?.offsetParent && flow.lastElementChild === all && rect(all).height >= 36)));
						return { width: innerWidth, height: innerHeight, view, overflowPx: document.documentElement.scrollWidth - innerWidth, paneBottom: Math.round(pane.bottom), noBottomBar: !$("#mobileNav") && !$(".mobile-dock"), topBarVisible, singleHeaderRow, topToolsOrdered, pathOk, hitOk, askOk, sessionSettingsVisible: !!$("#settingsBtn").offsetParent };
					})()`);
					metrics.mobile.samples.push(sample);
				}
				if (width === 390 && height === 844) {
					// 헤더 계단과 휴대폰 뒤로(ADR 0135): 대화와 작업 화면에서 제목을 눌러 연 계단의 모양, 다시 누르면 닫히고 초점이 제목에 남음, 뒤로 두 번에 대화, 작업, 세션 순으로 올라감.
					metrics.mobile.path = await tab.evaluate(`(async () => {
						const wait = (ms) => new Promise((r) => setTimeout(r, ms)), $ = (s) => document.querySelector(s), rect = (el) => el.getBoundingClientRect();
						const input = $("#q"), form = $("#form");
						const composerPx = Math.round(rect(form).height), inputFontPx = parseFloat(getComputedStyle(input).fontSize);
						const stairs = $("#mobileStairs"), level = $("#mobileLevel"), front = $(".mobile-front");
						// 띠마다 x(왼쪽 끝), 너비, 높이. 앞 줄에서 d 단계 먼 띠는 x 가 d*16px, 너비가 화면 너비, 높이 28px, 글자 12px, 아이콘 13px, 아래 띠와 3px 겹침, 왼쪽 위 14px 둥글기.
						// 단계마다 이름은 하나다(ADR 0147): 닫힌 헤더의 부제가 펼쳐도 그대로이고, 그 단계가 띠가 되어도 같은 이름이다. 입력창은 펼쳐도 제자리다.
						const closed = {}, still = () => { closed[document.body.dataset.mobileView] = $("#mobileSub").textContent; return $("#askBar").offsetParent ? rect($("#askBar")).top : null; };
						const look = (askTop) => {
							const rows = [...stairs.querySelectorAll(".stair:not([hidden])")], n = rows.length;
							const strips = rows.map((r) => ({ step: r.classList[1], x: Math.round(rect(r).left), width: Math.round(rect(r).width), height: Math.round(rect(r).height) }));
							const rowsOk = rows.every((r, i) => { const s = strips[i], next = rows[i + 1] ?? front; return s.x === (n - i) * 16 && s.width === innerWidth && s.height === 36 && getComputedStyle(r).fontSize === "12px" && Math.round(rect(r.querySelector("svg")).width) === 13 && Math.round(rect(r).bottom - rect(next).top) === 3 && getComputedStyle(r).borderTopLeftRadius === "14px" && r.querySelector(".stair-title").textContent.trim() !== ""; })
								&& getComputedStyle(front).borderTopLeftRadius === "18px" && rect(stairs).bottom <= rect(front).top + 3.5
								&& Math.abs(rect([...document.querySelectorAll("#logWrap, #flow")].find((pane) => pane.offsetParent)).top - rect(front).bottom) <= 1;
							const titlesOk = rect($("#mobileSub")).width > 0 && $("#mobileSub").textContent === closed[document.body.dataset.mobileView] && rows.every((r) => !closed[r.classList[1]] || closed[r.classList[1]] === r.querySelector(".stair-title").textContent);
							const bar = rect($("#askBar")), composerFixed = bar.top === askTop && $("#askBar").contains(document.elementFromPoint(bar.left + 2, bar.top + 2));
							// 띠가 쌓인 채로 더보기 메뉴를 열어도 메뉴 항목이 헤더에 잘리지 않고 눌린다(1.9.5 에서 헤더의 overflow:hidden 이 메뉴를 가렸다).
							const menu = $("#mobileMenu"); menu.open = true;
							const menuOk = [...menu.querySelectorAll(".mobile-menu-item")].every((item) => { const r = rect(item), hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2); return r.height > 0 && item.contains(hit); });
							menu.open = false;
							return { open: !stairs.inert && level.getAttribute("aria-expanded") === "true", steps: strips.map((s) => s.step).join(" "), strips, rowsOk, menuOk, titlesOk, composerFixed, overflowPx: document.documentElement.scrollWidth - innerWidth, frontPx: Math.round(rect(front).height) };
						};
						// 닫힌 겹침(ADR 0137, 0145): 대화 화면은 띠 셋이 16px 씩 밀려 10px 씩 보이고 앞 줄이 35px 에서 시작한다. 닫힌 띠는 초점과 보조 기술에서 빠지고(inert), 이름은 아래 장에 덮여 비치지 않는다.
						const peeks = [...stairs.querySelectorAll(".stair:not([hidden])")];
						const peekOk = peeks.length === 3 && peeks.every((p, i) => Math.round(rect(p).left) === (3 - i) * 16 && Math.round(rect(p).top) === 5 + i * 10 && [...p.children].every((c) => rect(c).top >= rect(peeks[i + 1] ?? front).top - 1)) && Math.round(rect(front).top) === 35 && Math.round(rect(front).width) === innerWidth && stairs.inert;
						goStep("sessions"); await wait(80); still(); tap("#currentOpen"); await wait(80);
						if (document.body.dataset.mobileView === "work") { still(); tap("#flow .flow-all"); await wait(200); }
						const chatAsk = still();
						tap("#mobileLevel"); await wait(80);
						const chat = look(chatAsk);
						tap("#mobileLevel"); await wait(40);
						const focusBack = document.activeElement === level && level.getAttribute("aria-expanded") === "false" && stairs.inert;
						goStep("work"); await wait(80);
						const workAsk = still();
						tap("#mobileLevel"); await wait(80);
						const work = look(workAsk);
						document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); await wait(40);
						const escClosed = stairs.inert && document.activeElement === level;
						goStep("sessions"); await wait(80);
						const focusHome = document.body.dataset.mobileView === "sessions" && stairs.inert;
						await wait(200);
						tap("#currentOpen"); await wait(80);
						tap("#flow .flow-all"); await wait(200);
						// 뒤로 두 번: 대화, 작업, 세션. 앞으로 가기로 다시 올라선 항목이 남으므로 뒤로마다 기다린다.
						const views = [document.body.dataset.mobileView];
						for (let i = 0; i < 2; i++) { history.back(); await wait(300); views.push(document.body.dataset.mobileView); }
						tap("#currentOpen"); await wait(80); tap("#flow .flow-all"); await wait(80);
						return { composerPx, inputFontPx, peekOk, chat, work, focusBack, escClosed, focusHome, views: views.join(" > ") };
					})()`);
				}
				if (width === 390 && height === 844) {
					// 바이브코딩 사전 휴대폰 화면(ADR 0143): 카드는 한 줄, 카드의 담기 버튼은 숨기고, 카드를 누르면 상세가 화면 전체로 넘어간다.
					metrics.mobile.review = await tab.evaluate(`(async () => {
						const wait = (ms) => new Promise((r) => setTimeout(r, ms)), $ = (s) => document.querySelector(s);
						$("#mobileReview").click();
						for (let i = 0; i < 50 && !$("#reviewBody .rv-card"); i++) await wait(100);
						const cards = [...document.querySelectorAll("#reviewBody .rv-card")].map((c) => c.getBoundingClientRect());
						const singleColumn = cards.length >= 2 && cards.every((r) => Math.abs(r.left - cards[0].left) < 0.5);
						const puts = [...document.querySelectorAll("#reviewBody .rv-card .rv-put")], cardPutHidden = puts.length > 0 && puts.every((b) => !b.getBoundingClientRect().width);
						$("#reviewBody .rv-card .rv-open").click(); await wait(150);
						const detail = $("#rvDetail").getBoundingClientRect(), detailFullWidth = !$("#rvDetail").hidden && Math.round(detail.width) === innerWidth;
						const overflowPx = document.documentElement.scrollWidth - innerWidth;
						$("#rvDetail .rv-dback").click(); await wait(100);
						$("#reviewClose").click(); await wait(100);
						const td = document.createElement("dialog"); td.id = "termDialog";
						const th = document.createElement("h2"); th.textContent = "WebSocket";
						td.append(th); document.body.append(td); td.showModal();
						const tdr = td.getBoundingClientRect();
						const termSheetFullWidth = Math.round(tdr.width) >= innerWidth - 2;
						const termTitleFontPx = parseFloat(getComputedStyle(th).fontSize);
						td.close(); td.remove();
						return { overflowPx, singleColumn, cardPutHidden, detailFullWidth, termSheetFullWidth, termTitleFontPx };
					})()`);
				}
				if (process.env.DESIGN_SHOTS && height === 844) await shot(tab, `${process.env.DESIGN_SHOTS}${LANGUAGE}-390x844-chat.webp`);
				if (height === 420) Object.assign(metrics.mobile, await tab.evaluate(`(() => {
					const input = document.querySelector("#q");
					input.value = ${JSON.stringify(SAMPLE.multi)}; input.dispatchEvent(new Event("input", { bubbles: true }));
					const box = document.querySelector("#form").getBoundingClientRect();
					return { keyboard: { viewportWidth: innerWidth, viewportHeight: innerHeight, composerTop: box.top, composerBottom: box.bottom, composerLeft: box.left, composerRight: box.right } };
				})()`));
			}
			return metrics;
		} finally {
			tab.close();
		}
	} finally {
		for (const child of children) child.kill("SIGTERM");
		await Promise.all(children.map((child) => (child.exitCode === null && child.signalCode === null ? once(child, "exit") : null)));
		await rm(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 });
	}
}

/** 페이지 안에서 실행된다. 열린 드로어(설정창, 바이브코딩 사전)가 화면 끝에 붙고 뒤의 장이 보이게 겹쳤는지 잰다(ADR 0145). */
function drawerMeasure(id) {
	const rect = (s) => document.querySelector(s).getBoundingClientRect(), r = rect(`#${id}`), round = (n) => Math.round(n * 10) / 10;
	return { id, width: innerWidth, left: round(r.left), top: round(r.top), right: round(innerWidth - r.right), bottom: round(innerHeight - r.bottom), behindPx: round(r.top - (innerWidth > 760 ? rect("#chatPane").top : rect(".mobile-front").bottom)) };
}

/**
 * 페이지 안에서 실행된다. 바이브코딩 사전 단어 탭을 열어 그린 모든 카드의 높이 차(격자가 같은 줄을 늘려 주므로 줄 안이 아니라 전체로 잰다),
 * 카드 사이 가로와 세로 간격(소수 첫째 자리), 문서 가로 넘침, 잘리거나 화면 밖으로 나간 탭을 잰다(ADR 0143). 표본 풀이는 길이가 다르다.
 */
async function reviewMeasure() {
	const wait = (ms) => new Promise((r) => setTimeout(r, ms)), $ = (s) => document.querySelector(s);
	$(innerWidth > 760 ? "#reviewBtn" : "#mobileReview").click();
	for (let i = 0; i < 50 && !$("#reviewBody .rv-card"); i++) await wait(100);
	const rows = new Map();
	for (const card of document.querySelectorAll("#reviewBody .rv-card")) {
		const r = card.getBoundingClientRect(), top = Math.round(r.top);
		if (!rows.has(top)) rows.set(top, []);
		rows.get(top).push(r);
	}
	const round = (n) => Math.round(n * 10) / 10, gaps = new Set(), tops = [...rows.keys()].sort((a, b) => a - b);
	const heights = [...rows.values()].flat().map((r) => r.height);
	const heightSpreadPx = heights.length ? round(Math.max(...heights) - Math.min(...heights)) : Infinity;
	for (const list of rows.values()) {
		list.sort((a, b) => a.left - b.left);
		for (let i = 1; i < list.length; i++) gaps.add(round(list[i].left - list[i - 1].right));
	}
	if (tops.length > 1) gaps.add(round(rows.get(tops[1])[0].top - rows.get(tops[0])[0].bottom));
	const tabsCut = [...document.querySelectorAll(".rv-tab")].filter((tab) => tab.scrollWidth > tab.clientWidth + 1 || tab.getBoundingClientRect().right > innerWidth + 0.5).map((tab) => tab.textContent);
	return { cards: [...rows.values()].flat().length, heightSpreadPx, gapsPx: [...gaps], overflowPx: document.documentElement.scrollWidth - innerWidth, tabsCut };
}

/** 지금 화면을 webp 로 남긴다. 경로는 저장소 기준으로 풀고, 폴더가 없으면 만든다. */
async function shot(tab, path) {
	const file = resolve(root, path);
	await mkdir(dirname(file), { recursive: true });
	const { data } = await tab.send("Page.captureScreenshot", { format: "webp", quality: 80 });
	await writeFile(file, Buffer.from(data, "base64"));
}

const metrics = await main();
let answers = null;
if (jevEnabled) {
	const questions = Object.fromEntries(RULES.map((rule, i) => [`r${i}`, { type: "noul", instructions: `측정값(metrics)이 다음 기준을 만족하는가? 기준: ${rule.rule}` }]));
	answers = await judge(JSON.stringify({ metrics }), questions);
	if (!answers) {
		console.error("Jev 판정을 받지 못했어요. 키와 네트워크를 확인한 뒤 다시 실행해 주세요.");
		process.exit(2);
	}
}
let failed = 0;
console.log(`디자인 검사 (${LANGUAGE}, ${VIEWPORT.width}x${VIEWPORT.height}, 기하 ${LAYOUT_SIZES.map(([w, h]) => `${w}x${h}`).join(" ")}, ${jevEnabled ? "수치 기준 + Jev" : "수치 기준만, TYPESAFE_API_KEY 없음"})\n`);
for (const [i, rule] of RULES.entries()) {
	const byNumber = rule.pass(metrics);
	const p = answers?.[`r${i}`]?.noul;
	const byJev = answers ? Number.isFinite(p) && p >= 0.5 : true;
	const ok = byNumber && byJev;
	if (!ok) failed++;
	console.log(`${ok ? "통과" : "실패"}  ${rule.name}: ${rule.show(metrics)}${answers ? `  (Jev ${Number.isFinite(p) ? p.toFixed(2) : "응답 없음"})` : ""}${byNumber ? "" : "  [수치 기준 어긋남]"}`);
	if (!ok) console.log(`      기준: ${rule.rule}`);
}
console.log(`\n${RULES.length}개 중 ${RULES.length - failed}개 통과`);
process.exit(failed ? 1 : 0);
