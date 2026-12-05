import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { AGENT_PRODUCT_NAMES, AgentAvatar } from "../AgentIdentity";
import { agentApprovalTitle, approvalOptionLabel } from "../agentdText";
import { ApprovalDetailView } from "../ApprovalDetailView";
import { ConversationTranscript } from "../ConversationTranscript";
import type { ApprovalResponse } from "../generated/ApprovalResponse";
import type { CancelTurnResponse } from "../generated/CancelTurnResponse";
import type { SessionEvent } from "../generated/SessionEvent";
import type { SteerTurnResponse } from "../generated/SteerTurnResponse";
import type { UserInputResponse } from "../generated/UserInputResponse";
import { Icon } from "../Icon";
import { useLocale, useUiText } from "../locale";
import type { PhonePending, PhoneSessionSummary, PhoneState } from "../phoneContract";
import { conversationTurnsFromEvents, projectRenderedTurns, type RenderedTurnCache } from "../sessionHydration";
import { UserInputDialog } from "../UserInputDialog";
import { SessionFeed, type FeedState, type FeedTransport } from "./feed";
import { ConversationSettings, SettingsChip, currentConfigOptions } from "./ConversationSettings";
import { CommandId, Gateway, PhoneRpcError, RPC_ERRORS, refusalIn } from "./gateway";
import { ImageRefused, imageForTurn, roomFor, type PickedImage } from "./images";
import { measureComposer } from "./keyboard";
import { folderName } from "./SessionList";
import type { PhoneSocket } from "./socket";
import { SubagentsPanel } from "../SubagentsPanel";
import { TasksSection } from "./TasksSection";

/** The turn still running by the record: begun and not yet ended. */
export function runningTurnId(events: readonly SessionEvent[]): string | undefined {
  const open = new Set<string>();
  for (const event of events) {
    if (!event.turnId) continue;
    if (event.event.type === "turn_started") open.add(event.turnId);
    else if (event.event.type === "turn_completed") open.delete(event.turnId);
  }
  return [...open].at(-1);
}

/** Near the end of the page: a new reply keeps it there; reading back stays put. */
function nearBottom(): boolean {
  return document.documentElement.scrollHeight - (scrollY + innerHeight) < 160;
}

export function SessionScreen({ sessionId, gateway, socket, feeds, state, pending, operations, connection, onBack }: {
  sessionId: string;
  gateway: Gateway;
  socket: PhoneSocket;
  feeds: Set<SessionFeed>;
  state?: PhoneState;
  /** This conversation's waiting approvals and questions. */
  pending: PhonePending[];
  /** The computer takes this phone's actions: its Synchord offers them and its service runs. */
  operations: boolean;
  connection?: string;
  onBack: () => void;
}) {
  const text = useUiText().phone;
  const [feed, setFeed] = useState<FeedState>({ events: [], loading: true });
  const transport = useMemo<FeedTransport>(() => ({
    get generation() { return socket.generation; },
    get open() { return socket.open; },
    watch: (sessionIds) => socket.watch(sessionIds),
    unwatch: (sessionIds) => socket.unwatch(sessionIds),
    rpc: (method, params) => gateway.rpc(method, params),
  }), [gateway, socket]);
  const feedRef = useRef<SessionFeed | undefined>(undefined);
  useEffect(() => {
    const instance = new SessionFeed(transport, sessionId, setFeed);
    feedRef.current = instance;
    feeds.add(instance);
    void instance.sync();
    return () => {
      feeds.delete(instance);
      instance.stop();
    };
  }, [feeds, sessionId, transport]);

  const summary: PhoneSessionSummary | undefined = state?.catalog?.sessions.find((item) => item.sessionId === sessionId) ?? feed.view?.session;
  const tasks = state?.tasks?.find((group) => group.sessionId === sessionId);
  const cache = useRef<RenderedTurnCache>(new Map());
  const turns = useMemo(() => projectRenderedTurns(conversationTurnsFromEvents(feed.events), feed.events, cache.current), [feed.events]);
  const activeTurnId = summary?.activeTurnId ?? runningTurnId(feed.events);
  const agent = summary?.agent;
  const agentName = agent ? AGENT_PRODUCT_NAMES[agent] : "Agent";
  const workspacePath = feed.view?.snapshot.workspacePath ?? summary?.workspacePath ?? "";
  const configOptions = useMemo(() => currentConfigOptions(feed.view, feed.events), [feed.view, feed.events]);
  const [settingsOpen, setSettingsOpen] = useState(false);

  // Opened at its end; a new reply follows only a reader already there.
  const following = useRef(true);
  useEffect(() => {
    const watch = () => { following.current = nearBottom(); };
    addEventListener("scroll", watch, { passive: true });
    return () => removeEventListener("scroll", watch);
  }, []);
  useLayoutEffect(() => {
    if (following.current) scrollTo({ top: document.documentElement.scrollHeight });
  }, [turns, pending.length]);

  const [copied, setCopied] = useState<string>();
  const copy = useCallback((key: string, content: string) => {
    void navigator.clipboard?.writeText(content).then(() => {
      setCopied(key);
      setTimeout(() => setCopied((current) => current === key ? undefined : current), 1500);
    }, () => undefined);
  }, []);
  const noReference = useCallback(() => undefined, []);

  return (
    <>
      <header className="phone-header phone-session-header">
        <button aria-label={text.session.back} className="phone-icon-button phone-back" onClick={onBack} type="button"><Icon name="chevron" size={18} /></button>
        {agent && <AgentAvatar agent={agent} size={26} />}
        <span className="phone-session-heading">
          <strong>{summary?.title || text.list.untitled}</strong>
          <small>{agentName}{summary ? ` · ${folderName(summary.workspacePath)}` : ""}</small>
        </span>
      </header>
      {connection && <p className="phone-connection" role="status">{connection}</p>}
      <main className="phone-conversation">
        {feed.view?.unavailableReason && <p className="phone-notice">{feed.view.unavailableReason}</p>}
        {feed.loading && <p className="phone-muted phone-centered" role="status">{text.session.loading}</p>}
        {feed.error && <div className="phone-error" role="alert">
          <p>{text.session.failed(feed.error)}</p>
          <button className="button secondary" onClick={() => void feedRef.current?.sync()} type="button">{text.session.retry}</button>
        </div>}
        <div className="phone-transcript workbench-shell">
          <ConversationTranscript
            activeTurnId={activeTurnId}
            agent={agent}
            agentName={agentName}
            avatar={agent ? <AgentAvatar agent={agent} className="message-avatar agent-avatar" size={20} /> : null}
            copiedMessage={copied}
            onCheckHealth={noReference}
            onCopy={copy}
            onOpenReference={noReference}
            sessionId={sessionId}
            turns={turns}
            workspacePath={workspacePath}
          />
        </div>
        {tasks && <TasksSection gateway={gateway} group={tasks} operations={operations} />}
        {/* Codex reads its children from its running app-server; the others keep them with the record. */}
        {feed.view?.snapshot.commands?.some((command) => command.action.type === "show_subagents") && (summary?.live || agent !== "codex")
          && <SubagentsSection agentName={agentName} sessionId={sessionId} />}
        {pending.map((item) => <PendingCard agentName={agentName} gateway={gateway} item={item} key={item.requestId} operations={operations} workspacePath={workspacePath} />)}
      </main>
      <Composer activeTurnId={activeTurnId} gateway={gateway} operations={operations} sessionId={sessionId} summary={summary}
        acceptsImages={Boolean(feed.view?.snapshot.acceptsImagePrompts)}
        settings={operations && <SettingsChip onOpen={() => setSettingsOpen(true)} options={configOptions} />} />
      {settingsOpen && <ConversationSettings gateway={gateway} onChanged={() => feedRef.current?.reinspect() ?? Promise.resolve()}
        onClose={() => setSettingsOpen(false)} options={configOptions} running={Boolean(activeTurnId)} sessionId={sessionId} />}
    </>
  );
}

/**
 * The conversation's subagents and each one's own conversation, as the
 * desktop's Subagents tab shows them: read through the gateway while open.
 * Their stop and words are their tasks', above.
 */
function SubagentsSection({ sessionId, agentName }: { sessionId: string; agentName: string }) {
  const text = useUiText();
  const [open, setOpen] = useState(false);
  return (
    <details className="phone-subagents" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>{text.subagents.title}</summary>
      {open && <SubagentsPanel agentName={agentName} controlsElsewhere={text.phone.session.subagentsInTasks}
        onOpenReference={() => undefined} sessionId={sessionId} workspacePath="" />}
    </details>
  );
}

function Composer({ sessionId, gateway, summary, activeTurnId, operations, acceptsImages, settings }: {
  sessionId: string;
  gateway: Gateway;
  summary?: PhoneSessionSummary;
  activeTurnId?: string;
  operations: boolean;
  /** The Agent takes images in this conversation, with a new turn. */
  acceptsImages: boolean;
  /** The model and effort, over the box. */
  settings?: ReactNode;
}) {
  const text = useUiText().phone.session;
  const locale = useLocale();
  const [prompt, setPrompt] = useState("");
  const [photos, setPhotos] = useState<PickedImage[]>([]);
  const picker = useRef<HTMLInputElement>(null);
  // A preview's address lasts as long as its photo here.
  const shown = useRef(photos);
  shown.current = photos;
  useEffect(() => () => { for (const photo of shown.current) URL.revokeObjectURL(photo.url); }, []);
  const [busy, setBusy] = useState<"send" | "stop">();
  const [error, setError] = useState<string>();
  const [sending] = useState(() => new CommandId());
  const [stopping] = useState(() => new CommandId());
  // The conversation keeps room at its end for the composer, however tall it grows.
  const footer = useRef<HTMLElement>(null);
  useEffect(() => footer.current ? measureComposer(footer.current) : undefined, [operations]);
  if (!operations) {
    return <footer className="phone-composer read-only" ref={footer}><p>{text.readOnly}</p></footer>;
  }
  const running = Boolean(activeTurnId);
  const action = running ? summary?.actions.steer : summary?.actions.start;
  const words = prompt.trim();
  // Photos go with a new turn; adding to a running one is words alone.
  const canSend = (running ? Boolean(words) && photos.length === 0 : Boolean(words) || photos.length > 0) && action?.available === true && !busy;
  const canStop = running && summary?.actions.cancel.available === true && !busy;

  async function pick(files: FileList | null) {
    const chosen = [...(files ?? [])];
    if (picker.current) picker.current.value = "";
    if (chosen.length === 0) return;
    setError(undefined);
    let read: PickedImage[] = [];
    try {
      read = await Promise.all(chosen.map((file, index) => imageForTurn(file, `${Date.now()}:${index}:${file.name}`)));
      const full = roomFor(photos, read);
      if (full) {
        for (const photo of read) URL.revokeObjectURL(photo.url);
        setError(full === "count" ? text.photosCount : text.photosTotal);
        return;
      }
      setPhotos((current) => [...current, ...read]);
    } catch (cause) {
      for (const photo of read) URL.revokeObjectURL(photo.url);
      setError(cause instanceof ImageRefused && cause.reason === "tooLarge" ? text.photoTooLarge : text.photoUnreadable);
    }
  }

  function drop(id: string) {
    setPhotos((current) => current.filter((photo) => {
      if (photo.id === id) URL.revokeObjectURL(photo.url);
      return photo.id !== id;
    }));
  }

  async function send() {
    if (!canSend) return;
    setBusy("send");
    setError(undefined);
    try {
      if (running && activeTurnId) {
        const { accepted } = await sending.run<SteerTurnResponse>(gateway, "turn.steer", { sessionId, turnId: activeTurnId, prompt: words });
        // Not taken: the words stay here, to send once the turn is seen to have ended.
        if (!accepted) { setError(text.notTaken); return; }
      } else {
        await sending.run(gateway, "turn.start", { sessionId, prompt: words, ...(photos.length ? { attachments: photos.map((photo) => photo.attachment) } : {}) });
        for (const photo of photos) URL.revokeObjectURL(photo.url);
        setPhotos([]);
      }
      setPrompt("");
    } catch (cause) {
      setError(refusalIn(locale, cause, text.outcomeUnknown));
    } finally {
      setBusy(undefined);
    }
  }

  async function stop() {
    if (!canStop || !activeTurnId) return;
    setBusy("stop");
    setError(undefined);
    try {
      const { cancelled } = await stopping.run<CancelTurnResponse>(gateway, "turn.cancel", { sessionId, turnId: activeTurnId });
      if (!cancelled) setError(text.notStopped);
    } catch (cause) {
      setError(refusalIn(locale, cause, text.outcomeUnknown));
    } finally {
      setBusy(undefined);
    }
  }

  return (
    <footer className="phone-composer" ref={footer}>
      {error && <p className="phone-error" role="alert">{error}</p>}
      {action && !action.available && action.reason && <p className="phone-muted">{action.reason}</p>}
      {running && photos.length > 0 && <p className="phone-muted">{text.photosAfterTurn}</p>}
      {settings}
      {photos.length > 0 && <ul className="phone-photos">{photos.map((photo) => (
        <li key={photo.id}>
          <img alt={photo.name} src={photo.url} />
          <button aria-label={text.removePhoto} onClick={() => drop(photo.id)} type="button"><Icon name="close" size={12} /></button>
        </li>
      ))}</ul>}
      <form onSubmit={(event) => { event.preventDefault(); void send(); }}>
        {acceptsImages && <>
          <button aria-label={text.photos} className="phone-round-button attach" disabled={busy !== undefined} onClick={() => picker.current?.click()} type="button"><Icon name="image" size={17} /></button>
          <input accept="image/*" hidden multiple onChange={(event) => void pick(event.target.files)} ref={picker} type="file" />
        </>}
        <textarea
          aria-label={text.message}
          enterKeyHint="send"
          onChange={(event) => setPrompt(event.target.value)}
          placeholder={running ? text.steer : text.message}
          rows={Math.min(5, Math.max(1, prompt.split("\n").length))}
          value={prompt}
        />
        {running && <button aria-label={text.stop} className="phone-round-button stop" disabled={!canStop} onClick={() => void stop()} type="button"><Icon name="stop" size={16} /></button>}
        <button aria-label={running ? text.steer : text.send} className="phone-round-button send" disabled={!canSend} type="submit"><Icon name="send" size={16} /></button>
      </form>
    </footer>
  );
}

function PendingCard({ item, gateway, operations, agentName, workspacePath }: {
  item: PhonePending;
  gateway: Gateway;
  operations: boolean;
  agentName: string;
  workspacePath: string;
}) {
  const text = useUiText().phone;
  const locale = useLocale();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string>();
  const [feedback, setFeedback] = useState("");
  const [asking, setAsking] = useState(false);
  const [command] = useState(() => new CommandId());

  async function respond(method: "approval.respond" | "input.respond", response: ApprovalResponse | UserInputResponse) {
    setBusy(true);
    setFailed(undefined);
    try {
      await command.run(gateway, method, { requestId: item.requestId, response });
      setAsking(false);
    } catch (cause) {
      setFailed(cause instanceof PhoneRpcError && cause.code === RPC_ERRORS.requestResolved ? text.pending.resolved : refusalIn(locale, cause, text.session.outcomeUnknown));
    } finally {
      setBusy(false);
    }
  }

  if (item.kind === "input") {
    return (
      <section className="phone-pending">
        <span className="kicker"><Icon name="message" size={13} /> {text.pending.input}</span>
        <h3 className="phone-pending-title">{item.request.title}</h3>
        {operations ? <button className="button primary phone-wide" disabled={busy} onClick={() => setAsking(true)} type="button">{text.pending.answer}</button>
          : <p className="phone-muted">{text.pending.onComputer}</p>}
        {failed && <p className="phone-error" role="alert">{failed}</p>}
        {asking && <UserInputDialog
          agentName={agentName}
          failed={Boolean(failed)}
          onAnswer={(response) => {
            // Closing the form here leaves the question for the computer too.
            if (response.action === "cancel") setAsking(false);
            else void respond("input.respond", response);
          }}
          request={item.request}
          sending={busy}
        />}
      </section>
    );
  }
  const request = item.request;
  const feedbackOption = request.detail?.feedbackOption;
  return (
    <section className="phone-pending">
      <span className="kicker"><Icon name="shield" size={13} /> {text.pending.approval}</span>
      <h3 className="phone-pending-title">{agentApprovalTitle(locale, request.title)}</h3>
      <ApprovalDetailView agentName={agentName} detail={request.detail} workspacePath={workspacePath} />
      {operations ? <>
        {feedbackOption && <label className="phone-field">
          <span>{text.pending.feedback}</span>
          <textarea onChange={(event) => setFeedback(event.target.value)} rows={2} value={feedback} />
        </label>}
        <div className="phone-actions">
          {request.options.map((option, index) => (
            <button
              className={`button ${index === 0 ? "primary" : "secondary"}`}
              disabled={busy}
              key={option.optionId}
              onClick={() => void respond("approval.respond", {
                optionId: option.optionId,
                ...(option.optionId === feedbackOption && feedback.trim() ? { feedback: feedback.trim() } : {}),
              })}
              type="button"
            >{approvalOptionLabel(locale, option.label)}</button>
          ))}
          {/* As on the desktop: no option chosen, which the Agent takes as a refusal. */}
          <button className="button ghost" disabled={busy} onClick={() => void respond("approval.respond", {})} type="button">{text.pending.cancel}</button>
        </div>
      </> : <p className="phone-muted">{text.pending.onComputer}</p>}
      {failed && <p className="phone-error" role="alert">{failed}</p>}
    </section>
  );
}
