import { useState } from "react";

import { Icon } from "./Icon";
import { useUiText } from "./locale";
import type { SetupStep } from "./setupSteps";

/**
 * The one thing a computer needs next before its Agents can be reached,
 * on the start page, with the button that does it (`setupStep`). Windows'
 * installer runs in a window of its own; this only starts it and says what
 * comes after.
 */
export function SetupGuide({ step, busy, started, failure, onInstall, onChoose, onRecheck, onUseWindows }: {
  step: SetupStep;
  /** A check of the computer, or the installer's start, is on its way. */
  busy: boolean;
  /** The installer's window was opened for this step. */
  started: boolean;
  /** Why the installer did not start, in Windows' own words. */
  failure?: string;
  onInstall: (kind: "wsl" | "distribution") => void;
  onChoose: (distro: string) => void;
  onRecheck: () => void;
  /**
   * Run the Agents on Windows itself instead, where this build carries the
   * Windows service: WSL's setup is only for a person who chose WSL.
   */
  onUseWindows?: () => void;
}) {
  const text = useUiText().setup;
  const offered = step.kind === "choose_distribution" ? step.distros : [];
  const [picked, setPicked] = useState(() => offered.find((distro) => distro.default)?.name ?? offered[0]?.name ?? "");
  const choice = offered.some((distro) => distro.name === picked) ? picked : offered[0]?.name ?? "";
  const copy = step.kind === "no_wsl_program" ? text.noWslProgram
    : step.kind === "install_wsl" ? text.installWsl
    : step.kind === "install_distribution" ? text.installDistribution
    : text.chooseDistribution;

  return <section aria-label={text.label} className="setup-guide">
    <h2><Icon name="warning" size={15} />{copy.title}</h2>
    <p>{step.kind === "choose_distribution" && step.missing ? text.chooseDistribution.missing(step.missing) : copy.body}</p>
    {(step.kind === "install_wsl" || step.kind === "install_distribution") && <p>{started ? (step.kind === "install_wsl" ? text.installWsl.started : text.installDistribution.started) : (step.kind === "install_wsl" ? text.installWsl.steps : text.installDistribution.steps)}</p>}
    {step.kind === "choose_distribution" && <div aria-label={text.chooseDistribution.title} className="setup-distributions" role="radiogroup">
      {offered.map((distro) => <label className={distro.name === choice ? "selected" : ""} key={distro.name}>
        <input checked={distro.name === choice} disabled={busy} name="setup-distribution" onChange={() => setPicked(distro.name)} type="radio" value={distro.name} />
        <strong>{distro.name}</strong>
        <small>{[distro.default ? text.defaultDistribution : undefined, distro.version > 0 ? `WSL ${distro.version}` : undefined].filter(Boolean).join(" · ")}</small>
      </label>)}
    </div>}
    {failure !== undefined && <p className="setup-guide-failure" role="alert">{text.notStarted(failure)}</p>}
    <div className="setup-guide-actions">
      {step.kind === "install_wsl" && <button className="button primary compact" disabled={busy} onClick={() => onInstall("wsl")} type="button">{text.installWsl.action}</button>}
      {step.kind === "install_distribution" && <button className="button primary compact" disabled={busy} onClick={() => onInstall("distribution")} type="button">{text.installDistribution.action}</button>}
      {step.kind === "choose_distribution" && <button className="button primary compact" disabled={busy || !choice} onClick={() => onChoose(choice)} type="button">{text.chooseDistribution.action(choice)}</button>}
      {step.kind !== "choose_distribution" && <button className="button secondary compact" disabled={busy} onClick={onRecheck} type="button">{busy ? text.checking : text.recheck}</button>}
      {onUseWindows && step.kind !== "choose_distribution" && <button className="button ghost compact" disabled={busy} onClick={onUseWindows} type="button">{text.useWindows}</button>}
    </div>
  </section>;
}
