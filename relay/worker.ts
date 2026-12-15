// Cloudflare Worker + Durable Object adapter: one hibernating DO per server_id.
import { RelayRoom, verifyPcSignature, type PeerSocket, type PeerState } from "./core.ts";

// Minimal ambient Workers types so this file needs no @cloudflare/workers-types install.
interface CfWebSocket {
  accept(): void;
  send(data: string | ArrayBuffer | Uint8Array): void;
  close(code?: number, reason?: string): void;
  serializeAttachment(value: unknown): void;
  deserializeAttachment(): unknown;
}
interface DurableObjectState {
  acceptWebSocket(ws: CfWebSocket): void;
  getWebSockets(): CfWebSocket[];
  setWebSocketAutoResponse(pair: unknown): void;
}
interface DurableObjectNamespace {
  idFromName(name: string): unknown;
  get(id: unknown): { fetch(req: Request): Promise<Response> };
}
interface RateLimit {
  limit(opts: { key: string }): Promise<{ success: boolean }>;
}
interface Env {
  RELAY_ROOM: DurableObjectNamespace;
  RL_PER_IP?: RateLimit;
  RL_GLOBAL?: RateLimit;
}
declare const WebSocketPair: { new (): { 0: CfWebSocket; 1: CfWebSocket } };
declare const WebSocketRequestResponsePair: new (request: string, response: string) => unknown;

type Attachment = PeerState & { id: string; sid: string };

function upgrade(ws: CfWebSocket): Response {
  return new Response(null, { status: 101, webSocket: ws } as ResponseInit);
}

export default {
  async fetch(req: Request, env: Env): Promise<Response> {
    const url = new URL(req.url);
    if (url.pathname === "/health") return new Response("ok");
    if (url.pathname !== "/v1/ws") return new Response("not found", { status: 404 });
    if (req.headers.get("Upgrade")?.toLowerCase() !== "websocket") return new Response("upgrade required", { status: 426 });
    const sid = url.searchParams.get("server_id") ?? "";
    const role = url.searchParams.get("role");
    if (!/^[0-9a-f]{32}$/.test(sid) || (role !== "pc" && role !== "phone")) return new Response("bad request", { status: 400 });

    // Bindings are absent under a bare local runtime; then every connection passes.
    const ip = req.headers.get("CF-Connecting-IP") ?? "unknown";
    // Per-IP first, so one IP cannot spend the global budget.
    if ((await env.RL_PER_IP?.limit({ key: ip }))?.success === false) return new Response("too many requests", { status: 429 });
    if ((await env.RL_GLOBAL?.limit({ key: "global" }))?.success === false) return new Response("too many requests", { status: 429 });

    if (url.searchParams.get("v") !== "1") {
      const { 0: client, 1: server } = new WebSocketPair();
      server.accept();
      server.close(1008, "unsupported version");
      return upgrade(client);
    }
    return env.RELAY_ROOM.get(env.RELAY_ROOM.idFromName(sid)).fetch(req);
  },
};

export class RelayDurableObject {
  private room: RelayRoom | null = null;

  constructor(private state: DurableObjectState) {
    // Answered by Cloudflare without waking the DO.
    state.setWebSocketAutoResponse(new WebSocketRequestResponsePair('{"type":"ping"}', '{"type":"pong"}'));
    // After hibernation the in-memory room is gone; rebuild it from socket attachments.
    for (const ws of state.getWebSockets()) {
      const a = ws.deserializeAttachment() as Attachment | null;
      if (a) this.roomFor(a.sid).restore(wrap(ws, a.id, a.sid), a);
    }
  }

  private roomFor(sid: string): RelayRoom {
    return (this.room ??= new RelayRoom(sid, verifyPcSignature));
  }

  async fetch(req: Request): Promise<Response> {
    const url = new URL(req.url);
    const sid = url.searchParams.get("server_id")!;
    const role = url.searchParams.get("role") as "pc" | "phone";
    const { 0: client, 1: server } = new WebSocketPair();
    this.state.acceptWebSocket(server);
    this.roomFor(sid).onConnect(role, wrap(server, crypto.randomUUID(), sid));
    return upgrade(client);
  }

  async webSocketMessage(ws: CfWebSocket, msg: string | ArrayBuffer): Promise<void> {
    const a = ws.deserializeAttachment() as Attachment | null;
    if (a) await this.room?.onMessage(a.id, msg);
  }

  // compatibility_date >= 2026-04-07 auto-replies to the close frame, so no ws.close() here.
  async webSocketClose(ws: CfWebSocket): Promise<void> {
    const a = ws.deserializeAttachment() as Attachment | null;
    try {
      ws.serializeAttachment(null);
    } catch {}
    if (a) this.room?.onClose(a.id);
  }

  async webSocketError(ws: CfWebSocket): Promise<void> {
    await this.webSocketClose(ws);
  }
}

function wrap(ws: CfWebSocket, id: string, sid: string): PeerSocket {
  return {
    id,
    send: (d) => {
      try {
        ws.send(d);
      } catch {}
    },
    // Drop the attachment first so a CLOSING socket is not restored into the room after hibernation.
    close: (c, r) => {
      try {
        ws.serializeAttachment(null);
      } catch {}
      try {
        ws.close(c, r);
      } catch {}
    },
    attach: (s) => {
      try {
        ws.serializeAttachment({ ...s, id, sid } satisfies Attachment);
      } catch {}
    },
  };
}
