// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { LocaleProvider } from "./locale";
import { SetupGuide } from "./SetupGuide";
import type { SetupStep } from "./setupSteps";

afterEach(cleanup);

function show(step: SetupStep, props: Partial<Parameters<typeof SetupGuide>[0]> = {}) {
  const handlers = { onInstall: vi.fn(), onChoose: vi.fn(), onRecheck: vi.fn() };
  render(<SetupGuide busy={false} started={false} step={step} {...handlers} {...props} />);
  return handlers;
}

it("offers Windows' installer for WSL and says what follows it", () => {
  const { onInstall, onRecheck } = show({ kind: "install_wsl" });
  expect(screen.getByRole("heading", { name: "Install WSL first" })).toBeTruthy();
  expect(screen.getByText(/Windows asks for the administrator/)).toBeTruthy();
  expect(screen.getByText(/has to restart afterwards/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Install WSL" }));
  expect(onInstall).toHaveBeenCalledWith("wsl");
  fireEvent.click(screen.getByRole("button", { name: "Check again" }));
  expect(onRecheck).toHaveBeenCalled();
});

it("says the installer's window is open, or why it did not start", () => {
  show({ kind: "install_wsl" }, { started: true });
  expect(screen.getByText("The installer's window is open. When it has finished, restart the computer and open Synchord again.")).toBeTruthy();
  cleanup();
  show({ kind: "install_wsl" }, { failure: "The operation was canceled by the user." });
  expect(screen.getByRole("alert").textContent).toBe("The installer did not start. Windows said: The operation was canceled by the user.");
  cleanup();
  show({ kind: "install_wsl" }, { failure: "" });
  expect(screen.getByRole("alert").textContent).toContain("it has to be allowed");
});

it("offers a distribution where WSL has none, and nothing to install where Windows has no WSL", () => {
  const { onInstall } = show({ kind: "install_distribution" });
  fireEvent.click(screen.getByRole("button", { name: "Install Ubuntu" }));
  expect(onInstall).toHaveBeenCalledWith("distribution");
  cleanup();
  show({ kind: "no_wsl_program" });
  expect(screen.getByText(/update Windows first/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: /Install/ })).toBeNull();
  expect(screen.getByRole("button", { name: "Check again" })).toBeTruthy();
});

it("lets the person choose among the distributions, the default first in mind", () => {
  const distros = [{ name: "Debian", state: "stopped" as const, version: 2, default: false }, { name: "Ubuntu", state: "running" as const, version: 2, default: true }];
  const { onChoose } = show({ kind: "choose_distribution", distros });
  // The default is chosen until the person says otherwise.
  expect((screen.getByRole("radio", { name: /Ubuntu/ }) as HTMLInputElement).checked).toBe(true);
  expect(screen.getByRole("radio", { name: /Ubuntu/ }).closest("label")?.textContent).toContain("default · WSL 2");
  fireEvent.click(screen.getByRole("radio", { name: /Debian/ }));
  fireEvent.click(screen.getByRole("button", { name: "Use Debian and connect" }));
  expect(onChoose).toHaveBeenCalledWith("Debian");
});

it("says so when the distribution chosen before is gone, in the person's language", () => {
  render(<LocaleProvider locale="zh-Hans"><SetupGuide busy={false} onChoose={vi.fn()} onInstall={vi.fn()} onRecheck={vi.fn()} started={false}
    step={{ kind: "choose_distribution", missing: "Ubuntu-20.04", distros: [{ name: "Ubuntu", state: "stopped", version: 2, default: true }] }} /></LocaleProvider>);
  expect(screen.getByText("设置里选的发行版 Ubuntu-20.04 已经不在这台电脑上了，请另选一个。")).toBeTruthy();
  expect(screen.getByRole("button", { name: "使用 Ubuntu 并连接" })).toBeTruthy();
});
