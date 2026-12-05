import { useCallback, useLayoutEffect, useRef, useState, type ReactNode } from "react";

import { Icon, type IconName } from "./Icon";
import { modelSelectLabel } from "./agentTransports";
import { useCollaborationText, type CollaborationText } from "./collaborationText";
import type { AgentKind } from "./generated/AgentKind";
import type { CreateCompetitionParams } from "./generated/CreateCompetitionParams";
import type { CreateDiscussionParams } from "./generated/CreateDiscussionParams";
import type { CreateReviewLoopParams } from "./generated/CreateReviewLoopParams";
import type { RunAgent } from "./generated/RunAgent";
import type { RunCapabilities } from "./generated/RunCapabilities";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import type { SessionTeam } from "./generated/SessionTeam";
import type { TeamSettings } from "./generated/TeamSettings";
import { choiceText } from "./choiceText";
import { useLocale, useUiText } from "./locale";
import { rpcFailure } from "./reviewPresentation";
import { TeamDraft, TeamSetup, settingsTitle, teamRefusal, type AgentChoice, type RenderAvatar } from "./SessionTeamPanel";
import { DEFAULT_TEAM } from "./teamPresentation";
import { useComposerPopoverPosition } from "./useComposerPopoverPosition";
import { useDismissablePopover } from "./useDismissablePopover";

/**
 * The composer's Collaborate menu: the
 * three ways Agents work together -- a team this conversation leads; a
 * review, by hand or in automatic rounds (the sequential recipe's place);
 * a competition (fan-out's); a discussion, held in the middle -- each explained by a picture beside its row while it is
 * pointed at, and set up in the same menu. Review rounds, competitions and
 * discussions are the service's runs; the menu
 * supplies every choice they need and decides none of what they do.
 */

type Way = "team" | "review" | "competition" | "discussion";
/** The two ways with the conversations one already has, each a dialog of its own. */
type Existing = "turns" | "several";

/** What the menu measures itself against: a conversation's panel or the start page. */
const SURFACE = ".conversation-panel, .new-conversation";
/** The picture's width and its gap (`.collab-fly`). */
const FLY_ROOM = 316;

/**
 * The conversation the menu is opened from, its Agent and current choices;
 * on the start page, the Agent and choices the new conversation would have,
 * with no conversation yet.
 */
export interface CollaborationConversation {
  sessionId: string | null;
  agent: AgentKind;
  workspacePath: string;
  model?: string;
  reasoningEffort?: string;
  permissionMode?: string;
}

// What was chosen the last time, so a second run is one press.
export const COLLABORATION_CHOICES_KEY = "synchord.collaboration.choices.v1";

interface Remembered {
  agents?: Partial<Record<AgentKind, { model?: string; reasoningEffort?: string; permissionMode?: string }>>;
  members?: AgentKind[];
  discussionMembers?: AgentKind[];
  checkCommand?: string;
  checkMinutes?: number;
  judge?: AgentKind | "none";
  implementer?: AgentKind;
  reviewer?: AgentKind;
  rounds?: number;
}

function storage(): Pick<Storage, "getItem" | "setItem"> {
  return globalThis.localStorage ?? { getItem: () => null, setItem: () => undefined };
}

export function readCollaborationChoices(store: Pick<Storage, "getItem"> = storage()): Remembered {
  try {
    const value: unknown = JSON.parse(store.getItem(COLLABORATION_CHOICES_KEY) ?? "{}");
    return value && typeof value === "object" && !Array.isArray(value) ? value as Remembered : {};
  } catch {
    return {};
  }
}

function rememberChoices(update: Remembered, agents: readonly RunAgent[], store: Pick<Storage, "getItem" | "setItem"> = storage()) {
  const known = readCollaborationChoices(store);
  const kept = { ...known.agents };
  for (const agent of agents) {
    kept[agent.agent] = {
      model: agent.model,
      ...(agent.reasoningEffort ? { reasoningEffort: agent.reasoningEffort } : {}),
      ...(agent.permissionMode ? { permissionMode: agent.permissionMode } : {}),
    };
  }
  try {
    store.setItem(COLLABORATION_CHOICES_KEY, JSON.stringify({ ...known, ...update, agents: kept }));
  } catch {
    // Unsaved, the next run starts on the defaults again.
  }
}

/** A model id as the Agent lists it, an alias kept as given. */
function listed(choice: AgentChoice, model: string | undefined): string | undefined {
  return model && choice.models?.some((candidate) => candidate.id === model || candidate.aliases?.includes(model)) ? model : undefined;
}

/**
 * An Agent's selection for a run: what was chosen for it last, else this
 * conversation's own model, effort and mode where the Agent is the same,
 * else its first listed model and its defaults. A run needs a model by name;
 * effort and mode left empty are the Agent's own.
 */
export function runAgentFor(choice: AgentChoice, conversation: CollaborationConversation | undefined, remembered?: Remembered["agents"], evaluator = false): RunAgent {
  const kept = remembered?.[choice.id];
  const same = conversation?.agent === choice.id ? conversation : undefined;
  const model = listed(choice, kept?.model) ?? listed(choice, same?.model) ?? choice.models?.[0]?.id ?? "";
  const efforts = choice.efforts?.(model) ?? [];
  const effortOf = (effort?: string) => effort && efforts.includes(effort) ? effort : undefined;
  const modes = choice.permissionModes ?? [];
  const modeOf = (mode?: string) => mode && modes.some((candidate) => candidate.value === mode) ? mode : undefined;
  return {
    agent: choice.id,
    model,
    reasoningEffort: effortOf(kept?.reasoningEffort) ?? effortOf(same?.reasoningEffort) ?? null,
    // A judge or reviewer is held to reading by the service; it takes no mode.
    permissionMode: evaluator ? null : modeOf(kept?.permissionMode) ?? modeOf(same?.permissionMode) ?? null,
  };
}

/** A conversation's current choice of one kind (model, effort, mode), where it names one. */
export function configValue(options: readonly SessionConfigOption[], category: string): string | undefined {
  const value = options.find((option) => option.category === category)?.currentValue;
  return typeof value === "string" && value ? value : undefined;
}

/** Why the composer's words cannot be a run's task, if they cannot. */
export function taskProblem(prompt: string, blocked: boolean, text: CollaborationText): string | undefined {
  const task = prompt.trim();
  if (blocked) return text.needPlainTask;
  if (!task) return text.needTask;
  if (task.startsWith("/") || task.startsWith("!")) return text.needWords;
  return undefined;
}

const CHECK_MINUTES = [2, 5, 10, 15, 30];

export function CollaborateMenu(props: {
  conversation: CollaborationConversation;
  /** Agents that can take work, with their catalogs. */
  agents: readonly AgentChoice[];
  capabilities?: RunCapabilities;
  connected: boolean;
  /** The composer's words: the task of a review's rounds or a competition. */
  prompt: string;
  /** An attachment or a skill is with the words, which a run cannot take. */
  promptBlocked: boolean;
  renderAvatar?: RenderAvatar;
  team?: SessionTeam;
  /**
   * The start page's team for the conversation it would start, applied as
   * it changes; with it the Team page sets that instead of a conversation's.
   */
  newTeam?: { settings: TeamSettings; onChange: (settings: TeamSettings) => void; note?: string; disabled?: boolean };
  /** Absent where this conversation's Agent cannot lead. */
  leadAgent?: AgentKind;
  /** The start page's Without a project: a team and the runs work in a project's folder. */
  projectless?: boolean;
  onConfigureTeam: (settings: TeamSettings) => Promise<boolean>;
  onOpenHead?: (sessionId: string) => void;
  /** This conversation's changes can be sent for review now. */
  reviewThisAvailable: boolean;
  onReviewThis: () => void;
  /** Taking turns (the sequential recipe) and asking several (fan-out), with existing conversations. */
  sequential?: { available: boolean; active: boolean; open: () => void };
  fanout?: { available: boolean; open: () => void };
  onStartCompetition: (params: CreateCompetitionParams) => Promise<void>;
  /** Absent where discussions cannot be held (an older service). */
  onStartDiscussion?: (params: CreateDiscussionParams) => Promise<void>;
  onStartReviewLoop: (params: CreateReviewLoopParams) => Promise<void>;
}) {
  const text = useCollaborationText();
  const uiText = useUiText();
  const locale = useLocale();
  const teamText = uiText.team;
  const [open, setOpen] = useState(false);
  const [view, setView] = useState<Way>();
  const [pointed, setPointed] = useState<Way | Existing>();
  const [busy, setBusy] = useState(false);
  const container = useRef<HTMLDivElement>(null);
  const layer = useRef<HTMLDivElement>(null);
  const style = useComposerPopoverPosition(container, open, 470);
  const close = useCallback(() => { setOpen(false); setView(undefined); setPointed(undefined); }, []);
  // A run's task is what the composer says: while one is set up, writing it
  // there leaves the setup as it is.
  const taskBox = useCallback(() => view && view !== "team" ? container.current?.closest(".composer")?.querySelector(".composer-box") : undefined, [view]);
  useDismissablePopover(container, open && !busy, close, taskBox);
  const [flySide, setFlySide] = useState<"left" | "right" | "none">("left");
  // Above the composer's box, not over it: its words are the task being set up.
  const [lift, setLift] = useState<{ bottom: number; maxHeight: number }>();
  useLayoutEffect(() => {
    if (!open) return;
    const trigger = container.current?.getBoundingClientRect();
    const box = container.current?.closest(".composer")?.querySelector(".composer-box")?.getBoundingClientRect();
    const surface = container.current?.closest(SURFACE)?.getBoundingClientRect();
    if (!trigger?.height || !box?.height || !surface?.height) return;
    const bottom = Math.max(8, Math.round(trigger.top - box.top + 8));
    setLift({ bottom, maxHeight: Math.max(240, Math.round(box.top - surface.top - 16)) });
  }, [open, view]);
  // The picture goes where there is room for it: left of the menu, else right.
  useLayoutEffect(() => {
    if (!open || view) return;
    const box = layer.current?.getBoundingClientRect();
    const surface = layer.current?.closest(SURFACE)?.getBoundingClientRect();
    if (!box?.width || !surface?.width) return;
    setFlySide(box.left - surface.left >= FLY_ROOM ? "left" : surface.right - box.right >= FLY_ROOM ? "right" : "none");
  }, [open, view, style]);

  const settings = props.newTeam?.settings ?? props.team?.settings ?? DEFAULT_TEAM;
  const refused = props.leadAgent && !props.newTeam ? teamRefusal(props.team, locale) : undefined;
  const teamOn = settings.enabled;
  const shownMembers = teamOn ? [...new Set(settings.members.map((member) => member.agent))].slice(0, 3) : [];
  const readOnly = (props.capabilities?.readOnlyAgents ?? []).filter((agent) => props.agents.some((choice) => choice.id === agent));
  const ways: { way: Way; icon: IconName; name: string; help: string; state?: string; disabled?: string }[] = [
    { way: "team", icon: "team", name: text.team, help: text.teamHelp, state: teamOn ? text.teamOn : text.teamOff,
      disabled: props.projectless ? text.needsProject : !props.leadAgent ? text.teamCannotLead : refused },
    { way: "review", icon: "loop", name: text.review, help: text.reviewHelp, disabled: props.projectless ? text.needsProject : undefined },
    { way: "competition", icon: "compete", name: text.competition, help: text.competitionHelp, disabled: props.projectless ? text.needsProject : undefined },
    ...(props.onStartDiscussion ? [{ way: "discussion" as const, icon: "discussion" as const, name: text.discussion, help: text.discussionHelp,
      disabled: props.projectless ? text.needsProject : undefined }] : []),
  ];
  // While a turn-taking run is under way its row is the first one, Continue.
  const existing: { way: Existing; icon: IconName; name: string; help: string; available: boolean; unavailable: string; open: () => void }[] = [
    ...(props.sequential && !props.sequential.active ? [{ way: "turns" as const, icon: "recipe" as const, name: text.turns, help: text.turnsHelp,
      available: props.sequential.available, unavailable: text.turnsUnavailable, open: props.sequential.open }] : []),
    ...(props.fanout ? [{ way: "several" as const, icon: "fanout" as const, name: text.several, help: text.severalHelp,
      available: props.fanout.available, unavailable: text.severalUnavailable, open: props.fanout.open }] : []),
  ];
  const shown = view ?? pointed;

  return <div className="collab-anchor" ref={container}>
    <button aria-expanded={open} className={`button ghost compact collab-trigger${teamOn ? " is-team" : ""}`} disabled={!props.connected} onClick={() => (open ? close() : setOpen(true))}
      title={teamOn ? settingsTitle(settings, props.agents, teamText) : text.collaborate} type="button">
      <Icon name="nodes" size={15} />
      {/* A sequential workflow under way is continued from here, as the composer's old menu did. */}
      <span>{props.sequential?.active ? uiText.daily.continueWorkflow : text.collaborate}</span>
      {shownMembers.length > 0 && props.renderAvatar && <span className="collab-trigger-team">{shownMembers.map((agent) => <span key={agent}>{props.renderAvatar!(agent, 14)}</span>)}</span>}
    </button>
    {open && <div className={`collab-layer${view ? " is-setup" : ""}`} data-run-setup={view && view !== "team" ? view : undefined} ref={layer}
      style={{ ...(style ? { left: style.left, right: style.right } : {}), ...(lift ? { bottom: `calc(100% + ${lift.bottom}px)`, top: "auto" } : {}) }}>
      <div aria-label={text.collaborate} className="collab-menu" role="dialog" style={lift ? { maxHeight: lift.maxHeight } : undefined}
        onMouseLeave={() => { if (!view) setPointed(undefined); }}>
        {!view ? <>
          <div className="collab-menu-heading">{text.collaborate}</div>
          {props.sequential?.active && <button className="collab-way" onClick={() => { close(); props.sequential!.open(); }} onFocus={() => setPointed(undefined)} onMouseEnter={() => setPointed(undefined)} type="button">
            <span aria-hidden="true" className="collab-glyph"><Icon name="recipe" size={22} /></span>
            <span className="collab-way-text"><strong>{uiText.daily.continueWorkflow}</strong><small>{uiText.daily.workflow}</small></span>
            <span className="collab-way-state"><Icon name="chevron" size={14} /></span>
          </button>}
          {ways.map((row) => <button className={`collab-way${shown === row.way ? " is-pointed" : ""}`} disabled={Boolean(row.disabled)} key={row.way}
            onClick={() => setView(row.way)} onFocus={() => setPointed(row.way)} onMouseEnter={() => setPointed(row.way)} title={row.disabled} type="button">
            <span aria-hidden="true" className="collab-glyph"><Icon name={row.icon} size={22} /></span>
            {/* Why it cannot be used, said in the row: a disabled row shows no tooltip to every pointer. */}
            <span className="collab-way-text"><strong>{row.name}</strong><small>{row.help}</small>{row.disabled && <small className="collab-way-reason">{row.disabled}</small>}</span>
            <span className="collab-way-state">{row.state}<Icon name="chevron" size={14} /></span>
          </button>)}
          {existing.length > 0 && <div className="collab-menu-heading is-section">{text.existingHeading}</div>}
          {/* The step-by-step workflow and the fan-out, under names that say how
              they differ: they use the conversations one
              has, where the three above start new ones. */}
          {existing.map((row) => <button className={`collab-way${shown === row.way ? " is-pointed" : ""}`} disabled={!row.available} key={row.way}
            onClick={() => { close(); row.open(); }} onFocus={() => setPointed(row.way)} onMouseEnter={() => setPointed(row.way)} title={row.available ? undefined : row.unavailable} type="button">
            <span aria-hidden="true" className="collab-glyph"><Icon name={row.icon} size={22} /></span>
            <span className="collab-way-text"><strong>{row.name}</strong><small>{row.help}</small>{!row.available && <small className="collab-way-reason">{row.unavailable}</small>}</span>
            <span className="collab-way-state"><Icon name="chevron" size={14} /></span>
          </button>)}
        </> : <>
          <div className="collab-setup-head">
            <button aria-label={text.back} className="icon-button small collab-back" onClick={() => setView(undefined)} type="button"><Icon name="chevron" size={15} /></button>
            <strong>{view === "team" ? text.team : view === "review" ? text.review : view === "discussion" ? text.discussion : text.competition}</strong>
            <span>{view === "team" ? text.teamHelp : view === "review" ? text.reviewHelp : text.taskFromComposer}</span>
          </div>
          {view === "team" && props.leadAgent && (props.newTeam
            ? <TeamDraft agents={props.agents} disabled={Boolean(props.newTeam.disabled)} note={props.newTeam.note} onChange={props.newTeam.onChange} onDone={close} renderAvatar={props.renderAvatar} settings={props.newTeam.settings} />
            : <TeamSetup agents={props.agents} connected={props.connected} leadAgent={props.leadAgent} onConfigure={props.onConfigureTeam} onDone={close}
              onOpenHead={props.onOpenHead} onSaving={setBusy} renderAvatar={props.renderAvatar} team={props.team} />)}
          {view === "review" && <ReviewSetup {...props} onBusy={setBusy} onDone={close} readOnly={readOnly} text={text} />}
          {view === "competition" && <CompetitionSetup {...props} onBusy={setBusy} onDone={close} readOnly={readOnly} text={text} />}
          {view === "discussion" && <DiscussionSetup {...props} onBusy={setBusy} onDone={close} readOnly={readOnly} text={text} />}
        </>}
      </div>
      {!view && pointed && flySide !== "none" && <aside aria-hidden="true" className={`collab-fly is-${flySide}`}>
        <WayPicture agents={props.agents} conversation={props.conversation} renderAvatar={props.renderAvatar} readOnly={readOnly} team={props.team} text={text} way={pointed}
          min={props.capabilities?.minCompetitionMembers ?? 2} max={props.capabilities?.maxCompetitionMembers ?? 4}
          discussionMin={props.capabilities?.minDiscussionMembers ?? 2} discussionMax={props.capabilities?.maxDiscussionMembers ?? 3} />
      </aside>}
    </div>}
  </div>;
}

function Node({ children, plain }: { children: ReactNode; plain?: boolean }) {
  return <span className={`collab-node${plain ? " is-plain" : ""}`}>{children}</span>;
}

function Arrow({ both }: { both?: boolean }) {
  return <svg aria-hidden="true" className="collab-arrow" viewBox="0 0 26 14">
    <path d={both ? "M4 4h18M18 1l4 3-4 3M22 10H4M8 7l-4 3 4 3" : "M2 7h20M17 3l5 4-5 4"} />
  </svg>;
}

/** The picture beside a pointed row: what the way does, drawn, then said. */
function WayPicture({ way, text, agents, conversation, team, readOnly, renderAvatar, min, max, discussionMin, discussionMax }: {
  way: Way | Existing;
  text: CollaborationText;
  agents: readonly AgentChoice[];
  conversation: CollaborationConversation;
  team?: SessionTeam;
  readOnly: readonly AgentKind[];
  renderAvatar?: RenderAvatar;
  min: number;
  max: number;
  discussionMin: number;
  discussionMax: number;
}) {
  const name = (agent: AgentKind) => agents.find((choice) => choice.id === agent)?.name ?? agent;
  const agentNode = (agent: AgentKind) => <Node key={agent}>{renderAvatar?.(agent, 14)}{name(agent)}</Node>;
  const others = [conversation.agent, ...agents.map((choice) => choice.id).filter((agent) => agent !== conversation.agent)].slice(0, 3);
  if (way === "turns") {
    const role = (word: string, letter: string) => <span className="collab-role"><small>{word}</small><Node plain>{text.diagramConversation(letter)}</Node></span>;
    return <>
      <strong>{text.turnsFlyTitle}</strong>
      <div className="collab-diagram">{role(text.diagramImplement, "A")}<Arrow />{role(text.diagramReview, "B")}<Arrow />{role(text.diagramRevise, "A")}</div>
      <span>{text.turnsFlyBody}</span>
      <small>{text.turnsFlyFit}</small>
    </>;
  }
  if (way === "several") {
    return <>
      <strong>{text.severalFlyTitle}</strong>
      <div className="collab-diagram"><Node plain>{text.diagramMessage}</Node><Arrow /><span className="collab-stack">{["A", "B", "C"].map((letter) => <Node key={letter} plain>{text.diagramConversation(letter)}</Node>)}</span><Arrow /><Node plain>{text.diagramCompare}</Node></div>
      <span>{text.severalFlyBody}</span>
      <small>{text.severalFlyFit}</small>
    </>;
  }
  if (way === "discussion") {
    return <>
      <strong>{text.discussionFlyTitle}</strong>
      <div className="collab-diagram"><Node plain>{text.diagramTask}</Node><Arrow /><span className="collab-stack">{others.map(agentNode)}</span><Arrow both /><Node plain>{text.diagramYouChoose}</Node></div>
      <span>{text.discussionFlyBody(discussionMin, discussionMax)}</span>
      <small>{text.discussionFlyFit}</small>
    </>;
  }
  if (way === "team") {
    const members = [...new Set((team?.settings.members ?? []).map((member) => member.agent))];
    return <>
      <strong>{text.teamFlyTitle}</strong>
      <div className="collab-diagram"><Node plain>{text.diagramLead}</Node><Arrow /><span className="collab-stack">{(members.length ? members : others.slice(1).concat(others[0])).slice(0, 3).map(agentNode)}</span><Arrow /><Node plain>{text.diagramReports}</Node></div>
      <span>{text.teamFlyBody}</span>
      <small>{text.teamFlyFit}</small>
    </>;
  }
  if (way === "review") {
    const reviewer = readOnly.find((agent) => agent !== conversation.agent) ?? readOnly[0];
    return <>
      <strong>{text.reviewFlyTitle}</strong>
      <div className="collab-diagram is-loop">
        <span className="collab-role"><small>{text.diagramImplement}</small>{agentNode(conversation.agent)}</span>
        <span className="collab-rounds"><Arrow both /><small>{text.diagramRounds}</small></span>
        <span className="collab-role"><small>{text.diagramReview}</small>{reviewer ? agentNode(reviewer) : <Node plain>{text.diagramReview}</Node>}</span>
      </div>
      <span>{text.reviewFlyBody}</span>
      <small>{text.reviewFlyFit}</small>
    </>;
  }
  return <>
    <strong>{text.competitionFlyTitle}</strong>
    <div className="collab-diagram"><Node plain>{text.diagramTask}</Node><Arrow /><span className="collab-stack">{others.map(agentNode)}</span><Arrow /><Node plain>{text.diagramCheckJudge}</Node></div>
    <span>{text.competitionFlyBody(min, max)}</span>
    <small>{text.competitionFlyFit}</small>
  </>;
}

type SetupProps = Parameters<typeof CollaborateMenu>[0] & {
  text: CollaborationText;
  readOnly: readonly AgentKind[];
  onBusy: (busy: boolean) => void;
  onDone: () => void;
};

/** An Agent's model, effort and approval mode for a run, from its catalog. */
function RunAgentFields({ value, choice, onChange, text, agentLabel, agents, renderAvatar, bare, evaluator }: {
  value: RunAgent;
  choice: AgentChoice | undefined;
  onChange: (value: RunAgent) => void;
  text: CollaborationText;
  /** Where the Agent itself is chosen here, the Agents it may be. */
  agents?: readonly AgentChoice[];
  agentLabel?: string;
  renderAvatar?: RenderAvatar;
  /** The Agent is named beside it already. */
  bare?: boolean;
  /** A judge or reviewer: read-only by the service, with no approval mode. */
  evaluator?: boolean;
}) {
  const teamText = useUiText().team;
  const locale = useLocale();
  const said = (text: string | null | undefined) => text == null ? undefined : choiceText(locale, text);
  const name = choice?.name ?? value.agent;
  const efforts = choice?.efforts?.(value.model) ?? [];
  const modes = choice?.permissionModes ?? [];
  return <span className="collab-agent-fields">
    {agents ? <span className="collab-agent-select">{renderAvatar?.(value.agent, 16)}
      <select aria-label={agentLabel} onChange={(event) => {
        const next = agents.find((candidate) => candidate.id === event.target.value);
        if (next) onChange(runAgentFor(next, undefined, readCollaborationChoices().agents, evaluator));
      }} value={value.agent}>
        {agents.map((candidate) => <option key={candidate.id} value={candidate.id}>{candidate.name}</option>)}
      </select>
    </span> : !bare && <span className="collab-agent-name">{renderAvatar?.(value.agent, 16)}<span>{name}</span></span>}
    <select aria-label={text.model(name)} onChange={(event) => onChange({ ...value, model: event.target.value, reasoningEffort: null })} title={said(choice?.models?.find((model) => model.id === value.model)?.description)} value={value.model}>
      {value.model && !choice?.models?.some((model) => model.id === value.model) && <option value={value.model}>{value.model}</option>}
      {choice?.models?.map((model) => <option key={model.id} title={said(model.description)} value={model.id}>{modelSelectLabel(model)}</option>)}
    </select>
    {efforts.length > 0 && <select aria-label={text.effort(name)} onChange={(event) => onChange({ ...value, reasoningEffort: event.target.value || null })} value={value.reasoningEffort ?? ""}>
      <option value="">{teamText.defaultChoice}</option>
      {efforts.map((effort) => <option key={effort} value={effort}>{choiceText(locale, effort)}</option>)}
    </select>}
    {!evaluator && modes.length > 0 && <select aria-label={text.permission(name)} className="collab-mode" onChange={(event) => onChange({ ...value, permissionMode: event.target.value || null })}
      title={said(modes.find((mode) => mode.value === (value.permissionMode ?? ""))?.description ?? modes[0]?.description)} value={value.permissionMode ?? ""}>
      <option value="">{teamText.defaultMode(choiceText(locale, modes[0].name))}</option>
      {modes.map((mode) => <option key={mode.value} title={said(mode.description)} value={mode.value}>{choiceText(locale, mode.name)}</option>)}
    </select>}
  </span>;
}

/** The check every member's (or every round's) work is run through, if any. */
function CheckField({ command, minutes, onCommand, onMinutes, text, max }: {
  command: string;
  minutes: number;
  onCommand: (command: string) => void;
  onMinutes: (minutes: number) => void;
  text: CollaborationText;
  max: number;
}) {
  const choices = [...new Set([...CHECK_MINUTES, minutes])].filter((value) => value * 60 <= max).sort((a, b) => a - b);
  return <div className="collab-field">
    <span className="collab-label">{text.check}</span>
    <span className="collab-check">
      <input aria-label={text.check} className="collab-input" onChange={(event) => onCommand(event.target.value)} placeholder={text.checkPlaceholder} spellCheck={false} value={command} />
      <select aria-label={text.checkLimit} disabled={!command.trim()} onChange={(event) => onMinutes(Number(event.target.value))} title={text.checkLimit} value={minutes}>
        {choices.map((value) => <option key={value} value={value}>{text.minutes(value)}</option>)}
      </select>
    </span>
  </div>;
}

function checkOf(command: string, minutes: number, max: number) {
  const trimmed = command.trim();
  return trimmed ? { command: trimmed, timeoutSeconds: Math.min(minutes * 60, max) } : null;
}

function useStart(onBusy: (busy: boolean) => void, onDone: () => void, text: CollaborationText) {
  const [starting, setStarting] = useState(false);
  const [failure, setFailure] = useState<string>();
  async function start(run: () => Promise<void>) {
    setStarting(true);
    onBusy(true);
    setFailure(undefined);
    try {
      await run();
      onDone();
    } catch (cause) {
      setFailure(text.startFailed(rpcFailure(cause instanceof Error ? cause.message : String(cause)).message));
    } finally {
      setStarting(false);
      onBusy(false);
    }
  }
  return { starting, failure, start };
}

function ReviewSetup(props: SetupProps) {
  const { text, agents, conversation, readOnly, capabilities } = props;
  const remembered = useRef(readCollaborationChoices()).current;
  const problem = taskProblem(props.prompt, props.promptBlocked, text);
  // With no conversation yet (the start page), there are no changes of its own to review.
  const ofThis = conversation.sessionId !== null;
  const [mode, setMode] = useState<"this" | "task">(() => !ofThis || (props.prompt.trim() && !props.promptBlocked) ? "task" : "this");
  const choiceOf = (agent: AgentKind) => agents.find((choice) => choice.id === agent);
  const [implementer, setImplementer] = useState<RunAgent>(() => {
    const agent = choiceOf(remembered.implementer ?? conversation.agent) ?? choiceOf(conversation.agent) ?? agents[0];
    return runAgentFor(agent, conversation, remembered.agents);
  });
  const reviewers = agents.filter((choice) => readOnly.includes(choice.id));
  const [reviewer, setReviewer] = useState<RunAgent | undefined>(() => {
    const wanted = reviewers.find((choice) => choice.id === remembered.reviewer)
      ?? reviewers.find((choice) => choice.id !== implementer.agent) ?? reviewers[0];
    return wanted ? runAgentFor(wanted, conversation, remembered.agents, true) : undefined;
  });
  const maxRounds = capabilities?.maxReviewRounds ?? 10;
  const [rounds, setRounds] = useState(() => Math.min(Math.max(remembered.rounds ?? 2, 1), maxRounds));
  const [command, setCommand] = useState(remembered.checkCommand ?? "");
  const [minutes, setMinutes] = useState(remembered.checkMinutes ?? 10);
  const maxCheck = capabilities?.maxCheckTimeoutSeconds ?? 1800;
  const { starting, failure, start } = useStart(props.onBusy, props.onDone, text);
  const ready = mode === "this" ? props.reviewThisAvailable
    : !problem && Boolean(reviewer) && Boolean(implementer.model) && Boolean(reviewer?.model) && props.connected;

  function go() {
    if (mode === "this") {
      props.onDone();
      props.onReviewThis();
      return;
    }
    if (!reviewer) return;
    void start(async () => {
      await props.onStartReviewLoop({ workspacePath: conversation.workspacePath, originSessionId: conversation.sessionId, task: props.prompt.trim(), implementer, reviewer, maxRounds: rounds, checkCommand: checkOf(command, minutes, maxCheck) });
      rememberChoices({ implementer: implementer.agent, reviewer: reviewer.agent, rounds, checkCommand: command.trim(), checkMinutes: minutes }, [implementer, reviewer]);
    });
  }

  return <div className="collab-form">
    {ofThis ? <fieldset className="collab-choice" disabled={starting}>
      <legend className="collab-label">{text.reviewWhat}</legend>
      <label className={`collab-option${mode === "this" ? " is-selected" : ""}`}>
        <input checked={mode === "this"} name="collab-review" onChange={() => setMode("this")} type="radio" />
        <span><strong>{text.reviewThis}</strong><small>{props.reviewThisAvailable ? text.reviewThisHelp : text.reviewThisBusy}</small></span>
      </label>
      <label className={`collab-option${mode === "task" ? " is-selected" : ""}`}>
        <input checked={mode === "task"} name="collab-review" onChange={() => setMode("task")} type="radio" />
        <span><strong>{text.reviewTask}</strong><small>{text.reviewTaskHelp}</small></span>
      </label>
    </fieldset> : <p className="collab-note">{text.reviewTaskHelp}</p>}
    {mode === "task" && <>
      <div className="collab-field">
        <span className="collab-label">{text.implementer}</span>
        <RunAgentFields agentLabel={text.implementer} agents={agents} choice={choiceOf(implementer.agent)} onChange={setImplementer} renderAvatar={props.renderAvatar} text={text} value={implementer} />
      </div>
      <div className="collab-field">
        <span className="collab-label">{text.reviewer}</span>
        {reviewer ? <RunAgentFields agentLabel={text.reviewer} agents={reviewers} choice={choiceOf(reviewer.agent)} evaluator onChange={setReviewer} renderAvatar={props.renderAvatar} text={text} value={reviewer} />
          : <small className="collab-note">{text.noReadOnly}</small>}
        {reviewers.length > 0 && <small className="collab-note">{text.readOnlyNote(reviewers.map((choice) => choice.name).join(", "))}</small>}
      </div>
      <div className="collab-field collab-rounds-field">
        <span className="collab-label">{text.rounds}</span>
        <select aria-label={text.rounds} onChange={(event) => setRounds(Number(event.target.value))} value={rounds}>
          {Array.from({ length: maxRounds }, (_, index) => index + 1).map((value) => <option key={value} value={value}>{value}</option>)}
        </select>
      </div>
      <CheckField command={command} max={maxCheck} minutes={minutes} onCommand={setCommand} onMinutes={setMinutes} text={text} />
      {problem && <p className="collab-problem" role="status">{problem}</p>}
    </>}
    {failure && <p className="collab-problem" role="alert">{failure}</p>}
    <footer className="collab-foot">
      <span>{mode === "task" ? <>{text.footReview}<br />{text.reviewImpact(rounds)}</> : ""}</span>
      <button className="collab-go" disabled={!ready || starting} onClick={go} type="button">{starting ? text.starting : mode === "this" ? text.chooseReviewer : text.start}</button>
    </footer>
  </div>;
}

/** The Agents taking part, each with its own model, effort and approval mode, within the service's bounds. */
function MemberPicker({ agents, members, onChange, min, max, conversation, remembered, renderAvatar, text, disabled }: {
  agents: readonly AgentChoice[];
  members: readonly RunAgent[];
  onChange: (members: RunAgent[]) => void;
  min: number;
  max: number;
  conversation: CollaborationConversation;
  remembered: Remembered["agents"];
  renderAvatar?: RenderAvatar;
  text: CollaborationText;
  disabled: boolean;
}) {
  const choiceOf = (agent: AgentKind) => agents.find((choice) => choice.id === agent);
  function toggle(agent: AgentKind) {
    onChange(members.some((member) => member.agent === agent)
      ? members.filter((member) => member.agent !== agent)
      : members.length < max ? [...members, runAgentFor(choiceOf(agent)!, conversation, remembered)] : [...members]);
  }
  return <div className="collab-field">
    <span className="collab-label">{text.members}<em>{text.membersRange(min, max)}</em></span>
    <div className="collab-chips">{agents.map((choice) => {
      const on = members.some((member) => member.agent === choice.id);
      return <button aria-pressed={on} className={`collab-chip${on ? " is-on" : ""}`} disabled={disabled || (!on && members.length >= max)} key={choice.id} onClick={() => toggle(choice.id)} type="button">
        {renderAvatar?.(choice.id, 16)}{choice.name}
      </button>;
    })}</div>
    {members.length > 0 && <ul className="collab-member-rows">{members.map((member) => <li key={member.agent}>
      <RunAgentFields choice={choiceOf(member.agent)} onChange={(next) => onChange(members.map((item) => item.agent === member.agent ? next : item))} renderAvatar={renderAvatar} text={text} value={member} />
    </li>)}</ul>}
  </div>;
}

/** The members a run starts with: those chosen last time, else this conversation's Agent and the next ones. */
function initialMembers(kept: readonly AgentKind[] | undefined, agents: readonly AgentChoice[], conversation: CollaborationConversation, remembered: Remembered["agents"], min: number, max: number): RunAgent[] {
  const choiceOf = (agent: AgentKind) => agents.find((choice) => choice.id === agent);
  const known = (kept ?? []).filter((agent) => choiceOf(agent));
  const ids = known.length >= min ? known.slice(0, max)
    : [conversation.agent, ...agents.map((choice) => choice.id).filter((agent) => agent !== conversation.agent)].filter((agent) => choiceOf(agent)).slice(0, min);
  return ids.map((agent) => runAgentFor(choiceOf(agent)!, conversation, remembered));
}

function DiscussionSetup(props: SetupProps) {
  const { text, agents, conversation, capabilities } = props;
  const remembered = useRef(readCollaborationChoices()).current;
  const min = capabilities?.minDiscussionMembers ?? 2;
  const max = capabilities?.maxDiscussionMembers ?? 3;
  const problem = taskProblem(props.prompt, props.promptBlocked, text);
  const [members, setMembers] = useState<RunAgent[]>(() => initialMembers(remembered.discussionMembers, agents, conversation, remembered.agents, min, max));
  const { starting, failure, start } = useStart(props.onBusy, props.onDone, text);
  const ready = !problem && members.length >= min && members.length <= max && members.every((member) => member.model) && props.connected && Boolean(props.onStartDiscussion);

  function go() {
    void start(async () => {
      await props.onStartDiscussion!({ workspacePath: conversation.workspacePath, originSessionId: conversation.sessionId, task: props.prompt.trim(), members });
      rememberChoices({ discussionMembers: members.map((member) => member.agent) }, members);
    });
  }

  return <div className="collab-form">
    <MemberPicker agents={agents} conversation={conversation} disabled={starting} max={max} members={members} min={min} onChange={setMembers} remembered={remembered.agents} renderAvatar={props.renderAvatar} text={text} />
    {problem && <p className="collab-problem" role="status">{problem}</p>}
    {failure && <p className="collab-problem" role="alert">{failure}</p>}
    <footer className="collab-foot">
      <span>{text.footDiscussion}<br />{text.discussionImpact(members.length)}</span>
      <button className="collab-go" disabled={!ready || starting} onClick={go} type="button">{starting ? text.starting : text.startDiscussion(members.length)}</button>
    </footer>
  </div>;
}

function CompetitionSetup(props: SetupProps) {
  const { text, agents, conversation, readOnly, capabilities } = props;
  const remembered = useRef(readCollaborationChoices()).current;
  const min = capabilities?.minCompetitionMembers ?? 2;
  const max = capabilities?.maxCompetitionMembers ?? 4;
  const problem = taskProblem(props.prompt, props.promptBlocked, text);
  const choiceOf = (agent: AgentKind) => agents.find((choice) => choice.id === agent);
  const [members, setMembers] = useState<RunAgent[]>(() => initialMembers(remembered.members, agents, conversation, remembered.agents, min, max));
  const judges = agents.filter((choice) => readOnly.includes(choice.id));
  const [judge, setJudge] = useState<RunAgent | null>(() => {
    if (remembered.judge === "none") return null;
    const wanted = judges.find((choice) => choice.id === remembered.judge) ?? judges.find((choice) => choice.id === conversation.agent) ?? judges[0];
    return wanted ? runAgentFor(wanted, conversation, remembered.agents, true) : null;
  });
  const [command, setCommand] = useState(remembered.checkCommand ?? "");
  const [minutes, setMinutes] = useState(remembered.checkMinutes ?? 10);
  const maxCheck = capabilities?.maxCheckTimeoutSeconds ?? 1800;
  const { starting, failure, start } = useStart(props.onBusy, props.onDone, text);
  const ready = !problem && members.length >= min && members.length <= max && members.every((member) => member.model) && (!judge || Boolean(judge.model)) && props.connected;

  function go() {
    void start(async () => {
      await props.onStartCompetition({ workspacePath: conversation.workspacePath, originSessionId: conversation.sessionId, task: props.prompt.trim(), members, checkCommand: checkOf(command, minutes, maxCheck), judge });
      rememberChoices({ members: members.map((member) => member.agent), judge: judge?.agent ?? "none", checkCommand: command.trim(), checkMinutes: minutes }, judge ? [...members, judge] : members);
    });
  }

  return <div className="collab-form">
    <MemberPicker agents={agents} conversation={conversation} disabled={starting} max={max} members={members} min={min} onChange={setMembers} remembered={remembered.agents} renderAvatar={props.renderAvatar} text={text} />
    <CheckField command={command} max={maxCheck} minutes={minutes} onCommand={setCommand} onMinutes={setMinutes} text={text} />
    <div className="collab-field">
      <span className="collab-label">{text.judge}</span>
      <span className="collab-judge">
        <select aria-label={text.judge} onChange={(event) => {
          const next = judges.find((choice) => choice.id === event.target.value);
          setJudge(next ? runAgentFor(next, conversation, remembered.agents, true) : null);
        }} value={judge?.agent ?? ""}>
          <option value="">{text.noJudge}</option>
          {judges.map((choice) => <option key={choice.id} value={choice.id}>{choice.name}</option>)}
        </select>
        {judge && <RunAgentFields bare choice={choiceOf(judge.agent)} evaluator onChange={setJudge} text={text} value={judge} />}
      </span>
      <small className="collab-note">{judges.length ? text.readOnlyNote(judges.map((choice) => choice.name).join(", ")) : text.noReadOnly}</small>
    </div>
    {problem && <p className="collab-problem" role="status">{problem}</p>}
    {failure && <p className="collab-problem" role="alert">{failure}</p>}
    <footer className="collab-foot">
      <span>{text.footCompetition}<br />{text.competitionImpact(members.length, Boolean(judge))}</span>
      <button className="collab-go" disabled={!ready || starting} onClick={go} type="button">{starting ? text.starting : text.startCompetition(members.length)}</button>
    </footer>
  </div>;
}
