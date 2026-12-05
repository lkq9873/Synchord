import { encryptedStore } from "./encryptedStore";
import { RECOVERY_LIMIT, RecoveryError, type PickerCheckpoint, type PickerStore } from "./pickerRecovery";

/** Preserve the existing key, AAD and path across upgrades. */
export function createPickerStore(): PickerStore {
  return encryptedStore<PickerCheckpoint>({ key: "synchord.phone.picker-key.v1", service: "synchord.phone.picker",
    folder: "SynchordRecovery", file: "picker.aes", aad: "Synchord Android picker checkpoint v1", limit: RECOVERY_LIMIT,
    failure: (reason) => new RecoveryError(reason) });
}
