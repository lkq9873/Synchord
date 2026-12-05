import { describe, expect, it } from "vitest";

import { DOCUMENT_PREVIEW_TEXT, SIDE_SERVICE_TEXT, commandOutputText, documentPreviewError, savedSidesBlockingDelete, sideServiceText } from "./agentdText";
import { AGENT_MEMORY_STATUS, NATIVE_HISTORY_TEXT, nativeHistoryText, SUBAGENT_PREVIEW_TEXT, subagentPreviewReason, FOUND_IN_FOLDER, AGENT_APPROVAL_TITLES, AGENT_COMMAND_TEXT, AGENT_FORM_TEXT, AGENT_NOTICE_TEXT, APPROVAL_OPTION_TEXT, DESKTOP_TOOL_LINES, DESKTOP_TOOL_TITLES, EXTENSION_DETAIL_TEXT, EXTENSION_REFUSAL_TEXT, QUOTA_WINDOW_TEXT, STILL_REFRESHING, agentApprovalTitle, agentFormText, agentMemoryStatus, agentNotice, extensionDetail, extensionRefusal, agentCommandDescription, approvalOptionLabel, desktopToolApproval, quotaWindowLabel, shorterWindowsFirst } from "./agentdText";

const agentdSources = import.meta.glob("../../../crates/agentd/src/**/*.rs", {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

/**
 * Every description agentd writes next to a command name, read from its
 * sources, including one rustfmt put on a line of its own (Antigravity's
 * `/btw`, Codex's and Muse's `/goal`, the ACP and Claude Code `/rewind`).
 */
function agentdDescriptions(): Set<string> {
  const found = new Set<string>();
  for (const source of Object.values(agentdSources)) {
    for (const match of source.matchAll(/name: "[a-z-]+"\.(?:into|to_owned)\(\),\s*description:\s*"([^"]+)"/g)) found.add(match[1]);
  }
  return found;
}

describe("agentd's command descriptions in the reader's language", () => {
  const described = agentdDescriptions();

  it("reads agentd's sources, so an empty match cannot pass", () => {
    expect(described.size).toBeGreaterThan(30);
  });

  it.each(Object.keys(AGENT_COMMAND_TEXT) as (keyof typeof AGENT_COMMAND_TEXT)[])("translates each of them for %s", (locale) => {
    const missing = [...described].filter((text) => !(text in AGENT_COMMAND_TEXT[locale]));
    expect(missing).toEqual([]);
  });

  it("keeps no translation for a description agentd no longer writes", () => {
    for (const table of Object.values(AGENT_COMMAND_TEXT)) {
      expect(Object.keys(table).filter((text) => !described.has(text))).toEqual([]);
    }
  });

  it("leaves English, and a description an Agent reports itself, as they are", () => {
    expect(agentCommandDescription("en", "Switch the active Codex model")).toBe("Switch the active Codex model");
    expect(agentCommandDescription("zh-Hans", "Switch the active Codex model")).toBe("切换 Codex 当前使用的模型");
    expect(agentCommandDescription("zh-Hans", "Clear conversation history")).toBe("Clear conversation history");
  });
});

describe("a document preview's refusals in the reader's language", () => {
  const documents = Object.entries(agentdSources).find(([path]) => path.endsWith("workspace/documents.rs"))?.[1] ?? "";

  it("translates refusals agentd writes, word for word", () => {
    expect(documents.length).toBeGreaterThan(1000);
    for (const table of Object.values(DOCUMENT_PREVIEW_TEXT)) {
      expect(Object.keys(table).filter((text) => !documents.includes(`"${text}"`))).toEqual([]);
    }
    expect(documentPreviewError("zh-Hans", "the preview stopped at its 10 second limit")).toBe("预览到了 10 秒的上限，已停下。");
  });

  it("reads the refusals that name a limit, a part or a sheet", () => {
    for (const skeleton of ["MiB preview limit; it was not read", "inflates past {} MiB; it was not read", "has no {name}; it is not the file its name says", "has no worksheet named {name}"]) {
      expect(documents).toContain(skeleton);
    }
    expect(documentPreviewError("zh-Hans", "the file is over the 100 MiB preview limit; it was not read")).toBe("文件超过 100 MiB 的预览上限，没有读取。");
    expect(documentPreviewError("ja", "the package's word/document.xml inflates past 32 MiB; it was not read")).toBe("ファイル内の word/document.xml は展開すると 32 MiB を超えるため、読み込みませんでした。");
    expect(documentPreviewError("zh-Hans", "the workbook has no worksheet named 数据")).toBe("这个工作簿里没有名为「数据」的工作表。");
    // A system error keeps agentd's words.
    expect(documentPreviewError("zh-Hans", "cannot read /x: Permission denied")).toBe("cannot read /x: Permission denied");
    expect(documentPreviewError("en", "the workbook has no worksheet")).toBe("the workbook has no worksheet");
  });
});

describe("agentd's approval choices and allowance windows in the reader's language", () => {
  const all = Object.values(agentdSources).join("\n");

  it("translates every approval choice agentd offers itself", () => {
    const offered = new Set([...all.matchAll(/label: "((?:Allow|Deny)[^"]*)"\.(?:into|to_owned)\(\)/g)].map((match) => match[1]));
    // The desktop tools' choices for the rest of a conversation, one per tool and kind.
    const conversationWide = [...all.matchAll(/"(Allow [^"]* for this conversation)"/g)].map((match) => match[1]);
    expect(conversationWide).toHaveLength(4);
    for (const label of conversationWide) offered.add(label);
    expect(offered.size).toBeGreaterThan(1);
    for (const table of Object.values(APPROVAL_OPTION_TEXT)) expect([...offered].filter((label) => !(label in table))).toEqual([]);
    expect(approvalOptionLabel("zh-Hans", "Allow once")).toBe("允许一次");
    expect(approvalOptionLabel("zh-Hans", "Allow all edits")).toBe("Allow all edits");
  });

  it("names allowance windows part by part, keeping the groups an Agent names", () => {
    expect(quotaWindowLabel("zh-Hans", "Gemini Pro · Five hour")).toBe("Gemini Pro · 5 小时");
    // Codex's windows, by length as agentd now names them (`window_label`).
    expect(quotaWindowLabel("zh-Hans", "Five hour")).toBe("5 小时");
    expect(quotaWindowLabel("zh-Hans", "Seven day")).toBe("7 天");
    // A week is 7 days whichever Agent names it.
    for (const week of ["Seven day", "Weekly", "Weekly limit"]) {
      expect(quotaWindowLabel("zh-Hans", week)).toBe("7 天");
      expect(quotaWindowLabel("ja", week)).toBe("7 日間");
      expect(quotaWindowLabel("en", week)).toBe("7 days");
    }
    expect(quotaWindowLabel("en", "Five hour · Gemini 3.8 Flash")).toBe("5 hours · Gemini 3.8 Flash");
    expect(quotaWindowLabel("en", "Gemini 4 Argon")).toBe("Gemini 4 Argon");
    // Antigravity's declared groups keep their own names, as models do.
    expect(quotaWindowLabel("zh-Hans", "Seven day · Gemini Models")).toBe("7 天 · Gemini Models");
    expect(quotaWindowLabel("en", "Five hour · Claude and GPT models")).toBe("5 hours · Claude and GPT models");
    expect(quotaWindowLabel("zh-Hans", "2 day")).toBe("2 天");
    expect(quotaWindowLabel("zh-Hans", "90 minute")).toBe("90 分钟");
    // Claude Code's own windows for a model, and extra usage.
    expect(quotaWindowLabel("zh-Hans", "Seven day · Opus")).toBe("7 天 · Opus");
    expect(quotaWindowLabel("zh-Hans", "Extra usage")).toBe("额外用量");
    expect(quotaWindowLabel("ja", "3 hour")).toBe("3 時間");
    expect(quotaWindowLabel("en", "Weekly")).toBe("7 days");
  });

  it("puts a group's shorter window first, the groups and every other window where they were", () => {
    const labels = (quotas: { label: string }[]) => shorterWindowsFirst(quotas).map((quota) => quota.label);
    // Antigravity declares each group's week before its five hours (2.22.0); the user asked them the other way round.
    expect(labels([{ label: "Seven day · Gemini Models" }, { label: "Five hour · Gemini Models" }, { label: "Seven day · Claude and GPT models" }, { label: "Five hour · Claude and GPT models" }]))
      .toEqual(["Five hour · Gemini Models", "Seven day · Gemini Models", "Five hour · Claude and GPT models", "Seven day · Claude and GPT models"]);
    // The other Agents' windows already read so, and keep their order.
    expect(labels([{ label: "Five hour" }, { label: "Seven day" }, { label: "Seven day · Opus" }, { label: "Extra usage" }])).toEqual(["Five hour", "Seven day", "Seven day · Opus", "Extra usage"]);
  });

  it("translates only window names agentd still writes", () => {
    for (const table of Object.values(QUOTA_WINDOW_TEXT)) {
      for (const name of Object.keys(table)) expect(all, name).toContain(`"${name}`);
    }
  });
});

describe("the extension refusals agentd explains", () => {
  const all = Object.values(agentdSources).join("\n");

  it("are translated only while agentd still says them", () => {
    for (const table of Object.values(EXTENSION_REFUSAL_TEXT)) {
      for (const text of Object.keys(table)) expect(all, text).toContain(text.replace(/'/g, "'"));
    }
    const refusal = Object.keys(EXTENSION_REFUSAL_TEXT["zh-Hans"])[0];
    expect(extensionRefusal("zh-Hans", refusal)).toContain("手动删除");
    expect(extensionRefusal("en", refusal)).toBe(refusal);
    expect(extensionRefusal("zh-Hans", "The Agent refused the operation.")).toBeUndefined();
  });
});

describe("why a section of Tools & extensions or a plugin catalog lists nothing", () => {
  const all = Object.values(agentdSources).join("\n");
  const extensions = Object.entries(agentdSources).filter(([name]) => name.includes("/agent_extensions")).map(([, source]) => source).join("\n");

  it("is translated for every reason agentd gives in words", () => {
    const given = new Set([
      ...[...all.matchAll(/unavailable\(\s*(?:[^"()]|\([^()]*\))*?"([^"]+)"/g)].map((match) => match[1]),
      ...[...extensions.matchAll(/detail(?: =|:) Some\(\s*"([^"]+)"|Listing::failed\(\s*"([^"]+)"/g)].map((match) => match[1] ?? match[2]),
    ]);
    expect(given.size).toBeGreaterThan(5);
    for (const table of Object.values(EXTENSION_DETAIL_TEXT)) expect([...given].filter((text) => !(text in table))).toEqual([]);
  });

  it("keeps a translation only while agentd still says it", () => {
    for (const table of Object.values(EXTENSION_DETAIL_TEXT)) {
      for (const text of Object.keys(table)) expect(all, text).toContain(text);
    }
    expect(extensionDetail("zh-Hans", "The Agent's listing timed out.")).toBe("读取 Agent 的列表超时了。");
    expect(extensionDetail("ja", "The Agent's listing timed out.")).toContain("タイムアウト");
    expect(extensionDetail("en", "The Agent's listing timed out.")).toBe("The Agent's listing timed out.");
    expect(extensionDetail("zh-Hans", "A reason an Agent gives itself")).toBe("A reason an Agent gives itself");
    // A listing left to finish says so in a constant, which the scan above does not read.
    // Tools & extensions knows such a listing by the same constant.
    expect(all).toContain(`STILL_REFRESHING: &str =\n    "${STILL_REFRESHING}";`);
    expect(extensionDetail("zh-Hans", STILL_REFRESHING)).toBe("Agent 还在更新这个列表的内容，稍后再刷新。");
  });
});

const hostSources = import.meta.glob("../electron/host/{browserTools,windowsTools}.ts", {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

describe("the desktop tools' approvals in the reader's language", () => {
  const host = Object.values(hostSources).join("\n");

  it("are translated only while the host still words them so", () => {
    expect(Object.keys(hostSources)).toHaveLength(2);
    for (const table of [DESKTOP_TOOL_TITLES, DESKTOP_TOOL_LINES]) {
      for (const pairs of Object.values(table)) {
        for (const [english] of pairs) expect(host, english).toContain(english.replace(/^Action: /, "").replace(/:? $/, ""));
      }
    }
  });

  it("translate a title and its labels, never the target's words or the text to type", () => {
    const request = {
      title: "Type in window: Notes (notepad.exe)",
      detail: { tool: { type: "text" as const, input: { text: 'Window: Notes\nApp: notepad.exe\nControl: Edit "Body" (3:1)\nAction: replace its text\nReplacement text:\nApp: keep me\nAction: keep' } } },
    };
    const shown = desktopToolApproval("zh-Hans", request);
    expect(shown.title).toBe("在窗口中输入：Notes (notepad.exe)");
    const detail = shown.detail?.tool;
    expect(detail?.type === "text" && detail.input?.text).toBe('窗口：Notes\n应用：notepad.exe\n控件：Edit "Body" (3:1)\n操作：替换其中的文字\n替换为：\nApp: keep me\nAction: keep');
    expect(desktopToolApproval("ja", { title: "List open windows" }).title).toBe("開いているウィンドウを一覧表示");
    expect(desktopToolApproval("zh-Hans", { title: "Click page element: https://example.test/" }).title).toBe("点击网页元素：https://example.test/");
    // Another approval is the Agent's, and English is the host's own.
    const command = { title: "Run command: ls" };
    expect(desktopToolApproval("zh-Hans", command)).toBe(command);
    expect(desktopToolApproval("en", request)).toBe(request);
  });
});

describe("approvals agentd words itself", () => {
  const all = Object.values(agentdSources).join("\n");

  it("are translated while agentd still says them, labels and titles both", () => {
    for (const table of [...Object.values(AGENT_APPROVAL_TITLES), APPROVAL_OPTION_TEXT["zh-Hans"], APPROVAL_OPTION_TEXT.ja]) {
      for (const text of Object.keys(table)) expect(all, text).toContain(`"${text}"`);
    }
    expect(agentApprovalTitle("zh-Hans", "Approve the plan")).toBe("批准这个计划？");
    expect(agentApprovalTitle("en", "Approve the plan")).toBe("Approve the plan");
    expect(agentApprovalTitle("ja", "Run a command")).toBe("Run a command");
    expect(approvalOptionLabel("zh-Hans", "Keep planning")).toBe("继续规划");
    expect(approvalOptionLabel("zh-Hans", "Abandon")).toBe("放弃");
    expect(approvalOptionLabel("ja", "Approve")).toBe("承認");
  });
});

describe("forms agentd asks itself", () => {
  const all = Object.values(agentdSources).join("\n");

  it("are translated while agentd still says them, and others keep their words", () => {
    for (const table of Object.values(AGENT_FORM_TEXT)) {
      for (const text of Object.keys(table)) expect(all, text).toContain(`"${text}"`);
    }
    expect(agentFormText("zh-Hans", "Send feedback to OpenAI?")).toBe("向 OpenAI 发送反馈？");
    expect(agentFormText("ja", "Bad result")).toBe("結果が悪い");
    expect(agentFormText("zh-Hans", "Which database?")).toBe("Which database?");
    expect(agentFormText("en", "Category")).toBe("Category");
    // Antigravity's question, offered again for an answer in the user's words.
    expect(all).toContain('"{title} (your words)"');
    expect(agentFormText("zh-Hans", "Which database? (your words)")).toBe("Which database?（用自己的话回答）");
    expect(agentFormText("ja", "Which database? (your words)")).toBe("Which database?（自分の言葉で）");
  });

  it("name what Grok Build found in a folder item by item, keeping one they do not know", () => {
    expect(all).toContain('"Found in it: {}."');
    expect(Object.keys(FOUND_IN_FOLDER.ja)).toEqual(Object.keys(FOUND_IN_FOLDER["zh-Hans"]));
    for (const item of Object.keys(FOUND_IN_FOLDER["zh-Hans"])) expect(all, item).toContain(`"${item}"`);
    const found = "Found in it: MCP servers, project instructions, future.";
    expect(agentFormText("zh-Hans", found)).toBe("其中有：MCP 服务器、项目指令、future。");
    expect(agentFormText("ja", found)).toBe("見つかったもの：MCP サーバー、プロジェクトの指示、future。");
    expect(agentFormText("en", found)).toBe(found);
  });
});

describe("how an Agent's memory stands, as agentd words it", () => {
  const all = Object.values(agentdSources).join("\n");

  it("is translated while agentd still says it, and an Agent's own words stay", () => {
    for (const table of Object.values(AGENT_MEMORY_STATUS)) {
      for (const text of Object.keys(table)) expect(all, text).toContain(`"${text}"`);
    }
    expect(Object.keys(AGENT_MEMORY_STATUS.ja)).toEqual(Object.keys(AGENT_MEMORY_STATUS["zh-Hans"]));
    expect(agentMemoryStatus("zh-Hans", "off for this conversation")).toBe("这段对话已关闭");
    expect(agentMemoryStatus("zh-Hans", "off, set by shared project settings")).toBe("off, set by shared project settings");
  });
});

describe("command output agentd words itself", () => {
  const all = Object.values(agentdSources).join("\n");

  it("is said in the reader's language while agentd still says it, and an Agent's own keeps its words", () => {
    expect(all).toContain("### Claude Code /loop\\n\\nScheduled in Synchord: this conversation runs the prompt every {} (task `{}`). The first run is at the next interval; pause, edit or delete it with the scheduled tasks for this conversation.");
    expect(all).toContain("\"Conversation context compacted.\"");
    const loop = "### Claude Code /loop\n\nScheduled in Synchord: this conversation runs the prompt every 10 minutes (task `t-1`). The first run is at the next interval; pause, edit or delete it with the scheduled tasks for this conversation.";
    expect(commandOutputText("zh-Hans", loop)).toBe("### Claude Code /loop\n\n已在 Synchord 里设为定时任务：这段对话每 10 分钟运行一次这条提示（任务 `t-1`）。第一次在下一个间隔运行；可以在这段对话的定时任务里暂停、修改或删除。");
    expect(commandOutputText("ja", loop.replace("10 minutes", "1 hour"))).toContain("1時間ごとに");
    expect(commandOutputText("en", loop)).toBe(loop);
    expect(commandOutputText("zh-Hans", "Conversation context compacted.")).toBe("对话上下文已压缩。");
    expect(commandOutputText("zh-Hans", "Total cost: $0.01")).toBe("Total cost: $0.01");
  });
});

describe("notices agentd words itself", () => {
  const all = Object.values(agentdSources).join("\n");

  it("are translated while agentd still says them", () => {
    for (const table of Object.values(AGENT_NOTICE_TEXT)) {
      for (const text of Object.keys(table)) expect(all, text).toContain(`"${text}"`);
    }
    expect(agentNotice("zh-Hans", "Context compacted")).toBe("上下文已压缩");
    // Claude Code's fallback model taking a turn, in its own words.
    expect(agentNotice("zh-Hans", "Switched to Sonnet 5.5 due to high demand for Opus 5.5")).toBe("Opus 5.5 繁忙，这一轮换成了 Sonnet 5.5");
    expect(agentNotice("en", "Context compacted")).toBe("Context compacted");
  });

  it("keep what the Agent named while translating the rest", () => {
    expect(all).toContain("Codex switched this turn from {from} to {to} because {because}.");
    expect(all).toContain("it flagged possible high-risk cybersecurity activity");
    const rerouted = "Codex switched this turn from gpt-5.6 to gpt-5.6-mini because it flagged possible high-risk cybersecurity activity.";
    expect(agentNotice("zh-Hans", rerouted)).toBe("Codex 认为这一轮可能涉及高风险的网络安全活动，把模型从 gpt-5.6 换成了 gpt-5.6-mini。");
    expect(agentNotice("ja", rerouted)).toContain("gpt-5.6-mini");
    for (const header of ["Blocked by hook", "Hook failed", "Hook stopped", "Hook"]) expect(all).toContain(`"${header}"`);
    expect(agentNotice("zh-Hans", "Blocked by hook: No pushes on Fridays.\nAsk first.")).toBe("被钩子阻止：No pushes on Fridays.\nAsk first.");
    expect(agentNotice("zh-Hans", "Hook failed")).toBe("钩子失败");
    // What Muse Code's reopen settled, naming the tool or the question it was about.
    for (const said of ["it was rejected. Resend to try again.", "rejecting it failed and it was left pending.", "it was cancelled."]) expect(all).toContain(said);
    expect(agentNotice("zh-Hans", "bash was waiting for approval when this conversation closed; it was rejected. Resend to try again.")).toBe("bash 在这个对话关闭时正等待审批，已被拒绝。需要的话请重新发送。");
    expect(agentNotice("zh-Hans", "Which file? was waiting for an answer when this conversation closed; it was cancelled.")).toBe("Which file? 在这个对话关闭时正等待回答，已被取消。");
    expect(agentNotice("ja", "bash was waiting for approval when this conversation closed; rejecting it failed and it was left pending.")).toContain("bash");
    // A conversation started with a plugin folder, on a Grok Build that loads none.
    expect(all).toContain("Grok Build 2.x does not load a plugin folder for one conversation, so this one goes on without {dir}: its skills, hooks and MCP servers are not there.");
    const without = "Grok Build 2.x does not load a plugin folder for one conversation, so this one goes on without /home/me/plugins: its skills, hooks and MCP servers are not there.";
    for (const locale of ["zh-Hans", "ja"] as const) {
      expect(agentNotice(locale, without)).not.toBe(without);
      expect(agentNotice(locale, without)).toContain("/home/me/plugins");
    }
    // An Agent's own words stay as said.
    expect(agentNotice("zh-Hans", "Skill budget exceeded.")).toBe("Skill budget exceeded.");
  });

  it("keeps what Antigravity's server named in the notices agentd words about it", () => {
    for (const worded of [
      "Allowed once. The choice for the rest of this conversation could not be saved: {error}",
      "The conversation was rewound, but its saved positions could not be updated: {error}",
      "Antigravity no longer offers {retired}; this conversation now uses {}",
    ]) expect(all, worded).toContain(worded);
    expect(agentNotice("zh-Hans", "Antigravity no longer offers Gemini 3.6 Flash (High); this conversation now uses Gemini 3.6 Flash (Low)"))
      .toBe("Antigravity 不再提供 Gemini 3.6 Flash (High)，这个对话现在改用 Gemini 3.6 Flash (Low)。");
    expect(agentNotice("ja", "The conversation was rewound, but its saved positions could not be updated: disk full")).toContain("disk full");
    expect(agentNotice("zh-Hans", "Allowed once. The choice for the rest of this conversation could not be saved: disk full")).toContain("disk full");
    // What the server itself reported keeps its words.
    expect(agentNotice("zh-Hans", "Agent execution terminated due to error (model unavailable)")).toBe("Agent execution terminated due to error (model unavailable)");
  });
});

describe("deleting from an Agent's own history, as agentd words it", () => {
  const all = Object.values(agentdSources).join("\n");

  it("is translated while agentd still says it, and anything else stays", () => {
    for (const table of Object.values(NATIVE_HISTORY_TEXT)) {
      for (const text of Object.keys(table)) expect(all, text).toContain(`"${text}"`);
    }
    expect(Object.keys(NATIVE_HISTORY_TEXT.ja)).toEqual(Object.keys(NATIVE_HISTORY_TEXT["zh-Hans"]));
    expect(nativeHistoryText("zh-Hans", "Close this Codex conversation in Synchord before deleting its native history")).toBe("请先在 Synchord 里关闭这段 Codex 对话，再删除它自己的历史。");
    expect(nativeHistoryText("zh-Hans", "Codex thread/delete timed out")).toBe("Codex thread/delete timed out");
    expect(nativeHistoryText("en", "Deleting this Agent's CLI history is not available")).toBe("Deleting this Agent's CLI history is not available");
  });
});

describe("why a subagent has no preview, as agentd words it", () => {
  const all = Object.values(agentdSources).join("\n");

  it("is translated while agentd still says it, and an Agent's own error stays", () => {
    for (const table of Object.values(SUBAGENT_PREVIEW_TEXT)) {
      for (const text of Object.keys(table)) expect(all, text).toContain(`"${text}"`);
    }
    expect(Object.keys(SUBAGENT_PREVIEW_TEXT.ja)).toEqual(Object.keys(SUBAGENT_PREVIEW_TEXT["zh-Hans"]));
    expect(subagentPreviewReason("zh-Hans", "Muse Code has not started this child yet")).toBe("Muse Code 还没有启动这个子代理");
    expect(subagentPreviewReason("zh-Hans", "thread/items/list timed out")).toBe("thread/items/list timed out");
    expect(subagentPreviewReason("en", "Muse Code has not started this child yet")).toBe("Muse Code has not started this child yet");
  });
});

describe("what agentd says of saved side chats", () => {
  const all = Object.values(agentdSources).join("\n");

  it("is translated while agentd still says it, both languages alike", () => {
    for (const table of Object.values(SIDE_SERVICE_TEXT)) {
      for (const text of Object.keys(table)) expect(all, text).toContain(`"${text}"`);
    }
    expect(Object.keys(SIDE_SERVICE_TEXT.ja)).toEqual(Object.keys(SIDE_SERVICE_TEXT["zh-Hans"]));
  });

  it("reads the refusals that name the sides keeping a conversation, by how many", () => {
    const refusal = "Delete this conversation's saved side conversations first (s1, s2). No conversation was deleted.";
    expect(all).toContain("Delete this conversation's saved side conversations first ({}). No conversation was deleted.");
    expect(savedSidesBlockingDelete(refusal)).toBe(2);
    expect(savedSidesBlockingDelete("Saved side not found.")).toBeUndefined();
    expect(sideServiceText("zh-Hans", refusal)).toBe("先删除这段对话保存的 2 个旁支对话；对话没有删除。");
    expect(sideServiceText("ja", "Saved-side storage could not be verified: disk full")).toBe("サイド会話の保存を確認できません：disk full");
    expect(sideServiceText("en", refusal)).toBe(refusal);
    expect(sideServiceText("zh-Hans", "Codex could not open a side")).toBe("Codex could not open a side");
  });

  it("reads a deletion the Agent did not confirm, with the Agent's own reason", () => {
    expect(all).toContain("Antigravity side history was not confirmed deleted; its saved record was retained. Native reason: {reason}");
    expect(all).toContain("Codex side history was not confirmed deleted; its saved record was retained. Close any native client holding this side and retry. Native reason: {reason}");
    expect(sideServiceText("zh-Hans", "Antigravity side history was not confirmed deleted; its saved record was retained. Native reason: HTTP 500\nbusy"))
      .toBe("无法确认 Antigravity 已删掉这个旁支的历史，保存的记录还在。Antigravity 说：HTTP 500\nbusy");
    expect(sideServiceText("ja", "Codex side history was not confirmed deleted; its saved record was retained. Close any native client holding this side and retry. Native reason: locked"))
      .toBe("Codex がサイド会話の履歴を削除したか確認できませんでした。保存した記録は残っています。使用中の Codex クライアントを閉じてから試してください。Codex の返答：locked");
  });
});
