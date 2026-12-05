// The relay as a desktop and its phones meet it, against a local `wrangler
// dev` (RELAY_URL). Node's own test runner and WebSocket; nothing installed.
import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import http from "node:http";
import { test } from "node:test";

const base = new URL(process.env.RELAY_URL ?? "http://127.0.0.1:8799");
const PROTOCOL = "synchord-relay.v1";
const token = () => randomBytes(32).toString("base64url");
const hash = (value) => createHash("sha256").update(value).digest("base64url");
const roomName = () => randomBytes(18).toString("base64url");
/** The deployment key the local relay was started with (`.dev.vars`), when it was. */
const deployment = process.env.RELAY_CLAIM;
const claim = deployment ? [`claim.${deployment}`] : [];

/** The status a WebSocket handshake is answered with (101 when it is taken). */
function handshake(path, protocols) {
  return new Promise((resolve, reject) => {
    const request = http.request({
      host: base.hostname, port: base.port, path, method: "GET",
      headers: {
        Connection: "Upgrade", Upgrade: "websocket", "Sec-WebSocket-Version": "13",
        "Sec-WebSocket-Key": randomBytes(16).toString("base64"),
        ...(protocols ? { "Sec-WebSocket-Protocol": protocols.join(", ") } : {}),
      },
    });
    request.on("upgrade", (response, socket) => { socket.destroy(); resolve(response.statusCode); });
    request.on("response", (response) => { response.resume(); resolve(response.statusCode); });
    request.on("error", reject);
    request.end();
  });
}

/** A socket whose messages and close can be awaited in the order they came. */
function connect(path, protocols) {
  const socket = new WebSocket(new URL(path, base).href.replace(/^http/, "ws"), [PROTOCOL, ...protocols]);
  socket.binaryType = "arraybuffer";
  const queue = [], waiting = [];
  const push = (item) => { const next = waiting.shift(); if (next) next(item); else queue.push(item); };
  const said = (data) => { try { return JSON.parse(data); } catch { return data; } };
  socket.addEventListener("message", (event) => push(typeof event.data === "string" ? said(event.data) : new Uint8Array(event.data)));
  socket.addEventListener("close", (event) => push({ closed: event.code }));
  let step = 0;
  const next = () => new Promise((resolve, reject) => {
    step += 1;
    if (queue.length) { resolve(queue.shift()); return; }
    const at = step;
    const timer = setTimeout(() => reject(new Error(`nothing arrived on ${path} (its ${at}th read)`)), 5000);
    waiting.push((item) => { clearTimeout(timer); resolve(item); });
  });
  const opened = new Promise((resolve, reject) => {
    socket.addEventListener("open", () => resolve());
    socket.addEventListener("error", () => reject(new Error(`refused: ${path}`)));
  });
  return { socket, next, opened, quiet: () => queue.length === 0 };
}

/** A claimed room: its name, the desktop's secret, the phones' token, the desktop's socket. */
async function claimed() {
  const room = roomName(), secret = token(), join = token();
  const host = connect(`/v1/rooms/${room}/host`, [`auth.${secret}`, `join.${hash(join)}`, ...claim]);
  await host.opened;
  assert.equal(host.socket.protocol, PROTOCOL);
  return { room, secret, join, host };
}
/**
 * A phone's first bytes, read by the desktop: the real client says hello as
 * soon as it is connected. Under `wrangler dev` a socket that has sent nothing
 * and is closed by the room is left half-closed -- its client gets the close
 * frame and never the end of the connection (wrangler
 * 4.150.0) -- so the cases that close a phone let it speak first, as it would.
 */
async function spoken(phone, host) {
  phone.socket.send(new Uint8Array([0]));
  const heard = await host.next();
  assert.ok(heard instanceof Uint8Array && heard.length === 6);
}
const framed = (connection, bytes) => {
  const out = new Uint8Array(5 + bytes.length);
  out[0] = 1; new DataView(out.buffer).setUint32(1, connection); out.set(bytes, 5);
  return out;
};

test("answers only for rooms, and only WebSockets there", async () => {
  assert.equal((await fetch(new URL("/", base))).status, 200);
  assert.equal((await fetch(new URL("/v1/rooms", base))).status, 404);
  assert.equal((await fetch(new URL(`/v1/rooms/short/host`, base))).status, 404);
  assert.equal((await fetch(new URL(`/v1/rooms/${roomName()}/host`, base))).status, 426);
});

test("a room is its first desktop's, and a phone needs that desktop's token", async () => {
  const room = roomName(), secret = token(), join = token();
  const path = (side) => `/v1/rooms/${room}/${side}`;
  // Nobody has claimed it: a phone is refused whatever it offers, as with a wrong token.
  assert.equal(await handshake(path("phone"), [PROTOCOL, `auth.${join}`]), 403);
  // A claim needs the protocol and a secret; a phones' token's hash, if named, well formed.
  assert.equal(await handshake(path("host"), undefined), 400);
  assert.equal(await handshake(path("host"), [PROTOCOL]), 400);
  assert.equal(await handshake(path("host"), [PROTOCOL, "auth.short"]), 400);
  assert.equal(await handshake(path("host"), [PROTOCOL, `auth.${secret}`, "join.nothash", ...claim]), 400);
  assert.equal(await handshake(path("host"), [PROTOCOL, `auth.${secret}`, `join.${hash(join)}`, ...claim]), 101);
  // Claimed: another desktop is refused, the same one returns without naming the token again.
  assert.equal(await handshake(path("host"), [PROTOCOL, `auth.${token()}`, `join.${hash(token())}`, ...claim]), 403);
  assert.equal(await handshake(path("host"), [PROTOCOL, `auth.${secret}`]), 101);
  assert.equal(await handshake(path("phone"), [PROTOCOL, `auth.${token()}`]), 403);
  assert.equal(await handshake(path("phone"), [PROTOCOL, `auth.${secret}`]), 403);
  assert.equal(await handshake(path("phone"), [PROTOCOL, `auth.${join}`]), 101);
});

test("passes a phone's bytes to the desktop under its number, and the desktop's back", async () => {
  const { room, join, host } = await claimed();
  const phone = connect(`/v1/rooms/${room}/phone`, [`auth.${join}`]);
  await phone.opened;
  assert.deepEqual(await phone.next(), { t: "host", online: true });
  const opened = await host.next();
  assert.equal(opened.t, "open");
  const sealed = randomBytes(2000);
  phone.socket.send(sealed);
  assert.deepEqual(await host.next(), framed(opened.c, sealed));
  const answer = randomBytes(70_000);
  host.socket.send(framed(opened.c, answer));
  assert.deepEqual(await phone.next(), new Uint8Array(answer));
  // A second phone has its own number and hears nothing of the first's.
  const other = connect(`/v1/rooms/${room}/phone`, [`auth.${join}`]);
  await other.opened;
  assert.deepEqual(await other.next(), { t: "host", online: true });
  const second = await host.next();
  assert.notEqual(second.c, opened.c);
  host.socket.send(framed(second.c, new Uint8Array([7])));
  assert.deepEqual(await other.next(), new Uint8Array([7]));
  assert.ok(phone.quiet());
  // The desktop is told when a phone leaves, and once more if it writes to one that has.
  other.socket.close();
  assert.deepEqual(await host.next(), { t: "close", c: second.c });
  host.socket.send(framed(second.c, new Uint8Array([8])));
  assert.deepEqual(await host.next(), { t: "close", c: second.c });
  phone.socket.close(); host.socket.close();
});

test("a phone waits out a desktop that is away, and is handed to the one that returns", async () => {
  const { room, secret, join, host } = await claimed();
  const phone = connect(`/v1/rooms/${room}/phone`, [`auth.${join}`]);
  await phone.opened;
  assert.deepEqual(await phone.next(), { t: "host", online: true });
  const opened = await host.next();
  host.socket.close();
  assert.deepEqual(await phone.next(), { t: "host", online: false });
  // What it sends meanwhile is not kept; it is told again that nobody is there.
  phone.socket.send(new Uint8Array([1, 2, 3]));
  assert.deepEqual(await phone.next(), { t: "host", online: false });
  const back = connect(`/v1/rooms/${room}/host`, [`auth.${secret}`]);
  await back.opened;
  assert.deepEqual(await back.next(), { t: "open", c: opened.c, k: hash(join) });
  assert.deepEqual(await phone.next(), { t: "host", online: true });
  // Either side keeps its socket alive with a word the room answers in its sleep.
  back.socket.send("ping");
  assert.equal(await back.next(), "pong");
  phone.socket.send("ping");
  assert.equal(await phone.next(), "pong");
  // A newer socket of the same desktop takes the room from the older.
  const newer = connect(`/v1/rooms/${room}/host`, [`auth.${secret}`]);
  await newer.opened;
  assert.deepEqual(await back.next(), { closed: 4001 });
  assert.deepEqual(await newer.next(), { t: "open", c: opened.c, k: hash(join) });
  phone.socket.send(new Uint8Array([9]));
  assert.deepEqual(await newer.next(), framed(opened.c, new Uint8Array([9])));
  phone.socket.close(); newer.socket.close();
});

test("the desktop can drop a phone, and a phone cannot talk to the room", async () => {
  const { room, join, host } = await claimed();
  const phone = connect(`/v1/rooms/${room}/phone`, [`auth.${join}`]);
  await phone.opened; await phone.next();
  const opened = await host.next();
  await spoken(phone, host);
  host.socket.send(JSON.stringify({ t: "close", c: opened.c }));
  assert.deepEqual(await phone.next(), { closed: 4003 });
  assert.deepEqual(await host.next(), { t: "close", c: opened.c });
  const chatty = connect(`/v1/rooms/${room}/phone`, [`auth.${join}`]);
  await chatty.opened; await chatty.next();
  const second = await host.next();
  chatty.socket.send(JSON.stringify({ t: "forget" }));
  assert.deepEqual(await chatty.next(), { closed: 4002 });
  // The desktop hears that it went, and the room is still its own.
  assert.deepEqual(await host.next(), { t: "close", c: second.c });
  host.socket.send("ping");
  assert.equal(await host.next(), "pong");
  host.socket.close();
});

test("holds eight phones and no ninth", async () => {
  const { room, join, host } = await claimed();
  const phones = [];
  for (let index = 0; index < 8; index += 1) {
    const phone = connect(`/v1/rooms/${room}/phone`, [`auth.${join}`]);
    await phone.opened;
    phones.push(phone);
  }
  assert.equal(await handshake(`/v1/rooms/${room}/phone`, [PROTOCOL, `auth.${join}`]), 429);
  phones[0].socket.close();
  for (;;) { const said = await host.next(); if (said.t === "close") break; }
  assert.equal(await handshake(`/v1/rooms/${room}/phone`, [PROTOCOL, `auth.${join}`]), 101);
  for (const phone of phones) phone.socket.close();
  host.socket.close();
});

test("a desktop that leaves the relay takes its room with it", async () => {
  const { room, secret, join, host } = await claimed();
  const phone = connect(`/v1/rooms/${room}/phone`, [`auth.${join}`]);
  await phone.opened; await phone.next(); await host.next();
  await spoken(phone, host);
  host.socket.send(JSON.stringify({ t: "forget" }));
  assert.deepEqual(await phone.next(), { closed: 4004 });
  assert.deepEqual(await host.next(), { closed: 1000 });
  // Nothing of it is kept: the old token opens nothing, and the name can be claimed anew.
  assert.equal(await handshake(`/v1/rooms/${room}/phone`, [PROTOCOL, `auth.${join}`]), 403);
  assert.equal(await handshake(`/v1/rooms/${room}/host`, [PROTOCOL, `auth.${token()}`, `join.${hash(token())}`, ...claim]), 101);
});

test("a desktop changes its phones' token by naming a new one", async () => {
  const { room, secret, join, host } = await claimed();
  host.socket.close();
  const next = token();
  assert.equal(await handshake(`/v1/rooms/${room}/host`, [PROTOCOL, `auth.${secret}`, `join.${hash(next)}`]), 101);
  assert.equal(await handshake(`/v1/rooms/${room}/phone`, [PROTOCOL, `auth.${join}`]), 403);
  assert.equal(await handshake(`/v1/rooms/${room}/phone`, [PROTOCOL, `auth.${next}`]), 101);
});

// A stranger who learns the relay's address claims no room.
test("a new room is claimed only with the deployment key, a room already claimed without it", { skip: !deployment && "the local relay has no deployment key" }, async () => {
  const room = roomName(), secret = token();
  const path = `/v1/rooms/${room}/host`;
  assert.equal(await handshake(path, [PROTOCOL, `auth.${secret}`]), 403);
  assert.equal(await handshake(path, [PROTOCOL, `auth.${secret}`, `claim.${token()}`]), 403);
  assert.equal(await handshake(path, [PROTOCOL, `auth.${secret}`, `claim.${deployment}`]), 101);
  assert.equal(await handshake(path, [PROTOCOL, `auth.${secret}`]), 101);
});

/** A room claimed by a desktop that names its phones' keys, with what the room answered. */
async function keyed(keys, extra = []) {
  const room = roomName(), secret = token();
  const host = connect(`/v1/rooms/${room}/host`, [`auth.${secret}`, ...extra, ...claim]);
  await host.opened;
  host.socket.send(JSON.stringify({ t: "keys", keys: keys.map(([key, n]) => ({ h: hash(key), n })), legacy: false }));
  assert.deepEqual(await host.next(), { t: "keys", ok: true });
  return { room, secret, host };
}

// Each phone joins with a key of its own, a pairing code's key
// lasts as long as the code, and taking a key away closes what came with it.
test("phones join with the keys the desktop names, each within its places", async () => {
  const own = token(), pairing = token();
  const { room, host } = await keyed([[own, 1], [pairing, 2]]);
  const path = `/v1/rooms/${room}/phone`;
  const phone = connect(path, [`auth.${own}`]);
  await phone.opened;
  assert.deepEqual(await phone.next(), { t: "host", online: true });
  // The desktop hears which key it came with, as its hash.
  const opened = await host.next();
  assert.deepEqual(opened, { t: "open", c: opened.c, k: hash(own) });
  // One place for that key: a second phone with it is refused, a phone with another key is not.
  assert.equal(await handshake(path, [PROTOCOL, `auth.${own}`]), 429);
  assert.equal(await handshake(path, [PROTOCOL, `auth.${token()}`]), 403);
  const pairer = connect(path, [`auth.${pairing}`]);
  await pairer.opened; await pairer.next();
  const second = await host.next();
  assert.equal(second.k, hash(pairing));
  await spoken(phone, host);
  await spoken(pairer, host);
  // The pairing key withdrawn: its phone is closed, the desktop told, the key refused.
  host.socket.send(JSON.stringify({ t: "keys", keys: [{ h: hash(own), n: 1 }] }));
  assert.deepEqual(await pairer.next(), { closed: 4005 });
  assert.deepEqual(await host.next(), { t: "close", c: second.c });
  assert.deepEqual(await host.next(), { t: "keys", ok: true });
  assert.equal(await handshake(path, [PROTOCOL, `auth.${pairing}`]), 403);
  // The phone that kept its key is still there.
  host.socket.send(framed(opened.c, new Uint8Array([5])));
  assert.deepEqual(await phone.next(), new Uint8Array([5]));
  phone.socket.close(); host.socket.close();
});

test("a desktop gives up the first desktop's one token for its phones' own keys", async () => {
  const room = roomName(), secret = token(), join = token(), own = token();
  const host = connect(`/v1/rooms/${room}/host`, [`auth.${secret}`, `join.${hash(join)}`, ...claim]);
  await host.opened;
  const path = `/v1/rooms/${room}/phone`;
  const old = connect(path, [`auth.${join}`]);
  await old.opened; await old.next();
  const opened = await host.next();
  assert.equal(opened.k, hash(join));
  await spoken(old, host);
  // Named among the keys, the old token stays; with `legacy: false` and left out, it goes.
  host.socket.send(JSON.stringify({ t: "keys", keys: [{ h: hash(join), n: 2 }, { h: hash(own), n: 4 }], legacy: false }));
  assert.deepEqual(await host.next(), { t: "keys", ok: true });
  assert.equal(await handshake(path, [PROTOCOL, `auth.${join}`]), 101);
  host.socket.send(JSON.stringify({ t: "keys", keys: [{ h: hash(own), n: 4 }] }));
  assert.deepEqual(await old.next(), { closed: 4005 });
  for (;;) { const said = await host.next(); if (said.t === "keys") break; }
  assert.equal(await handshake(path, [PROTOCOL, `auth.${join}`]), 403);
  assert.equal(await handshake(path, [PROTOCOL, `auth.${own}`]), 101);
  host.socket.close();
});

test("refuses keys it cannot read", async () => {
  const { host } = await keyed([]);
  host.socket.send(JSON.stringify({ t: "keys", keys: [{ h: "short", n: 1 }] }));
  assert.deepEqual(await host.next(), { closed: 4002 });
  const again = await keyed([]);
  again.host.socket.send(JSON.stringify({ t: "keys", keys: [{ h: hash(token()), n: 9 }] }));
  assert.deepEqual(await again.host.next(), { closed: 4002 });
});
