import { createContext, useContext, useEffect, useSyncExternalStore } from "react";
import { AppState } from "react-native";
import type { PickerRecovery } from "./pickerRecovery";

export const PickerRecoveryContext = createContext<PickerRecovery | undefined>(undefined);
export const usePickerRecovery = () => useContext(PickerRecoveryContext);
const emptySubscribe = () => () => {}, emptySnapshot = () => undefined;
export function usePickerView() {
  const recovery = usePickerRecovery();
  return useSyncExternalStore(recovery?.subscribe ?? emptySubscribe, recovery?.snapshot ?? emptySnapshot, recovery?.snapshot ?? emptySnapshot);
}
export function usePickerResume(recovery: PickerRecovery) {
  useEffect(() => {
    void recovery.initialize();
    const subscription = AppState.addEventListener("change", (state) => { if (state === "active") void recovery.resume(); });
    return () => subscription.remove();
  }, [recovery]);
}
