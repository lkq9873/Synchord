import { encryptedStore } from "./encryptedStore";
import type { TaskShelfIO, TaskShelfRecord } from "./taskShelf";

/** The Tasks page's record, in the app's own encrypted file like its drafts. */
export function createTaskShelfStore(): TaskShelfIO {
  return encryptedStore<TaskShelfRecord>({ key: "synchord.phone.task-shelf-key.v1", service: "synchord.phone.tasks",
    folder: "SynchordTasks", file: "task-shelf.aes", aad: "Synchord Android task shelf v1", limit: 64 * 1024,
    failure: () => new Error("The Tasks page's record is unavailable.") });
}
