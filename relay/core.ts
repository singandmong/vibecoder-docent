// Runtime-independent relay room: PC proof, phone multiplexing, size and seat limits.
// The relay only moves opaque bytes; payloads are end-to-end encrypted by PC and phone.

export const MAX_FRAME_BYTES = 131072;
export const MAX_PHONES_PER_ROOM = 8;
export const MAX_PENDING_PCS = 4;
export const PC_PROOF_TIMEOUT_MS = 15_000;
export const MAX_UNPROVEN_PHONE_FRAMES = 8;
const PHONE_ID_BYTES = 16;
const enc = new TextEncoder();

export interface PeerSocket {
  id: string;
  send(data: string | ArrayBuffer | Uint8Array): void;
  close(code: number, reason?: string): void;
  /** Optional: persist per-socket state so a hibernated room can be rebuilt with `restore`. */
  attach?(state: PeerState): void;
}

export interface PeerState {
  role: "pc" | "phone";
  proven: boolean;
  nonce?: string;
  phoneId?: string;
  connectedAt?: number;
}

export type ProofVerifier = (pcPubRaw: Uint8Array, nonceHex: string, serverId: string, sigP1363: Uint8Array) => Promise<boolean>;

type Peer = { sock: PeerSocket; state: PeerState; idBytes?: Uint8Array; frames: number };

const hex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");

export async function computeServerId(pcPubRaw: Uint8Array): Promise<string> {
  const input = new Uint8Array([...enc.encode("docent-relay-v1"), ...pcPubRaw]);
  return hex(new Uint8Array(await crypto.subtle.digest("SHA-256", input)).subarray(0, 16));
}

export async function verifyPcSignature(pcPubRaw: Uint8Array, nonceHex: string, serverId: string, sigP1363: Uint8Array): Promise<boolean> {
  if (sigP1363.length !== 64) return false;
  try {
    // Copies give WebCrypto ArrayBuffer-backed views (inputs may sit on a SharedArrayBuffer).
    const key = await crypto.subtle.importKey("raw", new Uint8Array(pcPubRaw), { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]);
    const msg = enc.encode(`${serverId}\0${nonceHex}\0docent-relay-proof-v1`);
    return await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, key, new Uint8Array(sigP1363), msg);
  } catch {
    return false;
  }
}

export class RelayRoom {
  private peers = new Map<string, Peer>();
  private pcId: string | null = null;
  private phones = new Map<string, string>(); // phoneId hex -> sockId

  constructor(
    private serverId: string,
    private verifyPcProof: ProofVerifier,
  ) {}

  get empty(): boolean {
    return this.peers.size === 0;
  }

  onConnect(role: "pc" | "phone", sock: PeerSocket, now = Date.now()): void {
    if (role === "pc") {
      this.prunePendingPcs(now);
      const nonce = hex(crypto.getRandomValues(new Uint8Array(32)));
      this.add(sock, { role, proven: false, nonce, connectedAt: now });
      sock.send(JSON.stringify({ type: "challenge", nonce }));
      return;
    }
    if (this.phones.size >= MAX_PHONES_PER_ROOM) {
      const unauth = [...this.phones.values()].find((id) => !this.peers.get(id)?.state.proven);
      if (!unauth) {
        sock.close(1013, "room full");
        return;
      }
      this.closePeer(unauth, 4429, "replaced");
    }
    const idBytes = crypto.getRandomValues(new Uint8Array(PHONE_ID_BYTES));
    const phoneId = hex(idBytes);
    this.add(sock, { role, proven: false, phoneId }, idBytes);
    const pc = this.pcId ? this.peers.get(this.pcId) : undefined;
    sock.send(JSON.stringify({ type: "ready", pcOnline: !!pc }));
    pc?.sock.send(JSON.stringify({ type: "phone_open", phoneId }));
  }

  /** Re-register a socket that survived hibernation, without re-sending handshakes. */
  restore(sock: PeerSocket, state: PeerState): void {
    const idBytes = state.phoneId ? Uint8Array.from(state.phoneId.match(/../g) ?? [], (h) => parseInt(h, 16)) : undefined;
    this.peers.set(sock.id, { sock, state, idBytes, frames: 0 });
    if (state.role === "pc" && state.proven) this.pcId = sock.id;
    if (state.phoneId) this.phones.set(state.phoneId, sock.id);
  }

  async onMessage(sockId: string, data: string | ArrayBuffer | Uint8Array): Promise<void> {
    const peer = this.peers.get(sockId);
    if (!peer) return;
    if (data === '{"type":"ping"}') {
      peer.sock.send('{"type":"pong"}');
      return;
    }
    const bytes = typeof data === "string" ? enc.encode(data) : data instanceof Uint8Array ? data : new Uint8Array(data);
    const isPc = peer.state.role === "pc";
    // PC frames carry a 16-byte phone id header on top of a phone-sized payload.
    if (bytes.byteLength > MAX_FRAME_BYTES + (isPc && typeof data !== "string" ? PHONE_ID_BYTES : 0)) {
      this.closePeer(sockId, 1009, "frame too large");
      return;
    }
    if (!isPc) {
      const pc = this.pcId ? this.peers.get(this.pcId) : undefined;
      if (!pc) {
        // Normal phones wait for ready {pcOnline:true} before sending; close abusive idle-wake senders.
        this.closePeer(sockId, 1012, "pc offline");
        return;
      }
      if (!peer.state.proven && ++peer.frames > MAX_UNPROVEN_PHONE_FRAMES) {
        this.closePeer(sockId, 4429, "unproven frame limit");
        return;
      }
      const frame = new Uint8Array(PHONE_ID_BYTES + bytes.byteLength);
      frame.set(peer.idBytes!);
      frame.set(bytes, PHONE_ID_BYTES);
      pc.sock.send(frame);
      return;
    }
    if (typeof data === "string") {
      if (!peer.state.proven) await this.checkProof(sockId, peer, data);
      else if (sockId === this.pcId) this.pcControl(data);
      return;
    }
    if (sockId !== this.pcId || bytes.byteLength < PHONE_ID_BYTES) return;
    const phoneSock = this.phones.get(hex(bytes.subarray(0, PHONE_ID_BYTES)));
    this.peers.get(phoneSock ?? "")?.sock.send(bytes.subarray(PHONE_ID_BYTES));
  }

  onClose(sockId: string): void {
    const peer = this.peers.get(sockId);
    if (!peer) return;
    this.peers.delete(sockId);
    if (peer.state.phoneId) {
      this.phones.delete(peer.state.phoneId);
      const pc = this.pcId ? this.peers.get(this.pcId) : undefined;
      pc?.sock.send(JSON.stringify({ type: "phone_close", phoneId: peer.state.phoneId }));
    }
    if (sockId === this.pcId) {
      this.pcId = null;
      for (const id of [...this.phones.values()]) this.closePeer(id, 1012, "pc offline");
    }
  }

  private add(sock: PeerSocket, state: PeerState, idBytes?: Uint8Array): void {
    this.peers.set(sock.id, { sock, state, idBytes, frames: 0 });
    if (state.phoneId) this.phones.set(state.phoneId, sock.id);
    sock.attach?.(state);
  }

  private closePeer(sockId: string, code: number, reason: string): void {
    const peer = this.peers.get(sockId);
    if (!peer) return;
    this.onClose(sockId);
    peer.sock.close(code, reason);
  }

  private prunePendingPcs(now: number): void {
    const pending: string[] = [];
    for (const [id, peer] of this.peers) {
      if (peer.state.role !== "pc" || peer.state.proven) continue;
      if (peer.state.connectedAt != null && now - peer.state.connectedAt > PC_PROOF_TIMEOUT_MS) {
        this.closePeer(id, 4408, "proof timeout");
      } else {
        pending.push(id);
      }
    }
    while (pending.length >= MAX_PENDING_PCS) {
      this.closePeer(pending.shift()!, 4429, "too many pending pcs");
    }
  }

  /** Proven PC control messages: `phone_close` ends one phone; `phone_proven` marks an authenticated phone seat. */
  private pcControl(text: string): void {
    let msg: { type?: unknown; phoneId?: unknown; code?: unknown } | null;
    try {
      msg = JSON.parse(text) as typeof msg;
    } catch {
      return;
    }
    if (typeof msg?.phoneId !== "string") return;
    const id = this.phones.get(msg.phoneId);
    const phone = id ? this.peers.get(id) : undefined;
    if (!id || !phone) return;
    if (msg.type === "phone_proven") {
      if (!phone.state.proven) {
        phone.state = { ...phone.state, proven: true };
        phone.sock.attach?.(phone.state);
      }
      return;
    }
    if (msg.type !== "phone_close") return;
    const c = msg.code;
    const code = typeof c === "number" && Number.isInteger(c) && (c === 1000 || (c >= 4000 && c <= 4999)) ? c : 4401;
    // Remove without onClose so the PC is not told about a close it asked for.
    this.peers.delete(id);
    this.phones.delete(msg.phoneId);
    phone.sock.close(code, "closed by pc");
  }

  private async checkProof(sockId: string, peer: Peer, text: string): Promise<void> {
    if (peer.state.connectedAt != null && Date.now() - peer.state.connectedAt > PC_PROOF_TIMEOUT_MS) {
      this.closePeer(sockId, 4408, "proof timeout");
      return;
    }
    let ok = false;
    try {
      const msg = JSON.parse(text) as { type?: unknown; pub?: unknown; sig?: unknown };
      if (msg.type === "proof" && typeof msg.pub === "string" && typeof msg.sig === "string") {
        const pub = fromB64u(msg.pub);
        ok =
          (await computeServerId(pub)) === this.serverId &&
          (await this.verifyPcProof(pub, peer.state.nonce!, this.serverId, fromB64u(msg.sig)));
      }
    } catch {
      ok = false;
    }
    // Closed while verifying, or an earlier in-flight proof from this socket already won.
    if (this.peers.get(sockId) !== peer || this.pcId === sockId) return;
    if (!ok) {
      this.closePeer(sockId, 4401, "bad proof");
      return;
    }
    // A proven PC takes the seat: the old PC and its phones' sessions end.
    if (this.pcId) this.closePeer(this.pcId, 1008, "replaced");
    peer.state = { role: "pc", proven: true };
    peer.sock.attach?.(peer.state);
    this.pcId = sockId;
    peer.sock.send(JSON.stringify({ type: "ready" }));
    for (const [phoneId, id] of this.phones) {
      peer.sock.send(JSON.stringify({ type: "phone_open", phoneId }));
      this.peers.get(id)?.sock.send(JSON.stringify({ type: "ready", pcOnline: true }));
    }
  }
}

function fromB64u(s: string): Uint8Array<ArrayBuffer> {
  return Uint8Array.from(atob(s.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
}
