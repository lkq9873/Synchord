/** How much of the opening line is stored as the session's title. */
const TITLE_LIMIT = 64;

/**
 * A session's name, taken from the words that opened it.
 *
 * Nothing ever wrote a title: `record_session` copies the existing one and a
 * new session's is empty, so the list fell back to the workspace name. Three
 * Codex sessions in one directory were three identical rows, and the only way
 * to tell them apart was to open each. Reported from use.
 *
 * The limit is on what is *stored*, not what is shown -- the row already
 * ellipsises to whatever the panel is wide enough for. Storing the short
 * version instead would throw away the rest before transcript search could
 * find it, to save a few dozen bytes.
 *
 * A slash command is used like any other opening line. `/context` is what that
 * conversation is about, and a session named for it is more useful than one
 * named after the folder it happens to sit in.
 */
export function sessionTitleFromPrompt(prompt: string): string {
  const collapsed = prompt.replace(/\s+/gu, " ").trim();
  if (!collapsed) return "";
  return [...collapsed].slice(0, TITLE_LIMIT).join("").trim();
}

/**
 * Whether this session still has no name of its own.
 *
 * A title the user typed is never replaced, and neither is one an earlier turn
 * already derived -- the name should be what the conversation opened with, not
 * whatever was said most recently.
 */
export function needsDerivedTitle(title: string | null | undefined): boolean {
  return !(title ?? "").trim();
}
