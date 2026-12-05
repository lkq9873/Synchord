import type { SessionSnapshot } from "./generated/SessionSnapshot";

/** Text and code the bounded attachment path accepts from every Agent. */
const TEXT_TYPES = "text/*,.md,.json,.yaml,.yml,.toml,.js,.jsx,.ts,.tsx,.css,.html,.rs,.py,.go,.java,.kt,.c,.h,.cpp,.hpp,.cs,.rb,.php,.sh,.sql,.graphql,.proto,.diff,.patch";
const IMAGE_TYPES = "image/png,image/jpeg,image/gif,image/webp";
const OFFICE_TYPES = ".docx,.xlsx,.pptx";

/**
 * What the composer's file picker offers this session.
 *
 * Images used to be offered to every ACP session, because the transport was
 * all the frontend knew. Whether an Agent takes them is a property of the
 * *process*: ACP agents advertise `promptCapabilities.image` at initialize,
 * `agentd` refuses an image turn without it, and the refusal arrived after the
 * user had chosen a file and pressed send. The same shape as an earlier change -- the
 * dialog offering what the Agent rejects, from data that already existed.
 *
 * Native Codex reports image input from its model catalog through the same
 * capability. Transport identity alone is not evidence of image support.
 */
export function attachmentAccept(snapshot: SessionSnapshot | undefined): string {
  // Office files go to every Agent, as the file or as the text Synchord
  // reads from it; a PDF only to one that reads it.
  const pdf = snapshot?.fileInputMediaTypes?.includes("application/pdf") ? ",.pdf" : "";
  return `${snapshot?.acceptsImagePrompts ? `${IMAGE_TYPES},` : ""}${TEXT_TYPES},${OFFICE_TYPES}${pdf}`;
}
