// 다른 컴퓨터의 docent 를 세션 제공자로 (ADR 0011, interface 는 catalog.mjs, ADR 0056). 세션 목록·전사·라이브만 그쪽 API 에서 받아 온다.
// 답은 여기 omp 가 만든다. 원격 세션 id 는 `@<이름>/<원래 id>`.
// 원격 프로필 ID는 로컬 사용자와 동일인임을 보장하지 않으므로 문답 역사는 가져오지 않는다 (ADR 0014).
import { AUTO_KINDS } from "./session-view.mjs";

const LIST_TIMEOUT_MS = 5000;
const FETCH_TIMEOUT_MS = 30_000;
// 그쪽 서버 응답 크기 상한. 전사 상한은 이 컴퓨터의 세션 파일 상한(catalog.mjs MAX_SESSION_BYTES)과 같게 둔다.
const MAX_LIST_BYTES = 4 * 1024 * 1024;
const MAX_TRANSCRIPT_BYTES = 80 * 1024 * 1024;
// 원격 SSE 가 이만큼 쌓이도록 한 줄도 끝나지 않으면 연결을 끊는다.
const MAX_FRAME_BYTES = 1024 * 1024;

/** 목록 항목에서 이 컴퓨터의 화면·정렬이 쓰는 필드만, 맞는 형식일 때만 남긴다. 모르는 필드와 다른 형식은 버린다. */
const SESSION_TEXT_FIELDS = ["id", "provider", "title", "project", "repo", "cwd", "home", "started", "updated", "first", "worktree", "branch", "recent"];
export function cleanPeerSession(value) {
	if (!value || typeof value !== "object" || typeof value.id !== "string" || !value.id) return null;
	const out = {};
	for (const key of SESSION_TEXT_FIELDS) if (typeof value[key] === "string") out[key] = value[key];
	if (Number.isFinite(value.bytes)) out.bytes = value.bytes;
	if (value.detached === true) out.detached = true;
	if (value.closed === true) out.closed = true;
	// open 은 false 도 뜻이 있다(열려 있지 않음). 값이 없으면 모름이다.
	if (typeof value.open === "boolean") out.open = value.open;
	if (AUTO_KINDS.includes(value.auto)) out.auto = value.auto;
	const herdr = value.herdr;
	if (herdr && typeof herdr === "object") {
		const entry = {};
		for (const key of ["workspace", "label", "number", "pane"]) {
			const v = herdr[key];
			if (typeof v === "string" || Number.isFinite(v)) entry[key] = v;
		}
		if (Object.keys(entry).length) out.herdr = entry;
	}
	return out;
}

/** 본문을 max 바이트까지만 읽는다. 넘으면 끊고 오류로 알린다. */
async function readCappedBody(name, r, max) {
	const declared = Number(r.headers?.get?.("content-length") ?? 0);
	if (declared > max) throw new Error(`${name}: 응답이 너무 커요`);
	if (!r.body) {
		const text = await r.text();
		if (Buffer.byteLength(text) > max) throw new Error(`${name}: 응답이 너무 커요`);
		return text;
	}
	const chunks = [];
	let size = 0;
	for await (const chunk of r.body) {
		size += chunk.length;
		if (size > max) {
			try { await r.body.cancel?.(); } catch { /* 이미 끊겼을 수 있다 */ }
			throw new Error(`${name}: 응답이 너무 커요`);
		}
		chunks.push(Buffer.from(chunk));
	}
	return Buffer.concat(chunks).toString("utf8");
}

const HEALTH_MAX_BYTES = 4096;

/**
 * 다른 컴퓨터 docent 의 /api/health 에서 버전만 읽는다. 읽지 못하거나 모양이 다르면 version 은 null 이다. 던지지 않는다.
 * @returns {Promise<{ name: string, version: string | null }>}
 */
export async function peerHealth(name, base, { fetch = globalThis.fetch, timeoutMs = 3000 } = {}) {
	try {
		const r = await fetch(`${base.replace(/\/$/, "")}/api/health`, { signal: AbortSignal.timeout(timeoutMs), redirect: "manual" });
		if (!r.ok) return { name, version: null };
		const body = JSON.parse(await readCappedBody(name, r, HEALTH_MAX_BYTES));
		const version = body?.app === "vibecoder-docent" && typeof body.version === "string" && /^\d+\.\d+\.\d+$/.test(body.version) ? body.version : null;
		return { name, version };
	} catch {
		return { name, version: null };
	}
}

/** `fetch` 는 HTTP 연결 자리, `ssh(name, base)` 는 그 컴퓨터에 닿는 이 컴퓨터의 ssh 별칭을 찾는 자리다(ssh-aliases.mjs, ADR 0067). 시험은 메모리 안의 가짜를 넘긴다. */
export function peerProvider(name, base, { fetch = globalThis.fetch, ssh = null } = {}) {
	const prefix = `@${name}/`;
	const url = (path, sid) => `${base.replace(/\/$/, "")}${path}?id=${encodeURIComponent(sid.slice(prefix.length))}`;
	/** 본문을 max 바이트까지만 읽는다. 넘으면 끊고 오류로 알린다. */
	const readCapped = (r, max) => readCappedBody(name, r, max);
	const get = async (u, ms) => {
		// 그쪽 서버가 다른 주소로 돌려도 따라가지 않는다. 우리 서버를 통해 다른 곳을 부르는 통로가 되면 안 된다.
		const r = await fetch(u, { signal: AbortSignal.timeout(ms), redirect: "manual" });
		if (!r.ok) throw new Error(`${name}: ${r.status}`);
		return r;
	};
	// 마지막 목록 결과. 설정창이 연결 상태를 보여 줄 때 쓴다. 같은 오류는 로그에 한 번만 남긴다.
	let lastError = null, lastCount = null, lastAt = null;
	return {
		id: `@${name}`,
		host: name,
		url: base,
		owns: (sid) => sid.startsWith(prefix),
		/** 원격 id 의 나머지 모양은 그쪽 서버가 판단한다. */
		check() {},
		async list() {
			try {
				const found = ssh ? Promise.resolve(ssh(name, base)).catch(() => null) : null;
				// local=1: 그쪽 컴퓨터 세션만 받는다. 그쪽이 다시 이쪽을 물어 고리가 생기지 않는다 (ADR 0080).
				const r = await get(`${base.replace(/\/$/, "")}/api/sessions?local=1`, LIST_TIMEOUT_MS);
				const alias = found && (await found);
				const raw = r.body ? JSON.parse(await readCapped(r, MAX_LIST_BYTES)) : await r.json();
				if (!Array.isArray(raw)) throw new Error(`${name}: 세션 목록이 배열이 아니에요`);
				// 자기 컴퓨터가 알린 세션(host 참)과 ssh 값은 믿지 않고 버린다. 별칭만 이 컴퓨터의 ssh 설정에서 붙인다.
				const list = raw.filter((s) => s && !s.host).map(cleanPeerSession).filter(Boolean).map((s) => ({ ...s, id: prefix + s.id, host: name, ...(alias ? { ssh: alias } : {}) }));
				lastError = null; lastCount = list.length; lastAt = Date.now();
				return list;
			} catch (e) {
				if (e.message !== lastError) console.error(`docent: ${name} 세션 목록을 못 받았어요 (${e.message})`);
				lastError = e.message; lastCount = null; lastAt = Date.now();
				return [];
			}
		},
		/** 마지막 목록 결과: 받은 세션 수, 오류, 시각. 아직 한 번도 안 받았으면 모두 null. */
		state: () => ({ error: lastError, sessions: lastCount, at: lastAt }),
		/** 저장소·브랜치·최근 작업은 그쪽 서버가 자기 파일로 붙여 보냈다. 여기 폴더로 다시 찾지 않는다. */
		describe: async (sessions) => sessions,
		async transcript(sid) {
			const r = await get(url("/api/transcript", sid), FETCH_TIMEOUT_MS);
			return r.body ? await readCapped(r, MAX_TRANSCRIPT_BYTES) : await r.text();
		},
		/** 원격 SSE 를 그대로 흘려보낸다. stop 을 돌려준다. */
		watch(sid, send) {
			const ctl = new AbortController();
			(async () => {
				try {
					const r = await fetch(url("/api/live", sid), { signal: ctl.signal });
					if (!r.ok || !r.body) throw new Error(`${name}: ${r.status}`);
					let buf = "";
					const decoder = new TextDecoder();
					for await (const chunk of r.body) {
						buf += decoder.decode(chunk, { stream: true });
						if (buf.length > MAX_FRAME_BYTES) throw new Error(`${name}: 응답이 너무 커요`);
						let nl;
						while ((nl = buf.indexOf("\n\n")) >= 0) {
							const frame = buf.slice(0, nl);
							buf = buf.slice(nl + 2);
							const data = frame.split("\n").find((l) => l.startsWith("data: "));
							if (data) send(JSON.parse(data.slice(6)));
						}
					}
				} catch (e) {
					if (!ctl.signal.aborted) send({ kind: "warn", text: `${name} 연결이 끊겼어요: ${e.message}`, at: new Date().toISOString() });
				}
			})();
			return () => ctl.abort();
		},
		/** 다른 컴퓨터의 세션은 이 컴퓨터의 파일 경로가 없다. */
		idOf: async () => null,
	};
}

/** "이름=URL,이름=URL" 문자열과 config.peers 를 합친다. */
export function parsePeers(env, fromConfig) {
	const peers = { ...(fromConfig ?? {}) };
	for (const part of (env ?? "").split(",")) {
		const [name, ...rest] = part.split("=");
		if (name?.trim() && rest.length) peers[name.trim()] = rest.join("=").trim();
	}
	return peers;
}

// ---- 설정창에서 고르는 다른 컴퓨터 (ADR 0080) ----

const NAME_MAX = 32;
const DEFAULT_PORT = "4747";

/** 세션 id 앞부분(`@이름/`)으로 쓰는 이름. 영문 소문자, 숫자, -, _ 만, 첫 글자는 영문이나 숫자. */
export function cleanPeerName(value) {
	const name = String(value ?? "").trim().toLowerCase();
	if (!name) throw new Error("이름을 적어 주세요.");
	if (name.length > NAME_MAX) throw new Error(`이름은 ${NAME_MAX}자까지예요.`);
	if (!/^[a-z0-9][a-z0-9_-]*$/.test(name)) throw new Error("이름은 영문 소문자, 숫자, -, _ 로 적어 주세요.");
	return name;
}

const IPV4 = /^(\d{1,3})(\.\d{1,3}){3}$/;

/**
 * 사람이 적은 주소를 `http://호스트:포트` 로 고친다. 스킴이 없으면 http, 포트가 없으면 4747.
 * 받는 쪽 도슨트는 IP, `.ts.net`, `.local` 이름만 받는다(knownHost). 짧은 이름(q-book)은 `shortName(name)` 이 테일스케일 전체 이름으로 바꿔 준다.
 */
export function cleanPeerUrl(value, { shortName = () => null } = {}) {
	let text = String(value ?? "").trim();
	if (!text) throw new Error("주소를 적어 주세요.");
	if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(text)) text = `http://${text}`;
	let url;
	try { url = new URL(text); } catch { throw new Error("주소 모양이 올바르지 않아요."); }
	if (url.protocol !== "http:" && url.protocol !== "https:") throw new Error("http 나 https 주소만 쓸 수 있어요.");
	if (url.username || url.password) throw new Error("주소에 아이디나 비밀번호를 넣지 마세요.");
	if ((url.pathname && url.pathname !== "/") || url.search || url.hash) throw new Error("주소는 컴퓨터 이름과 포트까지만 적어 주세요.");
	let host = url.hostname.toLowerCase();
	const known = IPV4.test(host) || host.endsWith(".ts.net") || host.endsWith(".local") || host === "localhost";
	if (!known) {
		if (host.includes(".")) throw new Error("Tailscale 주소(100.x.x.x 나 이름.ts.net)를 적어 주세요.");
		const full = shortName(host);
		if (!full) throw new Error(`Tailscale에서 '${host}' 기기를 찾지 못했어요. Tailscale 기기 이름이나 100.x.x.x 주소를 적어 주세요.`);
		host = full;
	}
	return `${url.protocol}//${host}:${url.port || DEFAULT_PORT}`;
}

/**
 * 테일스케일 기기 중 도슨트가 켜진 컴퓨터를 찾는다. `status` 는 `tailscale status --json` 결과다.
 * 온라인인 컴퓨터(macOS, Linux, Windows)의 4747 포트에만 /api/health 를 묻고, 자기 자신은 뺀다.
 * @returns {Promise<Array<{ name: string, host: string, url: string, version: string, ips: string[] }>>}
 */
export async function discoverPeers(status, { fetch = globalThis.fetch, timeoutMs = 2500, max = 24 } = {}) {
	const OS = new Set(["macOS", "linux", "windows"]);
	const candidates = Object.values(status?.Peer ?? {})
		.filter((peer) => peer?.Online && OS.has(peer.OS) && typeof peer.DNSName === "string" && peer.DNSName.includes(".ts.net"))
		.slice(0, max);
	const found = await Promise.all(candidates.map(async (peer) => {
		const host = peer.DNSName.replace(/\.$/, "").toLowerCase();
		const url = `http://${host}:${DEFAULT_PORT}`;
		const label = host.split(".")[0];
		const { version } = await peerHealth(label, url, { fetch, timeoutMs });
		if (!version) return null;
		// IP로 붙여 둔 컴퓨터도 같은 컴퓨터로 알아보도록 테일스케일 주소를 함께 돌려준다.
		const ips = (Array.isArray(peer.TailscaleIPs) ? peer.TailscaleIPs : []).filter((ip) => typeof ip === "string").map((ip) => ip.toLowerCase());
		return { name: suggestName(label), host: label, url, version, ips };
	}));
	return found.filter(Boolean);
}

/** 테일스케일 기기 이름에서 peer 이름 후보를 만든다. 허용 글자만 남기고, 남는 게 없으면 "peer". */
function suggestName(label) {
	return label.toLowerCase().replace(/[^a-z0-9_-]/g, "-").replace(/^[^a-z0-9]+/, "").slice(0, NAME_MAX) || "peer";
}

/** 테일스케일 status JSON 에서 짧은 이름(q-book)을 전체 이름(q-book.xxx.ts.net)으로. 없으면 null. */
export function tailnetName(status, short) {
	for (const peer of Object.values(status?.Peer ?? {})) {
		const dns = typeof peer?.DNSName === "string" ? peer.DNSName.replace(/\.$/, "").toLowerCase() : "";
		if (dns.split(".")[0] === short || String(peer?.HostName ?? "").toLowerCase() === short) return dns || null;
	}
	return null;
}

/**
 * 이 서버 자신을 가리키는 주소인가. 자기 자신을 붙이면 세션 목록을 부를 때마다 자기에게 다시 묻는다.
 * 같은 컴퓨터라도 포트가 다르면 다른 도슨트라서 붙일 수 있다. `url` 은 cleanPeerUrl 이 고친 주소(포트가 늘 있다).
 */
export function selfAddress(url, { port, status = null, localName = "" } = {}) {
	const { hostname, port: urlPort } = new URL(url);
	if (String(urlPort || DEFAULT_PORT) !== String(port)) return false;
	const h = hostname.toLowerCase();
	if (h === "localhost" || h.startsWith("127.") || h === "[::1]") return true;
	const self = status?.Self;
	if (Array.isArray(self?.TailscaleIPs) && self.TailscaleIPs.includes(h)) return true;
	if (typeof self?.DNSName === "string" && self.DNSName.replace(/\.$/, "").toLowerCase() === h) return true;
	const local = String(localName).toLowerCase().replace(/\.local$/, "");
	return Boolean(local) && h === `${local}.local`;
}
