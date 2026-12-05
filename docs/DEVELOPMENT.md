# Development

Build, test and package Synchord from source. [Architecture](ARCHITECTURE.md)
says where the code is.

## Requirements

- Rust 1.88 or newer.
- Node 20.19+ or 22.12+ (the checked-in Vite release's range) and npm.
- On Windows: Node and Rust with the MSVC toolchain for the desktop and
  `agentd.exe`, on a native Windows path. For Agents that run inside WSL, also
  WSL 2 with an Ubuntu distribution, to build the Linux `agentd`: clone into the
  WSL file system (`/home/you/...`) and use Linux Git there; Windows Git may
  refuse its ownership.
- For the Linux desktop: `fonts-noto-cjk` for CJK text; on an Ubuntu without a
  desktop, Electron also needs `libnss3`, `libnspr4` and `libasound2t64`.

No Agent account is needed to build or to run the tests: they use fixtures and
loopback stand-ins and make no model calls.

## The service

From the repository root:

```sh
cargo build -p agentd --release
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
```

The wire types the desktop uses are generated from the Rust ones. After
changing a type in `crates/synchord-protocol` (or another wire/domain type),
regenerate them and commit `apps/desktop/src/generated` with the change:

```sh
cargo run -p synchord-protocol --example generate_types
```

Wire types change by addition, so an older desktop keeps reading a newer
service's replies.

## The desktop

From `apps/desktop`:

```sh
npm ci
node node_modules/electron/install.js   # npm ci does not fetch Electron's runtime
npm test                                # every frontend test
npx tsc --noEmit                        # the renderer's types
npm run typecheck:electron              # the Electron host's types
```

To run it against a service you built, put that `agentd` where the desktop
looks for its bundled service, then start it:

```sh
cp ../../target/release/agentd electron/resources/agentd-linux
npm run electron
```

On Windows, build `agentd` in WSL and copy it to the same place in the checkout
the Windows build uses; the desktop converts the path with `wslpath` and starts
it inside the selected distribution (Settings > Environment). For Agents that run
on Windows itself, build `agentd` with Windows Cargo and put it at
`electron/resources/agentd.exe`. A desktop started
with `SYNCHORD_USER_DATA_DIR` and `SYNCHORD_PREVIEW_ID` set keeps its own
profile and state, apart from an installed copy.

## Packaging

With the release `agentd` at `apps/desktop/electron/resources/agentd-linux`, and
for a Windows installer `agentd.exe` beside it:

```sh
npm run package:electron:installer          # Windows: release/Synchord-Setup-<version>.exe
npm run verify:package -- release/win-unpacked
```

The installer is a per-user NSIS one and carries both services: `agentd.exe` for
Agents that run on Windows, the Linux one for Agents that run in WSL. On Linux
the same command builds a `.deb`
(`release/synchord-desktop_<version>_amd64.deb`; verify `release/linux-unpacked`).
The build writes `resources/synchord-manifest.json`, and `verify:package` checks
an unpacked application against it.

## Companion sets

Synchord-chan's clips are in the repository. Each other character's set is a
release of this repository, `companions-<id>-<revision>`, downloaded when she is
chosen. `apps/desktop/src/companionPacks.json` names every file with its size
and SHA-256, and the desktop keeps a file only when both match. The
characters' pictures and clips were made with AI image and video tools and are
not under the MIT license: [ASSETS.md](../ASSETS.md) says what they may be used
for.

## Android app

`apps/mobile` is an Expo (React Native) app; [its README](../apps/mobile/README.md)
describes it. From `apps/mobile`, with its dependencies installed (`npm ci`)
and the desktop's too (its tests use the desktop's Vitest):

```sh
npm run test:plugins                     # the Expo config plugins
npm run typecheck
node ../desktop/node_modules/vitest/vitest.mjs run --config testing/vitest.config.mts
npx expo export --platform android       # the Hermes bundle
```

A release APK is `npm run prebuild:android`, then Gradle `:app:assembleRelease`
in `android/`, then `apksigner` with your own key. Keep that key and its
password out of Git and backed up: every later update must be signed with the
same key, and an APK signed with React Native's public debug key must never be
shipped.

### Notifications

The app can show approval, question and completion reminders through your own
Firebase project; without one it builds and works, and says notifications are
off. Only generic words and an opaque id go through Google; tapping a reminder
asks the desktop what it points to.

1. In the [Firebase console](https://console.firebase.google.com/), create a
   project (the free Spark plan is enough; Analytics can stay off).
2. Add an Android app with the package name `app.synchord.mobile` and download
   its `google-services.json`, outside the repository. Build the APK with
   `SYNCHORD_ANDROID_GOOGLE_SERVICES_FILE` naming that file.
3. In the same project's Cloud Messaging settings, check that the Firebase Cloud
   Messaging API (V1) is enabled.
4. Under Service accounts, generate a private key and import that file in the
   desktop's Settings > Phone > Android notifications. It stays on the desktop,
   encrypted by the operating system, and never goes into an APK.
5. On the phone, in the app's Settings > Notifications, check that both project
   ids match and turn notifications on.

## Phone access

The desktop's phone gateway listens on loopback; phones reach it through the
relay below, and pair with a QR code or a typed code from Settings > Phone. An
address on Tailscale Serve set up by an earlier version keeps working, but
Settings no longer sets one up.

## Phone relay

`services/relay` is a Cloudflare Worker that passes sealed messages between a
desktop and its phones; [its README](../services/relay/README.md) has the
protocol. Deploy it to your own Cloudflare account (`npx wrangler login`, then
`npm run deploy` in `services/relay`) and enter its address in Settings > Phone
> Relay. To check it locally:

```sh
npm ci
npm run typecheck
npx wrangler dev --port 8799 --ip 127.0.0.1                      # in one terminal
RELAY_URL=http://127.0.0.1:8799 node --test --test-force-exit test/relay.test.mjs
```
