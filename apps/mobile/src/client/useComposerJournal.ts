import { createContext, useContext, useEffect, useMemo, useSyncExternalStore } from "react";
import { AppState } from "react-native";
import type { PhoneConnection } from "../../../../packages/phone-client/connection";
import { PhoneForms } from "../../../../packages/phone-client/forms";
import type { ShareOwner } from "./shares";
import { describeControl } from "./controlRecovery";
import { ComposerJournal, type ComposerBinding, type JournalView } from "./composerJournal";

export const ComposerJournalContext = createContext<ComposerJournal | undefined>(undefined);
const empty: JournalView = { loaded: true, saving: false };
const subscribe = () => () => {}, snapshot = () => empty;
export function useComposerForms(client: PhoneConnection, owner: ShareOwner) {
  const journal = useContext(ComposerJournalContext);
  const binding = useMemo(() => journal?.binding(owner, (record) => client.actions.restoreCommand(record), (key, intent) => describeControl(key, intent, client.snapshot().state)), [journal, client, owner.origin, owner.serverId, owner.deviceId]);
  const fallback = useMemo(() => new PhoneForms(), [client]);
  useEffect(() => {
    if (!binding) return;
    void binding.initialize();
    const changes = AppState.addEventListener("change", (state) => { if (state !== "active") void binding.flush().catch(() => undefined); });
    return () => { changes.remove(); void binding.flush().catch(() => undefined); };
  }, [binding]);
  return { binding, forms: binding?.forms ?? fallback };
}
export function useJournalView(binding?: ComposerBinding) {
  return useSyncExternalStore(binding?.subscribe ?? subscribe, binding?.snapshot ?? snapshot, binding?.snapshot ?? snapshot);
}
