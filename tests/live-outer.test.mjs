// /api/live SSE 프레임 형식, 늦은 구독, 닫힌 뒤 미리 설명 대기열, 거절 네 단계 순서를 서버 바깥에서 고정하는 시험 (계획 §3.3, §5.3).
import assert from "node:assert/strict";
import { request } from "node:http";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { fixture, until } from "./omp-fixture.mjs";

/** /api/live 를 원시 HTTP 연결로 열어 첫 줄과 원시 프레임을 그대로 관찰한다. */
function openLive(address, query) {
	const { hostname, port } = new URL(address);
	return new Promise((resolve, reject) => {
		const req = request({
			host: hostname,
			port,
			path: `/api/live?${query}`,
			method: "GET",
			agent: false,
		}, (res) => {
			if (res.statusCode !== 200) {
				const chunks = [];
				res.on("data", (chunk) => chunks.push(chunk));
				res.on("end", () => {
					const text = Buffer.concat(chunks).toString("utf8");
					let body = null;
					try { body = JSON.parse(text); } catch {}
					resolve({ status: res.statusCode, headers: res.headers, body, text, close: () => req.destroy() });
				});
				return;
			}
			const rawFrames = [];
			const events = [];
			const waiters = [];
			let buf = "";
			const wake = () => {
				for (let i = waiters.length - 1; i >= 0; i--) {
					if (waiters[i].check()) {
						const w = waiters.splice(i, 1)[0];
						clearTimeout(w.timer);
						w.resolve();
					}
				}
			};
			res.setEncoding("utf8");
			res.on("data", (chunk) => {
				buf += chunk;
				let sep;
				while ((sep = buf.indexOf("\n\n")) >= 0) {
					const frame = buf.slice(0, sep);
					buf = buf.slice(sep + 2);
					rawFrames.push(`${frame}\n\n`);
					if (frame.startsWith("data: ")) events.push(JSON.parse(frame.slice(6)));
				}
				wake();
			});
			const waitFor = (predicate, ms = 5000) => {
				if (predicate()) return Promise.resolve();
				return new Promise((resWait, rejWait) => {
					const timer = setTimeout(() => {
						const idx = waiters.indexOf(entry);
						if (idx >= 0) waiters.splice(idx, 1);
						rejWait(new Error(`Timed out waiting for SSE condition (frames=${JSON.stringify(rawFrames)})`));
					}, ms);
					const entry = { check: predicate, resolve: resWait, timer };
					waiters.push(entry);
				});
			};
			const close = () => {
				res.destroy();
				req.destroy();
			};
			resolve({
				status: res.statusCode,
				headers: res.headers,
				rawFrames,
				events,
				close,
				async nextEvent(predicate, ms = 5000) {
					await waitFor(() => events.some(predicate), ms);
					return events.find(predicate);
				},
				async firstFrame(ms = 5000) {
					await waitFor(() => rawFrames.length >= 1, ms);
					return rawFrames[0];
				},
			});
		});
		req.on("error", reject);
		req.end();
	});
}

const askQuestionEntry = (uuid, question, ts = "2026-01-01T00:02:00Z") => ({
	type: "assistant",
	uuid,
	timestamp: ts,
	message: {
		role: "assistant",
		content: [{
			type: "tool_use",
			id: `tool-${uuid}`,
			name: "AskUserQuestion",
			input: { questions: [{ question, options: [{ label: "예", description: "진행" }] }] },
		}],
	},
});

test("SSE framing uses exact 'data: <json>\\n\\n' and leading ': jev=<bool>\\n\\n' line", async (t) => {
	const fOff = await fixture(t);
	const off = await openLive(fOff.address, `id=${encodeURIComponent(fOff.sessionId)}`);
	t.after(() => off.close());
	assert.equal(off.status, 200);
	assert.equal(off.headers["content-type"], "text/event-stream");
	assert.equal(off.headers["cache-control"], "no-store");
	assert.equal(await off.firstFrame(), ": jev=false\n\n");
	await off.nextEvent((ev) => ev.kind === "hello");
	const dataFrames = off.rawFrames.filter((frame) => !frame.startsWith(":"));
	assert.ok(dataFrames.length >= 1);
	for (const frame of dataFrames) {
		assert.ok(frame.startsWith("data: ") && frame.endsWith("\n\n"), `unexpected frame: ${JSON.stringify(frame)}`);
		const payload = frame.slice(6, -2);
		assert.equal(payload.includes("\n"), false, "SSE data frame must be single-line JSON");
		assert.equal(frame, `data: ${JSON.stringify(JSON.parse(payload))}\n\n`);
	}

	// TYPESAFE_API_KEY 가 있으면 첫 줄은 ': jev=true\n\n' 다.
	const fOn = await fixture(t, { env: { TYPESAFE_API_KEY: "test-jev-key", TYPESAFE_URL: "http://127.0.0.1:1" } });
	const on = await openLive(fOn.address, `id=${encodeURIComponent(fOn.sessionId)}`);
	t.after(() => on.close());
	assert.equal(on.status, 200);
	assert.equal(await on.firstFrame(), ": jev=true\n\n");
});

test("late subscribers receive past events and hello for both profile and profile-less /api/live", async (t) => {
	const f = await fixture(t);
	// 불필요한 omp 호출을 막아 시험을 빠르게 유지한다.
	assert.equal((await f.api("/api/profiles/default", "PATCH", { autoExplain: false })).status, 200);

	// 1) profileId 가 있는 구독(prefetchHub 경유)
	const subA = await openLive(f.address, `id=${encodeURIComponent(f.sessionId)}&profileId=default`);
	t.after(() => subA.close());
	await subA.nextEvent((ev) => ev.kind === "hello");

	await f.appendSession(askQuestionEntry("q1", "첫 번째 확인 질문인가요?"));
	const liveA = await subA.nextEvent((ev) => ev.kind === "question");
	assert.equal(Boolean(liveA.past), false);
	assert.equal(liveA.autoState, "disabled");

	const subB = await openLive(f.address, `id=${encodeURIComponent(f.sessionId)}&profileId=default`);
	t.after(() => subB.close());
	await subB.nextEvent((ev) => ev.kind === "hello");
	const pastB = await subB.nextEvent((ev) => ev.kind === "question");
	const helloB = subB.events.find((ev) => ev.kind === "hello");
	// 프로필이 있으면 지난 카드가 hello 보다 먼저 온다.
	assert.ok(subB.events.indexOf(pastB) < subB.events.indexOf(helloB), "profile replay: past cards before hello");
	assert.equal(pastB.text, "첫 번째 확인 질문인가요?");
	assert.equal(pastB.past, true);
	assert.equal(pastB.autoState, "past");
	assert.equal(pastB.ask, null);
	assert.equal(helloB.kind, "hello");

	// 늦게 붙은 구독도 이후 새 사건은 past 없이 받는다.
	await f.appendSession(askQuestionEntry("q2", "두 번째 실시간 질문인가요?", "2026-01-01T00:03:00Z"));
	const nextB = await subB.nextEvent((ev) => ev.kind === "question" && ev.text === "두 번째 실시간 질문인가요?");
	assert.equal(Boolean(nextB.past), false);

	// 2) profileId 없는 구독(catalog.watch 직접 경유, 다른 컴퓨터 도슨트 방식)
	const fNoProfile = await fixture(t);
	// default 프로필이 autoExplain: true 여도 profileId 없는 구독은 미리 설명을 예약하지 않는다.
	const peerA = await openLive(fNoProfile.address, `id=${encodeURIComponent(fNoProfile.sessionId)}`);
	t.after(() => peerA.close());
	await peerA.nextEvent((ev) => ev.kind === "hello");

	await fNoProfile.appendSession(askQuestionEntry("p1", "원격 구독용 질문인가요?"));
	const peerEvA = await peerA.nextEvent((ev) => ev.kind === "question");
	assert.equal(Boolean(peerEvA.past), false);
	assert.equal(peerEvA.autoState, undefined);
	assert.equal(peerEvA.ask, undefined);

	const peerB = await openLive(fNoProfile.address, `id=${encodeURIComponent(fNoProfile.sessionId)}`);
	t.after(() => peerB.close());
	const peerPastB = await peerB.nextEvent((ev) => ev.kind === "question");
	const peerHelloB = await peerB.nextEvent((ev) => ev.kind === "hello");
	// 프로필이 없으면 warn, hello, 지난 사건 순서로 다시 보낸다.
	const order = peerB.events.map((ev) => ev.kind);
	assert.ok(order.indexOf("warn") < order.indexOf("hello") && order.indexOf("hello") < order.indexOf("question"), `profile-less replay order: ${order}`);
	assert.equal(peerHelloB.kind, "hello");
	assert.equal(peerPastB.text, "원격 구독용 질문인가요?");
	assert.equal(peerPastB.past, true);
	assert.equal(peerPastB.autoState, undefined);
	assert.equal(peerPastB.ask, undefined);

	assert.deepEqual((await fNoProfile.api("/api/prefetch?profileId=default")).body, { enabled: true, used: 0, queued: 0, limit: 5 });
	assert.deepEqual(await fNoProfile.calls(), []);
	assert.deepEqual((await fNoProfile.api(`/api/history?id=${encodeURIComponent(fNoProfile.sessionId)}&profileId=default`)).body, []);
});

test("pre-explanation stays queued and finishes even after the SSE connection closes", async (t) => {
	const f = await fixture(t);
	await f.control({ holdExplanation: true });

	const sub = await openLive(f.address, `id=${encodeURIComponent(f.sessionId)}&profileId=default`);
	await sub.nextEvent((ev) => ev.kind === "hello");
	// 새 사건이 오기 전에 SSE 연결을 먼저 닫는다.
	sub.close();
	await delay(50);

	// SSE 가 닫힌 뒤 두 질문을 이어서 쓰면 하나는 실행 중(게이트에 묶임), 나머지 하나는 미리 설명 대기열에 남는다.
	await f.appendSession(askQuestionEntry("auto1", "닫힌 뒤 첫 번째 질문인가요?", "2026-01-01T00:02:00Z"));
	await f.appendSession(askQuestionEntry("auto2", "닫힌 뒤 두 번째 질문인가요?", "2026-01-01T00:02:01Z"));

	await until(async () => {
		const status = (await f.api("/api/prefetch?profileId=default")).body;
		return status.used === 2 && status.queued >= 1;
	}, 8000);
	const jobs = (await f.api(`/api/jobs?id=${encodeURIComponent(f.sessionId)}&profileId=default`)).body;
	assert.ok(jobs.some((job) => job.auto === true && job.stage === "queued"), `expected a queued auto job, got ${JSON.stringify(jobs)}`);

	// 첫 설명을 풀어 두 미리 설명이 모두 저장되는지 확인한다.
	await f.release();
	await until(async () => (await f.api(`/api/history?id=${encodeURIComponent(f.sessionId)}&profileId=default`)).body.length === 2, 10_000);
	const rows = (await f.api(`/api/history?id=${encodeURIComponent(f.sessionId)}&profileId=default`)).body;
	assert.ok(rows.every((row) => row.auto === true));
});

test("/api/live rejection stages 2, 3 (per-session 16), and 4 preserve exact order", async (t) => {
	const f = await fixture(t);
	const validId = encodeURIComponent(f.sessionId);

	// ② 나쁜 id / 모르는 provider 는 ④ 프로필 404 보다 먼저 400 을 돌려준다.
	const unknownProvider = await openLive(f.address, "id=bogus:a/b.jsonl&profileId=no-such-profile");
	assert.equal(unknownProvider.status, 400);
	assert.equal(unknownProvider.body.error, "unknown provider");

	const badId = await openLive(f.address, "id=claude:../escape.jsonl&profileId=no-such-profile");
	assert.equal(badId.status, 400);
	assert.equal(badId.body.error, "bad session id");

	// ④ 유효한 id + 없는 프로필은 404.
	const missingProfile = await openLive(f.address, `id=${validId}&profileId=no-such-profile`);
	assert.equal(missingProfile.status, 404);
	assert.equal(typeof missingProfile.body.error, "string");

	// 0.x 실제 동작 고정: 빈 profileId(`profileId=`)는 `if (profileId)` 가 거짓이라
	// 프로필 검사를 건너뛰고 프로필 없는 구독과 똑같이 200 SSE 를 연다(app/server.mjs:469).
	// 아래 16개 슬롯 채우기와 닫힘 시점이 겹치지 않도록 별도 세션 id 로 확인한다.
	const emptyProfile = await openLive(f.address, `id=${encodeURIComponent("claude:project/empty-profile.jsonl")}&profileId=`);
	assert.equal(emptyProfile.status, 200);
	emptyProfile.close();

	// 빈 profileId 는 프로필 없는 구독과 같아 미리 설명을 예약하지 않는다.
	const fEmpty = await fixture(t);
	const emptySub = await openLive(fEmpty.address, `id=${encodeURIComponent(fEmpty.sessionId)}&profileId=`);
	t.after(() => emptySub.close());
	await emptySub.nextEvent((ev) => ev.kind === "hello");
	await fEmpty.appendSession(askQuestionEntry("e1", "빈 프로필 구독용 질문인가요?"));
	const emptyEv = await emptySub.nextEvent((ev) => ev.kind === "question");
	assert.equal(emptyEv.autoState, undefined);
	assert.equal(emptyEv.ask, undefined);
	assert.equal((await fEmpty.api("/api/prefetch?profileId=default")).body.used, 0);
	assert.deepEqual(await fEmpty.calls(), []);

	// ③ 세션당 16 한도: profileId 없는 구독 16개로 한 세션 슬롯을 채운다(전체 128 미만).
	const conns = [];
	t.after(() => { for (const c of conns) c.close(); });
	for (let i = 0; i < 16; i++) {
		const c = await openLive(f.address, `id=${validId}`);
		assert.equal(c.status, 200, `connection ${i + 1}/16`);
		conns.push(c);
	}

	// ②(400) 가 ③(503) 보다 먼저다.
	const stage2Before3 = await openLive(f.address, "id=bogus:a/b.jsonl");
	assert.equal(stage2Before3.status, 400);

	// ③(503) 이 ④(404) 보다 먼저다: 17번째 구독은 없는 profileId 여도 503 이 된다.
	const stage3Before4 = await openLive(f.address, `id=${validId}&profileId=no-such-profile`);
	assert.equal(stage3Before4.status, 503);
	assert.match(stage3Before4.body.error, /지켜볼 수 없어요/);

	// 다른 세션은 아직 세션당 16 한도에 걸리지 않아 ④(404) 까지 내려간다.
	const otherSessionStage4 = await openLive(f.address, `id=${encodeURIComponent("claude:project/other.jsonl")}&profileId=no-such-profile`);
	assert.equal(otherSessionStage4.status, 404);

	// 하나를 닫으면 슬롯이 돌아와 다시 200 이 열린다.
	conns.pop().close();
	await until(async () => {
		const probe = await openLive(f.address, `id=${validId}`);
		if (probe.status !== 200) return false;
		probe.close();
		return true;
	});
});

test("/api/live rejection stage 3 (catalog total 128) runs after stage 2 and before stage 4", async (t) => {
	const f = await fixture(t);
	// profileId 있는 구독은 닫혀도 prefetchHub 가 12시간 감시자를 유지하므로,
	// liveConnections 는 0 으로 둔 채 catalog 전체 감시 수(LIVE_TOTAL=128)만 정확히 채울 수 있다.
	for (let base = 0; base < 128; base += 16) {
		const batch = await Promise.all(Array.from({ length: 16 }, (_, offset) => {
			const sid = encodeURIComponent(`claude:project/cap-${base + offset}.jsonl`);
			return openLive(f.address, `id=${sid}&profileId=default`);
		}));
		for (const conn of batch) {
			assert.equal(conn.status, 200);
			conn.close();
		}
	}
	// 닫힌 HTTP 소켓이 liveConnections 에서 빠질 때까지 잠깐 기다린다.

	// ②(400) 가 ③(카탈로그 전체 503) 보다 먼저다.
	const bad = await openLive(f.address, "id=unknown:x&profileId=no-such-profile");
	assert.equal(bad.status, 400);

	// ③(카탈로그 전체 503) 이 ④(프로필 404) 보다 먼저다.
	const overCatalog = await openLive(f.address, `id=${encodeURIComponent("claude:project/cap-128.jsonl")}&profileId=no-such-profile`);
	assert.equal(overCatalog.status, 503);
	assert.match(overCatalog.body.error, /지켜볼 수 없어요/);
});

test("/api/live rejection stage 1 (server total 128 connections) runs before stage 2", async (t) => {
	const f = await fixture(t);
	assert.equal((await f.api("/api/profiles/default", "PATCH", { autoExplain: false })).status, 200);

	// 같은 세션에 profileId 로 128개를 열면 catalog 감시는 1개만 쓰면서 server.mjs 의 liveConnections 128 을 채운다.
	const conns = [];
	t.after(() => { for (const c of conns) c.close(); });
	const query = `id=${encodeURIComponent(f.sessionId)}&profileId=default`;
	for (let base = 0; base < 128; base += 32) {
		const batch = await Promise.all(Array.from({ length: 32 }, () => openLive(f.address, query)));
		for (const c of batch) {
			assert.equal(c.status, 200);
			conns.push(c);
		}
	}

	// ①(503) 이 ②(나쁜 id 400) 보다 먼저다.
	const overServer = await openLive(f.address, "id=bogus:bad&profileId=no-such-profile");
	assert.equal(overServer.status, 503);
	assert.match(overServer.body.error, /실시간 연결이 너무 많아요/);

	// 하나를 닫으면 ① 을 통과해 ②(400) 로 내려간다.
	conns.pop().close();
	await until(async () => (await openLive(f.address, "id=bogus:bad")).status === 400);
});
