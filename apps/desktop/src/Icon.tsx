import type { ReactNode } from "react";

/**
 * The line-art icon set, and the one component that draws it.
 *
 * It lived inside `App.tsx`, which meant every component extracted from that
 * file either went without an icon or drew its own SVG. `ConnectionDrawer` was
 * the second to hit that wall, so the set moved out rather than being copied a
 * third time. Nothing about the drawing changed.
 */

export type IconName =
  | "activity"
  | "agent"
  | "bolt"
  | "globe"
  | "window"
  | "laptop"
  | "terminal"
  | "arrowUp"
  | "history"
  | "image"
  | "check"
  | "chevron"
  | "schedule"
  | "close"
  | "command"
  | "compete"
  | "compose"
  | "copy"
  | "diff"
  | "eye"
  | "file"
  | "files"
  | "folder"
  | "folderPlus"
  | "fork"
  | "expand"
  | "fanout"
  | "gauge"
  | "grid"
  | "link"
  | "loop"
  | "message"
  | "more"
  | "pencil"
  | "plug"
  | "prompt"
  | "puzzle"
  | "queue"
  | "recipe"
  | "review"
  | "rewind"
  | "moon"
  | "panelLeft"
  | "panelRight"
  | "paperclip"
  | "plus"
  | "search"
  | "tray"
  | "send"
  | "settings"
  | "shield"
  | "shieldOff"
  | "reload"
  | "external"
  | "slash"
  | "sliders"
  | "split"
  | "stop"
  | "trash"
  | "sun"
  | "team"
  | "tree"
  | "update"
  | "user"
  | "warning"
  | "wrench"
  | "hourglass"
  | "nodes"
  | "archive"
  | "discussion"
  | "annotate"
  | "sideChat"
  | "pullRequest"
  | "branchOut"
  | "worktree"
  | "info"
  | "target"
  | "chart"
  | "hook"
  | "fileEdit"
  | "flame";

const iconPaths: Record<IconName, ReactNode> = {
  activity: <path d="M4 12h3l2-6 4 12 2-6h5" />,
  history: <><circle cx="12" cy="12" r="8.5" /><path d="M12 7v5l3 2" /></>,
  // A picture: a frame, the sun, and hills.
  image: <><rect x="3.5" y="5" width="17" height="14" rx="2" /><circle cx="9" cy="10" r="1.5" /><path d="m4 17.5 5-5 4 4 2.5-2.5 5 4.5" /></>,
  // Back along a turn: an arrow curling counter-clockwise to where it began.
  rewind: <path d="M4.5 9.5A8 8 0 1 1 5 15M4.5 4.5v5h5" />,
  globe: <><circle cx="12" cy="12" r="8.5" /><path d="M3.5 12h17M12 3.5c2.4 2.4 3.6 5.3 3.6 8.5s-1.2 6.1-3.6 8.5c-2.4-2.4-3.6-5.3-3.6-8.5S9.6 5.9 12 3.5Z" /></>,
  // Group and sort: three tracks with a handle on each, the shape every list
  // control of this kind uses, so it reads as "how this list is arranged".
  sliders: <g><path d="M4 7h6M14 7h6M4 12h10M18 12h2M4 17h3M11 17h9" /><circle cx="12" cy="7" r="1.6" /><circle cx="16" cy="12" r="1.6" /><circle cx="9" cy="17" r="1.6" /></g>,
  agent: <><rect x="5" y="7" width="14" height="11" rx="3" /><path d="M9 11h.01M15 11h.01M9 15h6M12 7V4M10 4h4" /></>,
  check: <path d="m5 12.5 4.5 4.5L19 7.5" />,
  chevron: <path d="m9 18 6-6-6-6" />,
  schedule: <><path d="M21 7.5V6a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h3.5" /><path d="M16 2v4" /><path d="M8 2v4" /><path d="M3 10h5" /><circle cx="16" cy="16" r="6" /><path d="M16 14v2l1.5 1.2" /></>,
  close: <path d="m7 7 10 10M17 7 7 17" />,
  command: <><path d="M8 9 5 12l3 3M12 16h5" /><rect x="3" y="4" width="18" height="16" rx="3" /></>,
  copy: <><rect x="8" y="8" width="11" height="11" rx="2" /><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2" /></>,
  files: <><path d="M7 3.5h7l4 4V20H7Z" /><path d="M14 3.5v4h4M4 7v13h10" /></>,
  folder: <path d="M3.5 6.5h6l2 2h9V19h-17Z" />,
  expand: <><path d="M9 4H4v5M15 4h5v5M9 20H4v-5M15 20h5v-5" /><path d="m4 9 5-5M20 9l-5-5M4 15l5 5M20 15l-5 5" /></>,
  // One prompt to several isolated sessions, and one prompt through several
  // ordered steps. Both had full-width text labels in the composer's action
  // row and nothing to fall back to when that row ran out of width.
  fanout: <><circle cx="5" cy="12" r="2" /><circle cx="19" cy="6" r="2" /><circle cx="19" cy="12" r="2" /><circle cx="19" cy="18" r="2" /><path d="M7 12h4M17 12h-6M11 12V6h6M11 12v6h6" /></>,
  recipe: <><circle cx="6" cy="12" r="2.2" /><circle cx="12" cy="12" r="2.2" /><circle cx="18" cy="12" r="2.2" /><path d="M8.2 12h1.6M14.2 12h1.6" /></>,
  more: <><circle cx="12" cy="6" r="1.2" fill="currentColor" stroke="none" /><circle cx="12" cy="12" r="1.2" fill="currentColor" stroke="none" /><circle cx="12" cy="18" r="1.2" fill="currentColor" stroke="none" /></>,
  moon: <path d="M20 15.5A8.5 8.5 0 0 1 8.5 4 8.5 8.5 0 1 0 20 15.5Z" />,
  panelLeft: <><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M9 4v16" /></>,
  panelRight: <><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M15 4v16" /></>,
  paperclip: <path d="m8.5 12.5 5.9-5.9a3 3 0 0 1 4.2 4.2l-7.7 7.7a5 5 0 0 1-7.1-7.1l7.2-7.2" />,
  plus: <path d="M12 5v14M5 12h14" />,
  send: <><path d="m4 4 16 8-16 8 3-8-3-8Z" /><path d="M7 12h13" /></>,
  settings: <><circle cx="12" cy="12" r="3" /><path d="M19.4 15a1.7 1.7 0 0 0 .34 1.88l.06.06-2.83 2.83-.06-.06a1.7 1.7 0 0 0-1.88-.34 1.7 1.7 0 0 0-1.03 1.56V21h-4v-.09A1.7 1.7 0 0 0 9 19.36a1.7 1.7 0 0 0-1.88.34l-.06.06-2.83-2.83.06-.06A1.7 1.7 0 0 0 4.63 15a1.7 1.7 0 0 0-1.56-1.03H3v-4h.09A1.7 1.7 0 0 0 4.64 9a1.7 1.7 0 0 0-.34-1.88l-.06-.06 2.83-2.83.06.06A1.7 1.7 0 0 0 9 4.63a1.7 1.7 0 0 0 1.03-1.56V3h4v.09A1.7 1.7 0 0 0 15 4.64a1.7 1.7 0 0 0 1.88-.34l.06-.06 2.83 2.83-.06.06A1.7 1.7 0 0 0 19.37 9a1.7 1.7 0 0 0 1.56 1.03H21v4h-.09A1.7 1.7 0 0 0 19.4 15Z" /></>,
  stop: <rect x="7" y="7" width="10" height="10" rx="1" />,
  // A bin: its lid and handle, the body, two slats.
  trash: <><path d="M4.5 7h15M9.5 7V5.2a1.2 1.2 0 0 1 1.2-1.2h2.6a1.2 1.2 0 0 1 1.2 1.2V7" /><path d="M6.5 7l.8 11.2A2 2 0 0 0 9.3 20h5.4a2 2 0 0 0 2-1.8L17.5 7M10.2 11v5M13.8 11v5" /></>,
  // The alert triangle, drawn for the approval dialog's escalation list: the
  // one place in the product where a line of text is a grant of access.
  warning: <><path d="M12 4.5 2.8 19.5h18.4Z" /><path d="M12 10v4.5" /><circle cx="12" cy="17.2" r=".15" /></>,
  // One function, one icon (reported 2026-09-25: the fan-out glyph stood for
  // the team, forking, parallel dispatch and the team note at once). Each of
  // these draws something that is otherwise drawn by nothing else.
  team: <><circle cx="12" cy="5.5" r="2.5" /><circle cx="5.5" cy="18.5" r="2.5" /><circle cx="18.5" cy="18.5" r="2.5" /><path d="M12 8v4M5.5 16v-2.5A1.5 1.5 0 0 1 7 12h10a1.5 1.5 0 0 1 1.5 1.5V16" /></>,
  fork: <><circle cx="6" cy="5" r="2" /><circle cx="6" cy="19" r="2" /><circle cx="18" cy="6" r="2" /><path d="M6 7v10M18 8v1.5a4.5 4.5 0 0 1-4.5 4.5H10a4 4 0 0 0-4 3" /></>,
  slash: <><rect x="3.5" y="4" width="17" height="16" rx="3" /><path d="m14 8-4 8" /></>,
  prompt: <path d="m5 7 5 5-5 5M12 17h7" />,
  shield: <><path d="M12 3.5 5 6.2v5.3c0 4.3 2.9 7.6 7 9 4.1-1.4 7-4.7 7-9V6.2Z" /><path d="m9.2 12.2 2 2 3.8-4" /></>,
  shieldOff: <><path d="M12 3.5 5 6.2v5.3c0 4.3 2.9 7.6 7 9 4.1-1.4 7-4.7 7-9V6.2Z" /><path d="m4.5 4.5 15 15" /></>,
  reload: <><path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3" /><path d="M19.5 4.5v4h-4" /></>,
  external: <><path d="M14 4.5h5.5V10" /><path d="m19.5 4.5-8 8" /><path d="M17.5 14v4.5a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1v-11a1 1 0 0 1 1-1H10" /></>,
  diff: <><path d="M6 3.5h8l4 4v13H6Z" /><path d="M14 3.5v4h4M9.5 11h5M12 8.5v5M9.5 16.5h5" /></>,
  file: <><path d="M6 3.5h8l4 4v13H6Z" /><path d="M14 3.5v4h4" /></>,
  compose: <><path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7" /><path d="M18.4 2.6a2.1 2.1 0 0 1 3 3l-9 9a2 2 0 0 1-.9.5l-2.8.8a.5.5 0 0 1-.6-.6l.8-2.8a2 2 0 0 1 .5-.9Z" /></>,
  pencil: <><path d="m4 20 1-4.5L15.5 5a2.1 2.1 0 0 1 3 0l.5.5a2.1 2.1 0 0 1 0 3L8.5 19Z" /><path d="m13.5 7 3.5 3.5" /></>,
  search: <><circle cx="10.5" cy="10.5" r="6" /><path d="m15 15 5 5" /></>,
  // A tray: a sidebar section the person keeps, apart from the folder of a project.
  tray: <><path d="M4 13.5h4.2l1.6 2.5h4.4l1.6-2.5H20" /><path d="M6.2 5h11.6L20 13.5V18a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-4.5Z" /></>,
  link: <><path d="M10 14a4 4 0 0 0 5.66 0l3-3a4 4 0 0 0-5.66-5.66l-1 1" /><path d="M14 10a4 4 0 0 0-5.66 0l-3 3a4 4 0 0 0 5.66 5.66l1-1" /></>,
  plug: <><path d="M9 3.5v4M15 3.5v4" /><path d="M6.5 7.5h11V11a5.5 5.5 0 0 1-11 0Z" /><path d="M12 16.5v4" /></>,
  puzzle: <path d="M9 5.5a2.5 2.5 0 0 1 5 0V7h3.5a1 1 0 0 1 1 1v3.5H17a2.5 2.5 0 0 0 0 5h1.5V20a1 1 0 0 1-1 1H14v-1.5a2.5 2.5 0 0 0-5 0V21H5.5a1 1 0 0 1-1-1v-3.5H6a2.5 2.5 0 0 0 0-5H4.5V8a1 1 0 0 1 1-1H9Z" />,
  wrench: <path d="M14.7 6.3a4 4 0 0 0-5.4 5l-5 5a1.8 1.8 0 0 0 2.5 2.5l5-5a4 4 0 0 0 5-5.4l-2.4 2.4-2.2-.4-.4-2.2Z" />,
  gauge: <><path d="M4.5 17a8.5 8.5 0 1 1 15 0" /><path d="m12 13 4-4.5" /><circle cx="12" cy="13" r="1.3" /></>,
  // A day-by-day usage grid: squares in rows and columns.
  grid: <><rect x="4" y="4" width="4.5" height="4.5" rx="1" /><rect x="9.75" y="4" width="4.5" height="4.5" rx="1" /><rect x="15.5" y="4" width="4.5" height="4.5" rx="1" /><rect x="4" y="9.75" width="4.5" height="4.5" rx="1" /><rect x="9.75" y="9.75" width="4.5" height="4.5" rx="1" /><rect x="15.5" y="9.75" width="4.5" height="4.5" rx="1" /><rect x="4" y="15.5" width="4.5" height="4.5" rx="1" /><rect x="9.75" y="15.5" width="4.5" height="4.5" rx="1" /><rect x="15.5" y="15.5" width="4.5" height="4.5" rx="1" /></>,
  update: <><path d="M12 4v10M7.5 10 12 14.5 16.5 10" /><path d="M5 17v2.5h14V17" /></>,
  // A person: a head over shoulders, for the user without a picture or name.
  user: <><circle cx="12" cy="8.5" r="3.5" /><path d="M5 19.5c1.2-3.3 3.9-5 7-5s5.8 1.7 7 5" /></>,
  queue: <path d="M4 7h10M4 12h10M4 17h6M17.5 14v6M14.5 17h6" />,
  split: <><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M12 4v16" /></>,
  folderPlus: <><path d="M3.5 6.5h6l2 2h9V19h-17Z" /><path d="M12 11v5M9.5 13.5h5" /></>,
  tree: <><path d="M5 4v14M5 8h4M5 15h4" /><rect x="10" y="5.5" width="10" height="5" rx="1.2" /><rect x="10" y="12.5" width="10" height="5" rx="1.2" /></>,
  review: <><rect x="5.5" y="4.5" width="13" height="16" rx="2" /><path d="M9.5 3.5h5v3h-5Z" /><path d="m9 13 2 2 4-4" /></>,
  // Collaboration's ways, as the user took them from pictures:
  // review goes back and forth between two Agents; a competition sends one
  // task three ways and keeps one, ticked.
  loop: <><circle cx="5.5" cy="12" r="2.6" /><circle cx="18.5" cy="12" r="2.6" /><path d="M7.7 7.9c2.4-2.3 6.2-2.3 8.6 0M16.3 7.9l-.2-2.4M16.3 7.9l-2.4.2M16.3 16.1c-2.4 2.3-6.2 2.3-8.6 0M7.7 16.1l.2 2.4M7.7 16.1l2.4-.2" /></>,
  compete: <><circle cx="4.8" cy="5.3" r="2.2" /><circle cx="4.8" cy="12" r="2.2" /><circle cx="4.8" cy="18.7" r="2.2" /><path d="M7.1 5.3h3.1c1.3 0 2.2.7 2.8 1.9l1.2 2.6M7.1 12h6.5M7.1 18.7h3.1c1.3 0 2.2-.7 2.8-1.9l1.2-2.6" /><circle cx="17.5" cy="12" r="3.8" /><path d="m15.8 12 1.2 1.2 2.2-2.4" /></>,
  bolt: <path d="M13 3 5.5 13.5H11L10 21l7.5-10.5H12Z" />,
  message: <path d="M5 18.5V7a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H8.5Z" />,
  eye: <><path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12Z" /><circle cx="12" cy="12" r="2.8" /></>,
  // Another app's window: a frame with its title bar.
  window: <><rect x="3.5" y="5" width="17" height="14" rx="2" /><path d="M3.5 9h17M7 7h.01M9.5 7h.01" /></>,
  // This computer (Windows), and WSL's shell: where a project's folders are.
  laptop: <><rect x="4.5" y="5" width="15" height="10.5" rx="1.6" /><path d="M2.5 19h19" /></>,
  terminal: <><rect x="3.5" y="5" width="17" height="14" rx="2" /><path d="m7.5 10 2.5 2-2.5 2M12.5 15h4" /></>,
  arrowUp: <path d="M12 19V6M6.5 11.5 12 6l5.5 5.5" />,
  sun: <><circle cx="12" cy="12" r="4" /><path d="M12 2v2M12 20v2M4.93 4.93l1.42 1.42M17.65 17.65l1.42 1.42M2 12h2M20 12h2M4.93 19.07l1.42-1.42M17.65 6.35l1.42-1.42" /></>,
  // The icons below were drawn on 2026-10-25, when the person found one icon
  // standing for several things (each says what alone has it now).
  // Background work, running or waiting: the background panel and its mark.
  hourglass: <><path d="M7 3.5h10M7 20.5h10" /><path d="M8 3.5c0 4.2 8 4.6 8 8.5s-8 4.3-8 8.5M16 3.5c0 4.2-8 4.6-8 8.5s8 4.3 8 8.5" /></>,
  // Collaboration, as a whole: the composer's menu and the panel's tab.
  nodes: <><circle cx="6" cy="7" r="2.2" /><circle cx="18" cy="7" r="2.2" /><circle cx="12" cy="18" r="2.2" /><path d="M8.2 7h7.6M7.1 8.9l3.8 7.2M16.9 8.9l-3.8 7.2" /></>,
  archive: <><rect x="3.5" y="5" width="17" height="4" rx="1" /><path d="M5 9v9.5A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5V9M10 13h4" /></>,
  // Agents talking among themselves: collaboration's discussion.
  discussion: <><path d="M4 15V6.5A1.5 1.5 0 0 1 5.5 5h9A1.5 1.5 0 0 1 16 6.5V11a1.5 1.5 0 0 1-1.5 1.5H7.5Z" /><path d="M19 9.5h.5A1.5 1.5 0 0 1 21 11v8.5l-3-2.5h-6.5A1.5 1.5 0 0 1 10 15.5V15" /></>,
  // A note on a conversation for its feedback.
  annotate: <><path d="M5 4.5h14v10l-5 5H5Z" /><path d="M14 19.5v-5h5M8.5 9h7M8.5 12.5h4" /></>,
  // A side conversation, kept apart from the one it came from.
  sideChat: <path d="M5 18.5V7a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H8Z" strokeDasharray="2.6 2.4" />,
  pullRequest: <><circle cx="6" cy="6" r="2" /><circle cx="6" cy="18" r="2" /><circle cx="18" cy="18" r="2" /><path d="M6 8v8M18 16V9a3 3 0 0 0-3-3h-4" /><path d="m13 3.5-2.5 2.5L13 8.5" /></>,
  // A conversation forked from one of its turns; a Git branch keeps `fork`.
  branchOut: <><path d="M12 20.5V13M12 13 6.5 7M12 13l5.5-6" /><path d="M6.5 11V7h4M17.5 11V7h-4" /></>,
  // Another working copy of a project's repository.
  worktree: <><path d="M7.5 9h4.5l1.5 1.5h6.5v8.5H7.5Z" /><path d="M4.5 16V5.5h4.5l1.5 1.5h3.5" /></>,
  // What an Agent says about a turn besides its reply.
  info: <><circle cx="12" cy="12" r="8.5" /><path d="M12 11v5" /><circle cx="12" cy="8" r=".7" fill="currentColor" /></>,
  // A turn an Agent began toward a goal it was given.
  target: <><circle cx="12" cy="12" r="8.5" /><circle cx="12" cy="12" r="4.5" /><circle cx="12" cy="12" r=".9" fill="currentColor" /></>,
  // Token statistics.
  chart: <path d="M4 20h16M7.5 17v-5M12 17V7M16.5 17v-8" />,
  // An Agent's hooks, among its extensions.
  hook: <><circle cx="15" cy="4.5" r="1.5" /><path d="M15 6v7.5a4.5 4.5 0 0 1-9 0v-2.5l2.5 2.5" /></>,
  // A tool that edits a file; the pencil is the rename button's.
  fileEdit: <><path d="M12 20.5H6.5v-17H13l5 5v2.5" /><path d="M13 3.5v5h5" /><path d="m13.5 20.5.6-2.6 4.8-4.8a1.3 1.3 0 0 1 1.9 1.9L16 19.9Z" /></>,
  // Uses much more: the effort's top tier and Ultra. Drawn for
  // this alone: the warning triangle is errors' and approvals', the gauge the
  // allowance's, the bolt fast mode's.
  flame: <path d="M12 3.5c.5 3-2.5 4.6-2.5 7.4A2.5 2.5 0 0 0 12 13.4c1.4 0 2.4-1 2.4-2.4 0-.9-.3-1.6-.8-2.3 2.6 1.4 4.4 4 4.4 6.9a6 6 0 0 1-12 0c0-4.6 4-6.5 6-12.1Z" />,
};

export function Icon({ name, size = 18 }: { name: IconName; size?: number }) {
  return (
    <svg aria-hidden="true" className="icon" fill="none" height={size} viewBox="0 0 24 24" width={size}>
      <g stroke="currentColor" strokeLinecap="round" strokeLinejoin="round" strokeWidth="1.7">
        {iconPaths[name]}
      </g>
    </svg>
  );
}
