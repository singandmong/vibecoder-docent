// 모바일 릴레이 전송(호스팅 PWA). HttpTransport 의 fetchImpl 자리에 끼우는 `(url, init) => Promise<Response>`.
// 릴레이 WebSocket 하나(`relay/core.ts` 규격) 위에서 종단 암호화(relay-crypto.mjs)한 요청과 스트리밍 답을 id 로 나눠 싣는다
// (crates/docent-server/src/relay/client.rs 규격):
// - 휴대폰 → PC: `req {id,m,p,h,b?}`, `abort {id}`. PC → 휴대폰: `head {id,s,h}`, `chunk {id,d}`, `end {id}`, `err {id,e}`. `b`, `d` 는 표준 base64.
// - 25초마다 `{"type":"ping"}`, 30초 안에 `pong` 이 없으면 닫는다. 끊긴 뒤에는 다음 요청이 1초에서 30초까지 두 배씩 기다렸다 다시 붙는다.
// - PC 가 암호화 채널로 보낸 `{"t":"revoked"}` 를 받을 때만 onRevoked 를 부르고 페어링을 지운다(평문 4401 만으로는 지우지 않는다). 1012 는 PC 가 다시 켜지는 중이다.
import { BrowserE2eeSession, fromB64, toB64 } from "./relay-crypto.mjs";

const PING_EVERY = 25_000, PONG_WITHIN = 30_000, PROBE_PONG = 4_000, HANDSHAKE = 15_000, BACKOFF_MAX = 30_000, MIN_STABLE = 30_000;
const MAX_BODY = 64 * 1024, MAX_REQ_JSON = 128 * 1024 - 24;
const NO_BODY = new Set([204, 205, 304]);
const enc = new TextEncoder(), dec = new TextDecoder();
const abortError = (signal) => signal.reason ?? new DOMException("The operation was aborted.", "AbortError");
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

function bodyToBytes(body) {
	if (body == null) return null;
	if (typeof body === "string") return enc.encode(body);
	if (body instanceof Uint8Array) return body;
	if (body instanceof ArrayBuffer) return new Uint8Array(body);
	if (ArrayBuffer.isView(body)) return new Uint8Array(body.buffer, body.byteOffset, body.byteLength);
	throw new TypeError("unsupported relay request body");
}

/**
 * config: parseAndVerifyOffer 가 준 offer(`code` 가 있으면 처음 페어링). options:
 * `deviceKey`(getOrCreateDeviceKey), `deviceName`, `t`(화면 글), `onPaired(offer)`(코드를 쓴 페어링이 받아들여짐, 코드를 뺀 offer),
 * `onRevoked()`(PC 가 암호화 채널로 보낸 revoked), `onStatus({connected, error})`, `autoReconnect`(끊긴 뒤 백그라운드 자동 재연결),
 * `WebSocket`(시험에서 바꿔 끼운다).
 */
export function createRelayFetch(config, { deviceKey, deviceName, t = (key) => key, onPaired, onRevoked, onStatus, autoReconnect = false, reconnectBaseMs = 1000, WebSocket: Socket = globalThis.WebSocket } = {}) {
	let offer = config, live = null, connecting = null, failures = 0, revoked = false, closed = false, nextId = 0;
	let everConnected = !config?.code, reconnectTimer = null;

	function clearReconnect() {
		if (reconnectTimer) { clearTimeout(reconnectTimer); reconnectTimer = null; }
	}
	function scheduleReconnect() {
		if (!autoReconnect || closed || revoked || !everConnected || live || connecting || reconnectTimer) return;
		if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
		const step = Math.max(1, failures);
		const base = Math.min(reconnectBaseMs * 2 ** (step - 1), BACKOFF_MAX);
		const delay = failures === 0 ? reconnectBaseMs : base + Math.floor(Math.random() * base * 0.5);
		reconnectTimer = setTimeout(() => {
			reconnectTimer = null;
			if (!closed && !revoked && !live && !connecting) {
				connection({ skipBackoff: true }).catch(() => scheduleReconnect());
			}
		}, delay);
		reconnectTimer.unref?.();
	}
	const onGlobalWake = () => {
		if (closed || revoked || !everConnected) return;
		if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
		if (!live && !connecting) {
			clearReconnect();
			failures = Math.min(failures, 1);
			connection({ skipBackoff: true }).catch(() => scheduleReconnect());
		}
	};
	if (autoReconnect) {
		if (typeof document !== "undefined") document.addEventListener("visibilitychange", onGlobalWake);
		if (typeof window !== "undefined") window.addEventListener("online", onGlobalWake);
	}
	function stopGlobalWake() {
		clearReconnect();
		if (typeof document !== "undefined") document.removeEventListener("visibilitychange", onGlobalWake);
		if (typeof window !== "undefined") window.removeEventListener("online", onGlobalWake);
	}

	async function open() {
		const ws = new Socket(`${offer.relay.replace(/\/+$/, "")}/v1/ws?server_id=${offer.sid}&role=phone&v=1`);
		ws.binaryType = "arraybuffer";
		const inbox = [];
		let wake = null, session = null, sending = Promise.resolve(), receiving = Promise.resolve();
		let opened = false, pcSeen = false, ping = null, pong = null, handshakeTimer = null, stableTimer = null, lastTick = Date.now();
		const conn = { pending: new Map(), failure: null, send, close: () => fail(new Error(t("web.relay.lost")), 1000) };
		const poke = () => { wake?.(); wake = null; };
		const sendPing = (within) => {
			if (conn.failure || !opened) return;
			try { ws.send('{"type":"ping"}'); } catch { fail(new Error(t("web.relay.lost"))); return; }
			if (within < PONG_WITHIN && pong) { clearTimeout(pong); pong = null; }
			if (!pong) {
				pong = setTimeout(() => fail(new Error(t("web.relay.lost"))), within);
				pong.unref?.();
			}
		};
		const onWake = () => {
			if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
			if (session && !conn.failure) sendPing(PROBE_PONG);
		};
		function detachListeners() {
			if (typeof document !== "undefined") document.removeEventListener("visibilitychange", onWake);
			if (typeof window !== "undefined") window.removeEventListener("online", onWake);
		}
		function fail(error, code = 1000) {
			if (conn.failure) return;
			conn.failure = error;
			clearInterval(ping); clearTimeout(pong); clearTimeout(handshakeTimer); clearTimeout(stableTimer);
			detachListeners();
			const wasLive = live === conn;
			if (wasLive) live = null;
			for (const entry of [...conn.pending.values()]) entry.fail(error);
			poke();
			try { ws.close(code); } catch {}
			if (wasLive && !closed && !revoked) {
				onStatus?.({ connected: false, error });
				scheduleReconnect();
			}
		}
		function send(msg) {
			sending = sending.then(async () => {
				const frame = await session.encrypt(enc.encode(JSON.stringify(msg)));
				if (!conn.failure) ws.send(frame);
			}).catch(() => fail(new Error(t("web.relay.lost")), 4400));
		}
		const next = async () => {
			while (!inbox.length) {
				if (conn.failure) throw conn.failure;
				await new Promise((done) => { wake = done; });
			}
			return inbox.shift();
		};
		async function nextFrame() {
			for (;;) {
				const msg = await next();
				if (msg instanceof Uint8Array) return msg;
			}
		}

		ws.onopen = () => {
			opened = true;
			lastTick = Date.now();
			ping = setInterval(() => {
				const now = Date.now();
				const drifted = now - lastTick > PING_EVERY * 2;
				lastTick = now;
				sendPing(drifted ? PROBE_PONG : PONG_WITHIN);
			}, PING_EVERY);
			ping.unref?.();
			if (typeof document !== "undefined") document.addEventListener("visibilitychange", onWake);
			if (typeof window !== "undefined") window.addEventListener("online", onWake);
		};
		const markRevoked = () => {
			if (revoked) return;
			revoked = true;
			stopGlobalWake();
			fail(new Error(t("web.relay.revoked")), 4401);
			onRevoked?.();
		};
		const enqueueDecrypt = (bytes) => {
			receiving = receiving.then(async () => {
				const msg = JSON.parse(dec.decode(await session.decrypt(bytes)));
				if (msg.t === "revoked" || msg.type === "revoked") { markRevoked(); return; }
				if (conn.failure) return;
				const entry = conn.pending.get(msg.id);
				if (entry && Object.hasOwn(entry.on, msg.t)) entry.on[msg.t](msg);
			}).catch(() => fail(new Error(t("web.relay.lost")), 4400));
		};
		ws.onclose = ({ code }) => {
			// PC 가 보낸 암호화 `revoked` 프레임이 close 직전에 도착했을 수 있으니, 이미 받은 복호화 큐를 마친 뒤 닫힘을 확정한다.
			const closeError = new Error(t(code === 1012 ? "web.relay.pc_offline" : session ? "web.relay.lost" : "web.relay.unreachable"));
			if (session) void receiving.finally(() => fail(closeError));
			else fail(closeError);
		};
		ws.onmessage = ({ data }) => {
			if (typeof data === "string") {
				let msg;
				try { msg = JSON.parse(data); } catch { return; }
				if (msg?.type === "pong") { clearTimeout(pong); pong = null; }
				// PC 가 없으면 relay 는 `ready {pcOnline:false}` 를 보내고, PC 가 붙으면 `ready {pcOnline:true}` 를 다시 보낸다.
				else if (msg?.type === "ready" && msg.pcOnline) { pcSeen = true; inbox.push(msg); poke(); }
				return;
			}
			const bytes = new Uint8Array(data);
			if (!session) { inbox.push(bytes); poke(); return; }
			// 복호화는 카운터 순서대로 하나씩.
			enqueueDecrypt(bytes);
		};
		handshakeTimer = setTimeout(() => fail(new Error(t(opened && !pcSeen ? "web.relay.pc_offline" : "web.relay.unreachable"))), HANDSHAKE);
		handshakeTimer.unref?.();

		try {
			while ((await next()) instanceof Uint8Array);
			session = await BrowserE2eeSession.handshake((bytes) => ws.send(bytes), nextFrame, offer, deviceKey, deviceName);
			// auth_ok 복호화 도중 먼저 도착해 inbox 에 쌓인 이진 프레임(예: 즉시 revoked)을 빠짐없이 복호화 큐로 넘긴다.
			while (inbox.length) {
				const item = inbox.shift();
				if (item instanceof Uint8Array) enqueueDecrypt(item);
			}
			// 복호화 도중 이미 닫혔다면 실패한 연결을 돌려주지 않는다.
			if (conn.failure) throw conn.failure;
			stableTimer = setTimeout(() => { failures = 0; }, MIN_STABLE);
			stableTimer.unref?.();
		} catch (error) {
			if (error?.revoked) {
				markRevoked();
				throw new Error(t("web.relay.revoked"));
			}
			// welcome 서명이 QR 의 PC 공개키와 맞지 않거나 규격이 틀렸다. 먼저 닫혔으면 그 까닭을 그대로 낸다.
			fail(new Error(t("web.relay.bad_pc")), 4400);
			throw conn.failure;
		} finally {
			clearTimeout(handshakeTimer);
		}
		return conn;
	}

	async function connection({ skipBackoff = false } = {}) {
		if (closed) throw new Error(t("web.relay.lost"));
		if (live && !live.failure) return live;
		clearReconnect();
		connecting ??= (async () => {
			try {
				if (!skipBackoff && failures) {
					const base = Math.min(reconnectBaseMs * 2 ** (failures - 1), BACKOFF_MAX);
					await sleep(base + Math.floor(Math.random() * base * 0.5));
				}
				if (closed) throw new Error(t("web.relay.lost"));
				if (revoked) throw new Error(t("web.relay.revoked"));
				const conn = await open();
				if (closed) { conn.close(); throw new Error(t("web.relay.lost")); }
				live = conn;
				everConnected = true;
				if (offer.code) {
					const { code, ...paired } = offer;
					offer = paired;
					onPaired?.(paired);
				}
				onStatus?.({ connected: true });
				return live;
			} catch (error) {
				failures++;
				throw error;
			} finally {
				connecting = null;
			}
		})();
		return connecting;
	}

	async function relayFetch(url, init = {}) {
		const { signal } = init;
		if (signal?.aborted) throw abortError(signal);
		if (revoked) throw new Error(t("web.relay.revoked"));
		if (closed) throw new Error(t("web.relay.lost"));
		const bodyBytes = bodyToBytes(init.body);
		if (bodyBytes && bodyBytes.byteLength > MAX_BODY) {
			return new Response(JSON.stringify({ error: t("server.http.too_large") }), { status: 413, headers: { "content-type": "application/json; charset=utf-8" } });
		}
		const target = new URL(url);
		const id = nextId = (nextId + 1) % 2 ** 32;
		const req = { t: "req", id, m: (init.method ?? "GET").toUpperCase(), p: target.pathname + target.search, h: Object.fromEntries(new Headers(init.headers)) };
		if (bodyBytes) req.b = toB64(bodyBytes);
		// 서버 본문 한도(64 KiB)의 base64 와 헤더, GCM 꼬리를 합쳐도 릴레이 프레임 한도(128 KiB)를 넘지 않게 미리 막아 소켓을 지킨다.
		if (enc.encode(JSON.stringify(req)).byteLength > MAX_REQ_JSON) {
			return new Response(JSON.stringify({ error: t("server.http.too_large") }), { status: 413, headers: { "content-type": "application/json; charset=utf-8" } });
		}
		const conn = await connection();
		if (signal?.aborted) throw abortError(signal);
		if (conn.failure) throw conn.failure;
		return new Promise((resolve, reject) => {
			if (conn.failure) { reject(conn.failure); return; }
			let stream = null;
			const done = () => { conn.pending.delete(id); signal?.removeEventListener("abort", onAbort); };
			const entry = {
				on: {
					head(msg) {
						if (stream) return;
						const body = NO_BODY.has(msg.s) ? null : new ReadableStream({
							start(controller) { stream = controller; },
							cancel() { if (conn.pending.has(id)) { done(); conn.send({ t: "abort", id }); } },
						});
						resolve(new Response(body, { status: msg.s, headers: msg.h }));
					},
					chunk(msg) { stream?.enqueue(fromB64(msg.d)); },
					end() { done(); stream?.close(); },
					err(msg) { entry.fail(new Error(msg.e)); },
				},
				fail(error) { done(); if (stream) stream.error(error); else reject(error); },
			};
			const onAbort = () => { entry.fail(abortError(signal)); if (!conn.failure) conn.send({ t: "abort", id }); };
			conn.pending.set(id, entry);
			signal?.addEventListener("abort", onAbort, { once: true });
			conn.send(req);
		});
	}
	relayFetch.close = () => {
		closed = true;
		stopGlobalWake();
		live?.close();
		live = null;
	};
	return relayFetch;
}
