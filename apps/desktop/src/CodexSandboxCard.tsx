import { useCallback, useEffect, useState } from "react";

import type { CodexWindowsSandboxReadiness } from "./generated/CodexWindowsSandboxReadiness";
import type { CodexWindowsSandboxSetupCompletedNotification } from "./generated/CodexWindowsSandboxSetupCompletedNotification";
import type { ReadCodexWindowsSandboxResponse } from "./generated/ReadCodexWindowsSandboxResponse";
import type { StartCodexWindowsSandboxResponse } from "./generated/StartCodexWindowsSandboxResponse";
import { InfoTip } from "./InfoTip";
import { useLocale, useUiText } from "./locale";
import { rpcFailure } from "./reviewPresentation";
import { agentdServices, callAgentd, listenAgentdNotifications } from "./rpc";
import { serviceMessage } from "./serviceText";

/** What the Windows service says where Codex is not installed there: nothing to set up. */
const NO_CODEX = "Codex is unavailable on the Windows service.";

type Setup = { phase: "starting" | "waiting" } | { phase: "done"; outcome: CodexWindowsSandboxSetupCompletedNotification["outcome"]; error?: string };

/**
 * Codex's Windows sandbox, on the Windows service alone (the `agent.codexSandbox.*`): whether it is set up, and the setup
 * Codex's own CLI offers as "Set up default sandbox (requires Administrator
 * permissions)". Synchord only starts it: Windows asks the person (UAC), and
 * the service says how it ended, after which the state is read again.
 *
 * A row of Settings → Agent → Codex. Where there is nothing to set up -- no
 * Windows service on this desktop, that service down, or no Codex there --
 * the row stays, greyed, and says why in place.
 *
 * Reading starts a Codex app-server on that side, so it is read once as the
 * row is shown, and again after a setup.
 */
export function CodexSandboxRow({ windowsService }: {
  /** The desktop carries the Windows service (Settings, Environment). */
  windowsService: boolean;
}) {
  const text = useUiText().customization.codexSandbox;
  const locale = useLocale();
  // Undefined: the front service; null: no Windows service connected.
  const [service, setService] = useState<string | null | undefined>(null);
  const [looked, setLooked] = useState(false);
  const [status, setStatus] = useState<CodexWindowsSandboxReadiness>();
  const [missing, setMissing] = useState(false);
  const [failure, setFailure] = useState<string>();
  const [setup, setSetup] = useState<Setup>();
  const said = (cause: unknown) => serviceMessage(locale, rpcFailure(cause instanceof Error ? cause.message : String(cause)).message);

  // Where the Windows service is: the one in front, or the other of two.
  useEffect(() => {
    if (!windowsService) return;
    let current = true;
    void agentdServices().then(({ dual, services }) => {
      if (!current) return;
      setLooked(true);
      const windows = services.find((entry) => entry.side === "windows");
      if (!windows || windows.state !== "connected") { setService(null); return; }
      setService(dual && !windows.primary ? windows.serviceId ?? null : undefined);
    }).catch(() => { if (current) { setLooked(true); setService(null); } });
    return () => { current = false; };
  }, [windowsService]);

  const read = useCallback(async (target: string | undefined) => {
    try {
      setStatus((await callAgentd<ReadCodexWindowsSandboxResponse>("agent.codexSandbox.readiness", {}, target)).status);
      setFailure(undefined);
    } catch (cause) {
      const message = rpcFailure(cause instanceof Error ? cause.message : String(cause)).message;
      if (message === NO_CODEX) setMissing(true);
      else setFailure(serviceMessage(locale, message));
    }
  }, [locale]);
  useEffect(() => { if (service !== null) void read(service); }, [read, service]);

  // How the setup ended: only the Windows service sends this.
  useEffect(() => {
    if (service === null) return;
    let unlisten: (() => void) | undefined;
    let current = true;
    void listenAgentdNotifications((event) => {
      if (event.method !== "agent.codexSandbox.setupCompleted") return;
      const { outcome, error } = event.params as CodexWindowsSandboxSetupCompletedNotification;
      setSetup({ phase: "done", outcome, ...(error ? { error } : {}) });
      void read(service);
    }).then((stop) => { if (current) unlisten = stop; else stop(); });
    return () => { current = false; unlisten?.(); };
  }, [read, service]);

  async function start() {
    if (service === null) return;
    setSetup({ phase: "starting" });
    setFailure(undefined);
    try {
      await callAgentd<StartCodexWindowsSandboxResponse>("agent.codexSandbox.setupStart", {}, service);
      // The completion may already have come.
      setSetup((now) => now?.phase === "done" ? now : { phase: "waiting" });
    } catch (cause) {
      setSetup(undefined);
      setFailure(said(cause));
    }
  }

  // Nothing to set up here, and why: said in place, the row greyed.
  const why = !windowsService || status === "unsupported" ? text.onlyWindows
    : looked && service === null ? text.windowsOff
    : missing ? text.noCodex : undefined;
  const busy = setup?.phase === "starting" || setup?.phase === "waiting";
  const settable = !why && (status === "notConfigured" || status === "updateRequired");
  return <li aria-label={text.title} className={`agent-page-row${why ? " is-unavailable" : ""}`} data-kind="windows_sandbox">
    <div className="agent-page-row-text">
      <strong>{text.title}</strong>
      <span className="agent-page-row-detail">{text.help}<InfoTip>{text.more}</InfoTip></span>
      {why && <span className="agent-page-row-why">{why}</span>}
      {!why && status && status !== "unsupported" && <span className="agent-page-row-detail" role="status">{text.status[status]}</span>}
      {setup?.phase === "waiting" && <span className="agent-page-row-detail" role="status">{text.waiting}</span>}
      {setup?.phase === "done" && <span className={setup.outcome === "failed" ? "connection-notice error" : "agent-page-row-detail"} role={setup.outcome === "failed" ? "alert" : "status"}>
        {setup.outcome === "succeeded" ? text.succeeded : setup.outcome === "failed" ? text.failed(setup.error ? serviceMessage(locale, setup.error) : text.noReason) : text.unknown}
      </span>}
      {failure && <span className="connection-notice error" role="alert">{failure}</span>}
    </div>
    {settable && <div className="agent-page-row-control">
      <button className="button secondary compact" disabled={busy} onClick={() => void start()} type="button">{busy ? text.settingUp : text.setUp}</button>
    </div>}
  </li>;
}
