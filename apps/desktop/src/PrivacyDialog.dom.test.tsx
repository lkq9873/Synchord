// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { SessionPrivacy } from "./generated/SessionPrivacy";
import { LocaleProvider } from "./locale";
import { PrivacyDialog } from "./PrivacyDialog";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(cleanup);

let current: SessionPrivacy;
beforeEach(() => {
  vi.resetAllMocks();
  current = { signedIn: true, codingDataOptedIn: false };
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => {
    const params = raw as { codingDataOptedIn: boolean };
    if (method === "session.privacy.read") return current;
    if (method === "session.privacy.set") {
      current = { signedIn: true, codingDataOptedIn: params.codingDataOptedIn };
      return current;
    }
    throw new Error(`unexpected ${method}`);
  });
});

it("shows the account's choice, off by default, and changes it", async () => {
  render(<LocaleProvider locale="en"><PrivacyDialog onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  const box = await screen.findByRole<HTMLInputElement>("checkbox", { name: /Let SpaceXSI keep and train on my coding data/ });
  expect(box.checked).toBe(false);
  expect(screen.getByText(/applies wherever you use Grok Build/)).toBeTruthy();
  fireEvent.click(box);
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("session.privacy.set", { sessionId: "s1", codingDataOptedIn: true }));
  await waitFor(() => expect(box.checked).toBe(true));
});

it("says when there is no account to choose for, and why a change was refused", async () => {
  current = { signedIn: false, codingDataOptedIn: false };
  render(<LocaleProvider locale="zh-Hans"><PrivacyDialog onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  expect((await screen.findByRole("note")).textContent).toContain("没有用 SpaceXSI 账户登录");
  expect(screen.queryByRole("checkbox")).toBeNull();

  cleanup();
  current = { signedIn: true, codingDataOptedIn: false };
  vi.mocked(callAgentd).mockImplementation(async (method) => {
    if (method === "session.privacy.read") return current;
    throw new Error("remote RPC error -32000: xAI did not change it: Your team has Zero Data Retention.");
  });
  render(<LocaleProvider locale="en"><PrivacyDialog onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  fireEvent.click(await screen.findByRole("checkbox"));
  expect((await screen.findByRole("alert")).textContent).toBe("Not changed: xAI did not change it: Your team has Zero Data Retention.");
  expect((screen.getByRole("checkbox") as HTMLInputElement).checked).toBe(false);
});
