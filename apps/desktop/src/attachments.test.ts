// @vitest-environment jsdom
import { describe, expect, it } from "vitest";

import { attachmentsFromFiles, formatAttachmentSize } from "./attachments";

describe("attachments", () => {
  it("reads bounded text attachments into Synchord wire content", async () => {
    const file = new File(["hello"], "notes.md", { type: "text/markdown", lastModified: 1 });
    const attachments = await attachmentsFromFiles([file], [], false);
    expect(attachments[0]?.wire).toEqual({
      type: "text",
      name: "notes.md",
      media_type: "text/markdown",
      text: "hello",
    });
    expect(formatAttachmentSize(attachments[0]?.summary.sizeBytes ?? 0)).toBe("5 B");
  });

  it("rejects credential-shaped files, and images where the Agent takes none", async () => {
    await expect(attachmentsFromFiles([
      new File(["SECRET=x"], ".env", { type: "text/plain" }),
    ], [], true)).rejects.toThrow("credential-shaped");
    await expect(attachmentsFromFiles([
      new File(["image"], "shot.png", { type: "image/png" }),
    ], [], false)).rejects.toThrow("does not take images");
    const [image] = await attachmentsFromFiles([new File(["image"], "shot.png", { type: "image/png" })], [], true);
    expect(image?.wire).toEqual({ type: "image", name: "shot.png", media_type: "image/png", data_base64: btoa("image") });
  });

  it("sends a PDF only to an Agent that reads one, and an Office file to any, as text where it must", async () => {
    const pdf = () => new File(["%PDF-1.4"], "paper.pdf", { type: "", lastModified: 1 });
    const claude = { agentName: "Claude Code", native: ["application/pdf"] };
    const [read] = await attachmentsFromFiles([pdf()], [], true, claude);
    expect(read?.wire).toEqual({ type: "file", name: "paper.pdf", media_type: "application/pdf", data_base64: btoa("%PDF-1.4") });
    expect(read?.summary.readAsText).toBeUndefined();
    await expect(attachmentsFromFiles([pdf()], [], true, { agentName: "Codex", native: [] }))
      .rejects.toThrow("paper.pdf was not attached: Codex cannot read a PDF. Claude Code and Antigravity can.");
    // A workbook goes to Claude Code too, marked as the text Synchord reads.
    const [book] = await attachmentsFromFiles([new File(["PK"], "Book.XLSX", { type: "" })], [], true, claude);
    expect(book?.wire).toMatchObject({ type: "file", media_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" });
    expect(book?.summary.readAsText).toBe(true);
    // Larger than a file may be.
    const large = new File([new Uint8Array(8 * 1024 * 1024 + 1)], "big.docx");
    await expect(attachmentsFromFiles([large], [], true, claude)).rejects.toThrow("big.docx exceeds the 8 MiB file limit.");
  });
});
