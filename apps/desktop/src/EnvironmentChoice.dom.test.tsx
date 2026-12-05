// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { EnvironmentChoice } from "./EnvironmentChoice";
import { LocaleProvider } from "./locale";

afterEach(cleanup);

/** A new Windows desktop with WSL on it is asked once where its Agents run. */
it("offers Windows and WSL by name, and says which side each suits", () => {
  const onChoose = vi.fn();
  render(<LocaleProvider locale="zh-Hans"><EnvironmentChoice busy={false} onChoose={onChoose} wslName="WSL · Ubuntu" /></LocaleProvider>);
  expect(screen.getByRole("heading", { name: "Agent 在哪里运行？" })).toBeTruthy();
  expect(screen.getByRole("button", { name: /^Windows.*没用过 WSL 选这个$/ })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: /^WSL · Ubuntu.*平时在 WSL 里写代码选这个$/ }));
  expect(onChoose).toHaveBeenCalledWith("wsl");
  expect(screen.getByText("两边的项目和对话各自保留，换过去再换回来都还在。")).toBeTruthy();
});
