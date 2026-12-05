import { useEffect, useMemo, useRef, useState } from "react";

import { modelSelectLabel } from "../agentTransports";
import { effortsFor, firstAgent, modelsFor } from "../../../../packages/phone-client/conversationChoices";
import { useLocale, useUiText } from "../locale";
import { useModalBehavior } from "../modalBehavior";
import type { PhoneAgent, PhoneCatalog } from "../phoneContract";
import { CommandId, PhoneRpcError, RPC_ERRORS, refusalIn, type Gateway } from "./gateway";
import { folderName } from "./SessionList";

export { effortsFor, firstAgent } from "../../../../packages/phone-client/conversationChoices";

const pause = (milliseconds: number) => new Promise((resolve) => setTimeout(resolve, milliseconds));

/**
 * A new conversation from the phone, as the desktop starts one: a project the
 * computer has, an Agent, and the model, effort and approval mode where the
 * Agent lets them be chosen (nothing chosen is the Agent's own default, as on
 * the desktop). A mode without approvals is confirmed as on the desktop. The
 * first message goes once the Agent is up.
 */
export function NewConversation({ gateway, catalog, onCreated, onClose }: {
  gateway: Pick<Gateway, "rpc">;
  catalog: PhoneCatalog;
  onCreated: (sessionId: string) => void;
  onClose: () => void;
}) {
  const text = useUiText();
  const locale = useLocale();
  const words = text.phone.create;
  const dialogRef = useModalBehavior(true, onClose);
  const projects = useMemo(() => [...catalog.projects].sort((a, b) => b.lastOpenedAtUnixMs - a.lastOpenedAtUnixMs), [catalog.projects]);
  const [agents, setAgents] = useState<PhoneAgent[]>();
  const [project, setProject] = useState(projects[0]?.workspacePath ?? "");
  const [agentId, setAgentId] = useState("");
  const [model, setModel] = useState("");
  const [effort, setEffort] = useState("");
  const [mode, setMode] = useState("");
  const [acknowledged, setAcknowledged] = useState(false);
  const [prompt, setPrompt] = useState("");
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string>();
  const [creating] = useState(() => new CommandId());
  const [sending] = useState(() => new CommandId());
  /** Started already: a second tap sends the message again, into the same conversation. */
  const started = useRef<string | undefined>(undefined);

  useEffect(() => {
    let current = true;
    gateway.rpc<{ agents: PhoneAgent[] }>("agent.list", {}).then(({ agents: listed }) => {
      if (!current) return;
      setAgents(listed);
      setAgentId(firstAgent(listed, catalog)?.id ?? "");
    }, (cause) => { if (current) setFailed(refusalIn(locale, cause, text.phone.session.outcomeUnknown)); });
    return () => { current = false; };
  // eslint-disable-next-line react-hooks/exhaustive-deps -- read once, as the sheet opens
  }, [gateway]);

  const agent = agents?.find((candidate) => candidate.id === agentId);
  const models = modelsFor(agent, model);
  const efforts = agent?.launch.reasoningEffort ? effortsFor(agent, model) : [];
  const modes = agent?.permissionModes ?? [];
  const chosenMode = mode || modes[0]?.value || "";
  // Confirmed only when chosen here, as on the desktop: the Agent's default is its own.
  const dangerous = Boolean(mode && agent?.dangerousPermissionModes.includes(mode));
  const ready = Boolean(agent?.available && project && prompt.trim() && (!dangerous || acknowledged)) && !busy;

  function chooseAgent(id: string) {
    setAgentId(id);
    setModel("");
    setEffort("");
    setMode("");
    setAcknowledged(false);
  }

  async function start() {
    if (!ready || !agent) return;
    setBusy(true);
    setFailed(undefined);
    try {
      let sessionId = started.current;
      if (!sessionId) {
        ({ sessionId } = await creating.run<{ sessionId: string }>(gateway, "session.create", {
          workspacePath: project, agent: agent.id,
          ...(model ? { model } : {}), ...(effort ? { reasoningEffort: effort } : {}),
          ...(mode ? { permissionMode: mode } : {}), ...(dangerous ? { acknowledged: true } : {}),
        }));
        started.current = sessionId;
      }
      // The Agent may still be coming up: the computer says so, and the message waits a moment.
      for (let attempt = 0; ; attempt += 1) {
        try {
          await sending.run(gateway, "turn.start", { sessionId, prompt: prompt.trim() });
          break;
        } catch (cause) {
          if (!(cause instanceof PhoneRpcError && cause.code === RPC_ERRORS.capabilityUnavailable) || attempt >= 5) throw cause;
          await pause(800);
        }
      }
      onCreated(sessionId);
    } catch (cause) {
      const said = refusalIn(locale, cause, text.phone.session.outcomeUnknown);
      setFailed(started.current ? `${words.notSent} ${said}` : said);
    } finally {
      setBusy(false);
    }
  }

  const locked = busy || Boolean(started.current);
  return (
    <div className="dialog-backdrop phone-sheet-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="phone-new-conversation" aria-modal="true" className="phone-sheet" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="phone-new-conversation">{words.title}</h2>
        {projects.length === 0 ? <p className="phone-muted">{words.noProjects}</p> : !agents ? (!failed && <p className="phone-muted" role="status">{words.loading}</p>) : <>
          <label className="phone-field">
            <span>{words.project}</span>
            <select disabled={locked} onChange={(event) => setProject(event.target.value)} value={project}>
              {projects.map((item) => <option key={item.workspacePath} value={item.workspacePath}>{folderName(item.workspacePath)}</option>)}
            </select>
          </label>
          {!agents.some((candidate) => candidate.available) ? <p className="phone-muted">{words.noAgents}</p> : <>
            <label className="phone-field">
              <span>{words.agent}</span>
              <select disabled={locked} onChange={(event) => chooseAgent(event.target.value)} value={agentId}>
                {agents.map((candidate) => <option disabled={!candidate.available} key={candidate.id} value={candidate.id}>{candidate.available ? candidate.name : words.unavailable(candidate.name)}</option>)}
              </select>
            </label>
            {models.length > 0 && <label className="phone-field">
              <span>{text.workbench.model}</span>
              <select disabled={locked} onChange={(event) => { setModel(event.target.value); setEffort(""); }} value={model}>
                <option value="">{words.agentDefault}</option>
                {models.map((choice) => <option key={choice.value} title={choice.description} value={choice.value}>{modelSelectLabel(choice)}</option>)}
              </select>
              {models.find((choice) => choice.value === model)?.description && <small className="phone-muted">{models.find((choice) => choice.value === model)?.description}</small>}
            </label>}
            {efforts.length > 0 && <label className="phone-field">
              <span>{text.workbench.reasoningEffort}</span>
              <select disabled={locked} onChange={(event) => setEffort(event.target.value)} value={effort}>
                <option value="">{words.agentDefault}</option>
                {efforts.map((value) => <option key={value} value={value}>{value}</option>)}
              </select>
            </label>}
            {modes.length > 0 && <label className="phone-field">
              <span>{text.workbench.permissionMode}</span>
              <select disabled={locked} onChange={(event) => { setMode(event.target.value === modes[0].value ? "" : event.target.value); setAcknowledged(false); }} value={chosenMode}>
                {modes.map((choice) => <option key={choice.value} value={choice.value}>{choice.name}</option>)}
              </select>
            </label>}
            {dangerous && <label className="phone-acknowledge">
              <input checked={acknowledged} disabled={locked} onChange={(event) => setAcknowledged(event.target.checked)} type="checkbox" />
              <span>{text.workbench.bypassAcknowledge}</span>
            </label>}
            <label className="phone-field">
              <span>{words.message}</span>
              <textarea disabled={busy} onChange={(event) => setPrompt(event.target.value)} rows={3} value={prompt} />
            </label>
          </>}
        </>}
        {failed && <p className="phone-error" role="alert">{failed}</p>}
        <div className="phone-actions">
          <button className="button primary" disabled={!ready} onClick={() => void start()} type="button">{busy ? words.starting : words.start}</button>
          <button className="button ghost" onClick={onClose} type="button">{text.phone.settings.close}</button>
        </div>
      </div>
    </div>
  );
}
