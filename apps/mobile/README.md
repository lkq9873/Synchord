# Synchord Android app

React Native / Expo (SDK 57, RN 0.86), Android only, installed as an APK you
build and sign yourself. The app talks to the desktop's phone gateway through
the relay you deploy (`services/relay`; a Tailscale address paired before keeps
working), with the client code it shares with the desktop's earlier phone web
page (`packages/phone-client`).

What it does: QR or manual pairing; the conversation list with filters and
search; conversations with Markdown replies, tool calls (their commands,
outputs, diffs and pictures on a tap), plans, thinking and follow-ups sent
during a turn; sending text and photos, steering and stopping; model and effort
changes; new conversations; approvals and questions; subagents (message, stop,
read output) and workflows; receiving shares from other apps; notifications
through your own Firebase project; Chinese, English and Japanese, light and
dark following the phone.

## Layout

| Path | What |
| --- | --- |
| `App.tsx` | Pairing, connecting, revoked pairing, then the workbench. Language (remembered) and theme (the phone's). |
| `src/ui/` | Screens. `theme.ts` (direction A, graphite: the desktop's greys), `strings.ts` (zh/en/ja; shared desktop words come from `useText()`), `kit.tsx` (buttons, rows, sheets…), `icons.tsx` (Lucide line icons, Agent marks from `apps/desktop/src/agentGlyphs.ts`), `markdown.tsx`. |
| `src/client/` | Everything that is not drawing: the connection hook, encrypted stores, share intake, photo picking and recovery, notifications. |
| `plugins/` | Expo config plugins: pinned networking (no redirects), backup exclusions, notifications control, the share bridge, launch colours, the launch screen (the Synchord mark on the app's own background). |
| `testing/` | Headless checks: the real screens against fixture clients (`nativeFixture.tsx` stands in for React Native). They test behaviour, not pixels. |

## What it promises, and what it does not

- **Requests are not sent twice and not lost silently.** Every action carries an
  id the desktop deduplicates for 24 hours. A lost reply locks the form and
  offers "retry the original request" or "checked, make a new decision"; nothing
  is replayed automatically.
- **Drafts and unconfirmed actions survive a restart**, in an AES-GCM journal
  (key in the Android Keystore through SecureStore), bound to the desktop and
  pairing they were made for. Storage trouble blocks sending until it is retried
  or cleared.
- **Shares** are kept encrypted (at most three) until a conversation is chosen;
  links stay text, nothing is fetched or sent automatically. A share killed
  before it was saved can be lost: Expo keeps only the latest intent in memory.
- **A photo picked while Android restarted the app** can be restored to its
  conversation from a checkpoint saved before the picker opened (24 hours).
- **Notifications** carry generic words only; tapping one asks the desktop what
  it points to and opens it only if it is still current. Setup:
  [personal Firebase setup](../../docs/DEVELOPMENT.md#notifications).
- **Revocation** shows a screen; drafts are erased only when "pair again" is
  pressed.

The tests run the real screens against fixture clients; the app is also used
on a real Android phone. What a phone does on process death or with an
unusual keyboard is tried less than the rest.

## Checks and builds

From this folder, with its dependencies installed (`npm ci`) and the desktop's
too (the screen tests use `apps/desktop`'s Vitest):

```sh
npm run test:plugins        # the Expo config plugins
npm run typecheck
node ../desktop/node_modules/vitest/vitest.mjs run --config testing/vitest.config.mts
npx expo export --platform android   # the Hermes bundle
```

A release APK is `npm run prebuild:android`, then Gradle `:app:assembleRelease`
in `android/`, then `apksigner` with a private key kept outside Git. Every
later update must be signed with the same key; never ship one signed with
React Native's public debug key, and never commit the key or its password.

**Notifications in a build.** `SYNCHORD_ANDROID_GOOGLE_SERVICES_FILE` may name
the Android `google-services.json` of a Firebase project (never the desktop's
service-account key); unset, the app builds without Firebase and says so in
Settings. The service-account key is imported only in the desktop's
Settings → Phone.

[Development](../../docs/DEVELOPMENT.md#android-app) has the same steps.
