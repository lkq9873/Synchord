import type { AgentModel } from "./generated/AgentModel";
import type { SessionConfigChoice } from "./generated/SessionConfigChoice";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import type { Locale } from "./i18n";

/**
 * Every Agent's settings -- approval modes, modes, reasoning efforts, fast
 * mode, the options' own names -- and its models' descriptions, in the
 * reader's language. They showed in English in the Chinese interface, where
 * only the headings were translated; translate them all,
 * for every Agent, reasoning efforts too, and keep Muse's Contributor in English.
 *
 * Keyed by the exact English an Agent or agentd sends, as agentdText.ts is: a
 * name or description that changes shows its new English rather than a stale
 * translation. Model names stay as their Agents give them, and Muse's words on
 * its contributor models are kept in English.
 */
type Table = Readonly<Record<string, string>>;

const zhHans: Table = {
  // The options' own names.
  Model: "模型",
  "Reasoning effort": "推理强度",
  Mode: "模式",
  "Permission mode": "审批模式",
  Permissions: "审批模式",
  "Approval mode": "审批模式",
  "Fast mode": "快速模式",
  "Context window": "上下文窗口",

  // Approval modes, every Agent's.
  Approval: "这段对话的审批",
  "Ask before file edits, or approve tool calls, for this conversation. Grok's /always-approve. The sandbox stays the one this conversation started with.":
    "这段对话里改文件前先问，或者自动批准工具调用（Grok 的 /always-approve）。沙箱仍是这段对话开始时的那个。",
  Ask: "先问",
  "Ask before file edits": "改文件前先问",
  "Auto-approve": "自动批准",
  "Approve tool calls in this conversation": "这段对话里自动批准工具调用",
  "Web search": "网页搜索",
  // Claude Code's own agent and output style (`claude_session/choices.rs`);
  // the agents' and styles' names are Claude Code's and stay as it says them.
  "Choose the agent for a new conversation.": "给新对话选一个 agent。",
  "Use Claude Code's configured agent.": "用 Claude Code 设定的 agent。",
  // Antigravity's custom agents and Grok Build's agent profile at the start.
  "Use Antigravity's default agent.": "用 Antigravity 默认的 agent。",
  "Use Grok Build's configured agent.": "用 Grok Build 设定的 agent。",
  "Output style": "输出风格",
  "Change how Claude Code responds, starting with the next message.": "改变 Claude Code 回答的方式，从下一条消息起生效。",
  "Search and fetch the web in this conversation. Chosen when it starts. Off starts a process without those tools.":
    "这段对话能否搜索和抓取网页，开始时选定；关掉就启动一个不带这些工具的进程。",
  "Plugin directory": "插件目录",
  "Plugins from this directory for this conversation. Chosen when it starts. That directory's hooks and MCP servers are trusted.":
    "这段对话用这个文件夹里的插件，开始时选定；会信任这个文件夹里的 hooks 和 MCP 服务器。",
  "Permission profile": "权限方案",
  "Muse's own permission profiles, applied to the running session. A profile sets Muse's filesystem, network, approval and reviewer behavior together; the approval mode above remains the mode Muse reports separately.":
    "Muse 自己的权限方案，立即作用于这段对话：一个方案同时定下文件、网络、审批和审查方式；上面的审批模式是 Muse 另外报告的一项。",
  "Muse's own permission profiles, applied to the running session. This conversation currently runs under Muse's launch settings with no profile named; picking one applies it from here on.":
    "Muse 自己的权限方案，立即作用于这段对话。这段对话现在按 Muse 的启动设置运行，没有指定权限方案；选一个就从现在起生效。",
  // Muse's own four, as 1.4.8 lists them.
  "Read only": "只读",
  "Read files and run read-only commands.": "读文件，运行只读命令。",
  "Ask me": "先问我",
  "Ask before mutating actions.": "做出改动前先问。",
  "Auto-review": "自动审查",
  "An automatic reviewer decides.": "由自动审查决定。",
  Unrestricted: "不受限制",
  "Act without approval friction.": "不经审批，直接执行。",
  "Full access": "完全访问",
  "Approve for me": "替我审批",
  "Ask for approval": "先问我",
  "Unrestricted access to the internet and any file on your computer": "不受限制地访问互联网和电脑上的任何文件",
  "Only ask for actions detected as potentially unsafe": "只在检测到可能不安全的操作时才问",
  "Always ask to edit external files and use the internet": "编辑工作区以外的文件和联网前总是先问",
  Default: "默认",
  "Use Claude Code's normal rules and ask when native policy requires approval.": "按 Claude Code 自己的规则，需要审批时再问。",
  Plan: "计划",
  "Plan and inspect without making project changes.": "只做规划和查看，不改项目。",
  "Accept edits": "自动接受编辑",
  "Automatically approves file reads and edits inside this conversation's workspace and added folders (and /tmp); terminal commands, edits outside those folders, web fetches, external MCP tools and each write into Antigravity's customization folders or Git's configuration still require approval": "自动批准工作区、添加的文件夹（以及 /tmp）内的文件读取和修改；终端命令、这些文件夹以外的修改、网页抓取、外部 MCP 工具，以及每次写入 Antigravity 配置文件夹或 Git 配置，仍需审批",
  "Allow native file-edit operations while retaining other permission checks.": "允许直接编辑文件，其他操作照常检查权限。",
  Auto: "自动",
  "Use Claude's safety classifier without prompts; requires an eligible account, model, and provider.": "由 Claude 的安全分类器判断，不弹出询问；需要符合条件的账号、模型和服务商。",
  "Don't ask": "不询问",
  "Do not open new permission prompts; unapproved operations remain unavailable.": "不再弹出新的权限询问；没批准过的操作一律不能用。",
  "Bypass permissions": "跳过权限检查",
  "Run tools without Claude's permission checks. Use only in an isolated environment.": "不经 Claude 的权限检查直接运行工具。只在隔离的环境里用。",
  "Approves every tool call and runs without Grok's sandbox": "批准所有工具调用，不用 Grok 的沙箱",
  "Always approve in sandbox": "沙箱内全部批准",
  "Approves every tool call inside Grok's workspace sandbox: writes stay in the workspace, ~/.grok and temp; network stays allowed":
    "在 Grok 的工作区沙箱里批准所有工具调用：只能写工作区、~/.grok 和临时目录，可以联网",
  "Ask before edits": "改文件前先问",
  "Asks before file edits, following Grok's observed ACP file-edit policy. Command execution may still run without asking.":
    "按 Grok 的文件编辑规则，改文件前先问；运行命令仍可能不问。",
  // Grok Build 1.0.89's modes fixed when a conversation starts (grok_approval.rs);
  // its Auto-review and Read only are named as Muse's are, above.
  "Lets a classifier approve a routine tool call and asks the person before a call it will not allow, including a write to Grok's own config.":
    "常规的工具调用由分类器批准；它不放行的（包括改 Grok 自己的配置）会先问你。",
  "Blocks writes outside ~/.grok and temporary directories, and blocks child-process network on Linux, while reads stay allowed.":
    "除了 ~/.grok 和临时目录都不能写；在 Linux 上子进程不能联网；读不受限。",
  "Strict sandbox": "严格沙箱",
  "Blocks reads outside the workspace, system paths and ~/.grok, blocks writes outside the workspace, ~/.grok/sessions and temporary directories, and blocks child-process network on Linux.":
    "只能读工作区、系统路径和 ~/.grok；只能写工作区、~/.grok/sessions 和临时目录；在 Linux 上子进程不能联网。",
  "Minimal sandbox": "最小沙箱",
  "Blocks writes to the workspace and to temporary directories, blocks reads outside the workspace, ~/.grok and the paths Grok needs to start, and blocks child-process network on Linux.":
    "不能写工作区和临时目录；只能读工作区、~/.grok 和 Grok 启动要用的路径；在 Linux 上子进程不能联网。",
  "Chosen when the Grok session starts. Full access runs without Grok's sandbox. Always approve in sandbox uses the workspace profile. Asking is applied before the first user turn. Auto-review, read-only, strict and minimal are fixed for the process or the session and are not a live switch.":
    "在 Grok 会话开始时选定。完全访问不用 Grok 的沙箱；沙箱内全部批准用工作区那一档；「先问」在第一轮之前生效。自动审核、只读、严格沙箱和最小沙箱一旦开始就不变，中途不能切换。",
  "Fixed when this conversation started. A classifier approves a routine tool call and the person is asked before a call it will not allow. This is not a live switch.":
    "这段对话开始时就定了：常规的工具调用由分类器批准，它不放行的会先问你。中途不能切换。",
  "Run every tool call without asking and without Muse's sandbox, as muse --yolo does.": "不问、不用 Muse 的沙箱，直接运行所有工具调用，同 muse --yolo。",
  "Allow all in sandbox": "沙箱内全部允许",
  "Run every tool call without asking, inside Muse's sandbox.": "在 Muse 的沙箱里运行所有工具调用，不问。",
  "Ask unless a rule allows": "规则未允许时先问",
  "Ask when no configured rule already allows the call.": "没有规则允许这次调用时先问。",
  "Ask on request": "Agent 请求时再问",
  "Ask only when the Agent requests approval.": "只在 Agent 请求审批时才问。",
  "Deny unless a rule allows": "规则未允许就拒绝",
  "Refuse anything no configured rule already allows.": "没有规则允许的一律拒绝。",
  "Automatically executes tools without the terminal sandbox": "自动运行工具，不用终端沙箱",
  "Automatic in sandbox": "沙箱内自动",
  "Automatically executes commands in the terminal sandbox; additional access still requires a decision, as does each file-tool write into Antigravity's customization folders or Git's configuration. A command in the sandbox can still write a hook, and hooks and plugins run outside it": "在终端沙箱内自动运行命令；需要更多权限时仍需你确认，用文件工具写入 Antigravity 配置文件夹或 Git 配置时也需每次确认。沙箱内的命令仍可写入钩子，而钩子和插件会在沙箱外运行",
  "Ask before actions": "操作前先问",
  // Antigravity's Auto (2.32.1): the desktop app's own words.
  "Automatically decide if commands run. Terminal commands automatically proceed inside the sandbox. A command that needs to leave the sandbox proceeds only if an agent judges it reversible, and otherwise requests review. Each file-tool write into Antigravity's customization folders or Git's configuration requests review. A command in the sandbox can still write a hook, and hooks and plugins run outside it.": "自动决定命令是否运行：沙箱内的命令直接运行；需要超出沙箱的命令，由服务器上的安全模型判断可撤回才放行，否则需经你确认。用文件工具写入 Antigravity 配置文件夹或 Git 配置时，每次都会请你确认。沙箱内的命令仍可写入钩子，而钩子和插件会在沙箱外运行。",
  "Unavailable without the terminal sandbox: the server falls back to asking before commands run (Ask before actions).": "没有终端沙箱时用不了：服务器会退回成命令运行前先问（操作前先问）。",
  "Native permission requests require approval; conversation grants apply only to the action approved": "Antigravity 自己的权限请求需要审批；对话里给的许可只对批准的那一项有效",

  // Reasoning efforts. Agents name them in lower case or capitalised.
  none: "无",
  minimal: "最低",
  low: "低",
  Low: "低",
  medium: "中",
  Medium: "中",
  high: "高",
  High: "高",
  xhigh: "超高",
  "Extra High": "超高",
  // Antigravity's Orchestrator on 2.34.0+ (antigravity_server/orchestrator.rs).
  // Claude Code's advisor and auto-compact window for one conversation (claude_session/advisor.rs, autocompact.rs).
  Advisor: "Advisor",
  "Lets Claude consult a stronger model at key moments, in this conversation. Claude Code applies an advisor at least as strong as the conversation's model.":
    "遇到关键处，让 Claude 去请教一个更强的模型；只对这个对话。Claude Code 只用不弱于对话模型的 Advisor。",
  "Auto-compact": "自动压缩",
  // Claude Code's fallback model for one conversation (claude_session/fallback.rs).
  "Fallback model": "备用模型",
  "When this conversation's model is overloaded or unavailable, Claude Code answers that turn with this one and tries the conversation's model again with the next message. A change restarts Claude Code before the next message.":
    "这个对话的模型过载或用不了时，Claude Code 用它回答那一轮，下一条消息再试回对话的模型。改了它，下一条消息前会重启 Claude Code。",
  "Claude Code's own: the fallback model of its settings, if any": "用 Claude Code 自己的：它设置里的备用模型（如果有）",
  "How full this conversation's context gets before Claude Code summarizes it, in tokens.": "上下文涨到多少 token 时，Claude Code 把这个对话自动压缩。",
  "Claude Code's own: its settings, or the window it tunes for the model": "用 Claude Code 自己的：它的设置，或它按模型调好的大小",
  "100k": "10 万", "200k": "20 万", "400k": "40 万", "600k": "60 万", "800k": "80 万",
  "Plans with one model and carries out the plan with another": "用一个模型做计划，再用另一个模型执行",
  "Plan model": "主模型",
  "Choose the Antigravity model that plans and reviews each Orchestrator turn": "选 Orchestrator 每一轮里负责规划和审查的 Antigravity 模型。",
  "Plan reasoning effort": "主模型推理强度",
  "Choose the reasoning effort for the Orchestrator's plan model": "Orchestrator 主模型的推理强度。",
  "Execution model": "执行模型",
  "Choose the Antigravity model that carries out each Orchestrator plan": "选执行 Orchestrator 计划的 Antigravity 模型。",
  "Execution reasoning effort": "执行模型推理强度",
  "Choose the reasoning effort for the Orchestrator's execution model": "Orchestrator 执行模型的推理强度。",
  XHigh: "超高",
  max: "最高",
  "Agent default": "Agent 默认值",
  "Fast responses with lighter reasoning": "回答快，推理较浅",
  "Balances speed and reasoning depth for everyday tasks": "兼顾速度和推理深度，适合日常任务",
  "Greater reasoning depth for complex problems": "推理更深，适合复杂问题",
  "Extra high reasoning depth for complex problems": "推理很深，适合复杂问题",
  "Maximum reasoning depth for the hardest problems": "推理最深，适合最难的问题",
  "Maximum reasoning with automatic task delegation": "推理最深，并自动分派任务",
  "Fastest responses. Best for simple tasks.": "回答最快，适合简单任务。",
  "Strong quality with a faster turnaround.": "质量好，回答更快。",
  "Thorough reasoning and quality. Recommended.": "推理充分，质量高。推荐。",
  "Maximum reasoning for the hardest tasks.": "推理最深，适合最难的任务。",
  "Dynamic workflows at any effort, for this conversation only: Claude plans multi-agent workflows for substantive tasks and uses much more of your plan.":
    "任何推理强度都能开的动态工作流，只对这段对话开启：遇到实质性的任务时 Claude 会规划多代理工作流，会多用很多套餐额度。",

  // Fast mode.
  Off: "关",
  On: "开",
  // Codex's Fast beside its Ultrafast (codex_session/speed.rs); Ultrafast keeps the catalog's name.
  Fast: "快速",
  "Default speed, normal usage": "正常速度，正常用量",
  "1.5x speed, increased usage": "1.5 倍速度，用量更多",
  "Faster responses, increased usage": "回答更快，用量更多",

  // Models' descriptions, as each Agent words them.
  "Latest workhorse model for coding and everyday work.": "最新的主力模型，适合写代码和日常工作。",
  "Frontier intelligence for the most demanding work.": "前沿水平，适合最吃力的工作。",
  "Previous generation workhorse model.": "上一代主力模型。",
  "Fast and affordable model for easier tasks.": "又快又便宜，适合较简单的任务。",
  "Older generation workhorse model.": "更早一代的主力模型。",
  "Older balanced model for straightforward work.": "较早的均衡型模型，适合简单直接的工作。",
  "Older fast and efficient model.": "较早的快速高效模型。",
  "Use the default model (currently Opus 5.5) · $4/$20 per Mtok": "使用默认模型（目前是 Opus 5.5）· 每百万 token $4/$20",
  "Opus 5.5 · Best for everyday, complex tasks · $4/$20 per Mtok": "Opus 5.5 · 适合日常和复杂任务 · 每百万 token $4/$20",
  "Fable 5.1 · Most capable for your hardest and longest-running tasks": "Fable 5.1 · 能力最强，适合最难、最耗时的任务",
  "Fable 5.2 · Most capable for your hardest and longest-running tasks": "Fable 5.2 · 能力最强，适合最难、最耗时的任务",
  // Claude Code's fast mode (claude_session.rs, CLAUDE_FAST_DESCRIPTION).
  "Faster Opus output. Claude Code decides whether your plan allows it.": "Opus 输出更快；你的套餐能不能用，由 Claude Code 决定。",
  "Sonnet 5.5 · Efficient for routine tasks · $2/$10 per Mtok": "Sonnet 5.5 · 处理常规任务高效 · 每百万 token $2/$10",
  "Haiku 5.5 · Fastest for quick answers · $0.10/$0.50 per Mtok ($0.50/$2.50 for prompts over 100k)":
    "Haiku 5.5 · 最快，适合快速问答 · 每百万 token $0.10/$0.50（提示超过 10 万 token 时 $0.50/$2.50）",
  "SpaceXAI's latest frontier model": "SpaceXAI 最新的前沿模型",
  // Grok Build 1.0.89's catalog when signed out, and its built-in fallback.
  "SpaceXSI's latest frontier model": "SpaceXSI 最新的前沿模型",
  "Fast variant. 2x the price.": "快速版，价格是两倍。",
  "Notice · Sonnet 5.5 is now available on paid Pro and Ultra plans. Third-party model access will no longer be available on your current plan starting on November 2, 2026.":
    "提示 · Sonnet 5.5 现已在付费的 Pro 和 Ultra 套餐中提供。从 2026 年 11 月 2 日起，你当前的套餐不能再用第三方模型。",
  "Notice · Opus 5.5 is now available on paid Pro and Ultra plans. Third-party model access will no longer be available on your current plan starting on November 2, 2026.":
    "提示 · Opus 5.5 现已在付费的 Pro 和 Ultra 套餐中提供。从 2026 年 11 月 2 日起，你当前的套餐不能再用第三方模型。",
  "Notice · GPT-OSS will be removed from Antigravity on November 2, 2026.": "提示 · GPT-OSS 将于 2026 年 11 月 2 日从 Antigravity 移除。",
};

const ja: Table = {
  Model: "モデル",
  "Reasoning effort": "推論の強度",
  Mode: "モード",
  "Permission mode": "承認モード",
  Permissions: "承認モード",
  "Approval mode": "承認モード",
  "Fast mode": "高速モード",
  "Context window": "コンテキスト ウィンドウ",

  Approval: "この会話の承認",
  "Ask before file edits, or approve tool calls, for this conversation. Grok's /always-approve. The sandbox stays the one this conversation started with.":
    "この会話で、ファイルを編集する前に確認するか、ツール呼び出しを自動で承認します（Grok の /always-approve）。サンドボックスは会話を始めたときのままです。",
  Ask: "確認する",
  "Ask before file edits": "ファイル編集の前に確認",
  "Auto-approve": "自動承認",
  "Approve tool calls in this conversation": "この会話のツール呼び出しを自動で承認します",
  "Web search": "ウェブ検索",
  "Choose the agent for a new conversation.": "新しい会話のエージェントを選びます。",
  "Use Claude Code's configured agent.": "Claude Code に設定されたエージェントを使います。",
  // Antigravity's custom agents and Grok Build's agent profile at the start.
  "Use Antigravity's default agent.": "Antigravity のデフォルトのエージェントを使います。",
  "Use Grok Build's configured agent.": "Grok Build に設定されたエージェントを使います。",
  "Output style": "出力スタイル",
  "Change how Claude Code responds, starting with the next message.": "Claude Code の応答のしかたを、次のメッセージから変えます。",
  "Search and fetch the web in this conversation. Chosen when it starts. Off starts a process without those tools.":
    "この会話でウェブを検索・取得するかどうか。開始時に選び、オフにするとそのツールなしで起動します。",
  "Plugin directory": "プラグインフォルダー",
  "Plugins from this directory for this conversation. Chosen when it starts. That directory's hooks and MCP servers are trusted.":
    "この会話はこのフォルダーのプラグインを使います。開始時に選び、そのフォルダーの hooks と MCP サーバーを信頼します。",
  "Permission profile": "権限プロファイル",
  "Muse's own permission profiles, applied to the running session. A profile sets Muse's filesystem, network, approval and reviewer behavior together; the approval mode above remains the mode Muse reports separately.":
    "Muse 自身の権限プロファイルで、この会話にすぐ適用されます。プロファイルはファイル、ネットワーク、承認、レビューの扱いをまとめて決めます。上の承認モードは Muse が別に報告する項目です。",
  "Muse's own permission profiles, applied to the running session. This conversation currently runs under Muse's launch settings with no profile named; picking one applies it from here on.":
    "Muse 自身の権限プロファイルで、この会話にすぐ適用されます。この会話は現在、プロファイルを指定せず Muse の起動時の設定で動いています。選ぶとここから適用されます。",
  "Read only": "読み取り専用",
  "Read files and run read-only commands.": "ファイルを読み、読み取り専用のコマンドを実行します。",
  "Ask me": "確認する",
  "Ask before mutating actions.": "変更を伴う操作の前に確認します。",
  "Auto-review": "自動レビュー",
  "An automatic reviewer decides.": "自動レビューが判断します。",
  Unrestricted: "制限なし",
  "Act without approval friction.": "承認の手間なく実行します。",
  "Full access": "フルアクセス",
  "Approve for me": "代わりに承認",
  "Ask for approval": "承認を求める",
  "Unrestricted access to the internet and any file on your computer": "インターネットとコンピューター上のすべてのファイルに制限なくアクセスします",
  "Only ask for actions detected as potentially unsafe": "安全でない可能性がある操作のときだけ確認します",
  "Always ask to edit external files and use the internet": "ワークスペース外のファイルの編集とインターネットの利用の前に必ず確認します",
  Default: "既定",
  "Use Claude Code's normal rules and ask when native policy requires approval.": "Claude Code 自身のルールに従い、承認が必要なときに確認します。",
  Plan: "プラン",
  "Plan and inspect without making project changes.": "プロジェクトを変更せず、計画と調査だけを行います。",
  "Accept edits": "編集を自動承認",
  "Automatically approves file reads and edits inside this conversation's workspace and added folders (and /tmp); terminal commands, edits outside those folders, web fetches, external MCP tools and each write into Antigravity's customization folders or Git's configuration still require approval": "この会話のワークスペースと追加したフォルダー（および /tmp）内のファイルの読み書きを自動で承認します。ターミナルコマンド、それ以外の場所の編集、Web 取得、外部 MCP ツールは引き続き承認が必要で、Antigravity の設定フォルダーや Git の設定への書き込みも毎回承認が必要です",
  "Allow native file-edit operations while retaining other permission checks.": "ファイルの編集は許可し、その他の操作は通常どおり権限を確認します。",
  Auto: "自動",
  "Use Claude's safety classifier without prompts; requires an eligible account, model, and provider.": "確認を出さずに Claude の安全分類器が判断します。対象のアカウント、モデル、プロバイダーが必要です。",
  "Don't ask": "確認しない",
  "Do not open new permission prompts; unapproved operations remain unavailable.": "新しい権限の確認を出しません。承認されていない操作は使えないままです。",
  "Bypass permissions": "権限チェックを省略",
  "Run tools without Claude's permission checks. Use only in an isolated environment.": "Claude の権限チェックなしでツールを実行します。隔離された環境でのみ使ってください。",
  "Approves every tool call and runs without Grok's sandbox": "すべてのツール呼び出しを承認し、Grok のサンドボックスなしで実行します",
  "Always approve in sandbox": "サンドボックス内ですべて承認",
  "Approves every tool call inside Grok's workspace sandbox: writes stay in the workspace, ~/.grok and temp; network stays allowed":
    "Grok のワークスペースのサンドボックス内ですべてのツール呼び出しを承認します。書き込みはワークスペース、~/.grok、一時フォルダーに限られ、ネットワークは使えます",
  "Ask before edits": "編集前に確認",
  "Asks before file edits, following Grok's observed ACP file-edit policy. Command execution may still run without asking.":
    "Grok のファイル編集のルールに従い、ファイルを編集する前に確認します。コマンドは確認なしで実行されることがあります。",
  "Lets a classifier approve a routine tool call and asks the person before a call it will not allow, including a write to Grok's own config.":
    "通常のツール呼び出しは分類器が承認し、承認しないもの（Grok 自身の設定の書き換えを含む）は先に確認します。",
  "Blocks writes outside ~/.grok and temporary directories, and blocks child-process network on Linux, while reads stay allowed.":
    "~/.grok と一時フォルダー以外への書き込みを止め、Linux では子プロセスのネットワークも止めます。読み取りはできます。",
  "Strict sandbox": "厳格なサンドボックス",
  "Blocks reads outside the workspace, system paths and ~/.grok, blocks writes outside the workspace, ~/.grok/sessions and temporary directories, and blocks child-process network on Linux.":
    "読み取りはワークスペース、システムのパス、~/.grok だけ、書き込みはワークスペース、~/.grok/sessions、一時フォルダーだけにし、Linux では子プロセスのネットワークも止めます。",
  "Minimal sandbox": "最小のサンドボックス",
  "Blocks writes to the workspace and to temporary directories, blocks reads outside the workspace, ~/.grok and the paths Grok needs to start, and blocks child-process network on Linux.":
    "ワークスペースと一時フォルダーへの書き込みを止め、読み取りはワークスペース、~/.grok、Grok の起動に要るパスだけにし、Linux では子プロセスのネットワークも止めます。",
  "Chosen when the Grok session starts. Full access runs without Grok's sandbox. Always approve in sandbox uses the workspace profile. Asking is applied before the first user turn. Auto-review, read-only, strict and minimal are fixed for the process or the session and are not a live switch.":
    "Grok のセッション開始時に選びます。フルアクセスは Grok のサンドボックスなしで動き、サンドボックス内ですべて承認はワークスペースのプロファイルを使い、確認は最初のターンの前に適用されます。自動レビュー、読み取り専用、厳格・最小のサンドボックスは始まったら固定で、途中では切り替えられません。",
  "Fixed when this conversation started. A classifier approves a routine tool call and the person is asked before a call it will not allow. This is not a live switch.":
    "この会話の開始時に決まりました。通常のツール呼び出しは分類器が承認し、承認しないものは先に確認します。途中では切り替えられません。",
  "Run every tool call without asking and without Muse's sandbox, as muse --yolo does.": "確認なし、Muse のサンドボックスなしですべてのツール呼び出しを実行します（muse --yolo と同じ）。",
  "Allow all in sandbox": "サンドボックス内ですべて許可",
  "Run every tool call without asking, inside Muse's sandbox.": "Muse のサンドボックス内で、確認なしですべてのツール呼び出しを実行します。",
  "Ask unless a rule allows": "ルールで許可されていなければ確認",
  "Ask when no configured rule already allows the call.": "設定済みのルールで許可されていない呼び出しは確認します。",
  "Ask on request": "求められたときに確認",
  "Ask only when the Agent requests approval.": "Agent が承認を求めたときだけ確認します。",
  "Deny unless a rule allows": "ルールで許可されていなければ拒否",
  "Refuse anything no configured rule already allows.": "設定済みのルールで許可されていないものはすべて拒否します。",
  "Automatically executes tools without the terminal sandbox": "ターミナルのサンドボックスなしでツールを自動実行します",
  "Automatic in sandbox": "サンドボックス内で自動",
  "Automatically executes commands in the terminal sandbox; additional access still requires a decision, as does each file-tool write into Antigravity's customization folders or Git's configuration. A command in the sandbox can still write a hook, and hooks and plugins run outside it": "ターミナルのサンドボックス内でコマンドを自動実行します。それ以上のアクセスには確認が必要で、ファイルツールによる Antigravity の設定フォルダーや Git の設定への書き込みも毎回確認が必要です。サンドボックス内のコマンドでもフックを書き込むことができ、フックとプラグインはサンドボックス外で実行されます",
  "Ask before actions": "操作前に確認",
  "Automatically decide if commands run. Terminal commands automatically proceed inside the sandbox. A command that needs to leave the sandbox proceeds only if an agent judges it reversible, and otherwise requests review. Each file-tool write into Antigravity's customization folders or Git's configuration requests review. A command in the sandbox can still write a hook, and hooks and plugins run outside it.": "コマンドを実行するかを自動で判断します。サンドボックス内のコマンドはそのまま実行し、サンドボックス外に出るコマンドはサーバーの安全モデルが元に戻せると判断したときだけ実行し、それ以外は確認を求めます。ファイルツールによる Antigravity の設定フォルダーや Git の設定への書き込みは毎回確認を求めます。サンドボックス内のコマンドでもフックを書き込むことができ、フックとプラグインはサンドボックス外で実行されます。",
  "Unavailable without the terminal sandbox: the server falls back to asking before commands run (Ask before actions).": "ターミナルのサンドボックスがないと使えません。サーバーはコマンドの実行前に確認する設定（操作前に確認）に戻ります。",
  "Native permission requests require approval; conversation grants apply only to the action approved": "Antigravity 自身の権限リクエストには承認が必要です。会話内の許可は承認した操作にだけ適用されます",

  none: "なし",
  minimal: "最小",
  low: "低",
  Low: "低",
  medium: "中",
  Medium: "中",
  high: "高",
  High: "高",
  xhigh: "超高",
  "Extra High": "超高",
  Advisor: "Advisor",
  "Lets Claude consult a stronger model at key moments, in this conversation. Claude Code applies an advisor at least as strong as the conversation's model.":
    "要所で Claude がより強いモデルに相談します。この会話だけです。Claude Code は会話のモデル以上の Advisor だけを使います。",
  "Auto-compact": "自動圧縮",
  // Claude Code's fallback model for one conversation (claude_session/fallback.rs).
  "Fallback model": "フォールバックモデル",
  "When this conversation's model is overloaded or unavailable, Claude Code answers that turn with this one and tries the conversation's model again with the next message. A change restarts Claude Code before the next message.":
    "この会話のモデルが混雑しているか使えないとき、Claude Code はそのターンをこのモデルで答え、次のメッセージで会話のモデルをもう一度試します。変えると、次のメッセージの前に Claude Code を再起動します。",
  "Claude Code's own: the fallback model of its settings, if any": "Claude Code 自身のもの：設定にフォールバックモデルがあればそれ",
  "How full this conversation's context gets before Claude Code summarizes it, in tokens.": "この会話のコンテキストがどれだけたまったら Claude Code が要約するか（トークン数）。",
  "Claude Code's own: its settings, or the window it tunes for the model": "Claude Code 自身のもの：その設定、またはモデルに合わせた大きさ",
  "100k": "10万", "200k": "20万", "400k": "40万", "600k": "60万", "800k": "80万",
  "Plans with one model and carries out the plan with another": "一つのモデルで計画し、別のモデルで実行します",
  "Plan model": "計画モデル",
  "Choose the Antigravity model that plans and reviews each Orchestrator turn": "Orchestrator の各ターンで計画とレビューを担う Antigravity のモデルを選びます。",
  "Plan reasoning effort": "計画モデルの推論の強さ",
  "Choose the reasoning effort for the Orchestrator's plan model": "Orchestrator の計画モデルの推論の強さを選びます。",
  "Execution model": "実行モデル",
  "Choose the Antigravity model that carries out each Orchestrator plan": "Orchestrator の計画を実行する Antigravity のモデルを選びます。",
  "Execution reasoning effort": "実行モデルの推論の強さ",
  "Choose the reasoning effort for the Orchestrator's execution model": "Orchestrator の実行モデルの推論の強さを選びます。",
  XHigh: "超高",
  max: "最大",
  "Agent default": "Agent の既定",
  "Fast responses with lighter reasoning": "推論は軽めで、すばやく応答します",
  "Balances speed and reasoning depth for everyday tasks": "速度と推論の深さのバランスを取り、日常の作業に向きます",
  "Greater reasoning depth for complex problems": "より深く推論し、複雑な問題に向きます",
  "Extra high reasoning depth for complex problems": "非常に深く推論し、複雑な問題に向きます",
  "Maximum reasoning depth for the hardest problems": "最も深く推論し、最も難しい問題に向きます",
  "Maximum reasoning with automatic task delegation": "最も深く推論し、タスクを自動で振り分けます",
  "Fastest responses. Best for simple tasks.": "最も速く応答します。簡単な作業に最適です。",
  "Strong quality with a faster turnaround.": "品質を保ちつつ、より速く応答します。",
  "Thorough reasoning and quality. Recommended.": "十分に推論し、品質も高めです。おすすめ。",
  "Maximum reasoning for the hardest tasks.": "最も難しい作業のための最大の推論です。",
  "Dynamic workflows at any effort, for this conversation only: Claude plans multi-agent workflows for substantive tasks and uses much more of your plan.":
    "どの推論強度でも使える動的ワークフローを、この会話でだけ有効にします。実質的なタスクでは Claude がマルチエージェントのワークフローを計画し、プランの使用量が大きく増えます。",

  Off: "オフ",
  On: "オン",
  Fast: "高速",
  "Default speed, normal usage": "通常の速度、通常の使用量",
  "1.5x speed, increased usage": "1.5 倍の速度、使用量は増えます",
  "Faster responses, increased usage": "応答が速くなり、使用量は増えます",

  "Latest workhorse model for coding and everyday work.": "コーディングと日常の作業向けの最新の主力モデル。",
  "Frontier intelligence for the most demanding work.": "最も負荷の高い作業向けの最先端モデル。",
  "Previous generation workhorse model.": "前世代の主力モデル。",
  "Fast and affordable model for easier tasks.": "簡単な作業向けの、速くて手頃なモデル。",
  "Older generation workhorse model.": "旧世代の主力モデル。",
  "Older balanced model for straightforward work.": "単純な作業向けの、旧世代のバランス型モデル。",
  "Older fast and efficient model.": "旧世代の高速で効率的なモデル。",
  "Use the default model (currently Opus 5.5) · $4/$20 per Mtok": "既定のモデルを使用（現在は Opus 5.5）· 100 万トークンあたり $4/$20",
  "Opus 5.5 · Best for everyday, complex tasks · $4/$20 per Mtok": "Opus 5.5 · 日常の作業や複雑な作業に最適 · 100 万トークンあたり $4/$20",
  "Fable 5.1 · Most capable for your hardest and longest-running tasks": "Fable 5.1 · 最も難しく時間のかかる作業に最も強いモデル",
  "Fable 5.2 · Most capable for your hardest and longest-running tasks": "Fable 5.2 · 最も難しく時間のかかる作業に最も強いモデル",
  "Faster Opus output. Claude Code decides whether your plan allows it.": "Opus の出力が速くなります。プランで使えるかは Claude Code が判断します。",
  "Sonnet 5.5 · Efficient for routine tasks · $2/$10 per Mtok": "Sonnet 5.5 · 定型的な作業を効率よくこなす · 100 万トークンあたり $2/$10",
  "Haiku 5.5 · Fastest for quick answers · $0.10/$0.50 per Mtok ($0.50/$2.50 for prompts over 100k)":
    "Haiku 5.5 · すばやい回答に最も速い · 100 万トークンあたり $0.10/$0.50（10 万トークンを超えるプロンプトは $0.50/$2.50）",
  "SpaceXAI's latest frontier model": "SpaceXAI の最新の最先端モデル",
  "SpaceXSI's latest frontier model": "SpaceXSI の最新の最先端モデル",
  "Fast variant. 2x the price.": "高速版。価格は 2 倍です。",
  "Notice · Sonnet 5.5 is now available on paid Pro and Ultra plans. Third-party model access will no longer be available on your current plan starting on November 2, 2026.":
    "お知らせ · Sonnet 5.5 は有料の Pro と Ultra プランで使えるようになりました。2026 年 11 月 2 日から、現在のプランではサードパーティのモデルを使えなくなります。",
  "Notice · Opus 5.5 is now available on paid Pro and Ultra plans. Third-party model access will no longer be available on your current plan starting on November 2, 2026.":
    "お知らせ · Opus 5.5 は有料の Pro と Ultra プランで使えるようになりました。2026 年 11 月 2 日から、現在のプランではサードパーティのモデルを使えなくなります。",
  "Notice · GPT-OSS will be removed from Antigravity on November 2, 2026.": "お知らせ · GPT-OSS は 2026 年 11 月 2 日に Antigravity から削除されます。",
};

export const CHOICE_TEXT: Readonly<Record<Exclude<Locale, "en">, Table>> = { "zh-Hans": zhHans, ja };

/** Muse's words on its contributor models, kept as Muse writes them. */
export const KEPT_IN_ENGLISH: ReadonlySet<string> = new Set([
  "Your content, including inter-session messages, may be used for product improvement.",
]);

/**
 * The top tiers are names, not words: Codex's Ultra and Claude Code's
 * Ultracode, untranslated and capitalised in every language. The Agents send them in lower case.
 */
export const TIER_NAMES: Readonly<Record<string, string>> = { ultra: "Ultra", ultracode: "Ultracode" };

/** One name or description in the reader's language, or as the Agent wrote it. */
/**
 * What Muse's adapter adds to its approval mode's description when the Muse
 * host cannot enforce its sandbox (muse_msp_session.rs, `sandbox_note`):
 * shell calls cannot start until the person runs Muse's own setup. Said
 * where the mode is picked, short, in the reader's language. Matched by the
 * adapter's fixed words, so a reworded sentence says nothing rather than a
 * stale note.
 */
const SANDBOX_REASONS: Record<Locale, Record<string, string>> = {
  en: { "user namespaces are denied": "user namespaces are denied", "bubblewrap is unavailable": "bubblewrap is missing" },
  "zh-Hans": { "user namespaces are denied": "系统禁止了用户命名空间", "bubblewrap is unavailable": "缺少 bubblewrap" },
  ja: { "user namespaces are denied": "ユーザー名前空間が禁止されています", "bubblewrap is unavailable": "bubblewrap がありません" },
};
const SANDBOX_NOTES: Record<Locale, { windows: string; other: (reason?: string) => string }> = {
  en: {
    windows: "Muse's sandbox is not set up on this computer, so its shell commands cannot run: run `muse sandbox windows setup` once outside Synchord (Windows may ask for administrator approval). File work is unaffected; Full access runs without the sandbox.",
    other: (reason) => `Muse's sandbox cannot run on this computer${reason ? ` (${reason})` : ""}, so its shell commands cannot run here. File work is unaffected; Full access runs without the sandbox.`,
  },
  "zh-Hans": {
    windows: "这台电脑上 Muse 的沙箱还没装好，shell 命令跑不了：在 Synchord 外运行一次 `muse sandbox windows setup`（Windows 可能要管理员批准）。文件操作不受影响，完全访问不走沙箱。",
    other: (reason) => `这台电脑上 Muse 的沙箱用不了${reason ? `（${reason}）` : ""}，这里 shell 命令跑不了。文件操作不受影响，完全访问不走沙箱。`,
  },
  ja: {
    windows: "このコンピューターでは Muse のサンドボックスが未設定のため、シェルコマンドが動きません。Synchord の外で `muse sandbox windows setup` を一度実行してください（管理者の承認を求められることがあります）。ファイル操作には影響せず、フルアクセスはサンドボックスなしで動きます。",
    other: (reason) => `このコンピューターでは Muse のサンドボックスが使えません${reason ? `（${reason}）` : ""}。ここではシェルコマンドが動きません。ファイル操作には影響せず、フルアクセスはサンドボックスなしで動きます。`,
  },
};

export function sandboxUnavailableNote(locale: Locale, description: string | undefined): string | undefined {
  if (!description?.includes("Muse reports its sandbox is unavailable on this host")) return undefined;
  if (description.includes("run `muse sandbox windows setup` outside Synchord")) return SANDBOX_NOTES[locale].windows;
  const reason = description.match(/unavailable on this host \((user namespaces are denied|bubblewrap is unavailable) on this host\)/)?.[1];
  return SANDBOX_NOTES[locale].other(reason ? SANDBOX_REASONS[locale][reason] : undefined);
}

/** Codex's fast tier as its catalog describes it for each model ("2x speed, increased usage"). */
const SPEED = /^(\d+(?:\.\d+)?)x speed, increased usage$/;
const SPEED_TEXT: Record<Exclude<Locale, "en">, (times: string) => string> = {
  "zh-Hans": (times) => `${times} 倍速度，用量更多`,
  ja: (times) => `${times} 倍の速度、使用量は増えます`,
};

export function choiceText(locale: Locale, text: string): string {
  if (TIER_NAMES[text]) return TIER_NAMES[text];
  if (locale === "en" || KEPT_IN_ENGLISH.has(text)) return text;
  const speed = SPEED.exec(text);
  return CHOICE_TEXT[locale][text] ?? (speed ? SPEED_TEXT[locale](speed[1]) : text);
}

export function localizedChoice<T extends Pick<SessionConfigChoice, "name" | "description">>(locale: Locale, choice: T): T {
  if (locale === "en") return TIER_NAMES[choice.name] ? { ...choice, name: TIER_NAMES[choice.name] } : choice;
  return { ...choice, name: choiceText(locale, choice.name), description: choice.description == null ? choice.description : choiceText(locale, choice.description) };
}

/**
 * Claude Code's agents and output styles are named by Claude Code, and what
 * an agent says of itself is its own: its agent "Plan" read 计划 in a build, translated as if it were the plan mode. Only agentd's own
 * Default -- no agent (""), Claude Code's default style ("default") -- is ours.
 */
const NAMED_BY_THE_AGENT: ReadonlySet<string> = new Set(["agent_variant", "output_style"]);

/** One choice of a setting in the reader's language, as far as its words are not its Agent's own names. */
export function localizedOptionChoice<T extends Pick<SessionConfigChoice, "value" | "name" | "description">>(locale: Locale, optionId: string, choice: T): T {
  // A model's name is its Agent's; only what is said of it is translated.
  if (optionId === "model") return localizedModel(locale, choice);
  if (NAMED_BY_THE_AGENT.has(optionId) && choice.value !== "" && choice.value !== "default") return choice;
  return localizedChoice(locale, choice);
}

/** A conversation's settings as they are drawn; the values, which are what is sent, stay as they were. */
export function localizedOptions(locale: Locale, options: readonly SessionConfigOption[]): SessionConfigOption[] {
  if (locale === "en" && !options.some((option) => option.choices.some((choice) => TIER_NAMES[choice.name]))) return options as SessionConfigOption[];
  return options.map((option) => ({
    ...option,
    name: choiceText(locale, option.name),
    ...(option.description == null ? {} : { description: choiceText(locale, option.description) }),
    choices: option.choices.map((choice) => localizedOptionChoice(locale, option.id, choice)),
  }));
}

/** A model keeps its name; only its description is the reader's. */
export function localizedModel<T extends Pick<AgentModel, "description">>(locale: Locale, model: T): T {
  if (locale === "en" || model.description == null) return model;
  return { ...model, description: choiceText(locale, model.description) };
}
