# Headless checks

Run them from `apps/mobile` with the desktop's Vitest binary and this folder's
config (the app's README has the command):
`node ../desktop/node_modules/vitest/vitest.mjs run --config testing/vitest.config.mts`.

`nativeFixture.tsx` stands in for React Native (views become DOM elements,
`Pressable` a button, `Switch` a switch-role button) and `svgFixture.tsx` for
react-native-svg. `hermes.ts` takes away the Intl parts Hermes does not ship
(RelativeTimeFormat, PluralRules and the like) before every test, so a screen
that reaches for one fails here; on the phone it closed the app (2026-11-14).
The screen tests render the real components against fixture
clients and press controls by their accessibility labels, so a label change is a
test change. They check behaviour: what is sent, with which id, what is saved
and when, what stays locked. They say nothing about Android layout, the keyboard,
touch, the Keystore, real intents or process death; pictures of the screens are
taken apart from them (react-native-web in a headless browser), and a phone
remains the only acceptance.

| File | Covers |
| --- | --- |
| `foreground.test.tsx` | The workbench: sending, steering, stopping, approvals, questions, tasks (folded, cleared), workflows, settings, new conversations, drafts after restart, shares and photo recovery in the UI. |
| `recordedMedia.test.tsx` | Tool pictures, sent pictures and paged tool output: read only on a press, scoped to their conversation and connection. |
| `pairingScan.test.tsx` | QR pairing: permissions, confirmation before any request, duplicate frames, background and resume. |
| `markdown.test.tsx` | The Markdown reader. |
| `composerJournal`, `controlRecovery`, `pickerRecovery`, `pickerStore`, `shares`, `shareIntake`, `shareRecovery` | The encrypted stores and their ownership, expiry and recovery rules (fixture storage; `pickerStore`/`shares` also use Expo's real WebCrypto). |
| `notifications`, `expoNotifications` | Consent, registration, the app language, opening a tapped notification. |
| `photos.test.tsx` | Photo normalisation limits with the SDKs mocked. |
| `taskShelf.test.tsx` | The Tasks page's record on this phone: what was cleared and which failures it showed, read once, saved on each change. |
