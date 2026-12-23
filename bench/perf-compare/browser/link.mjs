// A slow line in front of the mock daemon: a TCP forwarder that holds every byte for half a round
// trip, each way. What the page pays is then its real number of round trips (requests, the
// WebSocket upgrade, park and unpark), not a delay somebody attached to a chosen route. Browser
// tools that emulate latency do not reach WebSocket frames, which is why this is a proxy.
//
// The kernel accepts a local connection at once, so the round trip of a TCP handshake is added to
// the first bytes of each connection. TLS would add at least one more: it is not modelled, and
// neither is bandwidth.
import { connect, createServer } from "node:net";

function delayed(from, to, holdMs, notBefore) {
  const queue = [];
  let timer = null;
  let last = 0;
  const flush = () => {
    timer = null;
    const now = performance.now();
    while (queue.length > 0 && queue[0].due <= now) {
      const { chunk } = queue.shift();
      if (to.destroyed) continue;
      if (chunk === null) to.end();
      else to.write(chunk);
    }
    if (queue.length > 0) timer = setTimeout(flush, Math.max(1, queue[0].due - now));
  };
  const push = (chunk) => {
    last = Math.max(last, Math.max(performance.now(), notBefore) + holdMs);
    queue.push({ due: last, chunk });
    if (timer === null) timer = setTimeout(flush, Math.max(1, last - performance.now()));
  };
  from.on("data", push);
  from.on("end", () => push(null));
  // An aborted connection takes the other side with it, as on a real line.
  from.on("error", () => to.destroy());
  from.on("close", (failed) => {
    if (failed) to.destroy();
  });
}

/** Forwards to `port` with `rttMs` per round trip. `{ port, close }`. */
export async function startLink(port, rttMs) {
  const sockets = new Set();
  const server = createServer({ allowHalfOpen: true }, (client) => {
    const upstream = connect({ port, host: "127.0.0.1", allowHalfOpen: true });
    for (const s of [client, upstream]) {
      s.setNoDelay(true);
      sockets.add(s);
      s.on("close", () => sockets.delete(s));
    }
    delayed(client, upstream, rttMs / 2, performance.now() + rttMs);
    delayed(upstream, client, rttMs / 2, 0);
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  return {
    port: server.address().port,
    close: () =>
      new Promise((resolve) => {
        server.close(() => resolve());
        for (const s of sockets) s.destroy();
      }),
  };
}
