import { useEffect, useId, useState, type ReactNode } from "react";

import { Icon } from "./Icon";
import { modelSelectLabel } from "./agentTransports";
import type { AgentKind } from "./generated/AgentKind";
import type { SessionTeam } from "./generated/SessionTeam";
import type { TeamHead } from "./generated/TeamHead";
import type { TeamHeadDetail } from "./generated/TeamHeadDetail";
import type { TeamSettings } from "./generated/TeamSettings";
import { useCollaborationText } from "./collaborationText";
import { choiceText } from "./choiceText";
import type { Locale } from "./i18n";
import { useLocale, useUiText } from "./locale";
import { serviceMessage } from "./serviceText";
import { StateMark } from "./stateMarks";
import { DEFAULT_TEAM, HEAD_BUDGETS, HEAD_MARK, MAX_MEMBERS, activeHeads, addMember, currentRound, headElapsed, memberNames, mergeSentences, parseHeadReports, removeMember, teamSettingsProblem, updateMember } from "./teamPresentation";

/** An Agent that may take work, with the models its heads can start on. */
export type AgentChoice = {
  id: AgentKind;
  name: string;
  models?: readonly { id: string; name: string; description?: string; aliases?: string[] }[];
  /** The efforts a model accepts; empty where the model names its own. */
  efforts?: (model: string) => readonly string[];
  /** The modes a new conversation starts in, the Agent's default first. */
  permissionModes?: readonly { value: string; name: string; description?: string }[];
};

/** A permission mode as its Agent names it, or as it is when unknown. */
export function permissionModeName(agents: readonly AgentChoice[], agent: AgentKind, mode: string | undefined): string | undefined {
  if (!mode) return undefined;
  return agents.find((candidate) => candidate.id === agent)?.permissionModes?.find((choice) => choice.value === mode)?.name ?? mode;
}
/** An Agent's avatar as the user set it up, at a size. */
export type RenderAvatar = (agent: AgentKind, size: number) => ReactNode;

/**
 * Whether a conversation leads, and its members: one row each, with
 * its own Agent, model and effort, so two members of one Agent can differ.
 * All of them may work at once. Laid out as the Collaborate menu's other
 * setups are (the team in the same style).
 */
export function TeamSettingsEditor({ settings, agents, disabled, onChange, renderAvatar }: {
  settings: TeamSettings;
  agents: readonly AgentChoice[];
  disabled: boolean;
  onChange: (settings: TeamSettings) => void;
  renderAvatar?: RenderAvatar;
}) {
  const text = useUiText().team;
  const locale = useLocale();
  const said = (words: string | null | undefined) => words == null ? undefined : choiceText(locale, words);
  const words = useCollaborationText();
  const membersLabel = useId();
  const budgets = [...new Set([...HEAD_BUDGETS, settings.minutesPerHead])].sort((a, b) => a - b);
  const names = memberNames(settings.members);
  // A new member starts on the Agent of the last one, so a second of the
  // same Agent is one click.
  const nextAgent = settings.members.at(-1)?.agent ?? agents[0]?.id;
  return <fieldset className="collab-team-settings" disabled={disabled}>
    <label className={`collab-option collab-switch${settings.enabled ? " is-selected" : ""}`}>
      <span><strong>{text.lead}</strong><small>{text.leadHint}</small></span>
      <input checked={settings.enabled} className="team-switch" onChange={(event) => onChange({ ...settings, enabled: event.target.checked })} role="switch" type="checkbox" />
    </label>
    {settings.enabled && <>
      <div className="collab-field">
        <span className="collab-label" id={membersLabel}>{text.members}<em>{words.teamUpTo(MAX_MEMBERS)}</em></span>
        {settings.members.length > 0 && <ul aria-labelledby={membersLabel} className="collab-member-rows">{settings.members.map((member, index) => {
          const agent = agents.find((candidate) => candidate.id === member.agent);
          const name = names[index];
          const model = member.model ?? "";
          const models = agent?.models?.map((candidate) => candidate.aliases?.includes(model) ? { ...candidate, id: model } : candidate);
          const efforts = agent?.efforts?.(model) ?? [];
          const effort = member.reasoningEffort ?? "";
          const modes = agent?.permissionModes ?? [];
          const mode = member.permissionMode ?? "";
          return <li className="collab-team-member" key={`${index}-${name}`} title={name}>
            <span className="collab-agent-fields">
              <span className="collab-agent-select">{renderAvatar?.(member.agent, 16)}
                <select aria-label={text.memberAgent(name)} onChange={(event) => onChange(updateMember(settings, index, { agent: event.target.value as AgentKind }))} value={member.agent}>
                  {!agent && <option value={member.agent}>{member.agent}</option>}
                  {agents.map((candidate) => <option key={candidate.id} value={candidate.id}>{candidate.name}</option>)}
                </select>
              </span>
              {(models?.length || model) ? <select aria-label={text.memberModel(name)} title={said(models?.find((candidate) => candidate.id === model)?.description)} onChange={(event) => onChange(updateMember(settings, index, { model: event.target.value }))} value={model}>
                <option value="">{text.defaultChoice}</option>
                {model && !models?.some((candidate) => candidate.id === model) && <option value={model}>{model}</option>}
                {models?.map((candidate) => <option key={candidate.id} title={said(candidate.description)} value={candidate.id}>{modelSelectLabel(candidate)}</option>)}
              </select> : null}
              {(efforts.length > 0 || effort) && <select aria-label={text.memberEffort(name)} onChange={(event) => onChange(updateMember(settings, index, { reasoningEffort: event.target.value }))} value={effort}>
                <option value="">{text.defaultChoice}</option>
                {effort && !efforts.includes(effort) && <option value={effort}>{choiceText(locale, effort)}</option>}
                {efforts.map((candidate) => <option key={candidate} value={candidate}>{choiceText(locale, candidate)}</option>)}
              </select>}
              {/* How its tool calls are approved: a member that asks waits for the user in its own conversation. */}
              {(modes.length > 0 || mode) && <select aria-label={text.memberPermissions(name)} className="collab-mode" onChange={(event) => onChange(updateMember(settings, index, { permissionMode: event.target.value }))}
                title={said(modes.find((choice) => choice.value === mode)?.description ?? modes[0]?.description)} value={mode}>
                <option value="">{modes[0] ? text.defaultMode(choiceText(locale, modes[0].name)) : text.defaultChoice}</option>
                {mode && !modes.some((choice) => choice.value === mode) && <option value={mode}>{mode}</option>}
                {modes.map((choice) => <option key={choice.value} title={said(choice.description)} value={choice.value}>{choiceText(locale, choice.name)}</option>)}
              </select>}
            </span>
            <button aria-label={text.removeMember(name)} className="icon-button small collab-remove" onClick={() => onChange(removeMember(settings, index))} title={text.removeMember(name)} type="button"><Icon name="close" size={12} /></button>
          </li>;
        })}</ul>}
        {settings.members.length < MAX_MEMBERS && nextAgent && <button className="text-button collab-add" onClick={() => onChange(addMember(settings, nextAgent))} type="button"><Icon name="plus" size={12} />{text.addMember}</button>}
        <small className="collab-note">{text.membersHint(MAX_MEMBERS)}</small>
      </div>
      <label className="collab-field collab-rounds-field">
        <span className="collab-label">{text.budget}</span>
        {/* A budget set elsewhere stays selectable as it is. */}
        <select onChange={(event) => onChange({ ...settings, minutesPerHead: Number(event.target.value) })} value={settings.minutesPerHead}>
          {budgets.map((minutes) => <option key={minutes} value={minutes}>{text.minutes(minutes)}</option>)}
        </select>
      </label>
      <label className={`collab-option collab-switch${settings.worktrees ? " is-selected" : ""}`}>
        <span><strong>{text.worktrees}</strong><small>{text.worktreesHint}</small></span>
        <input checked={settings.worktrees} className="team-switch" onChange={(event) => onChange({ ...settings, worktrees: event.target.checked })} role="switch" type="checkbox" />
      </label>
      {teamSettingsProblem(settings) === "no_members" && <p className="collab-problem" role="status">{text.noMembers}</p>}
    </>}
  </fieldset>;
}

/** The members as the Team control's title names them: `Muse Code ×2, Codex`. */
export function membersSummary(members: readonly TeamSettings["members"][number][], agentName: (agent: AgentKind) => string): string {
  const counts = new Map<AgentKind, number>();
  for (const member of members) counts.set(member.agent, (counts.get(member.agent) ?? 0) + 1);
  return [...counts].map(([agent, count]) => count > 1 ? `${agentName(agent)} ×${count}` : agentName(agent)).join(", ");
}

/**
 * A new conversation's team, chosen before it starts and applied as it
 * changes: the Team page of the start page's Collaborate menu (the start page offers what a conversation's menu does).
 */
export function TeamDraft({ settings, agents, disabled, onChange, note, onDone, renderAvatar }: {
  settings: TeamSettings;
  agents: readonly AgentChoice[];
  disabled: boolean;
  onChange: (settings: TeamSettings) => void;
  note?: ReactNode;
  onDone: () => void;
  renderAvatar?: RenderAvatar;
}) {
  const words = useCollaborationText();
  return <div className="collab-form">
    <TeamSettingsEditor agents={agents} disabled={disabled} onChange={onChange} renderAvatar={renderAvatar} settings={settings} />
    {note && <p className="collab-note">{note}</p>}
    <footer className="collab-foot">
      <span>{settings.enabled ? words.footTeamDraft : ""}</span>
      <button className="collab-go" onClick={onDone} type="button">{words.done}</button>
    </footer>
  </div>;
}

/** Why a conversation cannot take a team: its route has no team tool and it never led one. */
export function teamRefusal(team: SessionTeam | undefined, locale: Locale): string | undefined {
  return !team?.settings.enabled && !team?.heads.length && team?.leadUnavailable ? serviceMessage(locale, team.leadUnavailable) : undefined;
}

/** The team's state in a line: its members and budget, or that it can be set. */
export function teamTitle(team: SessionTeam | undefined, agents: readonly AgentChoice[], text: ReturnType<typeof useUiText>["team"]): string {
  return settingsTitle(team?.settings ?? DEFAULT_TEAM, agents, text);
}

/** Settings' state in a line, a new conversation's included. */
export function settingsTitle(settings: TeamSettings, agents: readonly AgentChoice[], text: ReturnType<typeof useUiText>["team"]): string {
  return settings.enabled ? text.summary(membersSummary(settings.members, (id) => agents.find((agent) => agent.id === id)?.name ?? id), settings.minutesPerHead, settings.worktrees) : text.edit;
}

/**
 * A conversation's team settings and the heads it started, saved by the
 * service on Save: the Team page of the composer's Collaborate menu, which
 * replaced the composer's own Team button.
 */
export function TeamSetup({ team, leadAgent, agents, connected, onConfigure, onOpenHead, onDone, onSaving, renderAvatar }: {
  team: SessionTeam | undefined;
  leadAgent: AgentKind;
  agents: readonly AgentChoice[];
  connected: boolean;
  onConfigure: (settings: TeamSettings) => Promise<boolean>;
  onOpenHead?: (sessionId: string) => void;
  /** Saved, or a head opened. */
  onDone: () => void;
  onSaving?: (saving: boolean) => void;
  renderAvatar?: RenderAvatar;
}) {
  const text = useUiText().team;
  const locale = useLocale();
  const words = useCollaborationText();
  const [draft, setDraft] = useState<TeamSettings>();
  const [saving, setSaving] = useState(false);
  const settings = team?.settings ?? DEFAULT_TEAM;
  const editing = draft ?? settings;
  const problem = teamSettingsProblem(editing);
  const restarts = leadAgent === "claude" && editing.enabled && !settings.enabled;
  // Grok Build and Antigravity reload the conversation, Muse Code restarts its
  // host and resumes it, either way; a lead on the fenced block keeps going.
  const reloads = (leadAgent === "grok" || leadAgent === "muse" || leadAgent === "antigravity") && team?.leadRoute === "tool" && editing.enabled !== settings.enabled ? leadAgent : undefined;
  // Without the team tool, the lead delegates in its replies.
  const byBlock = team?.leadRoute === "block";

  async function save() {
    if (!draft || problem) return;
    setSaving(true);
    onSaving?.(true);
    try {
      if (await onConfigure(draft)) {
        setDraft(undefined);
        onDone();
      }
    } finally {
      setSaving(false);
      onSaving?.(false);
    }
  }

  return <div className="collab-form">
    {team?.leadUnavailable && <p className="collab-problem" role="status">{serviceMessage(locale, team.leadUnavailable)}</p>}
    <TeamSettingsEditor agents={agents} disabled={!connected || saving} onChange={setDraft} renderAvatar={renderAvatar} settings={editing} />
    {restarts && <p className="collab-problem">{text.restartNote}</p>}
    {reloads && <p className="collab-problem">{text.reloadNote(reloads, editing.enabled)}</p>}
    {editing.enabled && (byBlock || !team?.heads.length) && <p className="collab-note">{byBlock ? text.blockRoute : text.noHeads}</p>}
    {onOpenHead && team && team.heads.length > 0 && <details className="collab-team-history">
      <summary>{text.history(team.heads.length)}</summary>
      <ul>{[...team.heads].reverse().map((head) => <li key={head.sessionId}>
        <button onClick={() => { onDone(); onOpenHead(head.sessionId); }} type="button">
          <span className="session-team-mark"><StateMark state={HEAD_MARK[head.status]} /></span>
          <strong title={head.title}>{head.title}</strong>
          <small>{[head.member, head.handle, agents.find((agent) => agent.id === head.agent)?.name ?? head.agent, head.model, head.reasoningEffort && choiceText(locale, head.reasoningEffort), choiceText(locale, permissionModeName(agents, head.agent, head.permissionMode) ?? ""), text.status[head.status]].filter(Boolean).join(" · ")}</small>
        </button>
      </li>)}</ul>
    </details>}
    <footer className="collab-foot">
      <span>{editing.enabled ? words.footTeam : ""}</span>
      <button className="collab-go" disabled={!connected || !draft || Boolean(problem) || saving} onClick={() => void save()} type="button">{saving ? text.saving : text.save}</button>
    </footer>
  </div>;
}

/**
 * The members a leader started, in the background view of the right-hand
 * dock: each member's task, state, model and report, with Open and Stop; the
 * latest round first and earlier rounds folded. It was a strip across the
 * conversation, above the composer, out of place there.
 */
export function TeamMembers({ team, agentName, modeName, connected, waiting, onStop, onOpen, onMerge, loadDetail, renderAvatar }: {
  team: SessionTeam | undefined;
  agentName: (agent: AgentKind) => string;
  /** A permission mode as its Agent names it. */
  modeName?: (agent: AgentKind, mode: string) => string;
  connected: boolean;
  /** Members with an approval or a question waiting for the user. */
  waiting: ReadonlySet<string>;
  onStop: (headSessionId?: string) => Promise<void>;
  onOpen: (sessionId: string) => void;
  /** Merge a finished member's kept worktree into the leader's checkout. */
  onMerge?: (headSessionId: string) => Promise<void>;
  loadDetail: (headSessionId: string) => Promise<TeamHeadDetail>;
  renderAvatar?: RenderAvatar;
}) {
  const text = useUiText().team;
  const [stopping, setStopping] = useState<string>();
  const [merging, setMerging] = useState<string>();
  const [now, setNow] = useState(() => Date.now());
  const running = activeHeads(team);
  const working = running.length > 0;
  // A running member's time moves; a finished one's is fixed.
  useEffect(() => {
    if (!working) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [working]);
  const heads = team?.heads ?? [];
  if (heads.length === 0) return null;
  const latest = currentRound(heads);
  const earlier = heads.filter((head) => !latest.includes(head)).sort((left, right) => right.startedAtUnixMs - left.startedAtUnixMs);

  async function stop(headSessionId?: string) {
    setStopping(headSessionId ?? "all");
    try {
      await onStop(headSessionId);
    } finally {
      setStopping(undefined);
    }
  }

  // Merging writes into the leader's checkout and closes the member's
  // conversation for good, so the user confirms it.
  async function merge(head: TeamHead) {
    if (!onMerge || !globalThis.confirm(text.mergeConfirm(head.title))) return;
    setMerging(head.sessionId);
    try {
      await onMerge(head.sessionId);
    } finally {
      setMerging(undefined);
    }
  }

  const member = (head: TeamHead) => <TeamMember agentName={agentName} connected={connected} head={head} key={head.sessionId} loadDetail={loadDetail} merging={merging} modeName={modeName} now={now}
    onMerge={onMerge && (() => void merge(head))} onOpen={onOpen} onStop={() => void stop(head.sessionId)} renderAvatar={renderAvatar} stopping={stopping} waiting={waiting.has(head.sessionId)} />;
  return <section aria-label={text.members} className="background-section team-members">
    <div className="background-section-heading">
      <strong>{text.members}</strong>
      <span>{working ? text.running(running.length) : text.done(latest.length)}</span>
      {working && <button className="text-button team-members-stop-all" disabled={!connected || Boolean(stopping)} onClick={() => void stop()} type="button">{stopping === "all" ? text.stopping : text.stopAll}</button>}
    </div>
    <ul className="team-member-list">{latest.map(member)}</ul>
    {earlier.length > 0 && <details className="team-members-earlier">
      <summary>{text.earlier(earlier.length)}</summary>
      <ul className="team-member-list">{earlier.map(member)}</ul>
    </details>}
  </section>;
}

type MemberDetail = TeamHeadDetail | "loading" | { failed: string };

function TeamMember({ head, agentName, modeName, connected, waiting, now, stopping, merging, onOpen, onStop, onMerge, loadDetail, renderAvatar }: {
  head: TeamHead;
  agentName: (agent: AgentKind) => string;
  modeName?: (agent: AgentKind, mode: string) => string;
  connected: boolean;
  waiting: boolean;
  now: number;
  stopping?: string;
  merging?: string;
  onOpen: (sessionId: string) => void;
  onStop: () => void;
  onMerge?: () => void;
  loadDetail: (headSessionId: string) => Promise<TeamHeadDetail>;
  renderAvatar?: RenderAvatar;
}) {
  const text = useUiText().team;
  const locale = useLocale();
  const [detail, setDetail] = useState<MemberDetail>();
  // Whether the member was at work when its detail was read: once it
  // finishes, its report is there to read.
  const [readWhileActive, setReadWhileActive] = useState<boolean>();
  const active = head.status === "starting" || head.status === "running";
  // A member that finished without its worktree merged back keeps it,
  // and so does one whose merge left paths with nowhere to go in the checkout:
  // merged again, they are tried again.
  const kept = !active && Boolean(head.worktree) && (!head.merged || (head.merged.unmerged?.length ?? 0) > 0);
  const mode = head.permissionMode && (modeName?.(head.agent, head.permissionMode) ?? head.permissionMode);
  const facts = [head.member, head.handle, agentName(head.agent), head.model, head.reasoningEffort, mode, text.status[head.status], text.elapsed(headElapsed(head, now)),
    head.merged ? text.merged(head.merged.changed.length, head.merged.conflicts.length, head.merged.unmerged?.length) : undefined, head.detail && serviceMessage(locale, head.detail)].filter(Boolean).join(" · ");
  // Read when first unfolded, and again once a member read at work finished.
  function load(open: boolean) {
    if (!open || detail === "loading") return;
    if (detail && !("failed" in detail) && readWhileActive === active) return;
    setDetail("loading");
    setReadWhileActive(active);
    loadDetail(head.sessionId).then(setDetail, (cause: unknown) => setDetail({ failed: cause instanceof Error ? cause.message : String(cause) }));
  }
  const body = (part: "brief" | "report") => detail === undefined || detail === "loading" ? <p className="team-member-text is-muted">{text.reading}</p>
    : "failed" in detail ? <p className="team-member-text" role="alert">{detail.failed}</p>
    : <div className="team-member-text">{detail[part] ?? (part === "report" ? text.noReport : text.noBrief)}</div>;
  return <li className={`team-member is-${head.status}${waiting ? " is-waiting" : ""}`}>
    <div className="team-member-row">
      <span className="session-team-mark" title={text.status[head.status]}><StateMark state={HEAD_MARK[head.status]} /></span>
      {renderAvatar?.(head.agent, 18)}
      <span className="team-member-heading">
        <strong title={head.title}>{head.title}</strong>
        <small title={facts}>{facts}</small>
      </span>
      <span className="session-team-actions">
        <button className="button ghost compact" onClick={() => onOpen(head.sessionId)} type="button">{text.open}</button>
        {active && <button className="button ghost compact" disabled={!connected || Boolean(stopping)} onClick={onStop} type="button">{stopping === head.sessionId ? text.stopping : text.stop}</button>}
        {kept && onMerge && <button className="button ghost compact" disabled={!connected || Boolean(merging)} onClick={onMerge} title={text.mergeHint} type="button">{merging === head.sessionId ? text.merging : text.mergeBack}</button>}
      </span>
    </div>
    {waiting && <p className="team-member-waiting" role="status"><Icon name="warning" size={12} />{text.waitingForYou}</p>}
    <details className="team-member-part" onToggle={(event) => load(event.currentTarget.open)}>
      <summary>{text.brief}</summary>
      {body("brief")}
    </details>
    {!active && <details className="team-member-part" onToggle={(event) => load(event.currentTarget.open)}>
      <summary>{text.report}</summary>
      {body("report")}
    </details>}
  </li>;
}

/**
 * The reports Synchord handed a block lead, as a digest after Droppy Code's:
 * one entry per head with its state, what merged back, and its report folded.
 * Text that is not in the reports' shape is shown whole.
 */
export function TeamReportsDigest({ prompt }: { prompt: string }) {
  const copy = useUiText();
  const locale = useLocale();
  const text = copy.team;
  const { heads, notStarted } = parseHeadReports(prompt);
  if (heads.length === 0) {
    return <details className="turn-origin-details"><summary>{copy.workbench.teamReports}</summary><div>{prompt}</div></details>;
  }
  return <ul className="team-reports">
    {heads.map((head) => {
      const status = head.status in HEAD_MARK ? head.status as TeamHead["status"] : undefined;
      return <li className={`is-${head.status}`} key={head.handle}>
        <div className="team-report-heading">
          <span className="session-team-mark" title={status ? text.status[status] : head.status}><StateMark state={status ? HEAD_MARK[status] : "completed"} /></span>
          <strong title={head.title}>{head.title}</strong>
          <small>{[head.handle, head.agent, status ? text.status[status] : head.status, head.detail].filter(Boolean).join(" · ")}</small>
        </div>
        {head.merged && <p className="team-report-merged">{mergeSentences(head.merged).map((sentence) => serviceMessage(locale, sentence)).join(" ")}</p>}
        {head.report && <details className="team-report-body"><summary>{text.report}</summary><div>{head.report}</div></details>}
      </li>;
    })}
    {notStarted.length > 0 && <li className="team-report-refused"><strong>{text.notStarted}</strong><small>{notStarted.join(" · ")}</small></li>}
  </ul>;
}
