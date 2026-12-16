// 모바일 릴레이의 종단 암호화(브라우저 쪽). 브라우저 내장 crypto.subtle 만 쓴다. 외부 암호 라이브러리는 없다.
// crates/docent-server/src/relay/crypto.rs 와 1바이트도 다르면 안 되는 규격이다:
// - 공개키는 압축하지 않은 P-256 점 65바이트(0x04 || x || y), 서명은 ECDSA P-256 SHA-256 P1363 64바이트(r || s). 둘 다 패딩 없는 base64url.
// - server_id = SHA-256("docent-relay-v1" || PC 공개키)[0..16] 의 소문자 hex 32자.
// - welcome 서명: sid || eph_phone(65) || eph_pc(65) || nonce_p(32) || nonce_c(32). auth 서명: sid || nonce_p || nonce_c || dev_pub(65).
// - HKDF-SHA256(ikm = ECDH x 32바이트, salt = nonce_p || nonce_c, info = "docent-e2ee-v1") 64바이트: 앞 32 = 휴대폰→PC, 뒤 32 = PC→휴대폰.
// - 프레임: [카운터 8B big-endian][AES-256-GCM 암호문 + 꼬리표 16B], IV = [0 4B][카운터 8B]. 방향마다 0 부터 하나씩.
const subtle = globalThis.crypto.subtle;
const enc = new TextEncoder(), dec = new TextDecoder();
const ECDSA = { name: "ECDSA", namedCurve: "P-256" };
const SIGN = { name: "ECDSA", hash: "SHA-256" };
const ECDH = { name: "ECDH", namedCurve: "P-256" };

const cat = (...parts) => {
	const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
	let at = 0;
	for (const p of parts) { out.set(p, at); at += p.length; }
	return out;
};
const binary = (bytes) => { let s = ""; for (const b of bytes) s += String.fromCharCode(b); return s; };
const raw = async (key) => new Uint8Array(await subtle.exportKey("raw", key));

/** 표준 base64(패딩 있음). 릴레이 요청 본문 `b` 와 응답 조각 `d` 에 쓴다. */
export const toB64 = (bytes) => btoa(binary(bytes));
export const fromB64 = (text) => Uint8Array.from(atob(text), (c) => c.charCodeAt(0));
/** 패딩 없는 base64url. 핸드셰이크와 offer 필드에 쓴다. */
export const b64u = (bytes) => toB64(bytes).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
export function fromB64u(text) {
	if (typeof text !== "string" || !/^[A-Za-z0-9_-]*$/.test(text) || text.length % 4 === 1) throw new Error("bad base64url");
	return fromB64(text.replace(/-/g, "+").replace(/_/g, "/"));
}
/** 정확히 n 바이트인 base64url 필드. */
function field(value, n) {
	const bytes = fromB64u(value);
	if (bytes.length !== n) throw new Error("bad field length");
	return bytes;
}

export async function serverId(pubRaw) {
	const hash = new Uint8Array(await subtle.digest("SHA-256", cat(enc.encode("docent-relay-v1"), pubRaw)));
	return Array.from(hash.subarray(0, 16), (b) => b.toString(16).padStart(2, "0")).join("");
}

/** `{p2c, c2p}`: 휴대폰은 p2c 로 보내고 c2p 로 받는다. */
export async function deriveKeys(shared, nonceP, nonceC) {
	const ikm = await subtle.importKey("raw", shared, "HKDF", false, ["deriveBits"]);
	const okm = new Uint8Array(await subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt: cat(nonceP, nonceC), info: enc.encode("docent-e2ee-v1") }, ikm, 512));
	return { p2c: okm.slice(0, 32), c2p: okm.slice(32) };
}

/**
 * QR 이나 붙여 넣은 연결 링크(`https://…/#offer=<base64url JSON>`, `#offer=…`)를 읽는다.
 * `sid` 가 `pub` 에서 나온 값이 아니면(위조) 연결하기 전에 거부한다. 돌려주는 값: `{v, sid, pub, relay, code?, name}`.
 */
export async function parseAndVerifyOffer(hashOrUrl) {
	const found = /(?:^|#)offer=([A-Za-z0-9_-]+)$/.exec(String(hashOrUrl).trim());
	if (!found) throw new Error("no offer");
	const offer = JSON.parse(dec.decode(fromB64u(found[1])));
	const { v, sid, pub, relay, code, name = "" } = offer ?? {};
	if (v !== 1 || typeof sid !== "string" || !/^[0-9a-f]{32}$/.test(sid)) throw new Error("bad offer");
	if (typeof relay !== "string" || typeof name !== "string") throw new Error("bad offer");
	let parsedRelay;
	try { parsedRelay = new URL(relay); } catch { throw new Error("bad offer"); }
	const httpsPage = globalThis.location?.protocol === "https:";
	const protoOk = httpsPage ? parsedRelay.protocol === "wss:" : (parsedRelay.protocol === "ws:" || parsedRelay.protocol === "wss:");
	if (!protoOk || !parsedRelay.hostname || parsedRelay.search || parsedRelay.hash) throw new Error("bad offer");
	if (code !== undefined && (typeof code !== "string" || code.length !== 8)) throw new Error("bad offer");
	const pubRaw = field(pub, 65);
	// 곡선 위의 점인지도 여기서 본다.
	await subtle.importKey("raw", pubRaw, ECDSA, false, ["verify"]);
	if ((await serverId(pubRaw)) !== sid) throw new Error("offer sid does not match its public key");
	return { v, sid, pub, relay, ...(code === undefined ? {} : { code }), name };
}

/** 브라우저 IndexedDB 한 칸. CryptoKey 는 그대로 넣고 꺼낼 수 있다(개인키 바이트는 밖으로 나오지 않는다). */
function indexedDbSlot() {
	const run = (mode, action) => new Promise((resolve, reject) => {
		const open = indexedDB.open("docent-relay", 1);
		open.onupgradeneeded = () => open.result.createObjectStore("keys");
		open.onerror = () => reject(open.error);
		open.onsuccess = () => {
			const db = open.result;
			try {
				const tx = db.transaction("keys", mode), request = action(tx.objectStore("keys"));
				tx.oncomplete = () => { db.close(); resolve(request.result); };
				tx.onerror = tx.onabort = () => { db.close(); reject(tx.error); };
			} catch (err) {
				try { db.close(); } catch {}
				reject(err);
			}
		};
	});
	return { get: () => run("readonly", (store) => store.get("device")), set: (pair) => run("readwrite", (store) => store.put(pair, "device")) };
}

/** 이 기기의 ECDSA P-256 키쌍. 개인키는 내보낼 수 없다. `storage` 는 `{get(), set(pair)}`(시험에서 메모리로 바꿔 끼운다). */
export async function getOrCreateDeviceKey(storage = indexedDbSlot()) {
	const stored = await storage.get();
	if (stored?.privateKey && stored?.publicKey) return stored;
	const pair = await subtle.generateKey(ECDSA, false, ["sign", "verify"]);
	await storage.set(pair);
	return pair;
}

const json = (value) => enc.encode(JSON.stringify(value));
function message(bytes, type) {
	const value = JSON.parse(dec.decode(bytes));
	if (value?.type !== type) throw new Error(`expected ${type}`);
	return value;
}
const MAX_COUNTER = (1n << 64n) - 1n;
function counterBytes(counter) {
	const head = new Uint8Array(8);
	new DataView(head.buffer).setBigUint64(0, counter);
	return head;
}
const iv = (head) => cat(new Uint8Array(4), head);

/** 핸드셰이크가 끝난 한 연결의 방향별 키와 카운터. 받기는 순서대로 하나씩 불러야 한다(번호가 하나라도 어긋나면 거부). */
export class BrowserE2eeSession {
	#send; #recv; #sendCounter = 0n; #recvCounter = 0n;
	constructor(sendKey, recvKey) { this.#send = sendKey; this.#recv = recvKey; }

	/** 32바이트 키 두 개(보낼 때, 받을 때)로 만든다. */
	static async fromKeys(sendKey, recvKey) {
		const aes = (key) => subtle.importKey("raw", key, "AES-GCM", false, ["encrypt", "decrypt"]);
		return new BrowserE2eeSession(await aes(sendKey), await aes(recvKey));
	}

	/**
	 * hello, welcome(PC 정적 키 서명 확인), 키 유도, 암호화한 auth, auth_ok.
	 * `sendRaw(bytes)` 는 릴레이로 이진 프레임 하나를 보내고 `recvRaw()` 는 다음 이진 프레임을 준다.
	 * welcome 서명이 QR 의 PC 공개키와 맞지 않으면(릴레이의 중간자 공격) auth 와 페어링 코드를 보내기 전에 멈춘다.
	 */
	static async handshake(sendRaw, recvRaw, offer, deviceKey, deviceName) {
		const sid = enc.encode(offer.sid);
		const pcKey = await subtle.importKey("raw", field(offer.pub, 65), ECDSA, false, ["verify"]);
		const eph = await subtle.generateKey(ECDH, false, ["deriveBits"]);
		const ephPhone = await raw(eph.publicKey), nonceP = globalThis.crypto.getRandomValues(new Uint8Array(32));
		sendRaw(json({ type: "hello", ephPub: b64u(ephPhone), nonce: b64u(nonceP) }));

		const welcome = message(await recvRaw(), "welcome");
		const ephPc = field(welcome.ephPub, 65), nonceC = field(welcome.nonce, 32), sig = field(welcome.sig, 64);
		if (!(await subtle.verify(SIGN, pcKey, sig, cat(sid, ephPhone, ephPc, nonceP, nonceC)))) throw new Error("welcome is not signed by the paired computer");
		const peer = await subtle.importKey("raw", ephPc, ECDH, false, []);
		const shared = new Uint8Array(await subtle.deriveBits({ name: "ECDH", public: peer }, eph.privateKey, 256));
		const { p2c, c2p } = await deriveKeys(shared, nonceP, nonceC);
		const session = await BrowserE2eeSession.fromKeys(p2c, c2p);

		const devPub = await raw(deviceKey.publicKey);
		const devSig = new Uint8Array(await subtle.sign(SIGN, deviceKey.privateKey, cat(sid, nonceP, nonceC, devPub)));
		const auth = { type: "auth", devPub: b64u(devPub), devName: deviceName, ...(offer.code ? { pairCode: offer.code } : {}), sig: b64u(devSig) };
		sendRaw(await session.encrypt(json(auth)));
		const reply = JSON.parse(dec.decode(await session.decrypt(await recvRaw())));
		if (reply?.t === "revoked" || reply?.type === "revoked") throw Object.assign(new Error("revoked"), { revoked: true });
		if (reply?.type !== "auth_ok") throw new Error("expected auth_ok");
		return session;
	}

	async encrypt(bytes) {
		if (this.#sendCounter > MAX_COUNTER) throw new Error("counter exhausted");
		const head = counterBytes(this.#sendCounter++);
		return cat(head, new Uint8Array(await subtle.encrypt({ name: "AES-GCM", iv: iv(head) }, this.#send, bytes)));
	}

	/** 변조, 다른 키, 재전송, 순서 바뀜은 throw. 거부한 프레임은 받는 카운터를 움직이지 않는다. */
	async decrypt(frame) {
		if (frame.length < 8 + 16) throw new Error("short frame");
		if (this.#recvCounter > MAX_COUNTER) throw new Error("counter exhausted");
		const head = frame.subarray(0, 8);
		if (new DataView(head.buffer, head.byteOffset, 8).getBigUint64(0) !== this.#recvCounter) throw new Error("bad counter");
		const plain = new Uint8Array(await subtle.decrypt({ name: "AES-GCM", iv: iv(head) }, this.#recv, frame.subarray(8)));
		this.#recvCounter++;
		return plain;
	}
}
