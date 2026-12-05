# Working on Synchord

For people and coding Agents changing this repository. [README](README.md)
says what Synchord is, [Architecture](docs/ARCHITECTURE.md) where the code is,
and [Development](docs/DEVELOPMENT.md) how to build and test it.

## Ground rules

- Read the implementation before saying what Synchord does, and a vendor's
  current documentation or a measurement of the installed CLI before saying
  what an Agent can or cannot do. A missing vendor method is not proof that a
  feature is impossible: native protocols, hooks, MCP, files and Synchord's own
  behaviour are all ways in.
- Keep `agentd` platform-neutral. Windows and WSL process hosting and path
  conversion belong to the desktop host (`apps/desktop/electron`); paths sent to
  `agentd` are in the Agents' namespace.
- Keep each vendor's protocol types inside its adapter. The wire and domain
  types are Synchord's own (`crates/synchord-protocol`); they change by
  addition, with `apps/desktop/src/generated` regenerated and committed.
- Keep a session's identity, its transport, the owner of each approval and its
  recovery explicit. A new conversation or another account is never a silent
  substitute for an existing one; a change to a persistent identity comes with
  its migration.
- Report accounts, plans, usage, errors and capabilities from evidence. A
  measurement that is unavailable is not zero usage.
- Never commit credentials, auth state, `.env` files, logs or build output.
  Real CLIs that write configuration are tried in an isolated `HOME`.

## Changes

- Test behaviour and regressions, not implementation details, and run the
  checks the change could break: `cargo fmt`, clippy and the tests of the area
  for Rust; the frontend tests and both type checks when `apps/desktop`
  changes; the app's checks when `apps/mobile` or `packages/phone-client` does.
  Look at the running desktop for an interface change.
- Keep a feature in its own modules and edits to the shared hubs
  (`crates/agentd/src/main.rs`, `api.rs`, `session.rs`, `apps/desktop/src/App.tsx`)
  small. Interface text lives in each feature's text module or `i18n.ts`, in
  English, Simplified Chinese and Japanese.
- Use the products' names in prose and in the interface: today Codex, Claude
  Code, Antigravity, Grok Build and Muse Code, and any Agent added later by its
  own product name. Keep stable internal ids. Nothing should assume the list
  stays at five.
