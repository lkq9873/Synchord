// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { TurnTimeline } from "./TurnTimeline";
import { LocaleProvider } from "./locale";
import type { Locale } from "./i18n";
import type { TurnSegment } from "./sessionHydration";
import type { ToolDetail } from "./generated/ToolDetail";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));

afterEach(() => { cleanup(); vi.clearAllMocks(); });

type Media = Extract<ToolDetail, { type: "generated_media" }>;

// One-pixel PNG.
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=";
const BYTES = atob(PNG).length;

function media(status: "in_progress" | "completed" | "failed", detail: Partial<Media> = {}): TurnSegment {
  return {
    type: "tool", key: "tool:call-1",
    tool: { id: "call-1", title: "imagine: a red square", status, detail: { type: "generated_media", media: "image", ...detail } },
  };
}

function show(segments: TurnSegment[], locale: Locale = "en") {
  return render(
    <LocaleProvider locale={locale}>
      <TurnTimeline onOpenReference={() => undefined} segments={segments} sessionId="session-1" workspacePath="/w" />
    </LocaleProvider>,
  );
}

describe("what an Agent generated", () => {
  it("shows the image itself, what was asked for and where it was saved", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ imageId: "image-1", mimeType: "image/png", byteLen: BYTES, dataBase64: PNG });
    const { container } = show([media("completed", {
      prompt: "a red square", path: "/home/u/.grok/sessions/s/images/1.jpg",
      images: [{ type: "stored", imageId: "image-1", mimeType: "image/png", byteLen: BYTES }],
    })]);
    expect(screen.getByText("Generated image")).toBeTruthy();
    expect(screen.getByText("a red square")).toBeTruthy();
    expect(screen.getByText("Saved to /home/u/.grok/sessions/s/images/1.jpg")).toBeTruthy();
    // Shown at once, not behind a disclosure.
    expect(container.querySelector("details")).toBeNull();
    await waitFor(() => expect(container.querySelector(".generated-media img")).toBeTruthy());
    expect(callAgentd).toHaveBeenCalledWith("session.readToolImage", { sessionId: "session-1", imageId: "image-1" });
  });

  it("says what is being made while it runs, and when it failed", () => {
    show([media("in_progress", { prompt: "a red square" })]);
    expect(screen.getByText("Generating image…")).toBeTruthy();
    cleanup();
    show([media("failed", { prompt: "a red square" })]);
    expect(screen.getByText("Generation failed")).toBeTruthy();
  });

  it("names a video by where it was saved", () => {
    const { container } = show([media("completed", { media: "video", path: "/s/videos/3.mp4" })]);
    expect(screen.getByText("Generated video")).toBeTruthy();
    expect(screen.getByText("Saved to /s/videos/3.mp4")).toBeTruthy();
    expect(container.querySelector(".tool-images")).toBeNull();
  });

  it("speaks the reader's language", () => {
    show([media("completed", { path: "/s/images/1.jpg" })], "zh-Hans");
    expect(screen.getByText("生成的图片")).toBeTruthy();
    expect(screen.getByText("已保存到 /s/images/1.jpg")).toBeTruthy();
  });
});
