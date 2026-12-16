// Cloudflare Pages 용 정적 휴대폰 화면(dist-pages/)을 만든다. 서버 없이 릴레이(relay) 모드로만 동작한다.
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const app = join(root, "app");
const out = join(root, "dist-pages");

if (!existsSync(join(app, "assets/docent-markdown.js")) || !existsSync(join(app, "assets/PretendardVariable.woff2"))) {
  execFileSync(process.execPath, [join(app, "build.mjs")], { stdio: "inherit" });
}

// crates/docent-server/src/assets.rs 의 STATIC_ASSETS 와 /favicon.svg. [배포 경로, app/ 안 파일]
const files = [
  ["assets/docent-markdown.js", "assets/docent-markdown.js"],
  ["assets/docent-markdown.css", "assets/docent-markdown.css"],
  ["assets/PretendardVariable.woff2", "assets/PretendardVariable.woff2"],
  ["assets/Pretendard-LICENSE.txt", "assets/Pretendard-LICENSE.txt"],
  ["mobile.css", "mobile.css"],
  ["mobile.mjs", "mobile.mjs"],
  ["conversations.mjs", "conversations.mjs"],
  ["transport.mjs", "transport.mjs"],
  ["relay-crypto.mjs", "relay-crypto.mjs"],
  ["relay-transport.mjs", "relay-transport.mjs"],
  ["session-client.mjs", "session-client.mjs"],
  ["session-view.mjs", "session-view.mjs"],
  ["manifest.webmanifest", "manifest.webmanifest"],
  ["sw.js", "sw.js"],
  ["offline.html", "offline.html"],
  ["app-icon-192.png", "assets/app-icon-192.png"],
  ["app-icon-512.png", "assets/app-icon-512.png"],
  ["favicon.svg", "favicon.svg"],
];

rmSync(out, { recursive: true, force: true });
mkdirSync(join(out, "assets"), { recursive: true });
for (const [to, from] of files) cpSync(join(app, from), join(out, to));

// routes.rs 의 render_index 와 같은 치환. 현재 호스팅 PWA 1차 빌드는 한국어(ko) 단일 정적 판이다.
const { version } = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
const ko = JSON.parse(readFileSync(join(app, "i18n/ko.json"), "utf8"));
const escapeHtml = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;").replace(/'/g, "&#39;");
const catalog = JSON.stringify(Object.fromEntries(Object.entries(ko).sort(([a], [b]) => (a < b ? -1 : 1)))).replace(/</g, "\\u003c");
const index = readFileSync(join(app, "index.html"), "utf8")
  .replace(/\{\{t:([^}]*)\}\}/g, (_, key) => escapeHtml(ko[key] ?? key))
  .replaceAll("__DOCENT_VERSION__", version)
  .replaceAll("__DOCENT_RELEASE__", version)
  .replaceAll("__DOCENT_LANG__", "ko")
  .replaceAll("__DOCENT_I18N__", () => catalog)
  .replace("<head>", '<head>\n  <meta name="docent-mode" content="relay">');
if (/\{\{t:|__DOCENT_/.test(index)) throw new Error("index.html 에 치환되지 않은 자리표시가 남았다");
if (!index.includes('<meta name="docent-mode" content="relay">')) throw new Error("docent-mode 메타가 빠졌다");
writeFileSync(join(out, "index.html"), index);
writeFileSync(join(out, "version.json"), JSON.stringify({ version }) + "\n");

// index.html 과 offline.html 의 인라인 <script>(application/json 제외)의 SHA-256 해시를 모두 계산해 unsafe-inline 없이 CSP 를 잠근다.
const scriptHashes = [];
for (const html of [index, readFileSync(join(out, "offline.html"), "utf8")]) {
  for (const match of html.matchAll(/<script(?:\s+([^>]*))?>([\s\S]*?)<\/script>/g)) {
    const attrs = match[1] ?? "";
    if (/type\s*=\s*["']application\/json["']/i.test(attrs) || /\bsrc\s*=/i.test(attrs)) continue;
    scriptHashes.push(`'sha256-${createHash("sha256").update(match[2], "utf8").digest("base64")}'`);
  }
}
if (scriptHashes.length < 3) throw new Error(`예상한 인라인 스크립트(3개)를 찾지 못했다: ${scriptHashes.length}`);

writeFileSync(join(out, "_headers"), `/*
  Content-Security-Policy: default-src 'self'; script-src 'self' ${scriptHashes.join(" ")}; connect-src 'self' wss:; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'self'; object-src 'none'; form-action 'self'
  X-Content-Type-Options: nosniff
  Referrer-Policy: no-referrer

/
  Cache-Control: no-store

/index.html
  Cache-Control: no-store

/version.json
  Cache-Control: no-store
`);
console.log(`dist-pages/ ${files.length + 2} files`);
