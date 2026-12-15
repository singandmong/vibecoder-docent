import { describe, expect, test } from "bun:test";
import {
  MAX_FRAME_BYTES,
  MAX_PENDING_PCS,
  MAX_PHONES_PER_ROOM,
  MAX_UNPROVEN_PHONE_FRAMES,
  PC_PROOF_TIMEOUT_MS,
  RelayRoom,
  computeServerId,
  verifyPcSignature,
  type PeerSocket,
  type PeerState,
} from "./core.ts";
import { startBunRelay } from "./bun-server.ts";

type Sent = string | Uint8Array;
// Control frames the relay sends in these tests; JSON comes from our own code under test.
type Msg = { type: string; nonce: string; phoneId: string; pcOnline?: boolean };

class FakeSocket implements PeerSocket {
  sent: Sent[] = [];
  closed: number | null = null;
  attached: PeerState | null = null;
  constructor(public id: string) {}
  attach(state: PeerState) {
    this.attached = state;
  }
  send(data: string | ArrayBuffer | Uint8Array) {
    this.sent.push(typeof data === "string" ? data : new Uint8Array(data));
  }
  close(code: number) {
    this.closed = code;
  }
  json(): Msg[] {
    return this.sent.filter((m): m is string => typeof m === "string").map((m) => JSON.parse(m) as Msg);
  }
  bins(): Uint8Array[] {
    return this.sent.filter((m): m is Uint8Array => typeof m !== "string");
  }
}

const b64u = (b: Uint8Array) => Buffer.from(b).toString("base64url");
const proofText = (serverId: string, nonce: string) =>
  new TextEncoder().encode(`${serverId}\0${nonce}\0docent-relay-proof-v1`);

async function pcKey() {
  const kp = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"]);
  const pub = new Uint8Array(await crypto.subtle.exportKey("raw", kp.publicKey));
  const sign = async (msg: Uint8Array) =>
    new Uint8Array(await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, kp.privateKey, msg));
  return { pub, sign, serverId: await computeServerId(pub) };
}

async function provenRoom() {
  const key = await pcKey();
  const room = new RelayRoom(key.serverId, verifyPcSignature);
  const pc = new FakeSocket("pc");
  room.onConnect("pc", pc);
  const { nonce } = pc.json()[0];
  const sig = await key.sign(proofText(key.serverId, nonce));
  await room.onMessage("pc", JSON.stringify({ type: "proof", pub: b64u(key.pub), sig: b64u(sig) }));
  return { room, pc, key };
}

describe("relay core", () => {
  test("rejects_pc_with_wrong_server_id_or_signature", async () => {
    const key = await pcKey();
    expect(key.serverId).toMatch(/^[0-9a-f]{32}$/);

    // Valid signature, but the key does not hash to this room's server_id.
    const other = await pcKey();
    const room1 = new RelayRoom(key.serverId, verifyPcSignature);
    const pc1 = new FakeSocket("pc1");
    room1.onConnect("pc", pc1);
    const c1 = pc1.json()[0];
    expect(c1.type).toBe("challenge");
    expect(c1.nonce).toMatch(/^[0-9a-f]{64}$/);
    const sig1 = await other.sign(proofText(key.serverId, c1.nonce));
    await room1.onMessage("pc1", JSON.stringify({ type: "proof", pub: b64u(other.pub), sig: b64u(sig1) }));
    expect(pc1.closed).toBe(4401);

    // Right key, signature over a different nonce.
    const room2 = new RelayRoom(key.serverId, verifyPcSignature);
    const pc2 = new FakeSocket("pc2");
    room2.onConnect("pc", pc2);
    const sig2 = await key.sign(proofText(key.serverId, "00".repeat(32)));
    await room2.onMessage("pc2", JSON.stringify({ type: "proof", pub: b64u(key.pub), sig: b64u(sig2) }));
    expect(pc2.closed).toBe(4401);

    // A failed PC must not have taken the seat: phones see no PC.
    const phone = new FakeSocket("ph");
    room2.onConnect("phone", phone);
    expect(phone.json()[0]).toEqual({ type: "ready", pcOnline: false });
  });

  test("admits_proven_pc_and_relays_opaque_frames", async () => {
    const { room, pc, key } = await provenRoom();
    expect(pc.closed).toBeNull();
    expect(pc.json()[1]).toEqual({ type: "ready" });

    const phone = new FakeSocket("ph");
    room.onConnect("phone", phone);
    expect(phone.json()[0]).toEqual({ type: "ready", pcOnline: true });
    const open = pc.json().find((m) => m.type === "phone_open")!;
    expect(open.phoneId).toMatch(/^[0-9a-f]{32}$/);
    const idBytes = Uint8Array.from(Buffer.from(open.phoneId, "hex"));

    // phone -> pc, binary and text, prefixed with the 16-byte phone id.
    await room.onMessage("ph", new Uint8Array([0, 1, 2, 255]));
    await room.onMessage("ph", "hi");
    const [b1, b2] = pc.bins();
    expect(b1).toEqual(Uint8Array.from([...idBytes, 0, 1, 2, 255]));
    expect(b2).toEqual(Uint8Array.from([...idBytes, ...new TextEncoder().encode("hi")]));

    // pc -> phone, header stripped, payload untouched.
    await room.onMessage("pc", Uint8Array.from([...idBytes, 9, 8, 7]).buffer);
    expect(phone.bins()[0]).toEqual(new Uint8Array([9, 8, 7]));

    // A second proven PC replaces the first; the first is closed with 1008.
    const pc2 = new FakeSocket("pc2");
    room.onConnect("pc", pc2);
    expect(pc.closed).toBeNull();
    const { nonce } = pc2.json()[0];
    const sig = await key.sign(proofText(key.serverId, nonce));
    await room.onMessage("pc2", JSON.stringify({ type: "proof", pub: b64u(key.pub), sig: b64u(sig) }));
    expect(pc.closed).toBe(1008);
    expect(phone.closed).toBe(1012);

    // Phone leaving notifies the PC; PC leaving closes phones with 1012.
    const phone2 = new FakeSocket("ph2");
    room.onConnect("phone", phone2);
    const open2 = pc2.json().find((m) => m.type === "phone_open")!;
    room.onClose("ph2");
    expect(pc2.json().at(-1)).toEqual({ type: "phone_close", phoneId: open2.phoneId });
    const phone3 = new FakeSocket("ph3");
    room.onConnect("phone", phone3);
    room.onClose("pc2");
    expect(phone3.closed).toBe(1012);
  });

  test("closes_oversized_frame_with_1009", async () => {
    const { room, pc } = await provenRoom();
    const phone = new FakeSocket("ph");
    room.onConnect("phone", phone);
    await room.onMessage("ph", new Uint8Array(MAX_FRAME_BYTES));
    expect(phone.closed).toBeNull();
    await room.onMessage("ph", new Uint8Array(MAX_FRAME_BYTES + 1));
    expect(phone.closed).toBe(1009);
    await room.onMessage("pc", "x".repeat(MAX_FRAME_BYTES + 1));
    expect(pc.closed).toBe(1009);
  });

  test("evicts_unauthenticated_phone_seats_and_protects_proven_ones", async () => {
    const { room, pc } = await provenRoom();
    const unauth = Array.from({ length: MAX_PHONES_PER_ROOM }, (_, i) => new FakeSocket(`u${i}`));
    unauth.forEach((p) => room.onConnect("phone", p));
    expect(unauth.every((p) => p.closed === null)).toBe(true);

    // 9th phone evicts the oldest unauthenticated phone instead of being blocked.
    const real = new FakeSocket("real");
    room.onConnect("phone", real);
    expect(unauth[0].closed).toBe(4429);
    expect(real.closed).toBeNull();

    // Mark all 8 current phones as proven by the PC; now the room is genuinely full.
    const activeIds = pc.json().filter((m) => m.type === "phone_open").slice(1).map((m) => m.phoneId);
    for (const phoneId of activeIds) {
      await room.onMessage("pc", JSON.stringify({ type: "phone_proven", phoneId }));
    }
    const ninth = new FakeSocket("ninth");
    room.onConnect("phone", ninth);
    expect(ninth.closed).toBe(1013);

    room.onClose("real");
    const again = new FakeSocket("again");
    room.onConnect("phone", again);
    expect(again.closed).toBeNull();
  });

  test("bounds_and_expires_pending_pc_proofs", async () => {
    const key = await pcKey();
    const room = new RelayRoom(key.serverId, verifyPcSignature);
    const t0 = 1_000_000;
    const pending = Array.from({ length: MAX_PENDING_PCS + 1 }, (_, i) => new FakeSocket(`pc${i}`));
    pending.forEach((s, i) => room.onConnect("pc", s, t0 + i * 100));
    expect(pending[0].closed).toBe(4429);
    expect(pending.slice(1).every((s) => s.closed === null)).toBe(true);

    // Expired pending PCs are pruned on the next connect.
    const fresh = new FakeSocket("fresh");
    room.onConnect("pc", fresh, t0 + PC_PROOF_TIMEOUT_MS + 1000);
    expect(pending.slice(1).every((s) => s.closed === 4408)).toBe(true);
    expect(fresh.closed).toBeNull();

    // A stale pending PC that sends a valid proof after timeout is rejected with 4408.
    const stale = new FakeSocket("stale");
    room.onConnect("pc", stale, Date.now() - PC_PROOF_TIMEOUT_MS - 1000);
    const sig = await key.sign(proofText(key.serverId, stale.json()[0].nonce));
    await room.onMessage("stale", JSON.stringify({ type: "proof", pub: b64u(key.pub), sig: b64u(sig) }));
    expect(stale.closed).toBe(4408);
  });

  test("closes_phone_sending_while_pc_offline_or_exceeding_unproven_frame_cap", async () => {
    const key = await pcKey();
    const offlineRoom = new RelayRoom(key.serverId, verifyPcSignature);
    const early = new FakeSocket("early");
    offlineRoom.onConnect("phone", early);
    await offlineRoom.onMessage("early", new Uint8Array([1, 2, 3]));
    expect(early.closed).toBe(1012);

    const { room, pc } = await provenRoom();
    const spammer = new FakeSocket("spam");
    room.onConnect("phone", spammer);
    for (let i = 0; i < MAX_UNPROVEN_PHONE_FRAMES; i++) {
      await room.onMessage("spam", new Uint8Array([i]));
      expect(spammer.closed).toBeNull();
    }
    await room.onMessage("spam", new Uint8Array([99]));
    expect(spammer.closed).toBe(4429);

    // Proven phone is not limited by MAX_UNPROVEN_PHONE_FRAMES.
    const good = new FakeSocket("good");
    room.onConnect("phone", good);
    const goodId = pc.json().filter((m) => m.type === "phone_open").at(-1)!.phoneId;
    await room.onMessage("pc", JSON.stringify({ type: "phone_proven", phoneId: goodId }));
    for (let i = 0; i < MAX_UNPROVEN_PHONE_FRAMES + 5; i++) {
      await room.onMessage("good", new Uint8Array([i]));
    }
    expect(good.closed).toBeNull();
  });

  test("proven_pc_closes_one_phone_and_ignores_unknown_ids", async () => {
    const { room, pc } = await provenRoom();
    const a = new FakeSocket("a");
    const b = new FakeSocket("b");
    room.onConnect("phone", a);
    room.onConnect("phone", b);
    const [openA, openB] = pc.json().filter((m) => m.type === "phone_open");
    const before = pc.sent.length;

    await room.onMessage("pc", JSON.stringify({ type: "phone_close", phoneId: "00".repeat(16), code: 4401 }));
    await room.onMessage("pc", "null");
    expect(a.closed).toBeNull();

    await room.onMessage("pc", JSON.stringify({ type: "phone_close", phoneId: openA.phoneId, code: 4401 }));
    expect(a.closed).toBe(4401);
    // Out-of-range code falls back to 4401; the PC gets no echo for closes it asked for.
    await room.onMessage("pc", JSON.stringify({ type: "phone_close", phoneId: openB.phoneId, code: 1011 }));
    expect(b.closed).toBe(4401);
    expect(pc.sent.length).toBe(before);

    // A closed phone's frames go nowhere.
    await room.onMessage("a", new Uint8Array([1]));
    expect(pc.bins().length).toBe(0);
  });

  test("duplicate_in_flight_proof_does_not_replace_itself", async () => {
    const key = await pcKey();
    const room = new RelayRoom(key.serverId, verifyPcSignature);
    const pc = new FakeSocket("pc");
    room.onConnect("pc", pc);
    const sig = await key.sign(proofText(key.serverId, pc.json()[0].nonce));
    const proof = JSON.stringify({ type: "proof", pub: b64u(key.pub), sig: b64u(sig) });
    await Promise.all([room.onMessage("pc", proof), room.onMessage("pc", proof)]);
    expect(pc.closed).toBeNull();
    expect(pc.json().filter((m) => m.type === "ready").length).toBe(1);
  });

  test("restore_rebuilds_room_after_hibernation", async () => {
    const { room: first, pc, key } = await provenRoom();
    const phone = new FakeSocket("ph");
    first.onConnect("phone", phone);
    const { phoneId } = pc.json().find((m) => m.type === "phone_open")!;

    await first.onMessage("pc", JSON.stringify({ type: "phone_proven", phoneId }));
    expect(phone.attached).toEqual({ role: "phone", proven: true, phoneId });

    // A fresh room (new DO instance) learns the sockets only from their saved state.
    const room = new RelayRoom(key.serverId, verifyPcSignature);
    room.restore(pc, { role: "pc", proven: true });
    room.restore(phone, phone.attached!);
    // Restored proven phone is protected from eviction when 8 proven phones fill the room.
    for (let i = 1; i < MAX_PHONES_PER_ROOM; i++) {
      const p = new FakeSocket(`rp${i}`);
      room.restore(p, { role: "phone", proven: true, phoneId: i.toString(16).padStart(32, "0") });
    }
    const overflow = new FakeSocket("overflow");
    room.onConnect("phone", overflow);
    expect(overflow.closed).toBe(1013);
    expect(phone.closed).toBeNull();
    const idBytes = Uint8Array.from(Buffer.from(phoneId, "hex"));
    await room.onMessage("ph", new Uint8Array([5]));
    expect(pc.bins().at(-1)).toEqual(Uint8Array.from([...idBytes, 5]));
    await room.onMessage("pc", Uint8Array.from([...idBytes, 6]));
    expect(phone.bins().at(-1)).toEqual(new Uint8Array([6]));
    room.onClose("ph");
    expect(pc.json().at(-1)).toEqual({ type: "phone_close", phoneId });
  });

  test("bun_adapter_ping_pong_and_health", async () => {
    const relay = startBunRelay(0);
    try {
      expect(relay.port).toBeGreaterThan(0);
      const health = await fetch(`http://127.0.0.1:${relay.port}/health`);
      expect(health.status).toBe(200);
      expect(await health.text()).toBe("ok");

      const sid = "ab".repeat(16);
      const bad = new WebSocket(`${relay.url}/v1/ws?server_id=${sid}&role=phone&v=2`);
      const closed = Promise.withResolvers<number>();
      bad.addEventListener("close", (e) => closed.resolve(e.code));
      expect(await closed.promise).toBe(1008);

      const ws = new WebSocket(`${relay.url}/v1/ws?server_id=${sid}&role=phone&v=1`);
      const msgs: string[] = [];
      const pong = Promise.withResolvers<void>();
      const opened = Promise.withResolvers<void>();
      ws.addEventListener("message", (e) => {
        msgs.push(String(e.data));
        if (e.data === '{"type":"pong"}') pong.resolve();
      });
      ws.addEventListener("open", () => opened.resolve());
      await opened.promise;
      ws.send('{"type":"ping"}');
      await pong.promise;
      expect(JSON.parse(msgs[0])).toEqual({ type: "ready", pcOnline: false });
      ws.close();
    } finally {
      relay.stop();
    }
  });
});
