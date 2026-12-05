import { describe, expect, it } from "vitest";

import { AGENT_NOTICE_TEXT, NATIVE_HISTORY_TEXT } from "./agentdText";
import { CLIENT_PATTERNS, CLIENT_TEMPLATES, CLIENT_TEXT, SERVICE_PATTERNS, SERVICE_TEMPLATES, SERVICE_TEXT, serviceMessage } from "./serviceText";

const agentd = import.meta.glob("../../../crates/agentd/src/**/*.rs", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const host = import.meta.glob(["../electron/**/*.ts", "!../electron/**/*.test.ts"], { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const sources = [...Object.values(agentd), ...Object.values(host)].join("\n");
const desktop = import.meta.glob(["./**/*.ts", "./**/*.tsx", "!./**/*.test.ts", "!./**/*.test.tsx", "!./serviceText.ts", "!./i18n.ts", "!./agentdText.ts"], { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const interfaceSources = Object.values(desktop).join("\n");

/** A template with each of its places filled with a value of its own. */
function filled(template: string): { text: string; values: string[] } {
  const values: string[] = [];
  const text = template.replace(/\$\{[^}]+\}|\{[^}]*\}/g, () => {
    const value = `VALUE${values.length + 1}`;
    values.push(value);
    return value;
  });
  return { text, values };
}

describe("what the service and the host say when they refuse or fail", () => {
  it("is translated while its source still says it, word for word", () => {
    for (const table of Object.values(SERVICE_TEXT)) {
      for (const text of Object.keys(table)) expect(sources, text).toContain(text);
    }
    expect(Object.keys(SERVICE_TEXT.ja)).toEqual(Object.keys(SERVICE_TEXT["zh-Hans"]));
    for (const template of SERVICE_TEMPLATES) expect(sources, template).toContain(template);
  });

  it("reads what the interface itself refuses with, while its source still says it", () => {
    for (const table of Object.values(CLIENT_TEXT)) {
      for (const text of Object.keys(table)) expect(interfaceSources, text).toContain(text);
    }
    for (const template of CLIENT_TEMPLATES) {
      expect(interfaceSources, template).toContain(template);
      const { text, values } = filled(template);
      for (const locale of ["zh-Hans", "ja"] as const) {
        const said = serviceMessage(locale, text);
        expect(said, `${locale}: ${template}`).not.toBe(text);
        for (const value of values) expect(said, `${locale}: ${template}`).toContain(value);
      }
    }
    expect(CLIENT_PATTERNS["zh-Hans"]).toHaveLength(CLIENT_PATTERNS.ja.length);
    expect(serviceMessage("zh-Hans", "Attachments exceed the 8 MiB total limit.")).toBe("附件加起来超过了 8 MiB 的上限。");
  });

  it("keeps one translation of a sentence: none is also in agentdText's tables", () => {
    for (const text of Object.keys(SERVICE_TEXT["zh-Hans"])) {
      expect(AGENT_NOTICE_TEXT["zh-Hans"][text], text).toBeUndefined();
      expect(NATIVE_HISTORY_TEXT["zh-Hans"][text], text).toBeUndefined();
    }
  });

  it("reads every sentence with a value in it, in every language, and keeps the values as said", () => {
    for (const template of SERVICE_TEMPLATES) {
      const { text, values } = filled(template);
      for (const locale of ["zh-Hans", "ja"] as const) {
        const said = serviceMessage(locale, text);
        expect(said, `${locale}: ${template}`).not.toBe(text);
        for (const value of values) expect(said, `${locale}: ${template}`).toContain(value);
      }
    }
    // Each pattern reads one template, and none is left over.
    expect(SERVICE_PATTERNS["zh-Hans"]).toHaveLength(SERVICE_PATTERNS.ja.length);
  });

  it("reads what a team member's merge brought back and what stayed in its worktree", () => {
    expect(serviceMessage("zh-Hans", "Its changes could not be merged back (not written to your checkout: vendor/tool); they stay in its worktree at /w/1."))
      .toBe("它的改动没能并回（未写入你的检出：vendor/tool），留在它的工作树 /w/1 里。");
    expect(serviceMessage("ja", "Its changes were not merged; they stay in its worktree at /w/1.")).toBe("変更はマージされず、ワークツリー /w/1 に残っています。");
    expect(serviceMessage("zh-Hans", "Not merged into your checkout: vendor/tool.")).toBe("没能并入你的检出：vendor/tool。");
    expect(serviceMessage("en", "Not merged into your checkout: vendor/tool.")).toBe("Not merged into your checkout: vendor/tool.");
  });

  it("reads a past conversation too large for an @ reference, its title in the quotes its source escapes", () => {
    expect(sources).toContain("Past conversation \\\"{label}\\\" is too large to attach ({kib} KiB, ~{tokens} tokens; limit is {max_kib} KiB / ~{max_tokens} tokens). Compact it or quote a specific artifact instead.");
    const said = 'Past conversation "Login rate limit" is too large to attach (684 KiB, ~175000 tokens; limit is 512 KiB / ~131072 tokens). Compact it or quote a specific artifact instead.';
    expect(serviceMessage("zh-Hans", said)).toBe("历史对话「Login rate limit」过大，无法附加（684 KiB，约 175000 tokens；上限 512 KiB / 约 131072 tokens）。请先压缩该对话，或改为引用其中某个产物。");
    expect(serviceMessage("ja", said)).toContain("「Login rate limit」");
  });

  it("reads Claude Code's fallback model refusals", () => {
    expect(serviceMessage("zh-Hans", "Claude Code does not fall back to the conversation's own model; choose another one.")).toBe("Claude Code 不会退回到对话自己的模型；请选另一个。");
    expect(serviceMessage("ja", "Claude Code does not offer haiku as a fallback model here.")).toBe("Claude Code はここでは haiku をフォールバックモデルにできません。");
  });

  it("reads Claude Code's purge refused for conversations elsewhere, its sentences built of a constant and a list", () => {
    for (const words of ["const MOVED: &str = \"Claude Code keeps the records of conversations that moved to another folder under the folder they began in, so purging this folder would delete them\";",
      "\"{MOVED} ({}). Move them back to this folder or delete them first. No local data was deleted.\",",
      "const SUBFOLDERS: &str = \"Claude Code would also purge what was done in this folder's subfolders, and Synchord purges one folder at a time\";",
      "\"{SUBFOLDERS} ({names}). Purge each of those folders first, then this one. No local data was deleted.\"",
      "return Err(format!(\"{ACTIVE} {}\", holder.said()));"]) expect(sources).toContain(words);
    expect(serviceMessage("zh-Hans", 'Claude Code keeps the records of conversations that moved to another folder under the folder they began in, so purging this folder would delete them ("Fix login" (s1) in /w/b). Move them back to this folder or delete them first. No local data was deleted.'))
      .toBe("对话搬到别的文件夹后，Claude Code 仍将记录保存在最初的文件夹下，清理此文件夹会一并删除它们（\"Fix login\" (s1) in /w/b）。请先将它们搬回此文件夹或删除，再进行清理。未删除任何本地数据。");
    expect(serviceMessage("ja", "Claude Code would also purge what was done in this folder's subfolders, and Synchord purges one folder at a time (/w/a/sub, /w/a/two). Purge each of those folders first, then this one. No local data was deleted."))
      .toContain("（/w/a/sub, /w/a/two）");
    expect(serviceMessage("zh-Hans", "Close Claude Code conversations in this project before purging its local data. This Claude Code conversation is open in a terminal (process 42); finish it there before continuing or deleting it here."))
      .toBe("清理本地数据前，请先关闭这个项目中的 Claude Code 对话。这段 Claude Code 对话正开在终端里（进程 42）；先在那边做完，再到这里继续或删除。");
  });

  it("reads a purge's plan line, its folder refusals, Claude Code's own failure, and why a purged conversation is read-only", () => {
    // Claude Code's words: its plan's line as claude_project_purge.rs reads it, and its refusal of a folder it has nothing of (2.1.329).
    expect(sources).toContain('(rest == "prompt(s) typed in this project")');
    expect(serviceMessage("zh-Hans", "41 prompt(s) typed in this project")).toBe("在这个项目里输入过的 41 条提示词");
    expect(serviceMessage("ja", "1 prompt(s) typed in this project")).toBe("このプロジェクトで入力したプロンプト 1 件");
    expect(serviceMessage("en", "41 prompt(s) typed in this project")).toBe("41 prompt(s) typed in this project");
    expect(serviceMessage("zh-Hans", "Claude Code failed (exit status: 1): No Claude Code project data found for /w/gone under /home/p/.claude."))
      .toBe("Claude Code 出错了（exit status: 1）：在 /home/p/.claude 下没有找到 /w/gone 的 Claude Code 项目数据。");
    expect(serviceMessage("ja", "/w/a/notes.txt is not a folder; choose the project folder for Claude Code purge.")).toMatch(/^\/w\/a\/notes\.txt はフォルダーではありません/);
    expect(serviceMessage("zh-Hans", "Claude Code's local data for this conversation's folder was purged, and its native record of this conversation with it. Its saved Synchord record is read-only; it cannot be resumed or replaced."))
      .toBe("Claude Code 在该对话所在文件夹的本地数据已清理，其原生的对话记录也一并删除。Synchord 保存的记录现在为只读状态，无法继续对话，也不会被替换。");
  });

  it("says when a changed Codex rule holds", () => {
    expect(serviceMessage("zh-Hans", "Codex 0.171.0 reads these rules when a thread starts or resumes. A change does not hold in a conversation that is already open -- not for its next command and not for its next turn -- until that conversation is reopened."))
      .toMatch(/^Codex 0\.171\.0 在开始或恢复线程时读取这些规则/);
  });

  it("reads where a Claude Code message was sent, and the files a restore skipped", () => {
    expect(serviceMessage("zh-Hans", "This message was sent in /old. Return to that folder to restore its files.")).toBe("这条消息是在 /old 中发送的。请返回该文件夹以恢复其文件。");
    const skipped = "No files were confirmed restored. Claude Code skipped 2 files during file restore. It skips a path when it is a symlink, hard link, or other non-regular file, its parent now resolves to a different directory, it passes through a link in a directory writable by sandboxed commands, or its backup cannot be read safely.";
    expect(serviceMessage("zh-Hans", skipped)).toMatch(/^未能确认任何文件已恢复。Claude Code 在恢复文件时跳过了 2 个文件/);
    expect(serviceMessage("ja", skipped)).toMatch(/^復元を確認できたファイルはありません。Claude Code はファイルの復元時に 2 件のファイル/);
  });

  it("reads what Codex's thread holds where a rewind would cut, and which rules files fail to load", () => {
    expect(serviceMessage("zh-Hans", "Codex's thread holds a shell command's turn the record does not match where this rewind would cut, so it was not rewound."))
      .toBe("Codex 线程在此次回退截断的位置包含一轮与记录不匹配的 shell 命令，因此未回退。");
    expect(serviceMessage("ja", "Codex applies no rule of any rules file right now: /r/a.rules and 2 other rules files fail to load, and Codex then drops them all."))
      .toBe("Codex は現在どのルールファイルのルールも適用していません：/r/a.rules と他の 2 件のルールファイルが読み込めず、そのためすべてのルールファイルを無効にしています。");
  });

  it("drops how a refusal travelled, keeps what it says, and leaves a sentence it does not know as said", () => {
    const refused = "remote RPC error -32000: a turn is already running in this session";
    expect(serviceMessage("en", refused)).toBe("a turn is already running in this session");
    expect(serviceMessage("zh-Hans", refused)).toBe("这段对话已经有一轮在运行。");
    expect(serviceMessage("ja", refused)).toBe("このセッションではすでにターンが実行中です。");
    expect(serviceMessage("zh-Hans", "remote RPC error -32602: Invalid history parameters: missing field")).toBe("Invalid history parameters: missing field");
    expect(serviceMessage("zh-Hans", "这句已经是中文。")).toBe("这句已经是中文。");
  });

  it("finds a notice or a history word agentdText already translates", () => {
    expect(serviceMessage("zh-Hans", "Antigravity did not confirm the stop. Wait for it to finish before sending another message"))
      .toBe(AGENT_NOTICE_TEXT["zh-Hans"]["Antigravity did not confirm the stop. Wait for it to finish before sending another message"]);
    expect(serviceMessage("ja", "remote RPC error -32030: Close this Codex conversation in Synchord before deleting its native history"))
      .toBe(NATIVE_HISTORY_TEXT.ja["Close this Codex conversation in Synchord before deleting its native history"]);
  });

  it("says why a history search stopped in the reader's words, where it stopped as said", () => {
    expect(serviceMessage("zh-Hans", "Grok Build history search stopped at session 7f3a after reading 12 sessions (time limit). Later sessions were not searched."))
      .toBe("搜索读了 12 个会话，在 7f3a 停下了（时间到了上限），后面的会话没有搜。");
    expect(serviceMessage("ja", "Grok Build history search stopped before the first session (byte limit). Later sessions were not searched."))
      .toBe("検索は最初の会話を読む前に止まりました（読み取り量の上限）。それ以降の会話は検索していません。");
    expect(serviceMessage("zh-Hans", "Muse Code history search reads only the newest 2 MiB of a conversation's message text; older parts were not searched."))
      .toBe("每段对话只搜了最新的 2 MiB 消息正文，更早的部分没有搜。");
  });

  it("reads a reason inside a sentence, and a phone's refusal with the Agent's own name", () => {
    expect(serviceMessage("zh-Hans", "Muse's model catalog reports no reasoning tier for spark-lite, so high cannot be selected for it. Choose a tier spark-lite reports before switching to it."))
      .toBe("Muse 的模型目录里 spark-lite 没有推理强度可选，所以不能选 high。换到 spark-lite 之前，请先选一个它支持的推理强度。");
    expect(serviceMessage("zh-Hans", "Grok Build does not take that reasoning effort with grok-4.7.")).toBe("Grok Build 的 grok-4.7 不支持这个推理强度。");
    expect(serviceMessage("ja", "Grok Build does not take that reasoning effort.")).toBe("Grok Build はこの推論強度に対応していません。");
    expect(serviceMessage("zh-Hans", "This host is Muse Code 1.4.4: resuming a held workflow needs 1.4.6 or newer."))
      .toBe("这里的 Muse Code 是 1.4.4，恢复暂停的工作流需要 1.4.6 或更新的版本。");
  });

  it("says why an older Antigravity refuses a new conversation's tool limits or appended prompt", () => {
    expect(serviceMessage("zh-Hans", "Antigravity tool restrictions require Antigravity language server 2.32.1 or later"))
      .toBe("限制 Antigravity 的工具需要 Antigravity 语言服务 2.32.1 或更新版本。");
    expect(serviceMessage("ja", "Antigravity appended system instructions require Antigravity language server 2.32.1 or later"))
      .toBe("Antigravity に追加プロンプトを付けるには、Antigravity の言語サーバー 2.32.1 以降が必要です。");
    // Why a write into its customization folders asks in accept-edits.
    expect(serviceMessage("zh-Hans", "Antigravity loads files in this folder as configuration, including hooks and plugins that can run commands."))
      .toBe("Antigravity 会把这个文件夹里的文件当作配置加载，其中的钩子和插件可以运行命令。");
    expect(serviceMessage("ja", "Git reads configuration and hooks from this location, which can run commands automatically."))
      .toBe("Git はここから設定とフックを読み込みます。それらはコマンドを自動で実行することがあります。");
  });

  it("says that a new conversation is no longer started without commands or file writes", () => {
    const refused = "New conversations can no longer be started without commands or without file writes.";
    expect(serviceMessage("zh-Hans", refused)).toBe("新对话已不能再关闭运行命令或写入文件。");
    expect(serviceMessage("ja", refused)).toBe("新しい会話では、コマンド実行やファイル書き込みをオフにできなくなりました。");
  });

  it("says a model's refusal of pictures with the model's own name", () => {
    expect(serviceMessage("zh-Hans", "gpt-6-luna does not accept image input. Choose a model that does, or reference an image inside the workspace."))
      .toBe("gpt-6-luna 不接收图片。请换一个能接收图片的模型，或者引用工作区里的图片。");
    expect(serviceMessage("ja", "Codex is working toward its goal on its own. /compact runs as a turn of its own: queue it, or pause the goal."))
      .toBe("Codex は目標に向けて自分で作業中です。/compact は単独のターンとして実行されます。キューに入れるか、目標を一時停止してください。");
  });
});

describe("the notes of an Agent's history, as agentd words them", () => {
  // Antigravity's, Claude Code's and Grok Build's stood in English in a
  // Chinese History: no
  // check asked whether a note agentd writes had words in the reader's
  // language. Every note native_history/** pushes or names is read here.
  const notes = new Set<string>();
  for (const [path, source] of Object.entries(agentd)) {
    if (!path.includes("/native_history/") || /tests?\.rs$/.test(path)) continue;
    const body = source.split("#[cfg(test)]")[0];
    for (const match of body.matchAll(/(?:notes\.push|\.note|note)\(\s*(?:format!\()?\s*"((?:[^"\\]|\\.)*)"/g)) notes.add(match[1]);
    for (const match of body.matchAll(/const (?:NOT_LOCKED|EARLIER_OMITTED|NO_CONTEXT|UNSEEN_ELSEWHERE|OPEN_IN_[A-Z_]+): &str =\s*"((?:[^"\\]|\\.)*)";/g)) notes.add(match[1]);
  }

  it("reads agentd's sources, so an empty match cannot pass", () => {
    expect(notes.size).toBeGreaterThan(30);
  });

  it("says each in every language, keeping a value as said", () => {
    for (const note of notes) {
      const { text, values } = filled(note);
      for (const locale of ["zh-Hans", "ja"] as const) {
        const said = serviceMessage(locale, text);
        expect(said, `${locale}: ${note}`).not.toBe(text);
        for (const value of values) expect(said, `${locale}: ${note}`).toContain(value);
      }
    }
  });
});

describe("a fork Antigravity refuses after a subagent", () => {
  // Shown by the error banner, which reads the service's words through
  // `serviceMessage`: the RPC error's prefix gone, the sentence the reader's.
  // Not agentdText's table of commands, which only commands are read from.
  it("is said in the reader's language where the fork's failure is shown", () => {
    const after = "Antigravity cannot fork a conversation after a subagent has run. Fork from a message before the subagent, or start a new conversation.";
    const ever = "Antigravity cannot fork a conversation that has run a subagent. Start a new conversation instead.";
    expect(serviceMessage("zh-Hans", `remote RPC error -32603: ${after}`)).toBe("子代理跑过之后，Antigravity 不能从这里分叉对话。请从子代理之前的消息分叉，或者开一个新对话。");
    expect(serviceMessage("zh-Hans", `remote RPC error -32603: ${ever}`)).toBe("跑过子代理的对话，Antigravity 不能分叉。请改开一个新对话。");
    expect(serviceMessage("ja", ever)).toBe("サブエージェントを実行した会話は、Antigravity では分岐できません。新しい会話を始めてください。");
    expect(serviceMessage("en", `remote RPC error -32603: ${after}`)).toBe(after);
  });
});

// A Chinese sentence ended in the system's English (the UI audit of 2026-11-21).
describe("the system's words for a failed file call, inside a message", () => {
  it("says them in the reader's language with the code kept, and leaves English alone", () => {
    const failed = "Cannot inspect Claude Code start options: No such file or directory (os error 2)";
    expect(serviceMessage("zh-Hans", failed)).toBe("没能启动 Claude Code 来读取：找不到文件或文件夹（os error 2）");
    expect(serviceMessage("ja", failed)).toBe("Claude Code を起動して読み込めませんでした：ファイルまたはフォルダーが見つかりません（os error 2）");
    expect(serviceMessage("en", failed)).toBe(failed);
    expect(serviceMessage("zh-Hans", "Cannot inspect Claude Code start options: Access is denied. (os error 5)")).toBe("没能启动 Claude Code 来读取：没有权限（os error 5）");
  });
});

// Grok Build's import preview counts with a plural of its own, so serviceText holds no template of these: their source is held here.
describe("what Grok Build's import preview counts", () => {
  const source = Object.entries(agentd).filter(([path]) => path.endsWith("/acp_session/grok_import.rs")).map(([, text]) => text).join("\n");

  it("is read while the copy still words it so", () => {
    expect(source).toContain(`"{omitted_total} more item{} not listed above ({}) will still be imported if you confirm."`);
    expect(source).toContain("\"Skipped {count} Claude permission rule{} that Grok Build 1.0.89 does not recognize (for example `{sample}`); {} will not be imported.\"");
    expect(source).toContain(`format!("{file_name} was not read.")`);
    expect(source).toContain(`for file_name in ["settings.json", "settings.local.json"]`);
  });

  it("says each count in the reader's words, one or many", () => {
    expect(serviceMessage("zh-Hans", "3 more items not listed above (2 permission rules, 1 hook) will still be imported if you confirm."))
      .toBe("另外还有 3 项没有列在上面（2 条权限规则、1 个钩子），确认后也会导入。");
    expect(serviceMessage("ja", "1 more item not listed above (1 skill) will still be imported if you confirm.")).toBe("上に出していない 1 件（スキル 1 件）も、確定すると取り込みます。");
    expect(serviceMessage("ja", "Skipped 1 Claude permission rule that Grok Build 1.0.89 does not recognize (for example `Task(x)`); it will not be imported."))
      .toBe("Grok Build 1.0.89 が認識できない Claude の権限ルール 1 件をスキップしました（例：`Task(x)`）。取り込みません。");
    expect(serviceMessage("zh-Hans", "settings.json was not read.")).toBe("没能读取 settings.json。");
    expect(serviceMessage("zh-Hans", "notes.md was not read.")).toBe("notes.md was not read.");
  });
});
