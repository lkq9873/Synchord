import { useCallback, useEffect, useState } from "react";

import type { ExperimentalFeature } from "./generated/ExperimentalFeature";
import type { SessionExperimentalFeaturesResponse } from "./generated/SessionExperimentalFeaturesResponse";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callSettings, useSettingsSource, type SettingsMethod, type SettingsSourceProps } from "./settingsSource";

const READ: SettingsMethod = { session: "session.experimentalFeatures.read", agent: "agent.experimentalFeatures.read", withAgent: true };
const SET: SettingsMethod = { session: "session.experimentalFeatures.set", agent: "agent.experimentalFeatures.set", withAgent: true };

/**
 * Codex's `/experimental`: the features it has in beta, each switched on or
 * off in the person's config.toml, as Codex's own command saves them -- so
 * for every Codex conversation. Read fresh on opening and after each switch;
 * a switch Codex refused leaves the reading as it was. From Codex's page in
 * Settings → Agent, the same (`agent.experimentalFeatures.*`).
 */
export function ExperimentalFeaturesDialog(props: SettingsSourceProps & { onClose: () => void }) {
  const { onClose } = props;
  const source = useSettingsSource(props);
  const text = useUiText().experimental;
  const dialogRef = useModalBehavior(true, onClose);
  const [features, setFeatures] = useState<ExperimentalFeature[]>();
  const [readFailure, setReadFailure] = useState<string>();
  const [writeFailure, setWriteFailure] = useState<string>();
  const [busy, setBusy] = useState<string>();

  const read = useCallback(async () => {
    try {
      const reply = await callSettings<SessionExperimentalFeaturesResponse>(source, READ);
      setFeatures(reply.features);
      setReadFailure(undefined);
    } catch (cause) {
      setReadFailure(String(cause));
    }
  }, [source]);
  useEffect(() => { void read(); }, [read]);

  async function toggle(name: string, enabled: boolean) {
    if (busy) return;
    setBusy(name);
    setWriteFailure(undefined);
    try {
      const reply = await callSettings<SessionExperimentalFeaturesResponse>(source, SET, { enablement: { [name]: enabled } });
      setFeatures(reply.features);
    } catch (cause) {
      setWriteFailure(String(cause));
    } finally {
      setBusy(undefined);
    }
  }

  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="experimental-dialog-title" aria-modal="true" className="rewind-dialog memories-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="experimental-dialog-title">{text.title}</h2>
        <p className="rewind-note">{text.intro}</p>
        {!features && !readFailure && <p className="rewind-note">{text.loading}</p>}
        {readFailure && !features && <p role="alert">{text.failed(readFailure)}</p>}
        {features?.length === 0 && <p className="rewind-note">{text.none}</p>}
        {features && features.length > 0 && <div className="memories-switches">
          {features.map((feature) => (
            <label className="memories-switch" key={feature.name}>
              <input checked={feature.enabled} disabled={Boolean(busy)} onChange={(event) => void toggle(feature.name, event.target.checked)} type="checkbox" />
              <span>
                <strong>{feature.displayName}{busy === feature.name && <em className="memories-saving">{text.saving}</em>}</strong>
                {feature.description && <small>{feature.description}</small>}
                {feature.announcement && <small>{feature.announcement}</small>}
                <small><code>{feature.name}</code>{feature.defaultEnabled ? ` · ${text.onByDefault}` : ""}</small>
              </span>
            </label>
          ))}
        </div>}
        {writeFailure && <p role="alert">{writeFailure}</p>}
        <div className="rewind-actions">
          <button className="button primary" onClick={onClose} type="button">{text.close}</button>
        </div>
      </div>
    </div>
  );
}
