// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { LocaleProvider } from "./locale";
import { SessionMemoryDialog } from "./SessionMemoryDialog";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", async (original) => ({ ...await original<typeof import("./rpc")>(), callAgentd: api.call }));

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

const show = (locale: "en" | "zh-Hans" = "en") => render(<LocaleProvider locale={locale}><SessionMemoryDialog agentName="Codex" onClose={vi.fn()} sessionId="a" /></LocaleProvider>);

// A conversation's memory, read when it opens.
it("shows the summary the Agent chose, read fresh, and says what it is not", async () => {
  api.call.mockResolvedValue({ memory: { status: "available", summary: "- Prefers **short** replies" } });
  show();
  expect(await screen.findByText("short")).toBeTruthy();
  expect(screen.getByText(/not proof that every line was used/)).toBeTruthy();
  expect(api.call).toHaveBeenCalledWith("session.memory.read", { sessionId: "a" });
  fireEvent.click(screen.getByRole("button", { name: "Read again" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledTimes(2));
});

it("tells a conversation without a summary from an Agent that cannot say, each with its reason", async () => {
  api.call.mockResolvedValueOnce({ memory: { status: "empty", reason: "Memory use is off for this thread." } });
  show();
  expect(await screen.findByText("Codex has no memory summary for this conversation.")).toBeTruthy();
  expect(screen.getByText("Memory use is off for this thread.")).toBeTruthy();
  cleanup();
  api.call.mockResolvedValueOnce({ memory: { status: "unsupported", reason: "This Codex has no thread/memory/read." } });
  show("zh-Hans");
  expect(await screen.findByText("Codex 不提供对话用到的记忆。")).toBeTruthy();
  expect(screen.getByText("This Codex has no thread/memory/read.")).toBeTruthy();
});

it("says a failed read as one, never as no memory, and reads again on asking", async () => {
  api.call.mockRejectedValueOnce(new Error("session is not running"));
  api.call.mockResolvedValueOnce({ memory: { status: "available", summary: "Uses pnpm." } });
  show();
  expect((await screen.findByRole("alert")).textContent).toBe("Could not read it: session is not running");
  expect(screen.queryByText(/has no memory summary/)).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Read again" }));
  expect(await screen.findByText("Uses pnpm.")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
});
