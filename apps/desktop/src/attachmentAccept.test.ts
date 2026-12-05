import { describe, expect, it } from "vitest";

import { attachmentAccept } from "./attachmentAccept";
import type { SessionSnapshot } from "./generated/SessionSnapshot";

const snapshot = (over: Partial<SessionSnapshot>): SessionSnapshot =>
  ({ transport: "acp", acceptsImagePrompts: false, ...over }) as SessionSnapshot;

describe("what the composer offers to attach", () => {
  /**
   * Found by the combination audit that followed an earlier change: the picker keyed images
   * on the transport, and whether an Agent takes them is a property of the
   * process. ACP agents advertise `promptCapabilities.image` at initialize;
   * `agentd` refuses an image turn without it, and the refusal arrived after
   * the user had chosen a file and pressed send.
   */
  it("offers images only when this Agent said it takes them", () => {
    expect(attachmentAccept(snapshot({ acceptsImagePrompts: true }))).toContain("image/png");
    expect(attachmentAccept(snapshot({ acceptsImagePrompts: false }))).not.toContain("image/");
  });

  it("does not decide from the transport", () => {
    // An ACP session whose Agent did not advertise the capability, and a
    // native one -- both narrow, for the same reason.
    expect(attachmentAccept(snapshot({ transport: "acp" }))).not.toContain("image/");
    expect(attachmentAccept(snapshot({ transport: "native" }))).not.toContain("image/");
  });

  it("keeps the bounded text and code path open in every case", () => {
    for (const accepts of [true, false]) {
      const accept = attachmentAccept(snapshot({ acceptsImagePrompts: accepts }));
      expect(accept).toContain("text/*");
      expect(accept).toContain(".rs");
      expect(accept).toContain(".patch");
    }
  });

  it("offers text and code with no session at all", () => {
    // The picker is disabled without a session; it must still not claim images.
    expect(attachmentAccept(undefined)).toContain("text/*");
    expect(attachmentAccept(undefined)).not.toContain("image/");
  });

  it("offers Office files to every Agent and a PDF to one that reads it (G16)", () => {
    expect(attachmentAccept(snapshot({}))).toContain(".xlsx");
    expect(attachmentAccept(snapshot({}))).not.toContain(".pdf");
    expect(attachmentAccept(snapshot({ fileInputMediaTypes: ["application/pdf"] }))).toContain(".pdf");
  });
});
