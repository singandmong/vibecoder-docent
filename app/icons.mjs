// 화면 아이콘: Kubai Icons 의 line 스타일(MIT, THIRD_PARTY_NOTICES.md, ADR 0119). 쓰는 아이콘만 묶음에 들어간다. 실행 중 CDN 은 쓰지 않는다(ADR 0015).
// 버튼, 링크, 탭 같은 조작 요소 안의 아이콘은 그 요소에 마우스를 올리거나 키보드 초점이 가면 움직인다(터치는 누를 때).
// 조작 요소 밖의 아이콘과 상태 표시(꺾쇠, 점)는 가만히 있고, 움직임 줄이기 설정이면 모두 가만히 있다.
import {
	animate, bindTrigger, toSvg, triggerHost,
	AlignLeft, ArrowDown, ArrowDownToLine, ArrowUp, ArrowUpDown, BookOpen, Bot, Calendar,
	ChevronDown, ChevronLeft, ChevronRight, ChevronUp, ChevronsUpDown, CircleCheck, CircleDot, CircleHelp,
	ClipboardList, Code, Compass, Filter, Folder, GitBranch, Info, Languages, Laptop, LayoutList,
	Link2, List, Menu, MessageCircle, MessageSquareQuote, Palette, Pin, QrCode, Rows, Search, Settings, Sidebar,
	Sliders, Smartphone, Sparkles, Square, SquareTerminal, Star, SunMoon, Sync, TextSize, UserRound, Wifi, X, Zap,
} from "kubai-icons/line";

const ICONS = {
	"align-left": AlignLeft, "arrow-down": ArrowDown, "arrow-down-to-line": ArrowDownToLine, "arrow-up": ArrowUp,
	"arrow-up-down": ArrowUpDown, "book-open": BookOpen, bot: Bot, calendar: Calendar, "chevron-down": ChevronDown,
	"chevron-left": ChevronLeft, "chevron-right": ChevronRight, "chevron-up": ChevronUp, "chevrons-up-down": ChevronsUpDown,
	"circle-check": CircleCheck, "circle-dot": CircleDot, "circle-help": CircleHelp, "clipboard-list": ClipboardList,
	code: Code, compass: Compass, filter: Filter, folder: Folder, "git-branch": GitBranch, info: Info,
	languages: Languages, laptop: Laptop, "layout-list": LayoutList, "link-2": Link2, list: List, menu: Menu,
	"message-circle": MessageCircle, "message-square-quote": MessageSquareQuote, palette: Palette, pin: Pin,
	"qr-code": QrCode, rows: Rows, search: Search, settings: Settings, sidebar: Sidebar, sliders: Sliders,
	smartphone: Smartphone, sparkles: Sparkles, square: Square, "square-terminal": SquareTerminal, star: Star,
	"sun-moon": SunMoon, sync: Sync, "text-size": TextSize, "user-round": UserRound, wifi: Wifi, x: X, zap: Zap,
};
/** 아이콘이 12~20px 로 그려져도 보이는 선 굵기가 같도록, 그리는 크기에 맞춰 24 격자의 굵기를 정한다(index.html 의 --icon-stroke 와 같은 값). */
const STROKE_PX = 1.5;

/** 아이콘 SVG 글. `size` 는 CSS 가 그리는 px(굵기 계산용), `cls` 는 덧붙일 클래스, `variant: "fill"` 은 채운 모양, `attrs` 는 SVG 속성. */
export function icon(name, size = 16, { cls = "", variant, attrs } = {}) {
	return toSvg(ICONS[name], { size, strokeWidth: (STROKE_PX * 24) / size, variant, className: cls, attrs: { ...attrs, "data-kubai": name } });
}

const unbinders = new WeakMap();
const kubaiSvgs = (node) => (node.nodeType !== 1 ? [] : [...(node.matches("svg[data-kubai]") ? [node] : []), ...node.querySelectorAll("svg[data-kubai]")]);
function bind(svg) {
	if (unbinders.has(svg)) return;
	const data = ICONS[svg.dataset.kubai];
	const host = data && triggerHost(svg, data, "auto");
	unbinders.set(svg, host ? bindTrigger(host, animate(svg, data), data) : null);
}
function unbind(svg) {
	unbinders.get(svg)?.();
	unbinders.delete(svg);
}

if (typeof document !== "undefined") {
	// 정적 마크업의 자리 표시(`<i data-kubai="이름" data-size="16">`)를 아이콘으로 바꾼다.
	for (const mark of document.querySelectorAll("i[data-kubai]")) mark.outerHTML = icon(mark.dataset.kubai, Number(mark.dataset.size) || 16, { cls: mark.className, variant: mark.dataset.variant });
	for (const svg of kubaiSvgs(document.documentElement)) bind(svg);
	// 화면이 그릴 때마다 들어오는 아이콘에 움직임을 붙이고, 빠진 아이콘의 것은 뗀다(버튼이 남아 있어도 듣는 것이 쌓이지 않게).
	new MutationObserver((records) => {
		for (const record of records) {
			for (const node of record.removedNodes) for (const svg of kubaiSvgs(node)) if (!svg.isConnected) unbind(svg);
			for (const node of record.addedNodes) for (const svg of kubaiSvgs(node)) if (svg.isConnected) bind(svg);
		}
	}).observe(document.documentElement, { childList: true, subtree: true });
}
