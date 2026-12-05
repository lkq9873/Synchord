/**
 * Per-method ceiling for Desktop -> `agentd` requests.
 *
 * A port of `rpc_timeout.rs`, with the same numbers. They are not arbitrary:
 * the Git and search methods sit above `agentd`'s own 45s overall budget so the
 * service's answer wins over the host's impatience, and `session.open` is long
 * because launching an Agent may include a native handshake. A status read must
 * never wait that long.
 *
 * Reverse responses (`respondAgentdRequest`) are not covered here. They are
 * answers, not requests, and an approval the user has not reached yet is not a
 * timeout.
 */
export function callAgentdTimeoutMs(method: string): number {
  return callAgentdTimeoutSeconds(method) * 1000;
}

export function callAgentdTimeoutSeconds(method: string): number {
  switch (method) {
    case "session.create":
    case "session.open":
      return 50;
    case "agent.health":
    case "agent.extensions":
    // Reads Codex's features, saves them, and reads them again.
    case "session.experimentalFeatures.set":
    // Settings → Agent, with no conversation open: Codex's shared app-server,
    // started for the call where none runs (up to 12 seconds), then the call
    // (10); Muse Code's settings through a `muse serve` of their own.
    case "agent.experimentalFeatures.read":
    case "agent.experimentalFeatures.set":
    case "agent.memories.read":
    case "agent.memories.enable":
    case "agent.memories.update":
    case "agent.memories.reset":
    case "agent.museSettings.read":
    case "agent.museSettings.set":
    case "agent.museSettings.setKey":
    // An Agent page's commands: a short-lived Claude Code's in the project
    // (agentd waits 15 seconds for it), Grok Build's own (20).
    case "agent.commands":
      return 30;
    // A short-lived Claude Code read before and after the file is written.
    case "agent.claudeSettings.set":
    case "agent.memoryFiles.setAutoMemory":
    // Muse Code's own CLI, once for its configuration and once for a model.
    case "agent.museMaintenance.read":
      return 40;
    // A Grok Build of the page's own, started and asked (agentd: 20 seconds for the call).
    case "agent.privacy.set":
      return 45;
    // A commit or other change from the Changes panel, a push, the start
    // page switching a project folder's branch, a new worktree, a worktree
    // merged back: with the person's Git hooks switch on, the repository's
    // hooks run in them, and agentd gives a hook five minutes beside the
    // call's own 45 seconds.
    case "git.mutate":
    case "git.push":
    case "git.switchBranch":
    case "git.worktree.create":
    case "git.worktree.integrate":
      return 360;
    case "git.status":
    case "git.readDiff":
    case "git.history":
    case "git.worktree.list":
    case "git.worktree.planIntegration":
    case "git.mutateHunk":
    case "git.worktree.remove":
    case "workspace.searchFiles":
    case "workspace.suggestFiles":
    // Codex looks through Claude Code's setup, or imports it.
    case "session.import.detect":
    // The same with no conversation, through an app-server of its own.
    case "agent.import.detect":
    // Claude Code's command list read, then its own /import dry run.
    case "agent.claudeImport.preview":
    // Merges a member's worktree back file by file, through Git.
    case "team.merge":
    // Spends one of the account's resets: agentd gives Codex 45 seconds, and
    // its answer -- used or not -- must win over the host's impatience.
    case "agent.useAllowanceReset":
      return 50;
    case "turn.start":
    case "turn.steer":
    case "turn.cancel":
    case "turn.enqueue":
    case "turn.unqueue":
    case "turn.moveQueued":
    case "turn.editQueued":
    case "turn.steerQueued":
    case "turn.startNextQueued":
    case "session.close":
      return 15;
    // An import waits for Codex to say how it ended (agentd: 3 minutes).
    case "session.import.run":
    case "agent.import.run":
      return 240;
    // Claude Code's command list read, the dry run again, then its /import.
    case "agent.claudeImport.run":
      return 120;
    // Claude Code's own purge plan: agentd gives its dry run 45 seconds.
    case "agent.claudePurge.preview":
      return 50;
    // The plan read again, then `--yes` (agentd: 45 and 120 seconds). Never
    // resent: a host that gave up first would call a finished purge a failure.
    case "agent.claudePurge.run":
      return 180;
    // Carrying out a plan: Codex's own mode change acknowledged, a fresh
    // conversation made and prepared where asked, then the turn begun
    // (give it at least 180 seconds, never resend).
    case "session.plan.decide":
    // A saved side chat is opened by forking or restoring the Agent's own
    // record, and deleted from it with its native confirmation; deleting a
    // saved side through `session.delete` takes the same path. Never resent
    // (at least 180 seconds).
    case "session.side.open":
    case "session.side.reopen":
    case "session.side.delete":
    case "session.delete":
      return 200;
    // Muse Code goes back in a branch of its own, which agentd waits for and
    // then opens (45 seconds), or opens the session it was in again. Never
    // resent: a host that gave up first would call a finished rewind a failure.
    case "session.rewindConversation":
      return 300;
    // Starts the Agent's own history process and has it delete: agentd gives
    // the start 15 seconds and the deletion 15, and a host that gave up
    // first would call a finished deletion a failure.
    case "nativeHistory.delete":
      return 40;
    // Up to a hundred of one Agent's, one after another under one hold
    // (nativeHistory.deleteMany): the host waits for the whole selection
    // rather than call a deletion still under way a failure.
    case "nativeHistory.deleteMany":
      return 600;
    // Today's tokens for every Agent at once: its first reading after a start
    // builds the service's cache from each record (measured
    // up to 11 s for Claude Code's alone); later ones take a fraction.
    case "usage.today":
      return 60;
    case "terminal.open":
    case "agent.auth.start":
      return 15;
    case "agentd.initialize":
      return 10;
    default:
      return 20;
  }
}

export function callAgentdTimeoutMessage(method: string): string {
  return `${method} timed out after ${callAgentdTimeoutSeconds(method)}s. Synchord stopped waiting so the workbench can recover.`;
}
