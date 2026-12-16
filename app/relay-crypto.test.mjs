// 모바일 릴레이의 브라우저 쪽(app/relay-crypto.mjs, app/relay-transport.mjs). Node 내장 crypto.subtle 로 돈다.
// 가짜 PC 는 crates/docent-server/src/relay/crypto.rs 의 바이트 규격을 이 파일에서 따로 이어 붙여 검증한다(모듈 코드를 다시 쓰지 않는다).
import { test } from "node:test";
import assert from "node:assert/strict";
import { BrowserE2eeSession, b64u, deriveKeys, fromB64, fromB64u, getOrCreateDeviceKey, parseAndVerifyOffer, serverId, toB64 } from "./relay-crypto.mjs";
import { createRelayFetch } from "./relay-transport.mjs";

const subtle = globalThis.crypto.subtle;
const enc = new TextEncoder(), dec = new TextDecoder();
const ECDSA = { name: "ECDSA", namedCurve: "P-256" }, SIGN = { name: "ECDSA", hash: "SHA-256" }, ECDH = { name: "ECDH", namedCurve: "P-256" };
const hex = (b) => Buffer.from(b).toString("hex");
const unhex = (s) => new Uint8Array(Buffer.from(s, "hex"));
const cat = (...parts) => new Uint8Array(Buffer.concat(parts.map((p) => Buffer.from(p))));
const fill = (n, v) => new Uint8Array(n).fill(v);
const raw = async (key) => new Uint8Array(await subtle.exportKey("raw", key));

async function pcIdentity() {
	const key = await subtle.generateKey(ECDSA, false, ["sign", "verify"]);
	const pub = await raw(key.publicKey);
	return { key, pub, sid: await serverId(pub) };
}
const offerJson = (pc, extra = {}) => ({ v: 1, sid: pc.sid, pub: b64u(pc.pub), relay: "wss://relay.test", code: "01ABCDEF", name: "Studio", ...extra });
const offerLink = (json) => `https://app.test/#offer=${b64u(enc.encode(JSON.stringify(json)))}`;

test("rejects_forged_offer_where_sid_does_not_match_pub", async () => {
	const pc = await pcIdentity(), other = await pcIdentity();
	// 릴레이나 링크를 바꾼 사람이 자기 공개키를 넣고 원래 sid 를 남긴 경우.
	await assert.rejects(parseAndVerifyOffer(offerLink(offerJson(pc, { pub: b64u(other.pub) }))));
	await assert.rejects(parseAndVerifyOffer(offerLink(offerJson(pc, { sid: other.sid }))));
	await assert.rejects(parseAndVerifyOffer(offerLink(offerJson(pc, { sid: "0".repeat(32) }))));
	// 모양이 틀린 offer.
	await assert.rejects(parseAndVerifyOffer(offerLink(offerJson(pc, { v: 2 }))));
	await assert.rejects(parseAndVerifyOffer(offerLink(offerJson(pc, { relay: "https://relay.test" }))));
	await assert.rejects(parseAndVerifyOffer(offerLink(offerJson(pc, { relay: "wss://relay.test?x=1" }))));
	await assert.rejects(parseAndVerifyOffer(offerLink(offerJson(pc, { relay: "wss://relay.test#frag" }))));
	await assert.rejects(parseAndVerifyOffer(offerLink(offerJson(pc, { code: "123" }))));
	await assert.rejects(parseAndVerifyOffer(offerLink(offerJson(pc, { pub: `${b64u(pc.pub)}=` }))));
	await assert.rejects(parseAndVerifyOffer("#offer=not-json"));
	await assert.rejects(parseAndVerifyOffer("https://app.test/"));
});

test("parses_valid_offer_from_fragment", async () => {
	const pc = await pcIdentity();
	const json = offerJson(pc);
	const link = offerLink(json);
	const want = { v: 1, sid: pc.sid, pub: b64u(pc.pub), relay: "wss://relay.test", code: "01ABCDEF", name: "Studio" };
	assert.deepEqual(await parseAndVerifyOffer(link), want);
	assert.deepEqual(await parseAndVerifyOffer(link.slice(link.indexOf("#"))), want, "location.hash");
	assert.deepEqual(await parseAndVerifyOffer(`  ${link}\n`), want, "붙여 넣은 링크의 앞뒤 빈칸");
	// 페어링한 뒤 저장하는 offer 에는 코드가 없다.
	const { code, ...paired } = want;
	assert.equal(code, "01ABCDEF");
	assert.deepEqual(await parseAndVerifyOffer(offerLink(paired)), paired);
});

test("device_key_is_non_extractable_and_reused", async () => {
	const memory = { value: undefined, async get() { return this.value; }, async set(v) { this.value = v; } };
	const first = await getOrCreateDeviceKey(memory);
	assert.equal(first.privateKey.extractable, false);
	assert.equal((await raw(first.publicKey)).length, 65);
	assert.equal(await getOrCreateDeviceKey(memory), first);
});

/** 릴레이 서버와 PC 를 한데 흉내 낸다. 휴대폰 소켓마다 hello, welcome, auth, auth_ok 뒤 요청을 `handle` 로 넘긴다. */
function fakeRelay(pc, handle, { rejectAuth = false } = {}) {
	const relay = { sockets: [], auths: [], frames: [], senders: [] };
	relay.Socket = class {
		constructor(url) {
			this.url = url; this.readyState = 0;
			relay.sockets.push(this);
			this.pcSide = this.serve();
			setTimeout(() => { this.readyState = 1; this.onopen?.(); this.onmessage?.({ data: JSON.stringify({ type: "ready", pcOnline: true }) }); });
		}
		send(data) { if (this.readyState === 1) this.inbox.push(typeof data === "string" ? data : new Uint8Array(data)); }
		close(code = 1000) {
			if (this.readyState === 3) return;
			this.readyState = 3;
			setTimeout(() => this.onclose?.({ code }));
		}
		/** PC 가 보낸 프레임(휴대폰이 받는 이진 메시지). */
		push(bytes) { if (this.readyState === 1) this.onmessage?.({ data: bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) }); }
		async serve() {
			const queue = []; let wake = null;
			this.inbox = { push: (x) => { queue.push(x); wake?.(); } };
			const next = async () => { while (!queue.length) await new Promise((r) => { wake = r; }); return queue.shift(); };
			const hello = JSON.parse(dec.decode(await next()));
			assert.equal(hello.type, "hello");
			const ephP = fromB64u(hello.ephPub), nonceP = fromB64u(hello.nonce);
			assert.equal(ephP.length, 65); assert.equal(nonceP.length, 32);
			const eph = await subtle.generateKey(ECDH, false, ["deriveBits"]);
			const ephC = await raw(eph.publicKey), nonceC = crypto.getRandomValues(new Uint8Array(32));
			const sig = new Uint8Array(await subtle.sign(SIGN, pc.key.privateKey, cat(enc.encode(pc.sid), ephP, ephC, nonceP, nonceC)));
			assert.equal(sig.length, 64, "P1363");
			this.push(enc.encode(JSON.stringify({ type: "welcome", ephPub: b64u(ephC), nonce: b64u(nonceC), sig: b64u(sig) })));
			const shared = new Uint8Array(await subtle.deriveBits({ name: "ECDH", public: await subtle.importKey("raw", ephP, ECDH, false, []) }, eph.privateKey, 256));
			const { p2c, c2p } = await deriveKeys(shared, nonceP, nonceC);
			const session = await BrowserE2eeSession.fromKeys(c2p, p2c);
			const auth = JSON.parse(dec.decode(await session.decrypt(await next())));
			const devPub = fromB64u(auth.devPub);
			const devKey = await subtle.importKey("raw", devPub, ECDSA, false, ["verify"]);
			assert.ok(await subtle.verify(SIGN, devKey, fromB64u(auth.sig), cat(enc.encode(pc.sid), nonceP, nonceC, devPub)), "auth signature");
			relay.auths.push(auth);
			const send = async (msg) => this.push(await session.encrypt(enc.encode(JSON.stringify(msg))));
			relay.senders.push(send);
			if (rejectAuth) {
				await send({ t: "revoked" });
				this.close(4401);
				return;
			}
			await send({ type: "auth_ok" });
			for (;;) {
				const frame = await next();
				if (typeof frame === "string") continue;
				const msg = JSON.parse(dec.decode(await session.decrypt(frame)));
				relay.frames.push(msg);
				if (msg.t === "req") void handle(msg, send, this);
			}
		}
	};
	return relay;
}

test("relay_fetch_streams_chunks_and_handles_abort_and_4401_revoke", async () => {
	const pc = await pcIdentity();
	const offer = await parseAndVerifyOffer(offerLink(offerJson(pc)));
	const deviceKey = await getOrCreateDeviceKey({ async get() {}, async set() {} });
	const big = Uint8Array.from({ length: 100 * 1024 }, (_, i) => (i * 31 + (i >> 8)) & 255);
	let abortSeen, sawAbort = new Promise((r) => { abortSeen = r; });
	const relay = fakeRelay(pc, async (req, send) => {
		if (req.p === "/api/big?x=1") {
			await send({ t: "head", id: req.id, s: 200, h: { "content-type": "application/octet-stream" } });
			for (let i = 0; i < big.length; i += 32 * 1024) await send({ t: "chunk", id: req.id, d: toB64(big.subarray(i, i + 32 * 1024)) });
			await send({ t: "end", id: req.id });
		} else if (req.p === "/api/ask") {
			await send({ t: "head", id: req.id, s: 201, h: {} });
			await send({ t: "chunk", id: req.id, d: req.b });
			await send({ t: "end", id: req.id });
		} else if (req.p === "/api/live?id=s1") {
			await send({ t: "head", id: req.id, s: 200, h: { "content-type": "text/event-stream" } });
			await send({ t: "chunk", id: req.id, d: toB64(enc.encode("data: {}\n\n")) });
		} else if (req.p === "/api/missing") {
			await send({ t: "err", id: req.id, e: "bad request" });
		}
		// /api/hang 은 답하지 않는다.
	});
	relay.frames.push = ((push) => function (msg) { if (msg.t === "abort") abortSeen(msg); return push.call(this, msg); })(relay.frames.push);
	let revokedCalls = 0, pairedCalls = 0;
	const relayFetch = createRelayFetch(offer, { deviceKey, deviceName: "iPhone", WebSocket: relay.Socket, t: (key) => key, onRevoked: () => revokedCalls++, onPaired: () => pairedCalls++ });

	// 64 KiB 프레임 한도를 넘는 응답은 32 KiB 조각으로 와서 하나로 이어진다.
	const res = await relayFetch(new URL("https://app.test/api/big?x=1"), { headers: { accept: "*/*" } });
	assert.equal(res.status, 200);
	assert.equal(res.headers.get("content-type"), "application/octet-stream");
	assert.deepEqual(new Uint8Array(await res.arrayBuffer()), big);
	assert.equal(relay.sockets[0].url, `wss://relay.test/v1/ws?server_id=${pc.sid}&role=phone&v=1`);
	assert.deepEqual([relay.auths[0].devName, relay.auths[0].pairCode], ["iPhone", "01ABCDEF"]);
	assert.equal(pairedCalls, 1);
	assert.deepEqual(relay.frames[0], { t: "req", id: relay.frames[0].id, m: "GET", p: "/api/big?x=1", h: { accept: "*/*" } });

	// 본문은 표준 base64(패딩 있음)로 간다.
	const body = JSON.stringify({ question: "왜?" });
	const posted = await relayFetch(new URL("https://app.test/api/ask"), { method: "POST", headers: { "content-type": "application/json" }, body });
	assert.equal(posted.status, 201);
	assert.equal(await posted.text(), body);
	assert.equal(relay.frames[1].b, Buffer.from(body).toString("base64"));
	await assert.rejects(relayFetch(new URL("https://app.test/api/missing")), /bad request/);

	// 스트림 도중 abort: 읽던 쪽은 AbortError, PC 에는 {"t":"abort"}.
	const controller = new AbortController();
	const live = await relayFetch(new URL("https://app.test/api/live?id=s1"), { signal: controller.signal });
	const reader = live.body.getReader();
	assert.equal(dec.decode((await reader.read()).value), "data: {}\n\n");
	controller.abort();
	await assert.rejects(reader.read(), { name: "AbortError" });
	assert.equal((await sawAbort).id, relay.frames.find((f) => f.p === "/api/live?id=s1").id);
	await assert.rejects(relayFetch(new URL("https://app.test/api/big?x=1"), { signal: controller.signal }), { name: "AbortError" });

	// 55 KiB 본문(64 KiB 한도 안)은 정상 전달, 64 KiB 초과는 소켓을 끊지 않고 요청 단위 413 을 돌려준다.
	const largeOkBody = JSON.stringify({ question: "a".repeat(55 * 1024) });
	const largeOk = await relayFetch(new URL("https://app.test/api/ask"), { method: "POST", headers: { "content-type": "application/json" }, body: largeOkBody });
	assert.equal(largeOk.status, 201);
	assert.equal((await largeOk.text()).length, largeOkBody.length);
	const tooLarge = await relayFetch(new URL("https://app.test/api/ask"), { method: "POST", body: "x".repeat(64 * 1024 + 1) });
	assert.equal(tooLarge.status, 413);
	// 본문이 64 KiB 이하라도 헤더와 합쳐 128 KiB 직렬화 한도를 넘으면 소켓을 끊지 않고 413 을 돌려준다.
	const tooLargeEnvelope = await relayFetch(new URL("https://app.test/api/ask"), {
		method: "POST",
		headers: { "x-pad": "h".repeat(50 * 1024) },
		body: "x".repeat(64 * 1024),
	});
	assert.equal(tooLargeEnvelope.status, 413);
	assert.equal(relay.sockets.length, 1, "한도 초과 요청은 소켓을 끊지 않는다");

	// PC 가 다시 켜지면(1012) 다음 요청이 새로 붙는다. 페어링한 뒤라 코드는 보내지 않는다.
	relay.sockets[0].close(1012);
	await new Promise((r) => setTimeout(r, 20));
	const again = await relayFetch(new URL("https://app.test/api/ask"), { method: "POST", body: "{}" });
	assert.equal(await again.text(), "{}");
	assert.equal(relay.sockets.length, 2);
	assert.equal("pairCode" in relay.auths[1], false);

	// 릴레이가 혼자 평문 4401 로 닫아도(PC 암호화 revoked 없음) 페어링을 지우지 않고 다시 붙을 수 있다.
	relay.sockets[1].close(4401);
	await new Promise((r) => setTimeout(r, 20));
	assert.equal(revokedCalls, 0);
	const afterFake4401 = await relayFetch(new URL("https://app.test/api/ask"), { method: "POST", body: "{}" });
	assert.equal(await afterFake4401.text(), "{}");
	assert.equal(relay.sockets.length, 3);

	// PC 가 암호화 채널로 `{"t":"revoked"}` 를 보내고 4401 로 닫을 때만 onRevoked 가 한 번 불리고 다시 붙지 않는다.
	const hanging = relayFetch(new URL("https://app.test/api/hang"));
	await new Promise((r) => setTimeout(r, 20));
	await relay.senders[2]({ t: "revoked" });
	relay.sockets[2].close(4401);
	await assert.rejects(hanging, /web\.relay\.revoked/);
	assert.equal(revokedCalls, 1);
	await assert.rejects(relayFetch(new URL("https://app.test/api/big?x=1")), /web\.relay\.revoked/);
	assert.equal(relay.sockets.length, 3);
});

test("relay_fetch_rejects_unsupported_body_and_supports_close", async () => {
	const pc = await pcIdentity();
	const offer = await parseAndVerifyOffer(offerLink(offerJson(pc)));
	const relay = fakeRelay(pc, async (req, send) => {
		await send({ t: "head", id: req.id, s: 200, h: {} });
		await send({ t: "end", id: req.id });
	});
	const deviceKey = await getOrCreateDeviceKey({ async get() {}, async set() {} });
	const relayFetch = createRelayFetch(offer, { deviceKey, deviceName: "iPhone", WebSocket: relay.Socket });
	await assert.rejects(relayFetch(new URL("https://app.test/api/ask"), { method: "POST", body: new FormData() }), TypeError);
	const ok = await relayFetch(new URL("https://app.test/api/health"));
	assert.equal(ok.status, 200);
	relayFetch.close();
	await assert.rejects(relayFetch(new URL("https://app.test/api/health")), /web\.relay\.lost/);
});

test("handshake_authenticated_revoke_calls_onRevoked", async () => {
	const pc = await pcIdentity();
	const offer = await parseAndVerifyOffer(offerLink(offerJson(pc)));
	const relay = fakeRelay(pc, () => {}, { rejectAuth: true });
	const deviceKey = await getOrCreateDeviceKey({ async get() {}, async set() {} });
	let revokedCalls = 0;
	const relayFetch = createRelayFetch(offer, { deviceKey, deviceName: "iPhone", WebSocket: relay.Socket, onRevoked: () => revokedCalls++ });
	await assert.rejects(relayFetch(new URL("https://app.test/api/health")), /web\.relay\.revoked/);
	assert.equal(revokedCalls, 1);
});

test("handshake_rejects_welcome_signed_by_another_key", async () => {
	const pc = await pcIdentity(), impostor = await pcIdentity();
	const offer = await parseAndVerifyOffer(offerLink(offerJson(pc)));
	// 릴레이가 PC 인 척 자기 키로 welcome 에 서명한다.
	const relay = fakeRelay({ ...impostor, sid: pc.sid }, () => {});
	const deviceKey = await getOrCreateDeviceKey({ async get() {}, async set() {} });
	const relayFetch = createRelayFetch(offer, { deviceKey, deviceName: "iPhone", WebSocket: relay.Socket });
	await assert.rejects(relayFetch(new URL("https://app.test/api/sessions")));
	assert.equal(relay.auths.length, 0, "auth(페어링 코드)는 검증 전에 나가지 않는다");
});

test("interop_with_rust_docent_server_e2ee", async () => {
	// crates/docent-server/src/relay/identity.rs server_id_matches_sha256_prefix_and_persists_0600 (P-256 기준점 G).
	const g = unhex("046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5");
	assert.equal(await serverId(g), "b9ca0bcf6258e991ba91e3bdf94011bf");

	// crates/docent-server/src/relay/crypto.rs matches_webcrypto_vectors.
	const { p2c, c2p } = await deriveKeys(fill(32, 0x11), fill(32, 0x22), fill(32, 0x33));
	assert.equal(hex(p2c), "b28c9771619a2c2611c6a7b3ea79fbb125f568ef6b03010e1649df57f0c7c479");
	assert.equal(hex(c2p), "e3ad7fa49d3b8baad919aad01699452c3af4389b6261e220ea80875935d8179c");
	const phone = await BrowserE2eeSession.fromKeys(p2c, c2p);
	const f0 = await phone.encrypt(enc.encode("hi")), f1 = await phone.encrypt(enc.encode("hi"));
	assert.equal(hex(f0), "000000000000000050673768e0fedc75b0c1aca00f59ac5a156c");
	assert.equal(hex(f1), "0000000000000001e5d6d8fd90d8dfdae90087f6254427c4c1f8");
	const pcSide = await BrowserE2eeSession.fromKeys(c2p, p2c);
	await assert.rejects(pcSide.decrypt(f1), "순서가 바뀐 프레임");
	assert.equal(dec.decode(await pcSide.decrypt(f0)), "hi");
	const tampered = f1.slice(); tampered[tampered.length - 1] ^= 1;
	await assert.rejects(pcSide.decrypt(tampered), "꼬리표가 바뀐 프레임");
	assert.equal(dec.decode(await pcSide.decrypt(f1)), "hi");
	await assert.rejects(pcSide.decrypt(f0), "다시 보낸 프레임");
	// PC 가 보낸 프레임은 휴대폰이 c2p 로 푼다.
	assert.equal(dec.decode(await phone.decrypt(await pcSide.encrypt(enc.encode("ok")))), "ok");

	// Rust 가 받는 WebCrypto auth 서명(P1363 64바이트, high-S 그대로).
	const auth = JSON.parse('{"type":"auth","devPub":"BLyUuodS44gU36_OPpJsir1u8lIxWHWCTkQ3QIB62G7qUnWUg9MH57sw3ZVlJIb7Q25rhn7JawcxcGvYa64keFo","devName":"iPhone","sig":"eskvuKwmuZgDEw_ME7yO6SkhQA7C6pqsssFLbQliwNzhBggBt-bueMAYItiGqewrlJzflsTVNI-2QLScMl8j7g"}');
	const devPub = fromB64u(auth.devPub), sig = fromB64u(auth.sig);
	assert.deepEqual([devPub.length, sig.length], [65, 64]);
	const key = await subtle.importKey("raw", devPub, ECDSA, false, ["verify"]);
	assert.ok(await subtle.verify(SIGN, key, sig, cat(enc.encode("b9ca0bcf6258e991ba91e3bdf94011bf"), fill(32, 0x22), fill(32, 0x33), devPub)));

	// 표준 base64(req.b, chunk.d)와 base64url(핸드셰이크)은 Rust 의 STANDARD, URL_SAFE_NO_PAD 와 같다.
	const bytes = Uint8Array.from({ length: 256 }, (_, i) => i);
	assert.equal(toB64(bytes), Buffer.from(bytes).toString("base64"));
	assert.deepEqual(fromB64(Buffer.from(bytes).toString("base64")), bytes);
	assert.equal(b64u(bytes), Buffer.from(bytes).toString("base64url"));
	assert.throws(() => fromB64u("ab+/"));
});

test("auto_reconnects_after_temporary_1012_update_disconnect_until_closed", async () => {
	const pc = await pcIdentity();
	const offer = await parseAndVerifyOffer(offerLink(offerJson(pc)));
	const deviceKey = await getOrCreateDeviceKey({ async get() {}, async set() {} });
	const relay = fakeRelay(pc, async (req, send) => {
		await send({ t: "head", id: req.id, s: 200, h: {} });
		await send({ t: "end", id: req.id });
	});
	const statuses = [];
	const relayFetch = createRelayFetch(offer, {
		deviceKey,
		deviceName: "iPhone",
		WebSocket: relay.Socket,
		autoReconnect: true,
		reconnectBaseMs: 25,
		onStatus: (st) => statuses.push(st.connected),
	});
	const res = await relayFetch(new URL("https://app.test/api/health"));
	assert.equal(res.status, 200);
	assert.equal(relay.sockets.length, 1);
	assert.deepEqual(statuses, [true]);

	// PC 업데이트 등으로 1012(pc offline)가 나면 추가 fetch 요청이 없어도 스스로 다시 붙는다.
	relay.sockets[0].close(1012);
	const deadline = Date.now() + 1000;
	while (statuses.length < 3 && Date.now() < deadline) await new Promise((r) => setTimeout(r, 15));
	assert.deepEqual(statuses, [true, false, true]);
	assert.equal(relay.sockets.length, 2);

	// 명시적으로 끊으면(close) 더 이상 재연결하지 않는다.
	relayFetch.close();
	await new Promise((r) => setTimeout(r, 80));
	assert.equal(relay.sockets.length, 2);
});
