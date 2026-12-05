import { describe, expect, it } from "vitest";
import { readAgentAvatars } from "./agentAvatars";

class MemoryStorage {
  values = new Map<string, string>();
  getItem(key: string) { return this.values.get(key) ?? null; }
  setItem(key: string, value: string) { this.values.set(key, value); }
  removeItem(key: string) { this.values.delete(key); }
}
const avatar = (agent: string) => ({ agent, mimeType: "image/png", width: 64, height: 64, dataUrl: "data:image/png;base64,AAAA" });

describe("saved Agent avatars", () => {
  it("drop a removed Agent's avatar and keep the rest", () => {
    // Copilot was removed on 2026-09-23; avatars saved before then can include it.
    const storage = new MemoryStorage();
    storage.setItem("synchord.desktop.avatars.v1", JSON.stringify({ schemaVersion: 1, items: [avatar("copilot"), avatar("codex")] }));
    expect(readAgentAvatars(storage as unknown as Storage).map((item) => item.agent)).toEqual(["codex"]);
  });
});
