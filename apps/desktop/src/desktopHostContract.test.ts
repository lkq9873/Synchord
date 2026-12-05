import { describe, expect, it } from "vitest";
import { PHONE_LOCAL_COMMANDS } from "./phoneContract";

import {
  DESKTOP_COMMANDS,
  DESKTOP_EVENTS,
  DesktopHostUnavailable,
  SURFACE_COMMANDS,
  SURFACE_EVENTS,
  type DesktopCommand,
  type DesktopEvent,
  type DesktopSurface,
} from "./desktopHostContract";

const SURFACES: DesktopSurface[] = ["workbench", "companion"];

/**
 * Who is allowed to do what, asserted rather than assumed.
 *
 * The previous host drew this line in a comment and one constant: `agentd`
 * events were emitted to the `main` window only, because broadcasting handed
 * the companion every prompt, message chunk and reverse approval request. The
 * companion exists to read a small status projection precisely so it does not
 * need session data.
 */
describe("what each window is allowed to do", () => {
  it("keeps phone pairing, configuration, device administration and status on the workbench", () => {
    for (const command of PHONE_LOCAL_COMMANDS) {
      expect(SURFACE_COMMANDS.workbench).toContain(command);
      expect(SURFACE_COMMANDS.companion).not.toContain(command);
    }
    expect(SURFACE_EVENTS.workbench).toContain("phone-status");
    expect(SURFACE_EVENTS.companion).not.toContain("phone-status");
  });
  it("lets only the workbench drive or answer agentd", () => {
    const sessionCommands: DesktopCommand[] = [
      "connectAgentd",
      "disconnectAgentd",
      "callAgentd",
      "respondAgentdRequest",
    ];
    for (const command of sessionCommands) {
      expect(SURFACE_COMMANDS.workbench).toContain(command);
      expect(SURFACE_COMMANDS.companion, `the companion can ${command}`).not.toContain(command);
    }
  });

  /**
   * The companion may ask for a reply, an approval's answer or files in a
   * composer, but only of the workbench: the host passes each
   * request on, and the workbench decides it as its own.
   */
  it("lets the companion ask the workbench, which alone hears what it asks", () => {
    for (const command of ["companionReply", "companionAnswerApproval", "companionDropFiles"] as DesktopCommand[]) {
      expect(SURFACE_COMMANDS.companion).toContain(command);
    }
    for (const event of ["companion-reply", "companion-answer-approval", "companion-drop-files"] as DesktopEvent[]) {
      expect(SURFACE_EVENTS.workbench).toContain(event);
      expect(SURFACE_EVENTS.companion).not.toContain(event);
    }
  });

  it("sends session traffic to the workbench alone", () => {
    const sessionEvents: DesktopEvent[] = ["agentd-request", "agentd-notification", "agentd-exit", "agentd-stderr"];
    for (const event of sessionEvents) {
      expect(SURFACE_EVENTS.workbench).toContain(event);
      expect(SURFACE_EVENTS.companion, `the companion hears ${event}`).not.toContain(event);
    }
  });

  /**
   * The vendors' web apps moved into the workbench's panel. Placing and
   * closing them is the workbench's; the companion has no business with them.
   */
  it("lets only the workbench place the web apps", () => {
    for (const command of ["webAppList", "webAppSetBounds", "webAppNavigate", "webAppOpenExternal", "webAppClose"] as DesktopCommand[]) {
      expect(SURFACE_COMMANDS.workbench).toContain(command);
      expect(SURFACE_COMMANDS.companion).not.toContain(command);
    }
    expect(SURFACE_EVENTS.workbench).toContain("web-app-state");
    expect(SURFACE_EVENTS.companion).not.toContain("web-app-state");
  });

  /** The user's own web pages are panel tabs too. */
  it("lets only the workbench open and place the user's web pages", () => {
    for (const command of ["webPageList", "webPageOpen", "webPageSetBounds", "webPageLoad", "webPageNavigate", "webPageOpenExternal", "webPageClose"] as DesktopCommand[]) {
      expect(SURFACE_COMMANDS.workbench).toContain(command);
      expect(SURFACE_COMMANDS.companion).not.toContain(command);
    }
    for (const event of ["web-page-state", "web-page-opened"] as DesktopEvent[]) {
      expect(SURFACE_EVENTS.workbench).toContain(event);
      expect(SURFACE_EVENTS.companion).not.toContain(event);
    }
  });

  it("names every command and event in the allow-lists it declares", () => {
    for (const surface of SURFACES) {
      for (const command of SURFACE_COMMANDS[surface]) expect(DESKTOP_COMMANDS).toContain(command);
      for (const event of SURFACE_EVENTS[surface]) expect(DESKTOP_EVENTS).toContain(event);
    }
  });

  /**
   * A command that no surface may invoke is dead weight in the host, and a
   * command missing from the name list cannot be validated at the boundary at
   * all. Both are the kind of drift that goes unnoticed until a window quietly
   * gains access it was never meant to have.
   */
  it("gives every declared command an owner", () => {
    const owned = new Set(SURFACES.flatMap((surface) => SURFACE_COMMANDS[surface]));
    for (const command of DESKTOP_COMMANDS) expect([...owned], `${command} has no surface`).toContain(command);
  });
});

describe("an unavailable action", () => {
  it("says which host could not do it, and why that is not a failure to hide", () => {
    expect(new DesktopHostUnavailable("webAppList", "absent").message).toContain("needs the Synchord desktop host");
    expect(new DesktopHostUnavailable("webAppList", "electron").message).toContain("not implemented by the electron");
    expect(new DesktopHostUnavailable("webAppList", "electron").command).toBe("webAppList");
  });
});
