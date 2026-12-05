import { NativeModules } from "react-native";
import { ShareError } from "./shares";
import type { CapturedShare, ShareIntakePort } from "./shareIntake";

export function readCapturedShare(raw: unknown): CapturedShare | undefined {
  if (raw == null) return;
  const value = raw as CapturedShare;
  if (!value || typeof value.id !== "string" || !/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(value.id)
    || !Array.isArray(value.payloads) || !value.payloads.length || value.payloads.length > 9) throw new ShareError("read");
  // The inbox validates supported payloads and combined prompt/image bounds.
  // Do not carry native/vendor extras (including URI jobs) into its journal.
  return { id: value.id, payloads: value.payloads.map((item) => ({ value: item?.value, shareType: item?.shareType, mimeType: item?.mimeType })) };
}
const bounded = async <T,>(work: Promise<T>): Promise<T> => {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try { return await Promise.race([work, new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new ShareError("read")), 20000); })]); }
  finally { clearTimeout(timer); }
};
// A timed-out provider read retains its underlying lease. Further foreground
// callbacks cannot queue unbounded native provider work while it is hung.
let reading = false;
function control() {
  const native = NativeModules.SynchordShareIntake;
  if (!["peek", "acknowledge", "clear"].every((method) => typeof native?.[method] === "function")) throw new ShareError("read");
  return native;
}
export const nativeShareIntake: ShareIntakePort = {
  peek: async () => {
    if (reading) throw new ShareError("read");
    const native = control(); reading = true;
    const work = Promise.resolve().then(() => native.peek()).finally(() => { reading = false; });
    return readCapturedShare(await bounded(work));
  },
  acknowledge: (id) => bounded(Promise.resolve().then(() => control().acknowledge(id))),
  clear: () => bounded(Promise.resolve().then(() => control().clear())),
};
