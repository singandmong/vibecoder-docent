import React from "react";
import { createRoot } from "react-dom/client";
import { Streamdown } from "streamdown";
import { docentRemarkPlugins } from "./markdown-remark.mjs";
import "./markdown.css";

const mounts = new Map();
const plainTags = ["p", "h1", "h2", "h3", "h4", "h5", "h6", "ul", "ol", "li", "strong", "em", "del", "pre", "code", "table", "thead", "tbody", "tr", "th", "td", "hr", "br"];
const plain = Object.fromEntries(plainTags.map((tag) => [tag, ({ children, start, align, className }) => React.createElement(tag, { ...(className ? { className } : {}), ...(tag === "ol" && start ? { start } : {}), ...(align ? { style: { textAlign: align } } : {}) }, children)]));

function safeHref(value) {
  if (typeof value !== "string" || /[\u0000-\u0020\u007f]/.test(value)) return undefined;
  try {
    const url = new URL(value, window.location.href);
    return ["https:", "http:", "mailto:"].includes(url.protocol) ? url.href : undefined;
  } catch { return undefined; }
}

// Streamdown은 remark 플러그인의 함수 이름과 옵션(JSON)으로 처리기를 캐시한다.
// 용어 목록을 클로저에 담으면 처음 만든 처리기의 용어가 다른 답에도 재사용되므로, 반드시 옵션으로 넘긴다.
function docentProse({ names = [] } = {}) {
  return (tree) => {
    // 같은 용어는 답마다 처음 한 번만 링크한다.
    const linked = new Set();
    const visit = (node) => {
      if (["link", "linkReference", "code", "inlineCode", "html", "image", "imageReference"].includes(node.type)) return;
      // 굵은 글씨만 있는 문단(예: "**질문의 선택지**")은 소제목처럼 쓰인다. 아래 본문과 붙이고 앞 묶음과는 띄운다.
      if (node.type === "paragraph" && node.children?.[0]?.type === "strong" && node.children.slice(1).every((child) => child.type === "text" && /^\s*[:：]?\s*$/.test(child.value))) {
        node.data = { ...node.data, hProperties: { ...node.data?.hProperties, className: ["md-lead"] } };
      }
      if (node.type === "blockquote") {
        const text = node.children?.[0]?.children?.[0];
        const alert = text?.type === "text" && /^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]\s*/i.exec(text.value);
        if (alert) {
          text.value = text.value.slice(alert[0].length);
          node.data = { hProperties: { "data-callout": alert[1].toLowerCase() } };
        }
      }
      if (!node.children) return;
      // 글에 적힌 <img> 태그는 그리지 않는다. Markdown 그림과 같은 "그림: 설명" 안내로 바꾼다(태그가 글자 그대로 보이지 않게).
      node.children = node.children.flatMap((child) => {
        if (child.type !== "html" && child.type !== "text") return [child];
        const parts = child.value.split(/(<img\b[^>]*>)/i);
        if (parts.length === 1) return [child];
        return parts.filter(Boolean).map((part) => /^<img\b/i.test(part) ? { type: "image", url: "", alt: /\balt\s*=\s*(?:"([^"]*)"|'([^']*)')/i.exec(part)?.slice(1).find((v) => v != null) ?? "" } : { ...child, value: part });
      });
      node.children = node.children.flatMap((child) => {
        if (child.type !== "text" || !names.length) { visit(child); return [child]; }
        const text = child.value, lower = text.toLowerCase(), parts = [];
        const urls = [...text.matchAll(/(?:https?:\/\/|mailto:|www\.)\S+/gi)].map((match) => [match.index, match.index + match[0].length]);
        let cursor = 0, plainStart = 0;
        while (cursor < text.length) {
          // 앞 글자가 글자면 낱말 중간이라 잇지 않는다. 띄어쓰기 없는 중국어 문장은 앞 글자나 용어 첫 글자가 한자면 경계로 본다(ADR 0095 4절).
          const name = names.find((name) => !linked.has(name) && lower.startsWith(name, cursor)
            && (!/[\p{L}\p{N}_]/u.test(text[cursor - 1] ?? "") || /\p{Script=Han}/u.test(text[cursor - 1]) || /\p{Script=Han}/u.test(name[0]))
            && !/[A-Za-z0-9_]/.test(text[cursor + name.length] ?? "")
            && !urls.some(([start, end]) => cursor < end && cursor + name.length > start));
          if (!name) { cursor++; continue; }
          if (plainStart < cursor) parts.push({ type: "text", value: text.slice(plainStart, cursor) });
          linked.add(name);
          parts.push({ type: "link", url: "#term", data: { hProperties: { "data-docent-term": name } }, children: [{ type: "text", value: text.slice(cursor, cursor + name.length) }] });
          cursor += name.length; plainStart = cursor;
        }
        if (plainStart < text.length) parts.push({ type: "text", value: text.slice(plainStart) });
        return parts;
      });
    };
    visit(tree);
  };
}

// 화면 글은 `mountMarkdown` 옵션의 `labels` 로 받는다(웹이 지금 언어로 넘긴다). 없을 때만 영어.
const DEFAULT_LABELS = {
  note: "Note", tip: "Tip", important: "Important", warning: "Warning", caution: "Warning",
  image: (alt) => (alt ? `Image: ${alt} (external images aren't loaded)` : "External images aren't loaded."),
  term: (term) => `Meaning of ${term}`,
};

function render(entry) {
  const labels = entry.options.labels ?? DEFAULT_LABELS;
  const terms = new Map((entry.options.terms ?? []).filter((term) => typeof term?.term === "string" && term.term.length > 1).map((term) => [term.term.toLowerCase(), term]));
  const components = {
    ...plain,
    a: ({ href, children, node }) => {
      const term = terms.get(node?.properties?.["data-docent-term"]);
      if (term) return <button type="button" className="term-link" aria-haspopup="dialog" aria-label={labels.term(term.term)} onClick={(event) => entry.options.onTerm?.(term, event.currentTarget)}>{children}</button>;
      const safe = safeHref(href);
      return safe ? <a href={safe} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">{children}</a> : <span>{children}</span>;
    },
    img: ({ alt }) => <span className="markdown-image-note">{labels.image(alt)}</span>,
    blockquote: ({ children, node }) => {
      const kind = node?.properties?.["data-callout"];
      const label = ["note", "tip", "important", "warning", "caution"].includes(kind) ? labels[kind] : undefined;
      return <blockquote className={label ? `markdown-callout ${kind}` : undefined}>{label && <strong className="callout-title">{label}</strong>}{children}</blockquote>;
    },
  };
  const names = [...terms.keys()].sort((a, b) => b.length - a.length);
  entry.root.render(<Streamdown mode="static" parseIncompleteMarkdown={false} skipHtml rehypePlugins={[]} remarkPlugins={docentRemarkPlugins([[docentProse, { names }]])} components={components} controls={false} linkSafety={{ enabled: false }} urlTransform={(url, key) => key === "src" ? undefined : safeHref(url)}>{entry.text}</Streamdown>);
}

/** 같은 요소에 다시 부르면 root 를 새로 만들지 않고 다시 그린다. 스트리밍 중 내용이 한 프레임 비어 대화창이 떨리던 것을 막는다. */
// 화면 아이콘도 이 묶음에 함께 싣는다(정적 파일을 늘리지 않으려고). 불러오는 순간 정적 마크업의 아이콘 자리를 채운다.
export { icon } from "./icons.mjs";
export { agentLogo } from "./agent-logos.mjs";

export function mountMarkdown(element, text, options = {}) {
  let entry = mounts.get(element);
  if (!entry) {
    unmountMarkdown(element);
    element.classList.add("markdown");
    entry = { root: createRoot(element) };
    mounts.set(element, entry);
  }
  entry.text = String(text ?? "");
  entry.options = options;
  render(entry);
}

export function unmountMarkdown(container) {
  for (const [element, entry] of mounts) {
    if (container === element || container.contains(element)) {
      entry.root.unmount();
      mounts.delete(element);
    }
  }
}
