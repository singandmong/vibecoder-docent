// 휴대폰 중계 전송(호스팅 PWA). HttpTransport 의 fetchImpl 자리에 끼우는 `(url, init) => Promise<Response>`.
// 중계 WebSocket 하나(`relay/core.ts` 규격) 위에서 종단 암호화(relay-crypto.mjs)한 요청과 스트리밍 답을 id 로 나눠 싣는다
// (crates/docent-server/src/relay/client.rs 규격):
// - 휴대폰 → PC: `req {id,m,p,h,b?}`, `abort {id}`. PC → 휴대폰: `head {id,s,h}`, `chunk {id,d}`, `end {id}`, `err {id,e}`. `b`, `d` 는 표준 base64.
// - 25초마다 `{"type":"ping"}`, 30초 안에 `pong` 이 없으면 닫는다. 끊긴 뒤에는 다음 요청이 1초에서 30초까지 두 배씩 기다렸다 다시 붙는다.
// - 4401(해지, 짝짓기 거부)로 닫히면 onRevoked 를 한 번 부르고 다시 붙지 않는다. 1012 는 PC 가 다시 켜지는 중이다.
import { BrowserE2eeSession, fromB64, toB64 } from "./relay-crypto.mjs";

const PING_EVERY = 25_000, PONG_WITHIN = 30_000, HANDSHAKE = 15_000, BACKOFF_MAX = 30_000;
const NO_BODY = new Set([204, 205, 304]);
const enc = new TextEncoder(), dec = new TextDecoder();
const abortError = (signal) => signal.reason ?? new DOMException("The operation was aborted.", "AbortError");
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/**
 * config: parseAndVerifyOffer 가 준 offer(`code` 가 있으면 처음 짝짓기). options:
 * `deviceKey`(getOrCreateDeviceKey), `deviceName`, `t`(화면 글), `onPaired(offer)`(코드를 쓴 짝짓기가 받아들여짐, 코드를 뺀 offer),
 * `onRevoked()`(4401), `WebSocket`(시험에서 바꿔 끼운다).
 */
export function createRelayFetch(config, { deviceKey, deviceName, t = (key) => key, onPaired, onRevoked, WebSocket: Socket = globalThis.WebSocket } = {}) {
	let offer = config, live = null, connecting = null, failures = 0, revoked = false, nextId = 0;

	async function open() {
		const ws = new Socket(`${offer.relay.replace(/\/+$/, "")}/v1/ws?server_id=${offer.sid}&role=phone&v=1`);
		ws.binaryType = "arraybuffer";
		const inbox = [];
		let wake = null, session = null, sending = Promise.resolve(), receiving = Promise.resolve();
		let opened = false, pcSeen = false, ping = null, pong = null, handshakeTimer = null;
		const conn = { pending: new Map(), failure: null, send };
		const poke = () => { wake?.(); wake = null; };
		function fail(error, code = 1000) {
			if (conn.failure) return;
			conn.failure = error;
			clearInterval(ping); clearTimeout(pong); clearTimeout(handshakeTimer);
			try { ws.close(code); } catch {}
			for (const entry of [...conn.pending.values()]) entry.fail(error);
			poke();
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
			ping = setInterval(() => {
				ws.send('{"type":"ping"}');
				pong ??= setTimeout(() => fail(new Error(t("web.relay.lost"))), PONG_WITHIN);
			}, PING_EVERY);
		};
		ws.onclose = ({ code }) => {
			if (code === 4401 && !revoked) {
				revoked = true;
				fail(new Error(t("web.relay.revoked")));
				onRevoked?.();
			}
			fail(new Error(t(code === 1012 ? "web.relay.pc_offline" : session ? "web.relay.lost" : "web.relay.unreachable")));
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
			receiving = receiving.then(async () => {
				if (conn.failure) return;
				const msg = JSON.parse(dec.decode(await session.decrypt(bytes)));
				const entry = conn.pending.get(msg.id);
				if (entry && Object.hasOwn(entry.on, msg.t)) entry.on[msg.t](msg);
			}).catch(() => fail(new Error(t("web.relay.lost")), 4400));
		};
		handshakeTimer = setTimeout(() => fail(new Error(t(opened && !pcSeen ? "web.relay.pc_offline" : "web.relay.unreachable"))), HANDSHAKE);

		try {
			while ((await next()) instanceof Uint8Array);
			session = await BrowserE2eeSession.handshake((bytes) => ws.send(bytes), nextFrame, offer, deviceKey, deviceName);
		} catch {
			// welcome 서명이 QR 의 PC 공개키와 맞지 않거나 규격이 틀렸다. 먼저 닫혔으면 그 까닭을 그대로 낸다.
			fail(new Error(t("web.relay.bad_pc")), 4400);
			throw conn.failure;
		} finally {
			clearTimeout(handshakeTimer);
		}
		return conn;
	}

	async function connection() {
		if (live && !live.failure) return live;
		connecting ??= (async () => {
			try {
				if (failures) await sleep(Math.min(1000 * 2 ** (failures - 1), BACKOFF_MAX));
				if (revoked) throw new Error(t("web.relay.revoked"));
				live = await open();
				failures = 0;
				if (offer.code) {
					const { code, ...paired } = offer;
					offer = paired;
					onPaired?.(paired);
				}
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

	return async function relayFetch(url, init = {}) {
		const { signal } = init;
		if (signal?.aborted) throw abortError(signal);
		if (revoked) throw new Error(t("web.relay.revoked"));
		const conn = await connection();
		if (signal?.aborted) throw abortError(signal);
		const id = nextId = (nextId + 1) % 2 ** 32;
		const target = new URL(url);
		const req = { t: "req", id, m: (init.method ?? "GET").toUpperCase(), p: target.pathname + target.search, h: Object.fromEntries(new Headers(init.headers)) };
		// HttpTransport 는 본문을 문자열로 준다. 중계 프레임 한도(64 KiB) 때문에 본문은 48 KiB 남짓까지다.
		if (init.body != null) req.b = toB64(typeof init.body === "string" ? enc.encode(init.body) : init.body);
		return new Promise((resolve, reject) => {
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
	};
}
