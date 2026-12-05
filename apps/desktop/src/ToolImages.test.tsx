// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LocaleProvider } from "./locale";
import { MessageAttachments, ToolImages } from "./ToolImages";
import type { AttachmentSummary } from "./generated/AttachmentSummary";
import { TurnTimeline } from "./TurnTimeline";
import type { ToolImage } from "./generated/ToolImage";
import type { ReadToolImageResponse } from "./generated/ReadToolImageResponse";

const call = vi.hoisted(() => vi.fn());
vi.mock("./rpc", () => ({ callAgentd: call }));
const stored: ToolImage = { type: "stored", imageId: "image-a", mimeType: "image/png", byteLen: 8 };
const result: ReadToolImageResponse = { imageId: "image-a", mimeType: "image/png", byteLen: 8, dataBase64: "iVBORw0KGgo=" };
const create = vi.fn(() => "blob:fixture-image");
const revoke = vi.fn();
const gallery = (sessionId = "session-a") => <LocaleProvider locale="en"><ToolImages images={[stored]} sessionId={sessionId} /></LocaleProvider>;

beforeEach(() => {
  call.mockReset().mockResolvedValue(result);
  create.mockClear();
  revoke.mockClear();
  vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: create, revokeObjectURL: revoke }));
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe("recorded tool images", () => {
  it("fetches only expanded tool details and releases bytes when collapsed", async () => {
    const { container } = render(<LocaleProvider locale="en"><TurnTimeline sessionId="session-a" workspacePath="/work" onOpenReference={() => undefined} segments={[{ type: "tool", key: "t", tool: {
      id: "t", kind: "mcp", status: "completed", title: "screenshot", detail: { type: "mcp", server: "browser", tool: "screenshot", images: [stored] },
    } }]} /></LocaleProvider>);
    expect(call).not.toHaveBeenCalled();
    expect(container.querySelector("summary")?.textContent).toContain("1 image");
    const details = container.querySelector("details")!;
    details.open = true;
    fireEvent(details, new Event("toggle"));
    await screen.findByRole("button", { name: "View image 1" });
    expect(call).toHaveBeenCalledWith("session.readToolImage", { sessionId: "session-a", imageId: "image-a" });
    details.open = false;
    fireEvent(details, new Event("toggle"));
    await waitFor(() => expect(revoke).toHaveBeenCalledWith("blob:fixture-image"));
  });

  it("opens an accessible viewer and restores trigger focus on Escape", async () => {
    render(gallery());
    const trigger = await screen.findByRole("button", { name: "View image 1" });
    trigger.focus();
    fireEvent.click(trigger);
    expect(screen.getByRole("dialog", { name: "Image 1" }).getAttribute("aria-modal")).toBe("true");
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(document.activeElement).toBe(trigger);
  });

  it("reports missing and undecodable images and supports retry", async () => {
    call.mockRejectedValueOnce(new Error("missing file"));
    render(gallery());
    await screen.findByText(/may be missing or damaged/);
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    const trigger = await screen.findByRole("button", { name: "View image 1" });
    fireEvent.error(trigger.querySelector("img")!);
    expect(screen.getByText(/may be missing or damaged/)).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("does not reveal a late image response after switching sessions", async () => {
    let resolve!: (image: ReadToolImageResponse) => void;
    call.mockImplementationOnce(() => new Promise<ReadToolImageResponse>((done) => { resolve = done; }));
    const { rerender } = render(gallery());
    rerender(gallery("session-b"));
    await screen.findByRole("button", { name: "View image 1" });
    await act(async () => resolve(result));
    expect(create).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenLastCalledWith("session.readToolImage", { sessionId: "session-b", imageId: "image-a" });
  });

  it("rejects a mismatched or non-raster response before giving bytes to the browser", async () => {
    call.mockResolvedValueOnce({ ...result, mimeType: "image/svg+xml" });
    render(gallery());
    await screen.findByText(/may be missing or damaged/);
    expect(create).not.toHaveBeenCalled();
  });

  it("translates omissions without attempting an image or URL request", () => {
    render(<LocaleProvider locale="zh-Hans"><ToolImages sessionId="session-a" images={[
      { type: "unavailable", count: 1, reason: "too_large" },
      { type: "unavailable", count: 3, reason: "remote_url" },
    ]} /></LocaleProvider>);
    expect(screen.getByText(/超过 5 MiB/)).toBeTruthy();
    expect(screen.getByText(/3 张图片无法显示/)).toBeTruthy();
    expect(call).not.toHaveBeenCalled();
  });
});

describe("what a message was sent with", () => {
  const picture: AttachmentSummary = { name: "screen.png", mediaType: "image/png", sizeBytes: 8, image: stored };
  const notes: AttachmentSummary = { name: "notes.md", mediaType: "text/markdown", sizeBytes: 2048 };
  // Sent before pictures were kept: there is only its name to show.
  const old: AttachmentSummary = { name: "old.png", mediaType: "image/png", sizeBytes: 4096 };
  const sent = (attachments: AttachmentSummary[]) => <LocaleProvider locale="en"><MessageAttachments attachments={attachments} sessionId="session-a" /></LocaleProvider>;

  it("shows a kept picture as the picture, and everything else by its name", async () => {
    const { container } = render(sent([picture, notes, old]));
    const shown = await screen.findByRole("button", { name: "View screen.png" });
    expect(shown.querySelector("img")?.getAttribute("src")).toBe("blob:fixture-image");
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("session.readToolImage", { sessionId: "session-a", imageId: "image-a" });
    expect([...container.querySelectorAll(".message-attachment strong")].map((node) => node.textContent)).toEqual(["notes.md", "old.png"]);
    // The whole picture, on a tap.
    fireEvent.click(shown);
    expect(screen.getByRole("dialog", { name: "screen.png" })).toBeTruthy();
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("falls back to the name when the picture is no longer there, and draws nothing for no attachments", async () => {
    call.mockRejectedValue(new Error("missing file"));
    const { container, rerender } = render(sent([picture]));
    await waitFor(() => expect(container.querySelector(".message-attachment strong")?.textContent).toBe("screen.png"));
    expect(screen.queryByRole("button")).toBeNull();
    rerender(sent([]));
    expect(container.textContent).toBe("");
  });

  it("reads a picture only when it comes near the view", async () => {
    let seen: ((entries: Array<{ isIntersecting: boolean }>) => void) | undefined;
    vi.stubGlobal("IntersectionObserver", class { constructor(callback: typeof seen) { seen = callback; } observe() {} disconnect() {} });
    render(sent([picture]));
    expect(call).not.toHaveBeenCalled();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "View screen.png" }).disabled).toBe(true);
    await act(async () => seen?.([{ isIntersecting: true }]));
    await waitFor(() => expect(screen.getByRole("button", { name: "View screen.png" }).querySelector("img")).toBeTruthy());
    expect(call).toHaveBeenCalledTimes(1);
  });
});
