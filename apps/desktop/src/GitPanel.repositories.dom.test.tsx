// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { GitRepositoryStatus } from "./generated/GitRepositoryStatus";

const rpc = vi.hoisted(() => ({ callAgentd: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: rpc.callAgentd }));

import { GitPanel } from "./GitPanel";

// A project of several repositories reviews each one -- its status,
// history, diffs and changes asked of that repository by name; the remote
// line and the turn's files stay the primary repository's.
const change = (path: string) => ({ path, kind: "modified" as const, staged: false, unstaged: true, status: " M" });
const api: GitRepositoryStatus = { repository: "/work/api", attachedFolders: [], name: "api", primary: true, isRepository: true, branch: "main", head: "a1", revision: "r-api", changes: [change("server.ts")] };
const web: GitRepositoryStatus = { repository: "/work/web", attachedFolders: [], name: "web", primary: false, isRepository: true, branch: "redesign", head: "b2", revision: "r-web", changes: [change("App.tsx"), change("theme.css")] };

beforeEach(() => {
  rpc.callAgentd.mockReset();
  rpc.callAgentd.mockImplementation(async (method: string, params: { repository?: string }) => {
    const target = params.repository === web.repository ? web : api;
    if (method === "git.status") return { repository: true, targetRepository: target.repository, branch: target.branch, head: target.head, revision: target.revision, changes: target.changes, repositories: [api, web] };
    if (method === "git.history") return { branches: [{ name: target.branch, head: target.head, current: true }], commits: [] };
    if (method === "git.remoteStatus") throw new Error("no remote here");
    if (method === "git.mutate") return { repository: target.repository, status: { repository: true, targetRepository: target.repository, revision: `${target.revision}-2`, changes: [], repositories: [api, web] }, summary: "Staged", undoAvailable: false };
    throw new Error(`unexpected ${method}`);
  });
});
afterEach(cleanup);

it("lists the project's repositories and reviews the one chosen by name", async () => {
  const onOpenDiff = vi.fn();
  render(<GitPanel onError={() => undefined} onOpenDiff={onOpenDiff} refreshKey={0} sessionId="s1" />);
  const repositories = await screen.findByRole("radiogroup", { name: "Repositories in this project" });
  const choices = within(repositories).getAllByRole("radio");
  expect(choices.map((choice) => choice.textContent)).toEqual(["apimainmain1", "webredesign2"]);
  expect(choices[0].getAttribute("aria-checked")).toBe("true");
  // The primary repository is asked for without a name, as the service reads one.
  expect(rpc.callAgentd).toHaveBeenCalledWith("git.status", { sessionId: "s1" });

  fireEvent.click(choices[1]);
  await screen.findByLabelText("Select App.tsx");
  expect(rpc.callAgentd).toHaveBeenCalledWith("git.status", { sessionId: "s1", repository: "/work/web" });
  expect(rpc.callAgentd).toHaveBeenCalledWith("git.history", { sessionId: "s1", repository: "/work/web" });
  expect(within(screen.getByRole("radiogroup")).getAllByRole("radio")[1].getAttribute("aria-checked")).toBe("true");

  fireEvent.click(screen.getByTitle(/^App\.tsx · /));
  expect(onOpenDiff).toHaveBeenCalledWith(expect.objectContaining({ path: "App.tsx" }), "/work/web");

  fireEvent.click(screen.getByLabelText("Select App.tsx"));
  fireEvent.click(screen.getByRole("button", { name: "Stage" }));
  fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: /stage/i }));
  await waitFor(() => expect(rpc.callAgentd).toHaveBeenCalledWith("git.mutate", expect.objectContaining({ sessionId: "s1", repository: "/work/web", expectedRevision: "r-web", kind: "stage", paths: ["App.tsx"] })));
});

it("shows no picker for a project of one repository", async () => {
  rpc.callAgentd.mockImplementation(async (method: string) => {
    if (method === "git.status") return { repository: true, branch: "main", head: "a1", revision: "r1", changes: [change("server.ts")] };
    if (method === "git.history") return { branches: [], commits: [] };
    throw new Error(`unexpected ${method}`);
  });
  render(<GitPanel onError={() => undefined} onOpenDiff={() => undefined} refreshKey={0} sessionId="s1" />);
  await screen.findByLabelText("Select server.ts");
  expect(screen.queryByRole("radiogroup")).toBeNull();
});
