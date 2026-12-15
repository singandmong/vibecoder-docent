// Local / VPS relay: the same RelayRoom core behind Bun.serve.
import type { ServerWebSocket } from "bun";
import { MAX_FRAME_BYTES, RelayRoom, verifyPcSignature } from "./core.ts";

type WsData = { id: string; sid: string; role: "pc" | "phone"; bad: boolean };

export function startBunRelay(port = 0): { port: number; url: string; stop(): void } {
  const rooms = new Map<string, RelayRoom>();
  const server = Bun.serve<WsData>({
    port,
    hostname: process.env.RELAY_HOST ?? "127.0.0.1",
    fetch(req, srv) {
      const url = new URL(req.url);
      if (url.pathname === "/health") return new Response("ok");
      if (url.pathname !== "/v1/ws") return new Response("not found", { status: 404 });
      const sid = url.searchParams.get("server_id") ?? "";
      const role = url.searchParams.get("role");
      if (!/^[0-9a-f]{32}$/.test(sid) || (role !== "pc" && role !== "phone")) return new Response("bad request", { status: 400 });
      const data: WsData = { id: crypto.randomUUID(), sid, role, bad: url.searchParams.get("v") !== "1" };
      return srv.upgrade(req, { data }) ? undefined : new Response("upgrade required", { status: 426 });
    },
    websocket: {
      // Core closes oversized frames with 1009; this only bounds what Bun buffers.
      maxPayloadLength: MAX_FRAME_BYTES * 4,
      open(ws) {
        if (ws.data.bad) return ws.close(1008, "unsupported version");
        let room = rooms.get(ws.data.sid);
        if (!room) rooms.set(ws.data.sid, (room = new RelayRoom(ws.data.sid, verifyPcSignature)));
        room.onConnect(ws.data.role, peer(ws));
      },
      message(ws, msg) {
        return rooms.get(ws.data.sid)?.onMessage(ws.data.id, msg);
      },
      close(ws) {
        const room = rooms.get(ws.data.sid);
        room?.onClose(ws.data.id);
        if (room?.empty) rooms.delete(ws.data.sid);
      },
    },
  });
  const p = server.port!;
  return { port: p, url: `ws://127.0.0.1:${p}`, stop: () => server.stop(true) };
}

function peer(ws: ServerWebSocket<WsData>) {
  return { id: ws.data.id, send: (d: string | ArrayBuffer | Uint8Array) => void ws.send(d), close: (c: number, r?: string) => ws.close(c, r) };
}

if (import.meta.main) {
  const relay = startBunRelay(Number(process.env.PORT ?? 8787));
  console.log(`docent relay listening on ${relay.url}`);
}
