// 세션 목록 module (ADR 0056). 이 컴퓨터의 세션 폴더와 다른 컴퓨터의 도슨트(peers.mjs)를 같은 제공자 interface 로 묶는다.
//
// 제공자 interface (두 종류가 모두 낸다):
//   id                      "claude", "@book" 처럼 세션 id 앞부분
//   host                    null 이면 이 컴퓨터, 아니면 다른 컴퓨터 이름
//   owns(sessionId)         이 제공자의 세션 id 인가(앞부분만 본다)
//   check(sessionId)        이 제공자가 가질 수 없는 모양의 id 면 400 을 던진다
//   list()                  세션 목록 항목들(정렬 전, 꾸미기 전). 자동 실행이면 `auto` 가 붙는다(ADR 0085)
//   describe(sessions)      목록에 보일 세션에 붙일 정보(저장소, 브랜치, 워크트리, 최근 작업)를 붙여 같은 순서로 돌려준다
//   transcript(sessionId)   정규화 전사 markdown
//   watch(sessionId, send)  라이브 사건을 send 로 흘리고 stop 을 돌려준다
//   idOf(path)              이 컴퓨터의 파일 경로가 이 제공자 목록의 세션이면 그 id, 아니면 null
import { readdir, readFile, realpath, stat } from "node:fs/promises";
import { basename, isAbsolute, join, relative, resolve, sep } from "node:path";
import { httpError } from "./errors.mjs";
import { watchSession } from "./live.mjs";
import { compareSessions, herdrEntryFor } from "./herdr-workspaces.mjs";
import { gitLocationOf, headOf } from "./repo.mjs";
import { recentLine } from "./session-recent.mjs";
import { autoKindOf, cleanSessionRules } from "./session-place.mjs";
import { isAuto } from "./session-view.mjs";
import { pickFromTail, readHead } from "./session-file.mjs";

// 컴퓨터마다 사람 세션과 자동 실행 세션의 목록 한도 (ADR 0085).
const LIST_MAX = 200;
const AUTO_LIST_MAX = 30;
const STAT_CONCURRENCY = 16;
const PLACES_MAX = 2000;
const MAX_SESSION_BYTES = 80 * 1024 * 1024;
const TRANSCRIPT_CACHE = 8;
// 최근 작업 한 줄은 꼬리부터 읽는다. 끝부분이 도구 결과뿐이면 한 번 더 넓게 읽는다.
const RECENT_TAIL_BYTES = [256 * 1024, 2 * 1024 * 1024];

/** 순서를 지키며 `limit` 개씩 동시에 처리한다. */
async function mapLimit(items, limit, fn) {
	const out = new Array(items.length);
	let next = 0;
	await Promise.all(Array.from({ length: Math.min(limit, items.length) }, async () => {
		while (next < items.length) {
			const i = next++;
			out[i] = await fn(items[i]);
		}
	}));
	return out;
}

/**
 * 이 컴퓨터의 호스트 adapter 들을 세션 제공자로. 파일은 `<home>/<adapter.dir>` 아래 `depth` 단계 폴더 안에 있고 이름이 `match` 와 맞아야 한다.
 * 파일을 읽는 일은 session-file.mjs, 읽은 글의 해석(목록 메타·숨김, 전사, 사건 카드)은 adapter 가 한다 (ADR 0054).
 * `adapter.stamp(path)` 는 본 파일 밖에서 전사에 들어가는 것(예: 서브에이전트 파일)의 변경 표시다.
 * 제공자들은 전사 캐시(최근 8개)와 작업 폴더별 git 위치 기억(최근 2,000개)을 함께 쓴다.
 * `herdr`(herdr-workspaces.mjs 의 `herdrWorkspaces()`)를 주면 Herdr 창에 열린 세션 항목에 `herdr: {workspace, label, number, pane}` 을 붙인다 (ADR 0060). 없으면 붙이지 않는다.
 * `sessionRules` 는 config.json 의 같은 이름 값이다. 자동 실행 판정(session-place.mjs)에서 기본 규칙보다 먼저 본다 (ADR 0085).
 * `sources` 는 파일 꼬리가 아닌 출처의 제공자 만들기 함수들이다: `make({ home, placeOf, rules, herdr })` → 제공자 또는 null. adapter 제공자 뒤에 붙고 placeOf, rules 를 함께 쓴다.
 */
export function localProviders(adapters, { home, herdr = null, open = null, sessionRules, sources = [] }) {
	const transcripts = new Map();
	const places = new Map();
	const rules = cleanSessionRules(sessionRules);
	/** 작업 폴더의 git 위치(저장소, 워크트리, gitdir). 폴더 구조는 잘 바뀌지 않아 폴더별로 기억한다. 넘치면 오래된 것부터 지운다. */
	const placeOf = (cwd) => {
		if (!cwd) return null;
		let place = places.get(cwd);
		if (place === undefined) {
			place = gitLocationOf(cwd);
			places.set(cwd, place);
			if (places.size > PLACES_MAX) places.delete(places.keys().next().value);
		} else {
			// 쓰인 순서를 새로 매겨 자주 쓰는 폴더가 먼저 빠지지 않게 한다.
			places.delete(cwd);
			places.set(cwd, place);
		}
		return place;
	};
	return [
		...adapters.map((adapter) => localProvider(adapter, { home, transcripts, placeOf, herdr, open, rules })),
		// 파일 꼬리가 아닌 출처(Antigravity 의 SQLite 등)는 제공자를 직접 만든다. 만들 수 없는 환경이면 null 이라 뺀다.
		...sources.map((make) => make({ home, placeOf, rules, herdr })).filter(Boolean),
	];
}

function localProvider(adapter, { home, transcripts, placeOf, herdr, open = null, rules }) {
	const { id, depth = 1, match = /\.jsonl$/, headBytes } = adapter;
	const root = join(home, adapter.dir);
	const metas = new Map();
	const recents = new Map();
	const walk = async (dir, level) => {
		const entries = await readdir(dir, { withFileTypes: true }).catch(() => []);
		const found = [];
		for (const entry of entries) {
			const path = join(dir, entry.name);
			if (level < depth) {
				if (entry.isDirectory()) found.push(...await walk(path, level + 1));
			} else if (entry.isFile() && match.test(entry.name)) found.push(path);
		}
		return found;
	};
	/** 목록이 보는 자리인가: root 아래 `depth` 단계 폴더 안에 있고 이름이 `match` 와 맞는 파일. 목록, id → 경로, 경로 → id 가 같은 규칙을 쓴다. */
	const listable = (path) => {
		const rel = relative(root, path);
		if (!rel || isAbsolute(rel)) return false;
		const parts = rel.split(sep);
		return parts[0] !== ".." && parts.length === depth + 1 && match.test(parts[depth]);
	};
	/** root 기준 상대 경로. 세션 id 에는 운영체제와 관계없이 `/` 로 쓴다(Windows 경로의 `\` 도 `/`). */
	const relOf = (path) => relative(root, path).split(sep).join("/");
	/** 세션 id → 파일 경로. id 는 `<제공자>:<root 기준 상대 경로>` 이다. */
	const pathOf = (sid) => {
		const path = resolve(root, sid.slice(id.length + 1));
		if (!listable(path)) throw httpError(400, "bad session id");
		return path;
	};
	/** 최근 작업 한 줄. 파일이 바뀌었을 때만 꼬리를 다시 읽는다. */
	const recent = async (sid) => {
		const path = pathOf(sid);
		const st = await stat(path);
		const cached = recents.get(path);
		if (cached?.mtimeMs === st.mtimeMs) return cached.line;
		const line = await pickFromTail(path, RECENT_TAIL_BYTES, (tail) => recentLine(adapter.events(tail)), st.size);
		recents.set(path, { mtimeMs: st.mtimeMs, line });
		return line;
	};
	return {
		id,
		host: null,
		owns: (sid) => sid.startsWith(`${id}:`),
		/** 머리 읽기는 파일이 바뀐 것만. 이어 쓰는 세션은 머리가 한 번 다 찼으면 다시 읽지 않는다. */
		async list() {
			const out = [];
			const openList = (await herdr?.sessions()) ?? new Map();
			const paths = await walk(root, 0);
			// 사라진 파일의 기억은 지운다.
			const seen = new Set(paths);
			for (const cache of [metas, recents]) for (const path of cache.keys()) if (!seen.has(path)) cache.delete(path);
			const stats = await mapLimit(paths, STAT_CONCURRENCY, (path) => stat(path).catch(() => null));
			const now = Date.now();
			for (const [i, path] of paths.entries()) {
				const st = stats[i];
				if (!st?.size) continue;
				const cached = metas.get(path);
				let m;
				if (cached && (cached.mtimeMs === st.mtimeMs || (cached.m && cached.full && st.size >= cached.size))) m = cached.m;
				else {
					m = await adapter.meta(await readHead(path, headBytes), path, { headFull: st.size >= headBytes });
					metas.set(path, { mtimeMs: st.mtimeMs, size: st.size, full: st.size >= headBytes, m });
				}
				if (!m) continue;
				const rel = relOf(path);
				const place = herdrEntryFor(openList, path);
				const session = {
					id: `${id}:${rel}`,
					provider: id,
					title: m.title,
					project: m.cwd ? basename(m.cwd) : rel.split("/")[0],
					cwd: m.cwd,
					started: m.started,
					updated: st.mtime.toISOString(),
					bytes: st.size,
					first: m.first ?? null,
					host: null,
					home,
					...(place ? { herdr: place } : {}),
				};
				const auto = autoKindOf({ ...session, auto: m.auto }, { home, rules, now });
				out.push(auto ? { ...session, auto } : session);
			}
			return out;
		},
		/** 브랜치는 바뀌므로 매번 HEAD 를 읽는다. 같은 gitdir 은 한 번만 읽는다. */
		async describe(sessions) {
			const heads = new Map(), gone = new Map(), opens = new Map();
			// 세션 파일을 열어 두는 제공자만 "지금 열림"을 판정한다. lsof 결과는 이 목록(사람 200개와 자동 실행 30개)에만 쓴다.
			const openNow = adapter.holdsSessionFileOpen && open ? await open().catch(() => null) : null;
			const openSet = openNow ? new Set(await Promise.all([...openNow].map((file) => realpath(file).catch(() => file)))) : null;
			const missing = async (cwd) => {
				if (!cwd || !isAbsolute(cwd)) return false;
				if (!gone.has(cwd)) {
					const error = await stat(cwd).then(() => null, (e) => e);
					gone.set(cwd, error?.code === "ENOENT" || error?.code === "ENOTDIR");
				}
				return gone.get(cwd);
			};
			return Promise.all(sessions.map(async (session) => {
				const place = await placeOf(session.cwd);
				if (place?.gitdir && !heads.has(place.gitdir)) heads.set(place.gitdir, headOf(place.gitdir));
				const head = place?.gitdir ? await heads.get(place.gitdir) : null;
				// 자동 실행 세션은 짧은 카드로만 보여 최근 작업 꼬리를 읽지 않는다.
				const line = isAuto(session) ? "" : await recent(session.id).catch(() => "");
				const closed = await missing(session.cwd);
				if (openSet && !opens.has(session.id)) opens.set(session.id, await realpath(pathOf(session.id)).catch(() => null));
				const open = openSet ? openSet.has(opens.get(session.id)) : null;
				return { ...session, ...(session.cwd ? { repo: place?.repo ?? null } : {}), ...(place?.worktree ? { worktree: place.worktree } : {}), ...head, ...(line ? { recent: line } : {}), ...(closed ? { closed: true } : {}), ...(openSet ? { open } : {}) };
			}));
		},
		/** 같은 파일(크기·수정 시각·stamp)이면 정규화 결과를 다시 쓴다. 질문·원문 보기·전사 보기가 함께 쓴다. */
		async transcript(sid) {
			const path = pathOf(sid);
			const st = await stat(path);
			if (st.size > MAX_SESSION_BYTES) throw httpError(413, "session too large");
			const version = `${st.size}:${st.mtimeMs}:${adapter.stamp ? await adapter.stamp(path) : ""}`;
			const cached = transcripts.get(path);
			if (cached?.version === version) return cached.md;
			const md = await adapter.transcript(await readFile(path, "utf8"), path);
			transcripts.delete(path);
			transcripts.set(path, { version, md });
			while (transcripts.size > TRANSCRIPT_CACHE) transcripts.delete(transcripts.keys().next().value);
			return md;
		},
		check: (sid) => void pathOf(sid),
		watch: (sid, send) => watchSession(pathOf(sid), adapter, send),
		/** 목록이 보지 않는 자리의 파일, 아직 저장되지 않은 새 세션(첫 메시지 전)의 빈 파일은 null. */
		async idOf(path) {
			if (!listable(path)) return null;
			const st = await stat(path).catch(() => null);
			if (!st?.isFile() || !st.size) return null;
			return `${id}:${relOf(path)}`;
		},
	};
}

/**
 * 제공자들 위의 세션 목록. 세션 id 로 제공자 찾기, 합친 목록(사람 세션은 Herdr 에 열린 것 먼저, 그다음 최근 활동 순으로 컴퓨터마다 200개.
 * 그 뒤에 자동 실행 세션을 최근 순으로 컴퓨터마다 30개. 꾸미기는 그 세션을 가진 제공자가), 이 컴퓨터의 파일 경로 → 세션 id 를 맡는다.
 */
export function sessionCatalog(input) {
	// replacePeers 가 바꾸므로 받은 배열을 그대로 쓰지 않는다.
	const providers = [...input];
	/** 모르는 제공자, 그 제공자가 가질 수 없는 id 는 400. 라이브 스트림을 열기 전에 부를 수 있도록 바로 던진다. */
	const providerOf = (sessionId) => {
		const provider = providers.find((p) => p.owns(sessionId));
		if (!provider) throw httpError(400, "unknown provider");
		provider.check(sessionId);
		return provider;
	};
	// 감시기는 세션마다 하나. 화면 구독과 미리 설명이 함께 쓰고, 구독이 하나도 남지 않으면 멈춘다 (ADR 0075).
	const LIVE_PER_SESSION = 16;
	const LIVE_TOTAL = 128;
	const watches = new Map();
	let live = 0;
	/** 스트림을 열기 전에 자리가 있는지 본다. 헤더를 보낸 뒤에는 상태 코드를 바꿀 수 없어 여기서 먼저 확인한다. */
	const checkWatch = (sessionId) => {
		const provider = providerOf(sessionId);
		const entry = watches.get(sessionId);
		if ((entry?.subscribers.size ?? 0) >= LIVE_PER_SESSION || live >= LIVE_TOTAL) {
			throw httpError(503, "지금은 이 세션을 지켜볼 수 없어요. 잠시 뒤 다시 시도해 주세요.");
		}
		return provider;
	};
	// 감시기가 이미 돌고 있을 때 들어온 구독도 처음 연 것과 같은 화면을 보게, 보낸 사건을 최근 몇 개 기억했다가 이어 보낸다.
	// 텔레그램 봇이나 미리 설명이 먼저 지켜보던 세션을 웹에서 열면 재생 카드와 hello 가 오지 않아 작업 내용이 비어 있었다.
	const LIVE_HISTORY = 24;
	const watch = (sessionId, send) => {
		const provider = checkWatch(sessionId);
		let entry = watches.get(sessionId);
		if (entry) {
			// 늦게 들어온 구독에게는 지나간 사건이므로 past 로 보낸다. hello 와 경고는 그대로.
			for (const ev of entry.history) send(ev.kind === "hello" || ev.kind === "warn" ? ev : { ...ev, past: true });
		} else {
			const subscribers = new Set(), history = [];
			entry = {
				subscribers, history, provider,
				stop: provider.watch(sessionId, (ev) => {
					history.push(ev);
					if (history.length > LIVE_HISTORY) history.splice(0, history.length - LIVE_HISTORY);
					for (const fn of [...subscribers]) fn(ev);
				}),
			};
			watches.set(sessionId, entry);
		}
		entry.subscribers.add(send);
		live++;
		let stopped = false;
		return () => {
			if (stopped) return;
			stopped = true;
			live--;
			entry.subscribers.delete(send);
			// 연결이 바뀌어 이미 멈춘 감시라면 같은 세션의 새 감시를 지우지 않는다.
			if (!entry.subscribers.size && watches.get(sessionId) === entry) { entry.stop(); watches.delete(sessionId); }
		};
	};
	return {
		providerOf,
		/** 다른 컴퓨터 제공자만 바꾼다. 이 컴퓨터 제공자는 그대로 앞에 두어 정렬 순서가 바뀌지 않는다. 빠진 제공자의 감시는 멈추고 지켜보던 화면에 알린다. */
		replacePeers(next) {
			const local = providers.filter((p) => p.host == null);
			providers.splice(0, providers.length, ...local, ...next);
			for (const [sessionId, entry] of watches) {
				if (providers.includes(entry.provider)) continue;
				entry.stop();
				watches.delete(sessionId);
				const notice = { kind: "warn", text: "다른 컴퓨터 연결이 바뀌어 이 세션을 더 지켜볼 수 없어요. 세션을 다시 열어 주세요.", at: new Date().toISOString() };
				for (const fn of [...entry.subscribers]) fn(notice);
			}
		},
		/** 지금 붙어 있는 다른 컴퓨터 제공자들. */
		peers: () => providers.filter((p) => p.host != null),
		/** localOnly 면 이 컴퓨터 세션만. 다른 컴퓨터의 도슨트가 부르는 목록(ADR 0080). */
		async list({ localOnly = false } = {}) {
			const active = localOnly ? providers.filter((p) => p.host == null) : [...providers];
			const listed = await Promise.all(active.map(async (provider) => (await provider.list()).map((session) => ({ provider, session }))));
			const all = listed.flat();
			const hostOrder = (host) => active.findIndex((p) => p.host === host);
			// 사람 세션: Herdr 에 열린 것이 먼저(ADR 0060), 나머지는 최근 활동 순. 자르기 전에 정렬해 Herdr 세션이 한도 밖으로 밀리지 않는다.
			const people = all.filter((entry) => !isAuto(entry.session)).sort((a, b) => compareSessions(a.session, b.session, hostOrder));
			// 자동 실행: 최근 활동 순. updated 는 ISO UTC 문자열이라 < > 비교로 충분하다.
			const automatic = all.filter((entry) => isAuto(entry.session)).sort((a, b) => {
				const ua = a.session.updated ?? "", ub = b.session.updated ?? "";
				return ua < ub ? 1 : ua > ub ? -1 : 0;
			});
			// 컴퓨터마다 따로 센다. 세션이 많은 컴퓨터가 다른 컴퓨터 몫을, 자동 실행이 사람 세션 몫을 가져가지 않는다 (ADR 0080, 0085).
			const capped = (entries, max) => {
				const perHost = new Map();
				return entries.filter((entry) => {
					const host = entry.provider.host ?? null, count = perHost.get(host) ?? 0;
					if (count >= max) return false;
					perHost.set(host, count + 1);
					return true;
				});
			};
			// 사람 세션이 늘 앞이라 앞부분만 읽는 옛 소비자도 사람 세션을 받는다.
			const top = [...capped(people, LIST_MAX), ...capped(automatic, AUTO_LIST_MAX)];
			const described = new Map();
			await Promise.all(active.map(async (provider) => {
				const own = top.filter((entry) => entry.provider === provider).map((entry) => entry.session);
				if (!own.length) return;
				(await provider.describe(own)).forEach((session, i) => described.set(own[i], session));
			}));
			return top.map((entry) => described.get(entry.session));
		},
		transcript: async (sessionId) => providerOf(sessionId).transcript(sessionId),
		watch,
		checkWatch,
		/** 에이전트가 알려 준 자기 세션 파일 경로 → 세션 id (docent herdr, ADR 0044). 이 컴퓨터의 제공자만 답한다. */
		async resolve(path) {
			const absolute = resolve(path);
			for (const provider of providers) {
				const id = await provider.idOf(absolute);
				if (id) return id;
			}
			throw httpError(404, "이 파일은 도슨트가 읽는 세션 폴더에 없거나 아직 비어 있어요.");
		},
	};
}
