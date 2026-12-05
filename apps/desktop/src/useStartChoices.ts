import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import type { AgentKind } from "./generated/AgentKind";
import type { ReadSessionStartOptionsParams } from "./generated/ReadSessionStartOptionsParams";
import type { ReadSessionStartOptionsResponse } from "./generated/ReadSessionStartOptionsResponse";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import type { SessionStartChoices } from "./generated/SessionStartChoices";
import type { SessionTransport } from "./generated/SessionTransport";
import { callAgentd } from "./rpc";

/**
 * The Agents whose own choices for a new conversation are asked of the
 * service (`agent.startOptions`): Claude Code's agent and output style, read
 * from its catalog in the chosen folder, Antigravity's
 * custom agents and Grok Build's agent profiles. Every other
 * Agent answers with nothing, so it is not asked.
 */
const ASKED: ReadonlySet<AgentKind> = new Set(["claude", "antigravity", "grok"]);

/** A folder still being typed is not asked about at every keystroke. */
const SETTLE_MS = 350;

/**
 * What each Agent, route and folder last answered, shared by a page's
 * readings. The Agent menu reads the other Agents' choices beside their rows;
 * one chosen there has them at once, not after a reading that would take the
 * row just clicked away, and they are read again behind it.
 */
export type StartChoicesRead = Map<string, SessionConfigOption[]>;

export interface StartChoices {
  /** The Agent's own choices for this folder, each with what is chosen as its current value. */
  options: SessionConfigOption[];
  loading: boolean;
  /** Why they could not be read; a new conversation still starts without them. */
  error?: string;
  choose(id: string, value: string): void;
  /** Read them again (after an error, or once a definition was added). */
  retry(): void;
  /**
   * Choose these as soon as the folder's choices are read: a conversation's
   * own agent, kept when a new conversation is begun from it.
   */
  preset(values: Readonly<Record<string, string>>): void;
  /** Forget what was chosen: a conversation started with it. */
  reset(): void;
  /** What `session.create` takes: only what differs from the Agent's own default. */
  selection: SessionStartChoices | undefined;
}

interface Read {
  key: string;
  options: SessionConfigOption[];
}

/**
 * A new conversation's start choices on the start page. They are asked again
 * whenever the Agent, its route or the folder changes -- another project's
 * agents and styles are not this one's -- and what was chosen goes with them.
 */
export function useStartChoices({ agent, transport, workspacePath, enabled, known }: {
  agent: AgentKind;
  /** The route chosen; none for an Agent that lists none to choose (Grok Build), as `session.create` takes it. */
  transport?: SessionTransport;
  workspacePath: string;
  /** The start page is shown and the service connected. */
  enabled: boolean;
  /** The page's other readings, where it has several. */
  known?: StartChoicesRead;
}): StartChoices {
  const folder = workspacePath.trim();
  const asked = enabled && ASKED.has(agent) && folder.length > 0;
  const key = asked ? `${agent}\u0000${transport ?? ""}\u0000${folder}` : "";
  const [read, setRead] = useState<Read>();
  const [failure, setFailure] = useState<{ key: string; message: string }>();
  const [chosen, setChosen] = useState<{ key: string; values: Record<string, string> }>({ key: "", values: {} });
  const [attempt, setAttempt] = useState(0);
  const presetRef = useRef<Record<string, string> | undefined>(undefined);

  useEffect(() => {
    if (!key) return;
    let current = true;
    const timer = setTimeout(() => {
      const params: ReadSessionStartOptionsParams = { agent, workspacePath: folder, ...(transport ? { transport } : {}) };
      callAgentd<ReadSessionStartOptionsResponse>("agent.startOptions", params).then((response) => {
        if (!current) return;
        // An answer without any is none, not a page that stops drawing.
        known?.set(key, response.options ?? []);
        setRead({ key, options: response.options ?? [] });
        setFailure(undefined);
        const preset = presetRef.current;
        presetRef.current = undefined;
        setChosen((previous) => ({ key, values: { ...(previous.key === key ? previous.values : {}), ...listed(response.options, preset) } }));
      }, (cause: unknown) => {
        if (!current) return;
        setFailure({ key, message: cause instanceof Error ? cause.message : String(cause) });
      });
    }, SETTLE_MS);
    return () => { current = false; clearTimeout(timer); };
    // `agent`, `transport` and `folder` are what `key` is made of.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, attempt]);

  // Before its paint: a choice made beside an Agent not yet chosen shows as chosen at once.
  useLayoutEffect(() => {
    const before = key ? known?.get(key) : undefined;
    const preset = presetRef.current;
    if (!before || !preset) return;
    presetRef.current = undefined;
    setChosen((previous) => ({ key, values: { ...(previous.key === key ? previous.values : {}), ...listed(before, preset) } }));
    // Once as the key changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);

  // A reading that failed shows none, not the last one's.
  const reported = useMemo(() => read?.key === key ? read.options : failure?.key === key ? [] : known?.get(key) ?? [], [read, key, failure, known]);
  const values = chosen.key === key ? chosen.values : {};
  const options = useMemo(() => reported.map((option) => option.id in values
    ? { ...option, currentValue: values[option.id] }
    : option), [reported, values]);
  const selection = useMemo(() => startSelection(reported, values), [reported, values]);
  const choose = useCallback((id: string, value: string) => {
    setChosen((previous) => ({ key, values: { ...(previous.key === key ? previous.values : {}), [id]: value } }));
  }, [key]);
  const retry = useCallback(() => { setFailure(undefined); setAttempt((count) => count + 1); }, []);
  const preset = useCallback((next: Readonly<Record<string, string>>) => { presetRef.current = { ...next }; }, []);
  const reset = useCallback(() => setChosen({ key: "", values: {} }), []);

  return {
    options,
    loading: Boolean(key) && read?.key !== key && !known?.has(key) && failure?.key !== key,
    error: failure?.key === key ? failure.message : undefined,
    choose,
    retry,
    preset,
    reset,
    selection,
  };
}

/** The preset values this folder's catalog lists; an agent it lacks is not chosen. */
function listed(options: readonly SessionConfigOption[], preset: Readonly<Record<string, string>> | undefined): Record<string, string> {
  const kept: Record<string, string> = {};
  for (const [id, value] of Object.entries(preset ?? {})) {
    if (options.some((option) => option.id === id && option.choices.some((choice) => choice.value === value))) kept[id] = value;
  }
  return kept;
}

/**
 * The choices `session.create` is given. An agent is named only when one other
 * than Claude Code's own Default is chosen, and a style only when it differs
 * from the style the folder already uses: what is left out follows the
 * Agent's own settings, as the contract asks.
 */
export function startSelection(reported: readonly SessionConfigOption[], values: Readonly<Record<string, string>>): SessionStartChoices | undefined {
  const selection: SessionStartChoices = {};
  const differs = (id: string) => {
    const option = reported.find((candidate) => candidate.id === id);
    const value = values[id];
    return option && value !== undefined && value !== option.currentValue && option.choices.some((choice) => choice.value === value) ? value : undefined;
  };
  const agentVariant = differs("agent_variant");
  if (agentVariant) selection.agentVariant = agentVariant;
  // Grok Build's profile: a name other than its configured one (empty is that one, never sent).
  const agentProfile = differs("agent_profile");
  if (agentProfile) selection.agentProfile = agentProfile;
  const outputStyle = differs("output_style");
  if (outputStyle) selection.outputStyle = outputStyle;
  return Object.keys(selection).length > 0 ? selection : undefined;
}
