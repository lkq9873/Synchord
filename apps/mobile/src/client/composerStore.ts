import { encryptedStore } from "./encryptedStore";
import { COMPOSER_JOURNAL_LIMIT, JournalError, type ComposerRecord, type ComposerStore } from "./composerJournal";

export function createComposerStore(): ComposerStore {
  return encryptedStore<ComposerRecord>({ key: "synchord.phone.composer-key.v1", service: "synchord.phone.composer",
    folder: "SynchordDrafts", file: "composers.aes", aad: "Synchord Android composer journal v1", limit: COMPOSER_JOURNAL_LIMIT,
    failure: (reason) => new JournalError(reason) });
}
