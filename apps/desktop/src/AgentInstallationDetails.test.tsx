import { renderToStaticMarkup } from "react-dom/server";
import { expect, it } from "vitest";
import { AgentInstallationRow, installedComponents } from "./AgentInstallationDetails";
import type { AgentDescriptor } from "./generated/AgentDescriptor";

it("shows CLI and adapter versions independently and preserves the actual path", () => {
  const agent = { id: "codex", name: "Codex", available: true, transports: [
    { id: "acp", available: true, version: "1.10.0", path: "/home/a b/程序/codex-acp" },
    { id: "native", available: true, version: "codex-cli 0.153.4", path: "/home/a b/codex" },
  ] } as AgentDescriptor;
  const html = renderToStaticMarkup(<AgentInstallationRow agent={agent} />);
  expect(html).toContain("1.10.0");
  expect(html).toContain("codex-cli 0.153.4");
  expect(html).toContain("/home/a b/程序/codex-acp");
});

it("does not present MSP and exec as two installed copies of Muse Code", () => {
  const agent = { id: "muse", name: "Muse Code", transports: [
    { id: "msp", available: true, version: "1.0.3", path: "/home/me/muse" },
    { id: "native", available: true, version: "1.0.3", path: "/home/me/muse" },
  ] } as AgentDescriptor;
  expect(installedComponents(agent)).toHaveLength(1);
});

it("keeps a missing version unknown rather than repeating registry provenance", () => {
  const agent = { id: "grok", name: "Grok Build", available: true, path: "/home/me/grok", transports: [] } as unknown as AgentDescriptor;
  expect(renderToStaticMarkup(<AgentInstallationRow agent={agent} />)).toContain("Version not reported");
});

it("shows Antigravity's desktop server as its only component", () => {
  const agent = (available: boolean) => ({ id: "antigravity", name: "Antigravity", available, transports: [
    { id: "antigravity_server", available, ...(available ? { version: "2.19.1", path: "/home/me/.antigravity-server/bin/2.19.1/language_server" } : {}) },
  ] }) as AgentDescriptor;
  // Its CLI is not part of Synchord: no row asks for it, checks it or updates it.
  expect(installedComponents(agent(true)).map((component) => component.component)).toEqual(["server"]);
  const update = (target: string, snapshot: object = {}) => ({ snapshot: { target, phase: "idle", installationAttempted: false, ...snapshot }, connected: true, pending: false, unavailable: false, refreshFailed: false, check: () => undefined, apply: () => undefined, status: () => undefined });
  const updates = (server: object = {}) => ({ antigravity_server: update("antigravity_server", server) }) as never;

  // Installed: its version, its path, and an ordinary check.
  const installed = renderToStaticMarkup(<AgentInstallationRow agent={agent(true)} updates={updates()} />);
  expect(installed).toContain(">language server<");
  expect(installed).toContain("2.19.1");
  expect(installed).toContain("/home/me/.antigravity-server/bin/2.19.1/language_server");
  expect(installed).not.toContain(">CLI<");
  expect(installed).not.toContain("Install…");

  // Missing: said so, and the first step is to install it.
  const missing = renderToStaticMarkup(<AgentInstallationRow agent={agent(false)} updates={updates()} />);
  expect(missing).toContain("Not installed");
  expect(missing).toContain("Install…");
  const offered = renderToStaticMarkup(<AgentInstallationRow agent={agent(false)} updates={updates({ phase: "available", checkId: "c", targetVersion: "2.19.1" })} />);
  expect(offered).toContain("Install 2.19.1");
  expect(offered).toContain("about 180 MB");
  expect(offered).not.toContain("Update to 2.19.1");
});

// Every row but Antigravity's read alike, though Codex's
// program is run as an app-server. Each says how its conversations run.
it("says how each Agent's own program runs its conversations", () => {
  const row = (id: AgentDescriptor["id"], transport: string) => renderToStaticMarkup(<AgentInstallationRow agent={{ id, name: id, available: true, transports: [
    { id: transport, available: true, version: "1.0.0", path: "/bin/x" },
  ] } as AgentDescriptor} />);
  expect(row("codex", "native")).toContain("Command-line program: conversations run on its app-server");
  expect(row("codex", "native")).toContain(">CLI · app-server<");
  expect(row("claude", "native")).toContain(">CLI · stream JSON<");
  // Grok Build's ACP is its own program, not an adapter beside it.
  expect(row("grok", "acp")).toContain("conversations run on its ACP (agent stdio)");
  expect(row("grok", "acp")).toContain(">CLI · ACP<");
  expect(row("muse", "msp")).toContain(">CLI · MSP<");
  // Another Agent's ACP adapter is still that.
  expect(row("codex", "acp")).toContain(">ACP<");
  const server = row("antigravity", "antigravity_server");
  expect(server).toContain("Language server: Antigravity desktop");
  expect(server).toContain(">language server<");
  expect(server).not.toContain("Command-line program");
});

/**
 * Before Install, where it will go. The place is the
 * vendor installer's own, in the Agent's system, and nobody chooses it here;
 * a component already installed is updated where it is, and says nothing.
 */
it("says where a missing Agent will be put before it is installed", () => {
  // As agentd describes them when they are not there: Grok Build has no routes of its own.
  const agent = (id: "claude" | "grok") => ({ id, name: id, available: false, transports: id === "grok" ? [] : [{ id: "native", available: false }] }) as unknown as AgentDescriptor;
  const offer = { installerUrl: "https://claude.ai/install.sh", installerSha256: "150e3cf6", missingPrerequisites: [], requiresNode: false };
  const located = { entry: "/home/someone/.local/bin/claude", files: "/home/someone/.local/share/claude" };
  const snapshot = (extra: object) => ({ snapshot: { phase: "available", checkId: "c", targetVersion: "2.1.296", installationAttempted: false, installation: offer, ...extra }, connected: true, pending: false, unavailable: false, refreshFailed: false, check: () => undefined, apply: () => undefined, status: () => undefined });
  const claude = renderToStaticMarkup(<AgentInstallationRow agent={agent("claude")} updates={{ claude_cli: { ...snapshot({ target: "claude_cli", installLocation: located }) } } as never} />);
  expect(claude).toContain("Installs to /home/someone/.local/bin/claude, with the program&#x27;s files in /home/someone/.local/share/claude.");
  // The place is said as the service found it, in its own system's spelling, with no assumption that Windows means WSL.
  expect(claude).not.toContain("WSL");
  const grok = renderToStaticMarkup(<AgentInstallationRow agent={agent("grok")} grokUpdate={{ ...snapshot({ installLocation: { entry: "/home/someone/.grok/bin/grok", files: "/home/someone/.grok" } }) } as never} />);
  expect(grok).toContain("Installs to /home/someone/.grok/bin/grok, with the program&#x27;s files in /home/someone/.grok.");
  const installed = renderToStaticMarkup(<AgentInstallationRow agent={{ id: "claude", name: "claude", available: true, transports: [{ id: "native", available: true, version: "2.1.289" }] } as unknown as AgentDescriptor}
    updates={{ claude_cli: snapshot({ target: "claude_cli", currentVersion: "2.1.289", installLocation: located }) } as never} />);
  expect(installed).not.toContain("Installs to");
});

// Codex 18: a computer without Codex or Claude Code gets it from
// Agent updates, by its vendor's official install script; Muse Code too, by
// its launcher, and Grok Build through its own updater.
it("offers to install a missing Agent, and says what the installer is and what it lacks", () => {
  // As agentd describes a missing one: Codex and Claude Code by their one
  // route, Muse Code and Grok Build with none (Muse lists its routes only
  // where it is found; Grok Build never has).
  const agent = (id: "codex" | "claude" | "muse" | "grok", name: string) => ({ id, name, available: false, transports: id === "muse" || id === "grok" ? [] : [{ id: "native", available: false }] }) as unknown as AgentDescriptor;
  const update = (target: string, snapshot: object = {}) => ({ snapshot: { target, phase: "idle", installationAttempted: false, ...snapshot }, connected: true, pending: false, unavailable: false, refreshFailed: false, check: () => undefined, apply: () => undefined, status: () => undefined });
  const row = (id: "codex" | "claude" | "muse" | "grok", name: string, snapshot: object = {}) => renderToStaticMarkup(<AgentInstallationRow agent={agent(id, name)} updates={{ [`${id}_cli`]: update(`${id}_cli`, snapshot) } as never} />);

  // Nothing checked yet: it is not installed, and the first step installs it.
  for (const [id, name] of [["codex", "Codex"], ["claude", "Claude Code"], ["muse", "Muse Code"]] as const) {
    const missing = row(id, name);
    expect(missing).toContain("Not installed");
    expect(missing).toContain("Install…");
    expect(missing).not.toContain("Check for updates");
  }

  // The check found the official installer: the version, where it comes from, what it does.
  const offer = { installerUrl: "https://chatgpt.com/codex/install.sh", installerSha256: "150e3cf6", missingPrerequisites: [], requiresNode: false };
  const offered = row("codex", "Codex", { phase: "available", checkId: "c", targetVersion: "0.162.1", installation: offer });
  expect(offered).toContain("Install 0.162.1");
  expect(offered).toContain("Official installer: https://chatgpt.com/codex/install.sh");
  expect(offered).toContain("puts it where the vendor&#x27;s own installer would");
  expect(offered).toContain("the download can take a few minutes");
  expect(offered).not.toContain("Update to 0.162.1");
  // An update's words, about a version directory and closing sessions, are not an install's.
  expect(offered).not.toContain("switches the launch link");
  expect(offered).not.toContain("Close this Agent");

  // The installer cannot run here yet: which programs are absent, and nothing to apply.
  const lacking = row("claude", "Claude Code", { phase: "failed", issue: "unsupported_installation", installation: { ...offer, installerUrl: "https://claude.ai/install.sh", missingPrerequisites: ["curl or wget", "sha256sum"] } });
  expect(lacking).toContain("needs curl or wget, sha256sum on the Agent&#x27;s system");
  expect(lacking).not.toContain("outside the supported user paths");
  // Nothing was begun, so no update is "incomplete".
  expect(lacking).not.toContain("Update incomplete");
  expect(lacking).not.toContain("Install 0.162.1");

  // Muse Code's is its launcher, which fetches the program beside itself.
  const launcher = row("muse", "Muse Code", { phase: "available", checkId: "m", targetVersion: "1.4.6-R6000.1", installation: { ...offer, installerUrl: "https://api.meta.ai/muse-launcher.sh" } });
  expect(launcher).toContain("Install 1.4.6-R6000.1");
  expect(launcher).toContain("Official installer: https://api.meta.ai/muse-launcher.sh");

  // Grok Build's is its own updater's: the same words, and where xAI's script puts it.
  const grokUpdate = (snapshot: object = {}) => ({ ...update("grok", snapshot), snapshot: { phase: "idle", installationAttempted: false, ...snapshot } });
  const grok = (snapshot: object = {}) => renderToStaticMarkup(<AgentInstallationRow agent={agent("grok", "Grok Build")} grokUpdate={grokUpdate(snapshot) as never} />);
  expect(grok()).toContain("Not installed");
  expect(grok()).toContain("Install…");
  expect(grok()).not.toContain("Check for updates");
  const xai = grok({ phase: "available", checkId: "g", targetVersion: "1.0.52", installation: { ...offer, installerUrl: "https://x.ai/cli/install.sh" } });
  expect(xai).toContain("Install 1.0.52");
  expect(xai).toContain("Official installer: https://x.ai/cli/install.sh");
  expect(xai).toContain("~/.grok/bin");
  expect(xai).toContain("startup files are not edited");
  // An update's words, about automatic updates and closing sessions, are not an install's.
  expect(xai).not.toContain("turns off Grok Build");
  expect(xai).not.toContain("Update to 1.0.52");
  // Installed, it is updated as before.
  const installed = renderToStaticMarkup(<AgentInstallationRow agent={{ id: "grok", name: "Grok Build", available: true, transports: [{ id: "acp", available: true, version: "1.0.50" }] } as unknown as AgentDescriptor}
    grokUpdate={grokUpdate({ phase: "available", checkId: "g", currentVersion: "1.0.50", targetVersion: "1.0.52" }) as never} />);
  expect(installed).toContain("Update to 1.0.52");
  expect(installed).toContain("turns off Grok Build");

  // A component with no way to install it is only not found: a retired adapter.
  const adapter = renderToStaticMarkup(<AgentInstallationRow agent={{ id: "codex", name: "Codex", available: true, transports: [{ id: "native", available: true, version: "0.162.1" }, { id: "acp", available: false }] } as unknown as AgentDescriptor} />);
  expect(adapter).toContain("Not found");
  expect(adapter).not.toContain("Install…");
});
