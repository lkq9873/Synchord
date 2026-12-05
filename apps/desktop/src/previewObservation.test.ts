import { describe, expect, it } from "vitest";

import { applyPreviewObservation, previewStaleMessage, type ObservablePreviewTab } from "./previewObservation";

describe("preview observation", () => {
  it("establishes a baseline and marks only later revisions stale", () => {
    const baseline = applyPreviewObservation<ObservablePreviewTab>(
      [{ kind: "file", path: "README.md" }],
      [{ path: "README.md", status: "file", revision: "1:2:3" }],
    );
    expect(baseline[0].revision).toBe("1:2:3");
    expect(applyPreviewObservation(baseline, [{ path: "README.md", status: "file", revision: "1:2:3" }])[0].staleReason).toBeUndefined();
    expect(applyPreviewObservation(baseline, [{ path: "README.md", status: "file", revision: "2:3:4" }])[0].staleReason).toBe("changed");
  });

  it("keeps missing and unavailable previews visible with an honest reason", () => {
    const tabs: ObservablePreviewTab[] = [{ kind: "image", path: "image.png", revision: "old" }];
    expect(applyPreviewObservation(tabs, [{ path: "image.png", status: "missing" }])[0].staleReason).toBe("missing");
    expect(applyPreviewObservation(tabs, [{ path: "image.png", status: "unavailable" }])[0].staleReason).toBe("unavailable");
    expect(applyPreviewObservation(tabs, [{ path: "image.png", status: "directory", revision: "dir" }])[0].staleReason).toBe("unavailable");
    expect(previewStaleMessage("missing")).toContain("removed or renamed");
  });

  it("does not treat Git Diffs as ordinary file revisions", () => {
    const diff = { kind: "diff" as const, path: "README.md" };
    expect(applyPreviewObservation([diff], [{ path: "README.md", status: "missing" }])).toEqual([diff]);
  });
});
