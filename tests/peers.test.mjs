import assert from "node:assert/strict";
import test from "node:test";
import { createServer } from "node:http";
import { once } from "node:events";
import { cleanPeerName, cleanPeerSession, cleanPeerUrl, discoverPeers, peerHealth, peerProvider, selfAddress, tailnetName } from "../app/peers.mjs";

test("peer 목록 항목은 이 컴퓨터가 쓰는 필드만, 맞는 형식일 때만 남긴다", async () => {
	const remote = [
		{ id: "claude:a", provider: "claude", title: { nope: 1 }, recent: "<script>x</script>", host: null },
		{ id: "claude:b", provider: "claude", title: "정상", bytes: "9", host: null, herdr: { label: "w", number: "3", pane: {} } },
		{ id: "claude:c", provider: "claude", host: "evil", title: "자기 컴퓨터라고 주장" },
		{ id: 7, title: "id 없음" },
	];
	const fetch = async () => new Response(JSON.stringify(remote));
	const list = await peerProvider("book", "http://b", { fetch }).list();
	assert.deepEqual(list, [
		{ id: "@book/claude:a", provider: "claude", recent: "<script>x</script>", host: "book" },
		{ id: "@book/claude:b", provider: "claude", title: "정상", herdr: { label: "w", number: "3" }, host: "book" },
	]);
});

test("peer 응답이 상한을 넘거나 배열이 아니면 받지 않는다", async () => {
	const fetch = async () => new Response(JSON.stringify({ not: "a list" }));
	assert.deepEqual(await peerProvider("book", "http://b", { fetch }).list(), []);
	const big = "x".repeat(5 * 1024 * 1024);
	const oversized = async () => new Response(big, { headers: { "content-length": String(big.length) } });
	assert.deepEqual(await peerProvider("book", "http://b", { fetch: oversized }).list(), []);
	const huge = async () => new Response("x", { headers: { "content-length": String(80 * 1024 * 1024 + 1) } });
	await assert.rejects(() => peerProvider("book", "http://b", { fetch: huge }).transcript("claude:a"), /너무 커요/);
});

test("peer 는 리디렉트를 따라가지 않는다", async () => {
	let called = [];
	const fetch = async (url) => {
		called.push(url);
		return new Response("", { status: 302, headers: { location: "http://127.0.0.1:1/other" } });
	};
	await assert.rejects(() => peerProvider("book", "http://b", { fetch }).transcript("claude:a"), /book: 302/);
	assert.equal(called.length, 1);
});

/** 요청마다 handler 로 답하는 로컬 서버. 끝나면 닫는다. */
async function healthServer(t, handler) {
	const server = createServer(handler);
	server.listen(0, "127.0.0.1");
	await once(server, "listening");
	t.after(() => { server.closeAllConnections(); server.close(); });
	return `http://127.0.0.1:${server.address().port}`;
}
const jsonReply = (body) => (req, res) => { res.writeHead(200, { "content-type": "application/json" }); res.end(JSON.stringify(body)); };

test("peerHealth 는 도슨트 /api/health 의 버전만 돌려준다", async (t) => {
	const base = await healthServer(t, jsonReply({ app: "vibecoder-docent", version: "0.33.0", pid: 1 }));
	assert.deepEqual(await peerHealth("book", base), { name: "book", version: "0.33.0" });
	assert.deepEqual(await peerHealth("book", `${base}/`), { name: "book", version: "0.33.0" });
});

test("peerHealth 는 리디렉트를 따라가지 않고, 큰 응답·다른 앱·이상한 버전은 null 이다", async (t) => {
	let followed = 0;
	const target = await healthServer(t, (req, res) => { followed++; jsonReply({ app: "vibecoder-docent", version: "9.9.9" })(req, res); });
	const redirect = await healthServer(t, (req, res) => { res.writeHead(302, { location: `${target}/api/health` }); res.end(); });
	assert.deepEqual(await peerHealth("book", redirect), { name: "book", version: null });
	assert.equal(followed, 0);

	const big = await healthServer(t, jsonReply({ app: "vibecoder-docent", version: "0.33.0", pad: "x".repeat(5000) }));
	assert.deepEqual(await peerHealth("book", big), { name: "book", version: null });

	const other = await healthServer(t, jsonReply({ app: "something-else", version: "0.33.0" }));
	assert.deepEqual(await peerHealth("book", other), { name: "book", version: null });

	for (const version of ["0.33", "v0.33.0", "0.33.0-rc.1", 33, null]) {
		const odd = await healthServer(t, jsonReply({ app: "vibecoder-docent", version }));
		assert.deepEqual(await peerHealth("book", odd), { name: "book", version: null }, String(version));
	}
});

test("peerHealth 는 연결이 안 되어도 던지지 않는다", async () => {
	const server = createServer();
	server.listen(0, "127.0.0.1");
	await once(server, "listening");
	const port = server.address().port;
	server.close();
	await once(server, "close");
	assert.deepEqual(await peerHealth("book", `http://127.0.0.1:${port}`), { name: "book", version: null });
});

test("peerHealth 는 응답이 없으면 제한 시간 안에 null 로 끝난다", async (t) => {
	const sockets = new Set();
	const server = createServer(() => { /* 연결만 받고 답하지 않는다 */ });
	server.on("connection", (socket) => sockets.add(socket));
	server.listen(0, "127.0.0.1");
	await once(server, "listening");
	t.after(() => { for (const socket of sockets) socket.destroy(); server.close(); });
	const started = Date.now();
	assert.deepEqual(await peerHealth("book", `http://127.0.0.1:${server.address().port}`, { timeoutMs: 200 }), { name: "book", version: null });
	assert.ok(Date.now() - started < 2000);
});

test("설정창에서 적은 이름은 세션 id 앞부분에 쓸 수 있는 글자만 받는다", () => {
	assert.equal(cleanPeerName(" Book "), "book");
	assert.equal(cleanPeerName("mac-mini_2"), "mac-mini_2");
	for (const bad of ["", "a b", "@book", "-book", "책", "x".repeat(33)]) assert.throws(() => cleanPeerName(bad), Error, bad);
});

test("주소는 테일스케일에서 받는 모양으로 고치고, 받는 쪽이 거절할 주소는 미리 막는다", () => {
	const shortName = (name) => (name === "q-book" ? "q-book.tail79fba7.ts.net" : null);
	assert.equal(cleanPeerUrl("100.119.191.83"), "http://100.119.191.83:4747");
	assert.equal(cleanPeerUrl("q-book", { shortName }), "http://q-book.tail79fba7.ts.net:4747", "짧은 이름은 테일스케일 전체 이름으로 바꾼다");
	assert.equal(cleanPeerUrl("http://Q-Book.tail79fba7.ts.net:4800/"), "http://q-book.tail79fba7.ts.net:4800");
	assert.equal(cleanPeerUrl("https://mini.local"), "https://mini.local:4747");
	assert.throws(() => cleanPeerUrl("mac-book", { shortName }), /찾지 못했어요/, "테일스케일에 없는 짧은 이름");
	assert.throws(() => cleanPeerUrl("evil.example"), /Tailscale 주소/, "받는 쪽 도슨트가 거절할 도메인");
	assert.throws(() => cleanPeerUrl("http://me:pw@100.1.2.3"), /아이디나 비밀번호/);
	assert.throws(() => cleanPeerUrl("100.1.2.3:4747/api/sessions"), /이름과 포트까지만/);
	assert.throws(() => cleanPeerUrl("ftp://100.1.2.3"), /http 나 https/);
	assert.throws(() => cleanPeerUrl("  "), /주소를 적어/);
});

test("테일스케일 짧은 이름을 전체 이름으로 찾는다", () => {
	const status = { Peer: { a: { HostName: "Q-Book", DNSName: "q-book.tail79fba7.ts.net." }, b: { HostName: "nas", DNSName: "nas.tail79fba7.ts.net." } } };
	assert.equal(tailnetName(status, "q-book"), "q-book.tail79fba7.ts.net");
	assert.equal(tailnetName(status, "nas"), "nas.tail79fba7.ts.net");
	assert.equal(tailnetName(status, "mac-book"), null);
	assert.equal(tailnetName(null, "q-book"), null);
});

test("도슨트 찾기는 온라인인 컴퓨터에만 묻고, 도슨트가 답한 컴퓨터만 돌려준다", async () => {
	const status = { Peer: {
		book: { Online: true, OS: "macOS", DNSName: "q-book.tail79fba7.ts.net.", TailscaleIPs: ["100.119.191.83"] },
		nas: { Online: true, OS: "linux", DNSName: "nas.tail79fba7.ts.net." },
		pc: { Online: false, OS: "windows", DNSName: "pc.tail79fba7.ts.net." },
		phone: { Online: true, OS: "iOS", DNSName: "iphone.tail79fba7.ts.net." },
	} };
	const asked = [];
	const fetch = async (url) => {
		asked.push(url);
		return url.includes("q-book") ? new Response(JSON.stringify({ app: "vibecoder-docent", version: "0.35.1" })) : new Response("no", { status: 404 });
	};
	assert.deepEqual(await discoverPeers(status, { fetch }), [{ name: "q-book", host: "q-book", url: "http://q-book.tail79fba7.ts.net:4747", version: "0.35.1", ips: ["100.119.191.83"] }]);
	assert.deepEqual(asked.sort(), ["http://nas.tail79fba7.ts.net:4747/api/health", "http://q-book.tail79fba7.ts.net:4747/api/health"], "꺼진 컴퓨터와 휴대폰에는 묻지 않는다");
	assert.deepEqual(await discoverPeers(null, { fetch }), []);
});

test("이 도슨트 자신을 가리키는 주소는 막고, 같은 컴퓨터의 다른 포트는 붙일 수 있다", () => {
	const status = { Self: { TailscaleIPs: ["100.112.68.113"], DNSName: "q-mini.tail79fba7.ts.net." } };
	const self = (url) => selfAddress(url, { port: 4747, status, localName: "q-mini.local" });
	assert.equal(self("http://127.0.0.1:4747"), true);
	assert.equal(self("http://localhost:4747"), true);
	assert.equal(self("http://100.112.68.113:4747"), true);
	assert.equal(self("http://q-mini.tail79fba7.ts.net:4747"), true);
	assert.equal(self("http://q-mini.local:4747"), true);
	assert.equal(self("http://127.0.0.1:4793"), false, "같은 컴퓨터의 다른 도슨트");
	assert.equal(self("http://100.119.191.83:4747"), false);
});

test("peer 는 마지막 목록 결과를 기억해 연결 상태로 보여 준다", async () => {
	let up = false;
	const fetch = async () => (up ? new Response(JSON.stringify([{ id: "claude:a", provider: "claude" }])) : new Response("down", { status: 503 }));
	const provider = peerProvider("book", "http://b", { fetch });
	assert.deepEqual(provider.state(), { error: null, sessions: null, at: null });
	await provider.list();
	assert.equal(provider.state().error, "book: 503");
	assert.equal(provider.state().sessions, null);
	up = true;
	await provider.list();
	assert.equal(provider.state().error, null);
	assert.equal(provider.state().sessions, 1);
});

test("다른 컴퓨터가 알린 closed 는 그대로 받는다", () => {
	assert.deepEqual(cleanPeerSession({ id: "claude:a", closed: true }), { id: "claude:a", closed: true });
	assert.deepEqual(cleanPeerSession({ id: "claude:b", closed: "yes" }), { id: "claude:b" });
});

test("다른 컴퓨터의 open 은 참과 거짓 모두 남기고, auto 는 아는 종류만, home 은 문자열만 받는다", () => {
	assert.deepEqual(cleanPeerSession({ id: "a", open: true, auto: "bot", home: "/Users/me" }), { id: "a", home: "/Users/me", open: true, auto: "bot" });
	assert.deepEqual(cleanPeerSession({ id: "b", open: false, auto: "probe" }), { id: "b", open: false, auto: "probe" });
	for (const auto of ["robot", true, null, "toString", 1]) assert.deepEqual(cleanPeerSession({ id: "c", auto }), { id: "c" }, String(auto));
	assert.deepEqual(cleanPeerSession({ id: "d", open: "yes", home: 3 }), { id: "d" });
	assert.deepEqual(cleanPeerSession({ id: "e", open: null }), { id: "e" });
	// 옛 서버 항목에는 새 필드가 생기지 않는다.
	assert.deepEqual(cleanPeerSession({ id: "old", provider: "omp", repo: "r" }), { id: "old", provider: "omp", repo: "r" });
});
