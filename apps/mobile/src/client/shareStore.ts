import { encryptedStore } from "./encryptedStore";
import { SHARE_STORE_LIMIT, ShareError, type ShareRecord, type ShareStore } from "./shares";

export function createShareStore(): ShareStore {
  return encryptedStore<ShareRecord>({ key: "synchord.phone.share-key.v1", service: "synchord.phone.shares",
    folder: "SynchordShares", file: "inbox.aes", aad: "Synchord Android share inbox v1", limit: SHARE_STORE_LIMIT,
    failure: (reason) => new ShareError(reason) });
}
