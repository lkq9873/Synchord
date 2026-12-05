# Synchord's phone relay

A Cloudflare Worker with one Durable Object class, deployed to your own
Cloudflare account, so that a phone reaches the desktop without a VPN or an
open port. The desktop dials out
and holds a socket to its *room*; a phone dials the same room; the room
passes each side's messages to the other.

Both ends exist: the desktop's tunnel
(`apps/desktop/electron/host/relay/tunnel.ts`, run by the phone gateway for the
room Settings → Phone sets up) and the Android app's link
(`packages/phone-client/relay/link.ts`). They seal what they say to each other
(`packages/phone-client/relay/sealing.ts`), so the relay forwards ciphertext.
The relay is not deployed until you sign in to Cloudflare once.

## What the relay knows

- A room's name (22 to 64 URL-safe characters the desktop chose at random).
- Hashes: of the secret by which the first desktop claimed the room, and of
  the keys its phones join with -- each paired phone's own, a pairing code's
  while the code lasts, and, from a desktop before keys or until a phone has
  fetched its own, the room's one token. All arrive in the WebSocket's
  subprotocols or the desktop's messages, which no address carries, and none
  is kept in the clear.
- The first five bytes of a binary message from the desktop: its kind and
  the phone it is for. The rest, and everything a phone sends, is passed on
  unread; the two ends seal it with a key the relay never has.

It keeps no message. A phone's message while the desktop is away is dropped
and the phone is told the desktop is offline.

## The protocol (v1)

`GET /v1/rooms/<room>/host` and `GET /v1/rooms/<room>/phone`, as WebSocket
upgrades offering the subprotocol `synchord-relay.v1` and, beside it:

| Side | Offers | Meaning |
| --- | --- | --- |
| Desktop | `auth.<secret>`; `claim.<key>` to claim a new room where the relay has a deployment key; `join.<hash>` for the room's one token, from a desktop before keys or while that token is still honoured | The room is the first desktop's that claims it; `<hash>` is the URL-safe base64 SHA-256 of the token. |
| Phone | `auth.<key>` | Refused (403) unless its hash is a key the desktop named or the room's one token; an unclaimed room refuses alike. |

Then:

- A phone sends only binary messages. The desktop receives each as
  `[1][connection, 4 bytes big-endian][the message]`, and sends back in the
  same form; the phone receives the message alone.
- The room tells the desktop `{"t":"open","c":N,"k":"<hash>"}` (which key
  the phone came with, so the desktop answers it with that key's channel) and
  `{"t":"close","c":N}` as phones come and go, and a phone
  `{"t":"host","online":true|false}`.
- The desktop names its phones' keys, in full each time:
  `{"t":"keys","keys":[{"h":"<hash>","n":places}],"legacy":false}` (at most 24
  keys, 1 to 8 places each; `legacy: false` gives up the room's one token).
  The room answers `{"t":"keys","ok":true}` and closes the phones whose key is
  no longer named (4005). A relay that does not answer is one from before
  keys: the desktop then keeps to the one token.
- The desktop may say `{"t":"close","c":N}` to drop a phone, and
  `{"t":"forget"}` to give the room up: its phones are closed and nothing of
  the room is kept.
- Either side may send the text `ping`; the answer is `pong`, given without
  waking the room.
- A newer socket of the same desktop takes the room; the older is closed
  with 4001. Other closes: 4002 a phone spoke to the room (or the desktop
  said what the room cannot read), 4003 dropped by the desktop, 4004 the room
  was given up, 4005 the phone's key was withdrawn, 1009 a message over 1 MiB.
- At most sixteen phones in a room, and as many under one key as its places
  (eight under the room's one token); one more is refused (429).
- With a deployment key set (`CLAIM_SECRET`), a new room is claimed only by a
  desktop that offers it; a room already claimed is its desktop's without it.

## Checking

From this folder, with its dependencies installed (`npm ci`):

```sh
npm run typecheck
npx wrangler dev --port 8799 --ip 127.0.0.1                      # in one terminal
RELAY_URL=http://127.0.0.1:8799 node --test --test-force-exit test/relay.test.mjs
```

The tests drive the local `wrangler dev` with Node's own test runner and
WebSocket. No Cloudflare account is used and nothing is deployed
([Development](../../docs/DEVELOPMENT.md#phone-relay) has the commands).

Measured with wrangler 4.150.0 (2026-10-14): a socket that has sent nothing
and is closed by the room stays half-closed on its client, which gets the
close frame but not the end of the connection. Phones speak first, so the
tests let them; whether the deployed relay behaves so is not measured, and a
client should not wait on a close it did not ask for.

## Deploying

Once, sign in to your own Cloudflare account, in your own browser:

```sh
npx wrangler login
```

Then `npm run deploy` here, and give it a deployment key, so that nobody else
who learns the address claims a room on your account:

```sh
node -e "console.log(require('crypto').randomBytes(32).toString('base64url'))"
npx wrangler secret put CLAIM_SECRET     # paste what the line above printed
```

The address is `https://synchord-relay.<the account's subdomain>.workers.dev`;
it goes into Settings → Phone → Relay, with the deployment key beside it
(needed again only to set up a new room there). A relay deployed before keys
of their own (2026-11-15) is deployed again from this version: until then the
desktop's phones share the room's one key. Durable Objects here are SQLite-backed, the kind the
Workers free plan includes. wrangler keeps the sign-in in its own settings
folder (on Windows `%APPDATA%\xdg.config\.wrangler\`), which no check reads.
