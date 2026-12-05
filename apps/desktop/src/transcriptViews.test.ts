// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { TranscriptView } from "./desktopSettings";
import { nextTranscriptView, readTranscriptViews, TRANSCRIPT_VIEW_LIMIT, useTranscriptViews, writeTranscriptViews } from "./transcriptViews";

afterEach(() => localStorage.clear());

it("goes round the views in Claude desktop's order", () => {
  expect(nextTranscriptView("normal")).toBe("thinking");
  expect(nextTranscriptView("thinking")).toBe("verbose");
  expect(nextTranscriptView("verbose")).toBe("normal");
});

// After Claude desktop: the default is Settings › Appearance's;
// a view chosen in a conversation's menu changes that conversation alone.
describe("each conversation's transcript view", () => {
  it("is the default until one is chosen in its menu, and that one is its alone", () => {
    const { result, rerender } = renderHook(({ fallback }: { fallback: TranscriptView }) => useTranscriptViews(fallback), { initialProps: { fallback: "thinking" } });
    expect(result.current.viewOf("a")).toBe("thinking");
    act(() => result.current.choose("a", "verbose"));
    expect(result.current.viewOf("a")).toBe("verbose");
    expect(result.current.viewOf("b")).toBe("thinking");
    expect(result.current.viewOf(undefined)).toBe("thinking");
    // A new default reaches every conversation but one with its own.
    rerender({ fallback: "normal" });
    expect(result.current.viewOf("a")).toBe("verbose");
    expect(result.current.viewOf("b")).toBe("normal");
    // Kept on this computer: a window opened later reads it.
    expect(readTranscriptViews()).toEqual({ a: "verbose" });
  });

  it("drops what is not a view, and keeps the newest choices", () => {
    localStorage.setItem("synchord.transcriptViews.v1", JSON.stringify({ a: "summary", b: "normal", c: 3 }));
    expect(readTranscriptViews()).toEqual({ b: "normal" });
    localStorage.setItem("synchord.transcriptViews.v1", "not json");
    expect(readTranscriptViews()).toEqual({});
    const many = Object.fromEntries(Array.from({ length: TRANSCRIPT_VIEW_LIMIT + 5 }, (_, index) => [`s${index}`, "normal" as TranscriptView]));
    writeTranscriptViews(many);
    const read = readTranscriptViews();
    expect(Object.keys(read)).toHaveLength(TRANSCRIPT_VIEW_LIMIT);
    expect(read.s0).toBeUndefined();
    expect(read[`s${TRANSCRIPT_VIEW_LIMIT + 4}`]).toBe("normal");
  });
});
