import { useEffect, useState } from "react";

import type { AgentMuseMaintenance } from "./generated/AgentMuseMaintenance";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { serviceMessage } from "./serviceText";
import { callSettings, useSettingsSource, type SettingsMethod, type SettingsSourceProps } from "./settingsSource";

const READ: SettingsMethod = { session: "session.museMaintenance.read", agent: "agent.museMaintenance.read", withFolder: true };

/**
 * Muse Code's health, read only (`session.museMaintenance.read`): its
 * version, where its configuration comes from, the model's profile as Muse
 * prints it, and what could not be checked. Muse 1.4.24 has no doctor of its
 * own, so nothing here repairs or clears anything. From Muse Code's page in
 * Settings → Agent, the same in the project chosen there
 * (`agent.museMaintenance.read`), with no conversation's model to profile.
 */
export function MuseHealthDialog(props: SettingsSourceProps & { onClose: () => void }) {
  const { onClose } = props;
  const source = useSettingsSource(props);
  const text = useUiText().museHealth;
  const locale = useLocale();
  const dialogRef = useModalBehavior(true, onClose);
  // A conversation's reading names it too; the rest is alike.
  const [health, setHealth] = useState<AgentMuseMaintenance>();
  const [failure, setFailure] = useState<string>();

  useEffect(() => {
    let live = true;
    callSettings<AgentMuseMaintenance>(source, READ)
      .then((reading) => { if (live) setHealth(reading); })
      .catch((cause) => { if (live) setFailure(serviceMessage(locale, cause instanceof Error ? cause.message : String(cause))); });
    return () => { live = false; };
  }, [locale, source]);

  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="muse-health-title" aria-modal="true" className="rewind-dialog memories-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="muse-health-title">{text.title}</h2>
        <p className="rewind-note">{text.intro}</p>
        {!health && !failure && <p className="rewind-note" role="status">{text.reading}</p>}
        {failure && <p role="alert">{text.failed(failure)}</p>}
        {health && <dl className="muse-health">
          <dt>{text.version}</dt><dd>{health.version ?? text.unknown}</dd>
          {health.config && <>
            <dt>{text.config}</dt>
            <dd>
              {health.config.generation && <span>{text.generation(health.config.generation)}</span>}
              <ul>{health.config.sources.map((source) => <li key={`${source.plane}:${source.sourceClass}`}><code>{source.plane}</code> {source.sourceClass} · {source.state}</li>)}</ul>
            </dd>
          </>}
          {health.modelProfile && <>
            <dt>{text.profile(health.modelProfile.model)}</dt>
            <dd><pre className="config-import-text">{health.modelProfile.text}</pre></dd>
          </>}
        </dl>}
        {health?.note && <p className="rewind-note" role="note">{serviceMessage(locale, health.note)}</p>}
        <div className="rewind-actions">
          <button className="button primary" onClick={onClose} type="button">{text.close}</button>
        </div>
      </div>
    </div>
  );
}
