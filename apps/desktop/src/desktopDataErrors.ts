export type DesktopDataIssue =
  | "tooLarge" | "unsupported" | "invalidJson" | "duplicates" | "empty"
  | "backupUnavailable" | "backupWrite" | "noBackup" | "importRestored" | "rollbackIncomplete";

/** Logic reports a stable reason; the resource layer supplies the sentence. */
export class DesktopDataError extends Error {
  constructor(readonly issue: DesktopDataIssue, options?: ErrorOptions) {
    super(issue, options);
    this.name = "DesktopDataError";
  }
}
