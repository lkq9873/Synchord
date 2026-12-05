# Phone client core

Browser-independent HTTP, command retry identity and WebSocket/reconnection
logic used by the existing phone page and the React Native app.
Native authority/pairing validation is also dependency-free and fixture-tested. Platform code
supplies storage, UUID generation, the pinned endpoint and socket construction.
Browser defaults remain compatible with the shipped PWA.

Wire types currently come from the desktop-owned `phoneContract.ts` and generated
Rust domain types through type-only imports. This module owns no Agent process,
account credentials, UI, notification sender or platform dependency. History
projection remains shared through the desktop's nonvisual session modules.

`Gateway.registerNativePush`, `unregisterNativePush` and `nativePushEvent` share
the authenticated Android enrollment/event-lookup contract. They use the existing
pinned transport and pairing token; no Firebase sender credential crosses this
boundary. Enrollment/removal acknowledgements are validated at runtime. An event
UUID is a hint, matched to the original opaque enrollment receipt and resolved
on its paired desktop before fresh state is read. Lookup never answers a request
or issues an operation. `notification.ts` validates generic Google hints, exact
HTTP event identity/expiry and current catalog/pending targets without a platform
dependency. Protected desktop setup and the native SDK consent/open UI are
implemented and fixture-tested, included in desktop 1.15.0/native 0.9.0;
Firebase configuration and actual delivery remain pending.

## Native connection ownership

`connection.ts` manages one paired desktop's state, history transport and action
observations. `subscribe`/`snapshot` form a stable external store; the native hook
owns foreground changes and injects Expo UUIDs. Each socket confirms the stored
server/device identity and protocol before publishing fresh state or enabling
operations. Cached state may be displayed while disconnected but never admits
an action. Old bootstrap/RPC results cannot revoke or replace a resumed owner.
Transient bootstrap failures back off; identity/protocol mismatches require an
explicit reconnect of the same pairing. Revocation stops further retries.

The read transport exposes cached Agent discovery and inspect/events/watch/unwatch,
with generation-bound recorded results as described below.
Subscribe to connection changes and session events when constructing a `SessionFeed`.
Its generation changes on physical reconnect and Agent-service replacement
inside the same socket, so history catches up and the conversation is watched
again. Background pause closes the socket, clears retries and invalidates
read scopes. Pausing/resuming supports React development effect replay; disposal
permanently stops a standalone owner. No operation retries happen automatically.

## Operation intents

`operations.ts` provides typed start/steer/cancel, approval/input response,
task message/stop and workflow stop commands. The native factory injects Expo's UUID generator.
The native screens bind these commands through the selected layout B and
`forms.ts`; the existing PWA continues to use its shipped command flow.

Supply foreground/socket state and fresh bootstrap/live-state observations,
each stamped with the socket generation when received. After reconnecting,
refresh and verify the paired desktop's bootstrap before enabling operations.
Commands bind the desktop boot, Agent service connection, exact session/turn,
broker request or observed task; the gateway still performs final admission.

Keep **one command object per submitted intent**. Repeated `run()` calls while
in flight share the promise. An explicit retry after a transport failure uses
the same id and immutable payload, even if an accepted effect removed the
request or changed the turn. Do not create a replacement command for that retry.
No automatic retry is scheduled. A fresh service/desktop identity blocks the
old command, with an uncertain submission becoming terminally unknown;
background/disconnected/stale observations send nothing.

`completed` means a documented acknowledgement arrived. Check `accepted` or
`cancelled` before clearing a draft or claiming an effect; false stays false.
`unknown` is terminal: inspect history/state instead of sending under a new id.
Likewise, confirmed refusals are not replayed. A corrected, rejected form is a
new explicit intent. Uncertain retries expire at the contract's ledger retention;
a retry timestamp earlier than its first dispatch is refused. This layer owns no
storage. `checkpoint()` exposes an immutable command's
original method/id/encoded payload, desktop boot/service and first-attempt time.
`restoreCommand()` validates the ten supported submitted operation methods through
`commandRecovery.ts` and preserves that identity without dispatch or allocating a
new id. `restoreComposer()` remains a compatibility entry point restricted to
start/steer. Arbitrary methods, extra auth/transport fields, invalid typed answers
and changed encoding are refused. The desktop retains final request/capability
validation; recovered retries can retrieve a ledger receipt after the target or
choice disappears, using the original boot/service/id/body.
An expired/rolled-back/unknown checkpoint restores terminally unknown.

`PhoneForms` accepts optional platform persistence for selected form keys.
It gates edits/sends until recovery, awaits `beforeDispatch` before the RPC and
settles the persisted outcome before releasing the UI's pending state. Command
admission/retention checks run again after an asynchronous save. Native composer,
decision, task/workflow, cancel and creation/settings forms use the same encrypted
journal, with separate typed record schemas and a version-1 upgrade. Callers with
no persistence hook retain the existing in-memory behavior. Picker handoff
uses a temporary persisted destination lease so unrelated form saves cannot
replace it before checkpoint erasure. Platform code owns encryption, disk bounds,
backup exclusion and explicit erasure; these hooks never schedule automatic replay.

`prepareStart(sessionId, prompt, attachments)` optionally accepts portable images,
including a photo-only prompt. `images.ts` validates the shipped gateway's MIME,
base64, UTF-8 name and count/byte limits without Buffer or a browser decoder,
and copies each attachment before the command snapshots its payload. Platform
code owns selection/normalization. Steering remains text-only. The native UI
waits for freshly inspected image support; the desktop gateway rechecks support
at admission. A retry retains the original picture bytes and request id.

`prepareWorkflowStop(runId, workflowRevision)` binds the revision shown with the
control. It requires the workflows feature, an observed desktop workbench and a
stoppable running/ready workflow, rechecked just before first dispatch. The desktop
renderer still owns stopping its steps and acknowledging the result. Only
`accepted: true` confirms that handshake; renderer loss, rejection or a missing
acknowledgement remains unknown. A lost network reply can be retried under the
same id after the workflow disappears, retrieving the original ledger result.

## Recorded tool and task results

Create a `client.results(sessionId)` handle on a verified foreground connection.
It reads persisted tool images, paginated tool output and retained task output
without resuming the Agent, requiring a live task or accepting a filesystem path
parameter. The handle binds that session and connection generation. Background
pause, physical reconnect or service replacement invalidates both late replies
and subsequent reads; make a fresh handle for the new connection.

`toolOutput(toolCallId, offset)` uses the returned `nextOffset` byte cursor,
never the rendered string's length. Nonadvancing unfinished pages are errors;
the client does not automatically read unlimited pages. `toolImage(imageId)`
checks image identity, supported raster MIME, base64 and its byte count, without
a browser decoder dependency. `task(taskId)` preserves absent output and its
omitted-byte count rather than inventing empty/complete results. Read failures
remain errors; this layer persists no result content. Native display controls
are bound, while physical image rendering remains unverified.

## Creation and model/effort settings

`connection.conversations` reads the cached Agent catalog and conversation
settings, then prepares typed `session.create` and `session.configure` intents
through the same `PhoneCommandFactory`. Metadata belongs to the current
connection generation; resume/service replacement clears it, late replies cannot
replace it, and concurrent same-generation reads share work. Returned metadata
is copied so an editable form cannot alter admission. The gateway owns final
validation and uses its saved Agent discovery, without a fresh CLI probe.

Read `loadAgents()` before preparing creation. Choose an existing desktop project
and an available Agent; empty model/effort/mode selections are omitted so the
Agent chooses its defaults. Known catalogs validate explicit choices and legacy
aliases; Muse and an unreported model catalog retain the gateway's existing
freeform-model rule. Efforts are validated per model. A mode that skips approvals
requires explicit acknowledgement. Creating returns the session id and does not
send a first message; wait for the original session's ready catalog state before
preparing a separate start intent. Retry the original creation command after an
uncertain network result rather than creating another one.

Use the conversation feed's watch before `loadSettings(sessionId)`; the managed
connection forwards verified config events. Settings newer than a snapshot win,
and old replay cannot replace them. Only live model/effort choices change while
idle; a dormant session retains its original identity. A removed choice, running
turn, recovery requirement or setting that needs a new session is refused before
dispatch. Configuration acknowledgement must match the submitted setting/value;
malformed acknowledgement is terminally unknown. `conversationChoices.ts` shares
model/effort menus and config projection with the existing PWA, preserving vendor
order/notices and saved aliases. Native creation/settings controls use these
choices through the selected bottom navigation.
