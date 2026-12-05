# Agent protocol fixtures

## Local Codex command output

`codex-command-output.py` is a Synchord-owned app-server simulator used by
`codex_command_output.rs`. It emits the Codex CLI 0.153.4 command/delta shapes
and waits for a local release marker or interrupt. It never reads credentials
or invokes a model. The tests check live delivery, final replacement, identity
filtering, cancellation, process exit and replay through the real adapter.

`codex-turn-diff.py` uses the same test harness to check cumulative turn diffs,
cross-thread/turn and late-event rejection, authoritative empty updates,
cancellation and replay after closing. Only its isolated scratch workspace is
written. The native Desktop can use this fixture through an isolated service
HOME/state directory to inspect the actual conversation and file-opening flow.

## Local Codex tool images

codex-tool-images.py uses the same stdio harness to emit MCP raster content and
dynamic-tool image data URLs. Its deterministic PNG exceeds the event journal's
1 MiB boundary; only references enter the transcript. Tests verify image limits,
foreign/late items, cancellation, replay across a service restart, session-scoped
reads without an Agent launch, and deletion. Invalid data, unsupported formats,
oversized images and remote URLs exercise explicit omissions. No credentials,
network resources, browser or model are used.

## Local Codex browser tools

`codex-browser-tools.py` emits native `item/tool/call` requests and records their
actual callback answers. `codex_browser_tools.rs` checks capability negotiation,
active thread/turn ownership, duplicate calls, denial, cancellation at prepare,
approval and execution, late replies, and tool-image journaling. The `workflow`
scenario opens the URL in `SYNCHORD_BROWSER_FIXTURE_URL` (loopback 1425 by default),
inspects it, finds the returned references for `Apply change` and `Note`, clicks,
types `hello browser`, then requests a screenshot. Other scenarios exercise
refusal and cancellation. Use an isolated HOME, SYNCHORD_STATE_DIR and workspace.

The fixture itself never accesses credentials, a network or a model. Its
browser operations execute only when a capable desktop handles the callbacks
and the user/test harness approves them. The packaged Windows E5c probe uses it
against a real local page; the Rust test supplies an explicit fixture PNG and
does not claim a successful browser capture. See STATUS for the current preview.

## Local Codex approval detail

`codex-approval-detail.py` uses the same stdio harness to send the two approval
reverse requests the app-server actually makes, with the fields Codex CLI
0.153.4's generated JSON schema documents: a file change that carries only an
`itemId`, `reason` and `grantRoot`, and a command carrying `cwd`,
`networkApprovalContext`, `additionalPermissions` and `kind`. It waits for each
decision before continuing, so `codex_approval_detail.rs` answers them in order.
The tests check that the dialog is given the files a patch would change, the
directory a command would run in, the host and paths a decision would grant,
the fallback when the item was never announced, terminal input shown as input,
and the same detail replayed from the journal. No credentials, network
resources, browser or model are used.

## Public Muse MSP conformance fixture

`muse-conversation.ndjson` is the unmodified artificial single-turn transcript
from Meta's [Muse Code SDK](https://github.com/meta-models/muse-code-sdk/blob/main/schema/msp/transcripts/text-run-single-turn/transcript.ndjson),
retrieved on 2026-09-09. It contains fixture identities and paths, not a user's
session log. The upstream MIT notice is retained in `MUSE-LICENSE.txt`.

The regression test exercises the official `agentMessage`, item-id-only delta,
and authoritative completed-item shapes. A successful fixture replay proves
text folding; it does not prove authentication, paid entitlement, or a real
model turn on the currently installed Muse Code build.

## Local Muse account check

`muse-account.py` stands in for `muse serve` in the account check
(`agent_health.rs`). The test writes its scenario into the script: the answer
to `account/read`, which it gives only after the experimental opt-in as Muse
Code 1.3.0 does, or a refusal for a Muse without the method, and what
`usage/read` returns. The answers follow what an isolated `muse serve` 1.3.0
gave on 2026-09-25 (`loggedOut`, `envKey` labelled `META_API_KEY`, `apiKey`
labelled `stored key`); the account label of a sign-in is a made-up address.
It records its pid so the test can check that no host is left running. No
credentials, network resources or model are used.

## Cross-Agent review stand-ins

`review-codex.py` (app-server) and `review-claude.py` (stream JSON) stand in
for Codex and Claude Code in `review_workflow.rs`. A prompt's `EDIT` and
`DELETE` lines change files in the conversation's folder, and `RUN <command>
=> <code> :: <output>` reports a command as each Agent does: Codex with its
exit code, Claude Code with `Exit code N` only for a failure. A review
request is answered with findings naming its round and the Git tree it was
sent; anything else with `Implemented: <first line>`; `HOLD` keeps a turn
running until it is interrupted. The Codex stand-in keeps each thread's
folder across `thread/resume`, as Codex does, and neither writes outside
the test's own folder. No credentials, network or model are used.

`review-agents.py` does the same as Grok Build (`grok`, ACP), Muse Code
(`muse`, MSP) and Antigravity (`agy`, stream JSON), by the name it is
installed under. Grok reports a command's exit code, Muse Code and
Antigravity only whether it failed. Its Grok names each prompt in
`_x.ai/queue/changed` and reports it finished (`turn_completed`) before
answering, as Grok 1.0.40 does and the ACP adapter waits for. Its Grok and
Muse Code keep each session's folder across `session/load` and
`session/resume`; its Antigravity holds a `HOLD` turn until Synchord ends the
process, and starts again under the conversation `--conversation` names.
