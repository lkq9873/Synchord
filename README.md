# Synchord

[简体中文](README.zh-CN.md) · [日本語](README.ja.md)

Synchord is a desktop workbench for coding Agents. It puts Codex, Claude Code,
Antigravity, Grok Build (the terminal version), and Muse Code side by side in a
single window—keeping their conversations, approvals, files, terminals, and Git
in one place—and lets you hand one Agent's work off to another. More Agents can be added the same way; the
list is not fixed. Each Agent runs as its vendor's own program (a CLI, or
Antigravity's language server) using your own account; Synchord does not resell
or proxy any models.

This is a personal project, shared as-is with no promise of support. It is built
on and for Windows 11: on first launch, you choose whether Agents run directly
on Windows or inside WSL 2. The Linux desktop builds from the same source,
though it is rarely tested. The interface is available in English, Simplified
Chinese, and Japanese.

![A Claude Code conversation in Synchord beside a competition that Claude Code, Codex and Grok Build finished, ranked by Codex as the judge](images/competition.png)

## Download and setup

Download the Windows installer from the
[Releases page](https://github.com/lkq9873/Synchord/releases). Because it is
not code-signed, Windows SmartScreen will show a warning on first launch: click
**More info**, then **Run anyway**.

Install the Agents you want to use and sign in to each with your own
account—Synchord finds them automatically. No Android build is published;
`apps/mobile` builds from source with your own signing key
([Development](docs/DEVELOPMENT.md)).

New conversations start in each Agent's own full-access mode—no approval
prompts and no sandbox—unless you choose another permission mode under the
message box. The first time an Agent would start that way, Synchord asks you
to confirm.

## What it does

- **Persistent conversations with each Agent:** streaming replies, each Agent's
  own controls (model, effort, permission mode, plus commands and skills under
  one `/`), cancellation, and recovery after a restart. What each Agent offers
  depends on what its vendor's protocol carries.
- **Clear approval prompts:** see what every approval is for—the command and
  its folder, the files an edit would change with the change when it is known
  (the Agent's own diff, or Claude Code's edit worked out against the file as
  it stands), and any access granted beyond that single call.
- **Activity and tool visibility:** follow each Agent's commands and their
  output, file changes with diffs, MCP calls, plans, subagents, and tool
  images, as far as the Agent reports them.
- **Built-in workspace tools:** browse and preview workspace files, open
  terminals, review and commit local Git changes, and use managed worktrees.
- **Multi-Agent collaboration** (using the interface's own names):
  - **Team:** one conversation leads, hands parts of a task to members, and
    gathers their reports.
  - **Review:** another Agent checks the work, going for a few rounds if
    needed.
  - **Competition:** several Agents each write a version; checks and a judge
    rank them, and you adopt the best.
  - **Discussion:** Agents speak in turn while you choose who is next.
  - **Take turns:** your existing conversations pass the work along.
  - **Ask several:** send one message to several conversations.
  - **Comparison:** view conversations side by side.
- **Status, usage, and native history:** check each Agent's version, sign-in
  state, plan allowance (where the vendor reports it), and tokens used, and
  read or continue earlier conversations started outside Synchord.
- **On your phone:** an Android app (`apps/mobile`), built from source, lets
  you follow conversations and answer approvals and questions through a relay
  you deploy to your own Cloudflare account (`services/relay`).
- **Desktop companion:** a small character shows what the Agents are doing.
  Synchord-chan comes with the app, and other characters are downloaded when
  you choose one.

![Claude Code asking before it runs a command: the command, its folder and the choices](images/approval.png)

## How it is built

The Electron desktop app (React and TypeScript, `apps/desktop`) talks to
`agentd`, a Rust service (`crates/agentd`) that runs the Agent processes, keeps
the conversations, and owns every approval. On Windows, the desktop starts
`agentd.exe` when Agents run on Windows, and the Linux `agentd` inside WSL
when they run there; on Linux, it starts `agentd` directly. See
[Architecture](docs/ARCHITECTURE.md) for a map of the code and
[Development](docs/DEVELOPMENT.md) for build, test, and packaging commands.

None of the Agents is required to build or run the tests: the suite uses
fixtures and makes no model calls. Most of the code was written by the coding
Agents that Synchord runs.

## Companion characters

![The companion picker in Settings, with Synchord-chan and the five fan characters](images/companion.png)

Synchord-chan is Synchord's own character. Claude-chan, GPT-chan, Gemini-chan,
Grok-chan, and Muse-chan are unofficial fan characters inspired by the AI
products they are named after. They are not made, approved, or endorsed by
Anthropic, OpenAI, Google, SpaceXSI, or Meta. A rights holder who wants a
character removed can open an issue and it will be removed.

All six were made with AI image and video tools. Their pictures and clips are
not under the MIT license: they may be used only as part of Synchord, and not
commercially ([ASSETS.md](ASSETS.md)).

## Known issues

Synchord runs Anthropic's `claude` CLI in its official non-interactive mode
(`claude -p`), sending the same requests as the official client; Claude Code
itself labels them `sdk-cli`. In tests and public reports
([anthropics/claude-code#97074](https://github.com/anthropics/claude-code/issues/97074)),
Anthropic currently counts `sdk-cli` at roughly twice the rate toward the
five-hour allowance. In **Settings → Agents → Claude Code**, **Let Synchord
call Claude Code under its own name** (off by default) labels them `synchord`
instead, which matched terminal use in tests. The name is set through
`CLAUDE_CODE_ENTRYPOINT`, which Claude Code does not document, and Anthropic
has not said whether this counting is intentional or whether renaming is
allowed; if it is intentional, renaming could be seen as bypassing limits.
The choice is yours.

## Trademarks

Codex and OpenAI are trademarks of OpenAI. Claude and Claude Code are trademarks
of Anthropic. Antigravity, Gemini, and Google are trademarks of Google LLC. Grok
is a trademark of SpaceX Super Intelligence LLC. Muse and Meta are trademarks of
Meta Platforms, Inc. Synchord is an independent project, not affiliated with or
endorsed by any of them. Their names and marks appear only to say which Agent a
conversation uses; a trademark owner who wants a mark removed can open an issue
and it will be removed.

## Issues and pull requests

Issues are welcome. Because this is a personal project, a pull request may be
read without being merged.

## License

The code and documentation are under the [MIT license](LICENSE). The companion
characters' pictures and clips, and the Agents' names and marks, are not;
[ASSETS.md](ASSETS.md) explains what they may be used for.
