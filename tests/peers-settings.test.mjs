import assert from "node:assert/strict";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createServer, request } from "node:http";
import { join } from "node:path";
import test from "node:test";
import { fixture } from "./omp-fixture.mjs";

/** 다른 컴퓨터의 도슨트 흉내. /api/health 와, 그 컴퓨터 세션만 묻는 /api/sessions?local=1 에만 답한다. */
async function fakeDocent(t) {
	const server = createServer((req, res) => {
		const body = req.url === "/api/health" ? { app: "vibecoder-docent", version: "0.35.1", pid: 1 }
			: req.url === "/api/sessions?local=1" ? [{ id: "claude:remote.jsonl", provider: "claude", title: "맥북 세션", updated: "2026-11-30T00:00:00Z", host: null }]
			: null;
		res.writeHead(body ? 200 : 404, { "content-type": "application/json" });
		res.end(JSON.stringify(body ?? { error: "not found" }));
	});
	server.listen(0, "127.0.0.1");
	await once(server, "listening");
	t.after(() => server.close());
	return `127.0.0.1:${server.address().port}`;
}

/** Host 헤더를 직접 넣어 JSON 을 보낸다. 테일스케일 주소로 연 화면을 흉내 낸다. fetch 는 Host 를 바꿀 수 없다. */
function postWithHost(port, host, path, value) {
	return new Promise((resolve, reject) => {
		const req = request({ host: "127.0.0.1", port, path, method: "POST", headers: { host, "content-type": "application/json" } }, (res) => {
			let body = "";
			res.setEncoding("utf8");
			res.on("data", (chunk) => { body += chunk; });
			res.on("end", () => resolve({ status: res.statusCode, body }));
		});
		req.on("error", reject);
		req.end(JSON.stringify(value));
	});
}

test("설정창에서 다른 컴퓨터를 붙이고 떼면 config.json 과 세션 목록이 같이 바뀐다", async (t) => {
	const peer = await fakeDocent(t);
	// 언어가 이미 있어야 1.0 서버가 시작할 때 처음 정하기로 config 를 쓰지 않는다(ADR 0095).
	const f = await fixture(t, { config: { telegram: { owner: 1 }, language: "ko" } });
	const config = async () => JSON.parse(await readFile(join(f.stateHome, "config.json"), "utf8"));

	const added = await f.api("/api/peers", "POST", { name: "Book", url: peer });
	assert.equal(added.status, 200, JSON.stringify(added.body));
	assert.equal(added.body.editable, true);
	assert.deepEqual(added.body.peers.map(({ name, url, online, version, source }) => ({ name, url, online, version, source })), [{ name: "book", url: `http://${peer}`, online: true, version: "0.35.1", source: "config" }]);
	assert.deepEqual(await config(), { telegram: { owner: 1 }, language: "ko", peers: { book: `http://${peer}` } }, "다른 설정은 그대로 두고 peers 만 저장한다");
	const listed = await f.api("/api/sessions");
	assert.ok(listed.body.some((s) => s.id === "@book/claude:remote.jsonl" && s.host === "book"), "다시 켜지 않아도 세션 목록에 붙는다");

	const removed = await f.api("/api/peers", "POST", { name: "book", url: null });
	assert.equal(removed.status, 200);
	assert.deepEqual(removed.body.peers, []);
	assert.deepEqual((await config()).peers, {});
	assert.ok(!(await f.api("/api/sessions")).body.some((s) => s.id.startsWith("@book/")));
});

test("붙이기 전에 막는 것: 잘못된 이름, 답하지 않는 주소, 이 도슨트 자신, 테일스케일로 연 화면", async (t) => {
	const f = await fixture(t);
	const port = new URL(f.address).port;
	assert.equal((await f.api("/api/peers", "POST", { name: "a b", url: "100.1.2.3" })).status, 400);
	assert.equal((await f.api("/api/peers", "POST", { name: "book", url: "evil.example" })).status, 400);
	assert.equal((await f.api("/api/peers", "POST", { name: "book", url: `127.0.0.1:${port}` })).status, 400, "자기 자신을 붙이면 목록을 부를 때마다 자기에게 묻는다");
	const dead = await f.api("/api/peers", "POST", { name: "book", url: "127.0.0.1:1" });
	assert.equal(dead.status, 502);
	assert.match(dead.body.error, /답하지 않아요/);
	const remote = await postWithHost(port, "100.101.102.103:4747", "/api/peers", { name: "book", url: "127.0.0.1:1" });
	assert.equal(remote.status, 403, "테일스케일 주소로 연 화면은 이 서버가 부를 주소를 바꿀 수 없다");
	assert.equal((await f.api("/api/peers")).body.peers.length, 0);
});

test("환경변수로 정한 컴퓨터는 목록에 보이지만 화면에서 바꿀 수 없다", async (t) => {
	const f = await fixture(t, { env: { DOCENT_PEERS: "lab=http://127.0.0.1:1" } });
	const status = await f.api("/api/peers");
	assert.deepEqual(status.body.peers.map(({ name, source, online }) => ({ name, source, online })), [{ name: "lab", source: "env", online: false }]);
	assert.equal((await f.api("/api/peers", "POST", { name: "lab", url: null })).status, 409);
});

test("옛 설정의 규칙에 맞지 않는 이름도 뗄 수 있다", async (t) => {
	const f = await fixture(t, { config: { peers: { Book: "http://127.0.0.1:1", "mac.book": "http://127.0.0.1:2" } } });
	assert.equal((await f.api("/api/peers", "POST", { name: "Book", url: null })).status, 200);
	const left = await f.api("/api/peers", "POST", { name: "mac.book", url: null });
	assert.equal(left.status, 200);
	assert.deepEqual(left.body.peers, []);
	assert.equal((await f.api("/api/peers", "POST", { name: "none", url: null })).status, 404);
});
