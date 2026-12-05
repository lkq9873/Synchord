import type { SharePayload } from "expo-sharing";
import { ShareError, ShareInbox, shareOwner, type ShareOwner } from "./shares";

export type CapturedShare = { id: string; payloads: SharePayload[] };
export interface ShareIntakePort { peek(): Promise<CapturedShare | undefined>; acknowledge(id: string): Promise<void>; clear(): Promise<void> }
const same = (a?: ShareOwner, b?: ShareOwner) => a?.origin === b?.origin && a?.serverId === b?.serverId && a?.deviceId === b?.deviceId;

/** One owner and one reader across effect replay and overlapping native events.
 * Only a saved receipt permits native acknowledgement; this never sends. */
export class ShareIntake {
  private enabled = false;
  private owner?: ShareOwner;
  private epoch = 0;
  private wake = false;
  private pumping?: Promise<void>;
  constructor(private readonly inbox: ShareInbox, private readonly port: ShareIntakePort) {}
  configure(owner: ShareOwner | undefined, enabled: boolean): void {
    if (this.enabled !== enabled || !same(this.owner, owner)) ++this.epoch;
    this.owner = owner && shareOwner(owner); this.enabled = enabled;
  }
  read(): Promise<void> {
    this.wake = true;
    if (this.pumping) return this.pumping;
    return this.pumping = this.pump().finally(() => {
      this.pumping = undefined;
      if (this.wake && this.enabled && this.inbox.available()) void this.read();
    });
  }
  private async pump(): Promise<void> {
    while (this.wake && this.enabled && this.inbox.available()) {
      this.wake = false;
      const epoch = this.epoch, owner = this.owner;
      try {
        const captured = await this.port.peek();
        if (epoch !== this.epoch) { this.wake = this.enabled; continue; }
        if (!captured) return;
        await this.inbox.intake(captured.id, captured.payloads, owner, async (id) => {
          if (epoch !== this.epoch) throw new ShareError("changed");
          await this.port.acknowledge(id);
        });
        // A newer Intent may have arrived during saving; acknowledge only the
        // old snapshot, then read the SDK's current one.
        this.wake = true;
      } catch (cause) {
        if (epoch !== this.epoch) { this.wake = this.enabled; continue; }
        this.wake = false;
        if (!(cause instanceof ShareError) || cause.reason === "read" || cause.reason === "invalid") this.inbox.pauseIntake();
        else this.inbox.report(cause.reason);
        return;
      }
    }
  }
}
