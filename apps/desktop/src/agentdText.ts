import type { ApprovalDetail } from "./generated/ApprovalDetail";
import type { Locale } from "./i18n";

/**
 * Text agentd writes in English for the reader -- command descriptions,
 * approval choices, allowance windows, and why a section of Tools &
 * extensions lists nothing -- in the reader's language. The `/` menu, the
 * approval dialog, the usage page and Tools & extensions showed it in English
 * among translated rows.
 *
 * Each table is keyed by the exact English agentd sends, so text an Agent
 * reports itself keeps its own words, and text agentd rewords shows its new
 * English rather than a stale translation. agentdText.test.ts holds the
 * tables to agentd's sources.
 */
const zhHans: Record<string, string> = {
  "Switch the active Claude Code model": "切换 Claude Code 当前使用的模型",
  // Grok Build's /remember, written by agentd with no model turn (grok_memory.rs).
  "Save one sentence to Grok's long-term memory": "把一句话存进 Grok 的长期记忆",
  // Codex's /add-dir (codex_session).
  "Let Codex reach a folder besides the workspace": "让 Codex 能访问工作区以外的文件夹",
  // Antigravity's /add-dir and /goal (antigravity_server/session/catalog.rs).
  "Let Antigravity reach a folder besides the workspace": "让 Antigravity 能访问工作区以外的文件夹",
  "Give Antigravity a goal to keep working toward on its own, or pause, resume or clear it": "给 Antigravity 一个目标让它自己朝着做，或者暂停、继续、清除它",
  // Antigravity's settings, credits, feedback, artifact review and permission rules, and Grok Build's settings, doctor and import.
  "Read or change Antigravity's global settings": "查看或修改 Antigravity 的全局设置",
  "Show Antigravity's Google One AI credits balance": "查看 Antigravity 的 Google One AI 积分余额",
  "Send feedback to Google after previewing the full outgoing payload": "先看清要发出去的全部内容，再向 Google 提交反馈",
  "Review this conversation's plans, walkthroughs, and artifacts with line comments": "审阅这段对话的计划、讲解和产物，可以逐行写批注",
  "Add or remove Antigravity's global allow, ask and deny permission rules": "添加或删除 Antigravity 全局的允许、询问、拒绝权限规则",
  "Add or remove Grok Build's allow, ask and deny permission rules": "添加或删除 Grok Build 的允许、询问、拒绝权限规则",
  "Read and change Grok Build's config.toml": "查看和修改 Grok Build 的 config.toml",
  "Read Grok Build's doctor, configuration summary and disk use": "查看 Grok Build 的体检结果、配置摘要和磁盘占用",
  "Preview Claude Code settings to copy into Grok Build": "预览要从 Claude Code 复制到 Grok Build 的设置",
  // Antigravity's /rewind, which can restore its files.
  "Take the conversation back to before a message, optionally restoring files Antigravity edited": "把对话退回到某条消息之前，可以连 Antigravity 改过的文件一起还原",
  "Set Claude Code reasoning effort for this conversation": "设置这段对话中 Claude Code 的推理强度",
  "Show detailed Claude Code context usage": "查看 Claude Code 上下文用量明细",
  "Show Claude account and rate-limit usage": "查看 Claude 账号和速率限制用量",
  "Ask Claude Code to summarize and compact the current native context": "让 Claude Code 总结并压缩当前上下文",
  "List Claude Code background agents for this workspace": "列出此工作区的 Claude Code 后台代理",
  "List the hooks this workspace's Claude Code settings configure": "列出此工作区的 Claude Code 设置里配置的钩子",
  "Add or remove Claude Code permission rules": "添加或删除 Claude Code 权限规则",
  "Edit Claude Code's CLAUDE.md files and switch its auto memory": "编辑 Claude Code 的 CLAUDE.md 文件，开关它的自动记忆",
  "Let Claude Code reach a folder besides the workspace": "让 Claude Code 能访问工作区以外的文件夹",
  "Copy this conversation into a new one with its own Claude Code session": "把这段对话复制成新对话，使用独立的 Claude Code 会话",
  "Show Claude Code's version, model, sign-in and settings": "显示 Claude Code 的版本、模型、登录方式和设置",
  "Send feedback to Anthropic, with this conversation": "向 Anthropic 发送反馈（附带这段对话）",
  "Ask a side question without adding it to this conversation": "顺便问一句，不写进这段对话",
  "Turn Claude Code fast mode on or off for this conversation": "为这段对话开启或关闭 Claude Code 快速模式",
  "Inspect this conversation's subagent threads": "查看这段对话的子代理线程",
  "Read this conversation's subagents": "查看这段对话的子代理",
  "Manage Codex memory defaults and reset saved memories": "管理 Codex 的记忆默认设置，或重置已保存的记忆",
  "Switch the active Codex model": "切换 Codex 当前使用的模型",
  "Set Codex reasoning effort": "设置 Codex 的推理强度",
  "Choose Default or Plan mode": "选择默认模式或计划模式",
  "Choose who approves Codex's actions": "选择由谁审批 Codex 的操作",
  "Show the signed-in account, model, permissions and context": "查看登录账号、模型、权限和上下文",
  "Show thread context and token usage": "查看线程上下文和 token 用量",
  "Show this conversation's Antigravity context and token usage": "查看这段对话在 Antigravity 里的上下文和 token 用量",
  "Read or change Claude Code's own settings for this folder": "查看或修改 Claude Code 自己在这个文件夹里的设置",
  "Review uncommitted changes, or follow review instructions": "审查未提交的改动，或按给定说明审查",
  "Review this branch against a base branch": "对照基准分支审查此分支",
  "Review one commit": "审查一个提交",
  "Show account usage, credits, and rate-limit window": "查看账号用量、额度和速率限制窗口",
  "Compact this Codex thread's context": "压缩此 Codex 线程的上下文",
  "List Codex skills for this workspace": "列出此工作区的 Codex 技能",
  "Turn Codex fast mode on or off for models that offer it": "为支持的模型开启或关闭 Codex 快速模式",
  "Copy this conversation into a new one with its own Codex thread": "把这段对话复制成新对话，使用独立的 Codex 线程",
  "Take the conversation back to before a message; files stay as they are": "把对话回退到某条消息之前；文件保持现状",
  "Restore files to how they were before a message, and continue from there if you like": "把文件恢复到某条消息之前的样子，愿意的话从那里接着聊",
  "Give Codex a goal to keep working toward on its own, or pause, resume or clear it": "给 Codex 设一个它自己持续推进的目标，也可以暂停、继续或清除",
  "Give Muse a goal to keep working toward on its own, or pause, resume or clear it": "给 Muse 设一个它自己持续推进的目标，也可以暂停、继续或清除",
  "List background terminals": "列出后台终端",
  "Send feedback to OpenAI, with this session's logs if you choose": "向 OpenAI 发送反馈（可选附上本会话日志）",
  "Switch Codex's experimental features on or off": "开启或关闭 Codex 的实验性功能",
  "Import setup, this project and recent chats from Claude Code": "从 Claude Code 导入配置、本项目设置和最近的对话",
  "Stop all background terminals": "停止所有后台终端",
  "Ask in a temporary side conversation without interrupting this thread": "在旁支对话里顺便问一句，不打断当前线程",
  "Ask in a saved side conversation branched from this Antigravity conversation": "在旁支对话里顺便问一句；旁支从这段 Antigravity 对话分出，会保存下来",
  "Create an AGENTS.md file with instructions for Codex": "创建写给 Codex 的 AGENTS.md 说明文件",
  "List this workspace's Codex hooks and whether Codex trusts them": "列出此工作区的 Codex 钩子，以及 Codex 是否信任它们",
  "Show Muse Code session tokens and reference cost, not actual charges": "查看 Muse Code 会话的 token 和参考费用（不是实际扣费）",
  "Show Antigravity's account and model allowances": "查看 Antigravity 的账号和各模型额度",
  "List this conversation's Antigravity commands and skills": "列出这段对话可用的 Antigravity 指令和技能",
  "Switch the Antigravity model": "切换 Antigravity 使用的模型",
  "Choose how Antigravity's actions are approved in this conversation": "选择这段对话中 Antigravity 的操作如何审批",
  "Copy this conversation into a new Antigravity conversation": "把这段对话复制成一段新的 Antigravity 对话",
  "Switch the active Grok Build model": "切换 Grok Build 当前使用的模型",
  "Generate an image from a text description": "根据文字描述生成图片",
  "Generate a video from a text description": "根据文字描述生成视频",
  "Open the instruction files Grok Build reads, and its memory": "打开 Grok Build 读取的说明文件和它的记忆",
  "Choose whether SpaceXSI may keep and train on your coding data": "选择是否允许 SpaceXSI 保留你的编码数据并用来训练",
  "Change Muse Code's own settings, as its own /settings does": "修改 Muse Code 自己的设置（同它的 /settings）",
  "Set reasoning effort for the active Grok Build model": "设置 Grok Build 当前模型的推理强度",
  "Set the context window for this Grok Build conversation": "设置这个 Grok Build 对话的上下文窗口大小",
  "Show SpaceXSI account limits and session token usage": "查看 SpaceXSI 账号限额和会话 token 用量",
  "Copy this conversation into a new one with its own Grok Build session": "把这段对话复制成新对话，使用独立的 Grok Build 会话",
  "Switch the model on this running Muse session": "切换这个运行中的 Muse 会话的模型",
  "Set Muse reasoning effort for the next turn": "设置 Muse 下一回合的推理强度",
  "Set the approval mode on this running Muse session": "设置这个运行中的 Muse 会话的审批模式",
  "List enabled Muse Code skills for this workspace without a model call": "列出此工作区启用的 Muse Code 技能，不调用模型",
  "Compact this Muse session's context": "压缩此 Muse 会话的上下文",
  "Write AGENTS.md for this workspace with muse init, without a model call": "用 muse init 为此工作区写出 AGENTS.md，不调用模型",
  "Copy this conversation into a new one with its own Muse session": "把这段对话复制成新对话，使用独立的 Muse 会话",
  // /cd and /pwd, every Agent that can move (conversation_directory.rs).
  "Change this conversation's working directory": "换这段对话的工作文件夹",
  "Show this conversation's working directory": "显示这段对话的工作文件夹",
};

const ja: Record<string, string> = {
  "Switch the active Claude Code model": "Claude Code の使用モデルを切り替える",
  "Save one sentence to Grok's long-term memory": "1 文を Grok の長期記憶に保存する",
  "Let Codex reach a folder besides the workspace": "ワークスペース以外のフォルダーを Codex が使えるようにする",
  // Antigravity's /add-dir and /goal (antigravity_server/session/catalog.rs).
  "Let Antigravity reach a folder besides the workspace": "ワークスペース以外のフォルダーを Antigravity が使えるようにする",
  "Give Antigravity a goal to keep working toward on its own, or pause, resume or clear it": "Antigravity に自分で進める目標を与える、または一時停止・再開・解除する",
  // Antigravity's settings, credits, feedback, artifact review and permission rules, and Grok Build's settings, doctor and import.
  "Read or change Antigravity's global settings": "Antigravity の全体設定を確認・変更する",
  "Show Antigravity's Google One AI credits balance": "Antigravity の Google One AI クレジット残高を表示する",
  "Send feedback to Google after previewing the full outgoing payload": "送信内容をすべて確認してから Google にフィードバックを送る",
  "Review this conversation's plans, walkthroughs, and artifacts with line comments": "この会話の計画・説明・成果物を行ごとのコメント付きでレビューする",
  "Add or remove Antigravity's global allow, ask and deny permission rules": "Antigravity 全体の許可・確認・拒否の権限ルールを追加・削除する",
  "Add or remove Grok Build's allow, ask and deny permission rules": "Grok Build の許可・確認・拒否の権限ルールを追加・削除する",
  "Read and change Grok Build's config.toml": "Grok Build の config.toml を確認・変更する",
  "Read Grok Build's doctor, configuration summary and disk use": "Grok Build の診断結果、設定の概要、ディスク使用量を確認する",
  "Preview Claude Code settings to copy into Grok Build": "Claude Code から Grok Build にコピーする設定をプレビューする",
  "Take the conversation back to before a message, optionally restoring files Antigravity edited": "会話をメッセージの前まで巻き戻す。Antigravity が編集したファイルも一緒に戻せる",
  "Set Claude Code reasoning effort for this conversation": "この会話での Claude Code の推論レベルを設定する",
  "Show detailed Claude Code context usage": "Claude Code のコンテキスト使用量の詳細を表示する",
  "Show Claude account and rate-limit usage": "Claude のアカウントとレート制限の使用量を表示する",
  "Ask Claude Code to summarize and compact the current native context": "Claude Code に現在のコンテキストを要約して圧縮させる",
  "List Claude Code background agents for this workspace": "このワークスペースの Claude Code バックグラウンドエージェントを一覧表示する",
  "List the hooks this workspace's Claude Code settings configure": "このワークスペースの Claude Code 設定にあるフックを一覧表示する",
  "Add or remove Claude Code permission rules": "Claude Code の権限ルールを追加・削除する",
  "Edit Claude Code's CLAUDE.md files and switch its auto memory": "Claude Code の CLAUDE.md ファイルを編集し、自動メモリーを切り替える",
  "Let Claude Code reach a folder besides the workspace": "ワークスペース以外のフォルダーを Claude Code が使えるようにする",
  "Copy this conversation into a new one with its own Claude Code session": "この会話を、独自の Claude Code セッションを持つ新しい会話に複製する",
  "Show Claude Code's version, model, sign-in and settings": "Claude Code のバージョン、モデル、サインイン方法、設定を表示する",
  "Send feedback to Anthropic, with this conversation": "この会話を添えて Anthropic にフィードバックを送る",
  "Ask a side question without adding it to this conversation": "この会話に加えずに、ついでに質問する",
  "Turn Claude Code fast mode on or off for this conversation": "この会話の Claude Code 高速モードを切り替える",
  "Inspect this conversation's subagent threads": "この会話のサブエージェントのスレッドを確認する",
  "Read this conversation's subagents": "この会話のサブエージェントを確認する",
  "Manage Codex memory defaults and reset saved memories": "Codex のメモリーの既定値を管理し、保存済みのメモリーをリセットする",
  "Switch the active Codex model": "Codex の使用モデルを切り替える",
  "Set Codex reasoning effort": "Codex の推論レベルを設定する",
  "Choose Default or Plan mode": "デフォルトモードかプランモードを選ぶ",
  "Choose who approves Codex's actions": "Codex の操作を誰が承認するかを選ぶ",
  "Show the signed-in account, model, permissions and context": "サインイン中のアカウント、モデル、権限、コンテキストを表示する",
  "Show thread context and token usage": "スレッドのコンテキストとトークン使用量を表示する",
  "Show this conversation's Antigravity context and token usage": "この会話の Antigravity でのコンテキストとトークン使用量を表示する",
  "Read or change Claude Code's own settings for this folder": "このフォルダーでの Claude Code 自身の設定を確認・変更する",
  "Review uncommitted changes, or follow review instructions": "未コミットの変更をレビューする。指示があればそれに沿ってレビューする",
  "Review this branch against a base branch": "ベースブランチと比べてこのブランチをレビューする",
  "Review one commit": "1 つのコミットをレビューする",
  "Show account usage, credits, and rate-limit window": "アカウントの使用量、クレジット、レート制限の期間を表示する",
  "Compact this Codex thread's context": "この Codex スレッドのコンテキストを圧縮する",
  "List Codex skills for this workspace": "このワークスペースの Codex スキルを一覧表示する",
  "Turn Codex fast mode on or off for models that offer it": "対応モデルで Codex の高速モードを切り替える",
  "Copy this conversation into a new one with its own Codex thread": "この会話を、独自の Codex スレッドを持つ新しい会話に複製する",
  "Take the conversation back to before a message; files stay as they are": "会話をメッセージの前まで巻き戻す（ファイルはそのまま）",
  "Restore files to how they were before a message, and continue from there if you like": "ファイルをメッセージの前の状態に戻し、必要ならそこから続ける",
  "Give Codex a goal to keep working toward on its own, or pause, resume or clear it": "Codex が自分で進め続ける目標を設定する。一時停止・再開・クリアもできる",
  "Give Muse a goal to keep working toward on its own, or pause, resume or clear it": "Muse が自分で進め続ける目標を設定する。一時停止・再開・クリアもできる",
  "List background terminals": "バックグラウンドのターミナルを一覧表示する",
  "Send feedback to OpenAI, with this session's logs if you choose": "OpenAI にフィードバックを送信する（選べばこのセッションのログも）",
  "Switch Codex's experimental features on or off": "Codex の試験的な機能をオン・オフする",
  "Import setup, this project and recent chats from Claude Code": "Claude Code から設定・このプロジェクト・最近の会話を取り込む",
  "Stop all background terminals": "すべてのバックグラウンドのターミナルを停止する",
  "Ask in a temporary side conversation without interrupting this thread": "このスレッドを中断せずに、一時的なサイド会話で質問する",
  "Ask in a saved side conversation branched from this Antigravity conversation": "この Antigravity の会話から分かれた、保存されるサイド会話で質問する",
  "Create an AGENTS.md file with instructions for Codex": "Codex 向けの指示を書いた AGENTS.md を作成する",
  "List this workspace's Codex hooks and whether Codex trusts them": "このワークスペースの Codex フックと、Codex が信頼しているかを一覧表示する",
  "Show Muse Code session tokens and reference cost, not actual charges": "Muse Code セッションのトークンと参考コストを表示する（実際の請求額ではありません）",
  "Show Antigravity's account and model allowances": "Antigravity のアカウントと各モデルの利用枠を表示する",
  "List this conversation's Antigravity commands and skills": "この会話で使える Antigravity のコマンドとスキルを一覧表示する",
  "Switch the Antigravity model": "Antigravity のモデルを切り替える",
  "Choose how Antigravity's actions are approved in this conversation": "この会話で Antigravity の操作をどう承認するかを選ぶ",
  "Copy this conversation into a new Antigravity conversation": "この会話を新しい Antigravity の会話にコピーする",
  "Switch the active Grok Build model": "Grok Build の使用モデルを切り替える",
  "Generate an image from a text description": "テキストの説明から画像を生成する",
  "Generate a video from a text description": "テキストの説明から動画を生成する",
  "Open the instruction files Grok Build reads, and its memory": "Grok Build が読む指示ファイルとメモリーを開く",
  "Choose whether SpaceXSI may keep and train on your coding data": "SpaceXSI がコーディングデータを保持して学習に使うかどうかを選ぶ",
  "Change Muse Code's own settings, as its own /settings does": "Muse Code 自身の設定を変更する（/settings と同じ）",
  "Set reasoning effort for the active Grok Build model": "Grok Build の使用モデルの推論レベルを設定する",
  "Set the context window for this Grok Build conversation": "この Grok Build の会話のコンテキスト ウィンドウを設定する",
  "Show SpaceXSI account limits and session token usage": "SpaceXSI アカウントの上限とセッションのトークン使用量を表示する",
  "Copy this conversation into a new one with its own Grok Build session": "この会話を、独自の Grok Build セッションを持つ新しい会話に複製する",
  "Switch the model on this running Muse session": "実行中の Muse セッションのモデルを切り替える",
  "Set Muse reasoning effort for the next turn": "次のターンの Muse の推論レベルを設定する",
  "Set the approval mode on this running Muse session": "実行中の Muse セッションの承認モードを設定する",
  "List enabled Muse Code skills for this workspace without a model call": "モデルを呼ばずに、このワークスペースで有効な Muse Code スキルを一覧表示する",
  "Compact this Muse session's context": "この Muse セッションのコンテキストを圧縮する",
  "Write AGENTS.md for this workspace with muse init, without a model call": "モデルを呼ばずに、muse init でこのワークスペースの AGENTS.md を書き出す",
  "Copy this conversation into a new one with its own Muse session": "この会話を、独自の Muse セッションを持つ新しい会話に複製する",
  // /cd and /pwd, every Agent that can move (conversation_directory.rs).
  "Change this conversation's working directory": "この会話の作業フォルダーを変える",
  "Show this conversation's working directory": "この会話の作業フォルダーを表示する",
};

type Translated = Readonly<Record<Exclude<Locale, "en">, Readonly<Record<string, string>>>>;

export const AGENT_COMMAND_TEXT: Translated = { "zh-Hans": zhHans, ja };

/** The choices agentd itself offers in an approval. */
export const APPROVAL_OPTION_TEXT: Translated = {
  "zh-Hans": {
    "Allow once": "允许一次", "Allow for session": "本会话内允许", "Deny": "拒绝",
    "Allow this action in this conversation": "本次对话里这个操作都允许",
    "Allow reading pages for this conversation": "本次对话里读取网页都允许",
    "Allow on this site for this conversation": "本次对话里在这个网站都允许",
    "Always allow on this site": "以后在这个网站都允许",
    "Allow reading windows for this conversation": "本次对话里读取窗口都允许",
    "Allow in this window for this conversation": "本次对话里在这个窗口都允许",
    "Approve and accept edits": "批准并自动接受编辑", "Approve and ask before edits": "批准，编辑前询问",
    "Approve and bypass permissions": "批准并跳过所有权限确认", "Keep planning": "继续规划",
    // Grok Build's plan card (1.0.77, `grok_plan.rs`).
    "Approve": "批准", "Abandon": "放弃",
    "Send to Anthropic": "发送给 Anthropic", "Don't send": "不发送",
  },
  ja: {
    "Allow once": "今回だけ許可", "Allow for session": "このセッションでは許可", "Deny": "拒否",
    "Allow this action in this conversation": "この会話ではこの操作を許可",
    "Allow reading pages for this conversation": "この会話ではページの読み取りを許可",
    "Allow on this site for this conversation": "この会話ではこのサイトで許可",
    "Always allow on this site": "このサイトでは常に許可",
    "Allow reading windows for this conversation": "この会話ではウィンドウの読み取りを許可",
    "Allow in this window for this conversation": "この会話ではこのウィンドウで許可",
    "Approve and accept edits": "承認して編集を自動で受け入れる", "Approve and ask before edits": "承認して編集前に確認する",
    "Approve and bypass permissions": "承認してすべての権限確認を省略する", "Keep planning": "計画を続ける",
    "Approve": "承認", "Abandon": "破棄",
    "Send to Anthropic": "Anthropic に送る", "Don't send": "送らない",
  },
};

/** Titles agentd gives the approvals it words itself, rather than an Agent. */
export const AGENT_APPROVAL_TITLES: Translated = {
  "zh-Hans": {
    "Approve the plan": "批准这个计划？",
    "Antigravity wants to reach a file": "Antigravity 想访问一个文件",
    "Antigravity wants to run a command": "Antigravity 想运行一条命令",
    "Antigravity wants to call an MCP tool": "Antigravity 想调用一个 MCP 工具",
    "Antigravity wants to open a web page": "Antigravity 想打开一个网页",
    "Antigravity asks for approval": "Antigravity 请求批准",
    // A `!` command Synchord runs itself (composer_shell.rs).
    "Run shell command": "运行 Shell 命令？",
    "Send your feedback and this conversation to Anthropic?": "把你的反馈和这段对话发送给 Anthropic？",
  },
  ja: {
    "Approve the plan": "この計画を承認しますか？",
    "Antigravity wants to reach a file": "Antigravity がファイルにアクセスしようとしています",
    "Antigravity wants to run a command": "Antigravity がコマンドを実行しようとしています",
    "Antigravity wants to call an MCP tool": "Antigravity が MCP ツールを呼び出そうとしています",
    "Antigravity wants to open a web page": "Antigravity がウェブページを開こうとしています",
    "Antigravity asks for approval": "Antigravity が承認を求めています",
    // A `!` command Synchord runs itself (composer_shell.rs).
    "Run shell command": "シェルコマンドを実行しますか？",
    "Send your feedback and this conversation to Anthropic?": "フィードバックとこの会話を Anthropic に送りますか？",
  },
};

/** What a form agentd asks itself says (Codex's `/feedback`); an Agent's or a server's keeps its words. */
export const AGENT_FORM_TEXT: Translated = {
  "zh-Hans": {
    "Send feedback to OpenAI?": "向 OpenAI 发送反馈？",
    "Antigravity asks": "Antigravity 想问你",
    "Category": "类别",
    "Bug": "故障",
    "Crash, error message, hang, or broken UI/behavior": "崩溃、报错、卡住，或界面/行为异常",
    "Bad result": "结果不好",
    "Output was off-target, incorrect, incomplete, or unhelpful": "输出偏题、错误、不完整或没有帮助",
    "Good result": "结果很好",
    "Helpful, correct, high-quality, or delightful result worth celebrating": "有帮助、正确、高质量，值得称赞的结果",
    "Safety check": "安全检查",
    "Benign usage blocked due to safety checks or refusals": "正常使用被安全检查或拒绝拦了下来",
    "Other": "其他",
    "Slowness, feature suggestion, UX feedback, or anything else": "速度慢、功能建议、使用体验或其他",
    "Upload logs": "上传日志",
    "This session's logs and diagnostics, as Codex lists them: codex-logs.log, client-logs.txt, the doctor report and connectivity diagnostics.": "Codex 列出的本会话日志和诊断信息：codex-logs.log、client-logs.txt、诊断报告和连接诊断。",
    "Trust this folder for Grok Build?": "要让 Grok Build 信任这个文件夹吗？",
    "Trust this folder": "信任这个文件夹",
    "Grok Build loads them in every conversation in this folder. MCP servers and hooks can run commands on this computer.": "Grok Build 会在这个文件夹的每个对话里加载它们。MCP 服务器和钩子可以在这台电脑上运行命令。",
    "Don't trust": "不信任",
    "Grok Build works in this folder without them.": "Grok Build 在这个文件夹里工作时不使用它们。",
    "Grok Build loads what a folder configures for it only in a folder you trust.": "只有在你信任的文件夹里，Grok Build 才会加载这个文件夹为它准备的设置。",
  },
  ja: {
    "Send feedback to OpenAI?": "OpenAI にフィードバックを送信しますか？",
    "Antigravity asks": "Antigravity からの質問",
    "Category": "種類",
    "Bug": "不具合",
    "Crash, error message, hang, or broken UI/behavior": "クラッシュ、エラーメッセージ、フリーズ、UI や動作の不具合",
    "Bad result": "結果が悪い",
    "Output was off-target, incorrect, incomplete, or unhelpful": "出力が的外れ、誤り、不完全、または役に立たない",
    "Good result": "結果が良い",
    "Helpful, correct, high-quality, or delightful result worth celebrating": "役に立つ、正確、高品質で、称えたい結果",
    "Safety check": "安全チェック",
    "Benign usage blocked due to safety checks or refusals": "通常の使い方が安全チェックや拒否で止められた",
    "Other": "その他",
    "Slowness, feature suggestion, UX feedback, or anything else": "遅さ、機能の提案、使い勝手、その他",
    "Upload logs": "ログをアップロード",
    "This session's logs and diagnostics, as Codex lists them: codex-logs.log, client-logs.txt, the doctor report and connectivity diagnostics.": "Codex が挙げるこのセッションのログと診断情報：codex-logs.log、client-logs.txt、診断レポート、接続診断。",
    "Trust this folder for Grok Build?": "このフォルダーを Grok Build で信頼しますか？",
    "Trust this folder": "このフォルダーを信頼する",
    "Grok Build loads them in every conversation in this folder. MCP servers and hooks can run commands on this computer.": "Grok Build はこのフォルダーでのすべての会話でそれらを読み込みます。MCP サーバーとフックはこのコンピューターでコマンドを実行できます。",
    "Don't trust": "信頼しない",
    "Grok Build works in this folder without them.": "Grok Build はそれらを使わずにこのフォルダーで作業します。",
    "Grok Build loads what a folder configures for it only in a folder you trust.": "Grok Build は、信頼したフォルダーでのみ、そのフォルダーが用意した設定を読み込みます。",
  },
};

/** What Grok Build found in a folder it asks about, item by item (`grok_trust.rs`). */
export const FOUND_IN_FOLDER: Readonly<Record<Exclude<Locale, "en">, Readonly<Record<string, string>>>> = {
  "zh-Hans": {
    "project instructions": "项目指令", "MCP servers": "MCP 服务器", hooks: "钩子", skills: "技能", subagents: "子代理",
    "language servers": "语言服务器", "permission rules": "权限规则", "Claude Code settings": "Claude Code 设置", "Cursor settings": "Cursor 设置", plugins: "插件",
  },
  ja: {
    "project instructions": "プロジェクトの指示", "MCP servers": "MCP サーバー", hooks: "フック", skills: "スキル", subagents: "サブエージェント",
    "language servers": "言語サーバー", "permission rules": "権限ルール", "Claude Code settings": "Claude Code の設定", "Cursor settings": "Cursor の設定", plugins: "プラグイン",
  },
};

/** Form words agentd puts what an Agent named into: the fixed part translated. */
const AGENT_FORM_PATTERNS: Readonly<Record<Exclude<Locale, "en">, ReadonlyArray<readonly [RegExp, (...parts: string[]) => string]>>> = {
  "zh-Hans": [
    [/^Found in it: (.+)\.$/s, (items) => `其中有：${items.split(", ").map((item) => FOUND_IN_FOLDER["zh-Hans"][item] ?? item).join("、")}。`],
    // Antigravity's question, asked again for an answer in the user's words.
    [/^(.*) \(your words\)$/s, (question) => `${question}（用自己的话回答）`],
  ],
  ja: [
    [/^Found in it: (.+)\.$/s, (items) => `見つかったもの：${items.split(", ").map((item) => FOUND_IN_FOLDER.ja[item] ?? item).join("、")}。`],
    [/^(.*) \(your words\)$/s, (question) => `${question}（自分の言葉で）`],
  ],
};

/**
 * What agentd says of a transcript cut to its newest part
 * (`native_history/mod.rs`): a note of History's preview, which the window
 * says in its own words, and a notice of a conversation saved from it.
 */
export const EARLIER_OMITTED = "Showing the newest bounded part of native history. Earlier turns or output are omitted from this preview; the Agent's original history and continuation context are unchanged.";

/** Notices an Agent words the same way every time, so they can be translated. */
export const AGENT_NOTICE_TEXT: Translated = {
  "zh-Hans": {
    [EARLIER_OMITTED]: "这里只显示最新的一段。更早的内容仍在这个 Agent 自己的历史里，接着聊时它也都记得。",
    "Muse Code is not sending this conversation's progress (its live view is unavailable), so a message would run without Synchord seeing it. Start a new conversation to go on; this one stays readable.": "Muse Code 现在不发送这段对话的进度（它的实时视图不可用），发消息的话会在 Synchord 看不见的情况下运行。请新开一段对话继续；这一段仍然可以查看。",
    "Muse Code stopped sending this conversation's progress (its live view became unavailable). Its turn may still be running in Muse: stop it if it should not go on unseen.": "Muse Code 不再发送这段对话的进度了（它的实时视图变得不可用）。这一轮可能还在 Muse 里继续运行：不想让它在看不见的情况下继续，就停止它。",
    "Stopped; Muse Code sent no end for this turn, its live view being unavailable.": "已停止；因为 Muse Code 的实时视图不可用，它没有发来这一轮的结束。",
    "This request requires additional safety checks, some tool calls might take extra time": "这个请求需要额外的安全检查，部分工具调用可能会多花些时间。",
    "Codex is giving this request a little extra thought; the answer may take longer.": "Codex 正在对这个请求多做一些考虑，回答可能会慢一些。",
    "Context compacted": "上下文已压缩",
    "This Grok Build conversation was deleted from Grok Build's own history. Synchord kept this transcript and will not send it another message.": "这段 Grok Build 对话已经从 Grok Build 自己的历史里删除。Synchord 保留了这份记录，之后不会再向它发送消息。",
    "An approval left over from before the reopen offers no refusal and was left pending.": "重新打开前遗留的一项审批没有“拒绝”选项，仍处于待处理状态。",
    "Synchord could not save some recent conversation details. Later recording will resume when storage is available; omitted details will be marked in the saved history": "Synchord 没能保存这个对话最近的一些内容。能保存时会接着记录，漏掉的部分会在保存的记录里标出来。",
    "Antigravity's server restarted, and this conversation was reloaded from where it was": "Antigravity 的服务重启过，这个对话已从原来的位置重新载入。",
    "Antigravity did not confirm the stop. Wait for it to finish before sending another message": "Antigravity 没有确认已停止。请等它结束后再发下一条消息。",
    "Antigravity asked for something Synchord cannot show yet, so it was refused": "Antigravity 提出了一个 Synchord 还无法显示的请求，已替你拒绝。",
    "Antigravity reported a failed step": "Antigravity 报告有一步失败了。",
    "Antigravity did not take the answer to its subagent's request": "Antigravity 没有收下对它子代理请求的回答。",
    "Antigravity reported an error": "Antigravity 报告了一个错误。",
    "Your message reached Grok Build as its turn ended, so Grok Build answers it in a turn of its own.": "你的消息在这一轮结束时才送到 Grok Build，所以 Grok Build 另开一轮来回答它。",
    "Grok Build is working without this folder's instructions and settings, because the folder is not trusted.": "这个文件夹未被信任，所以 Grok Build 在工作时没有使用它的指令和设置。",
    "Grok Build trusts this folder now. Its MCP servers and hooks are loaded; its instructions and skills apply from your next conversation here.": "Grok Build 现在信任这个文件夹了。它的 MCP 服务器和钩子已经加载；它的指令和技能从你在这里的下一个对话开始生效。",
    "Your conversations have multiple flags for possible cybersecurity risk. Responses may take longer because extra safety checks are on. To get authorized for security work, join the Trusted Access for Cyber program: https://chatgpt.com/cyber": "你的对话多次被标记为可能存在网络安全风险。额外的安全检查已开启，回复可能会更慢。如需获得安全工作授权，请加入 Trusted Access for Cyber 计划：https://chatgpt.com/cyber",
  },
  ja: {
    [EARLIER_OMITTED]: "ここには最新の部分だけが表示されます。それ以前の内容はこの Agent 自身の履歴に残っていて、続けるときも Agent はすべて覚えています。",
    "Muse Code is not sending this conversation's progress (its live view is unavailable), so a message would run without Synchord seeing it. Start a new conversation to go on; this one stays readable.": "Muse Code はいまこの会話の進捗を送っていません（ライブビューを使えません）。メッセージを送ると、Synchord から見えないまま実行されます。続けるには新しい会話を始めてください。この会話は引き続き閲覧できます。",
    "Muse Code stopped sending this conversation's progress (its live view became unavailable). Its turn may still be running in Muse: stop it if it should not go on unseen.": "Muse Code はこの会話の進捗を送らなくなりました（ライブビューが使えなくなりました）。このターンは Muse でまだ実行中かもしれません。見えないまま続けさせたくなければ停止してください。",
    "Stopped; Muse Code sent no end for this turn, its live view being unavailable.": "停止しました。Muse Code のライブビューが使えないため、このターンの終了は送られてきませんでした。",
    "This request requires additional safety checks, some tool calls might take extra time": "このリクエストには追加の安全確認が必要なため、一部のツール呼び出しに時間がかかる場合があります。",
    "Codex is giving this request a little extra thought; the answer may take longer.": "Codex はこのリクエストを少し慎重に検討しています。回答に時間がかかる場合があります。",
    "Context compacted": "コンテキストを圧縮しました",
    "This Grok Build conversation was deleted from Grok Build's own history. Synchord kept this transcript and will not send it another message.": "この Grok Build の会話は Grok Build 自身の履歴から削除されました。Synchord はこの記録を残し、今後メッセージは送りません。",
    "An approval left over from before the reopen offers no refusal and was left pending.": "開き直す前から残っていた承認には拒否の選択肢がなく、保留のままです。",
    "Synchord could not save some recent conversation details. Later recording will resume when storage is available; omitted details will be marked in the saved history": "Synchord はこの会話の最近の内容の一部を保存できませんでした。保存できるようになると記録を再開し、抜けた部分は保存された履歴に記されます。",
    "Antigravity's server restarted, and this conversation was reloaded from where it was": "Antigravity のサーバーが再起動したため、この会話を元の位置から読み込み直しました。",
    "Antigravity did not confirm the stop. Wait for it to finish before sending another message": "Antigravity から停止の確認がありませんでした。終了を待ってから次のメッセージを送ってください。",
    "Antigravity asked for something Synchord cannot show yet, so it was refused": "Antigravity が Synchord ではまだ表示できない確認を求めたため、拒否しました。",
    "Antigravity reported a failed step": "Antigravity が失敗したステップを報告しました。",
    "Antigravity did not take the answer to its subagent's request": "Antigravity はサブエージェントのリクエストへの回答を受け取りませんでした。",
    "Antigravity reported an error": "Antigravity がエラーを報告しました。",
    "Your message reached Grok Build as its turn ended, so Grok Build answers it in a turn of its own.": "メッセージが Grok Build に届いたのはターンの終了時だったため、Grok Build は別のターンでそれに答えます。",
    "Grok Build is working without this folder's instructions and settings, because the folder is not trusted.": "このフォルダーは信頼されていないため、Grok Build はフォルダーの指示と設定を使わずに作業しています。",
    "Grok Build trusts this folder now. Its MCP servers and hooks are loaded; its instructions and skills apply from your next conversation here.": "Grok Build はこのフォルダーを信頼しました。MCP サーバーとフックは読み込まれました。指示とスキルは、ここでの次の会話から適用されます。",
    "Your conversations have multiple flags for possible cybersecurity risk. Responses may take longer because extra safety checks are on. To get authorized for security work, join the Trusted Access for Cyber program: https://chatgpt.com/cyber": "会話にサイバーセキュリティ上のリスクの可能性を示すフラグが複数付いています。追加の安全確認が有効なため、応答に時間がかかる場合があります。セキュリティ業務の承認を受けるには、Trusted Access for Cyber プログラムに参加してください：https://chatgpt.com/cyber",
  },
};

/**
 * Notices agentd words with the Agent's values in them: the fixed part is
 * translated, what the Agent named (a model, a hook's words) kept as said.
 */
const AGENT_NOTICE_PATTERNS: Readonly<Record<Exclude<Locale, "en">, ReadonlyArray<readonly [RegExp, (...parts: string[]) => string]>>> = {
  "zh-Hans": [
    // Claude Code's fallback model taking a turn (its own words, claude_session/fallback.rs).
    [/^Switched to (.+) due to high demand for (.+)$/s, (fallback, model) => `${model} 繁忙，这一轮换成了 ${fallback}`],
    [/^Codex switched this turn from (.+) to (.+) because it flagged possible high-risk cybersecurity activity\.$/s, (from, to) => `Codex 认为这一轮可能涉及高风险的网络安全活动，把模型从 ${from} 换成了 ${to}。`],
    [/^(.+) was waiting for approval when this conversation closed; it was rejected\. Resend to try again\.$/s, (tool) => `${tool} 在这个对话关闭时正等待审批，已被拒绝。需要的话请重新发送。`],
    [/^(.+) was waiting for approval when this conversation closed; rejecting it failed and it was left pending\.$/s, (tool) => `${tool} 在这个对话关闭时正等待审批；拒绝它没有成功，它仍处于待处理状态。`],
    [/^(.+) was waiting for an answer when this conversation closed; it was cancelled\.$/s, (title) => `${title} 在这个对话关闭时正等待回答，已被取消。`],
    [/^Blocked by hook: (.*)$/s, (said) => `被钩子阻止：${said}`],
    [/^Hook failed: (.*)$/s, (said) => `钩子失败：${said}`],
    [/^Hook stopped: (.*)$/s, (said) => `钩子已停止：${said}`],
    [/^Hook: (.*)$/s, (said) => `钩子：${said}`],
    [/^Blocked by hook$/, () => "被钩子阻止"],
    [/^Allowed once\. The choice for the rest of this conversation could not be saved: (.*)$/s, (why) => `已允许这一次，但“本次对话里都允许”没能保存：${why}`],
    [/^The conversation was rewound, but its saved positions could not be updated: (.*)$/s, (why) => `对话已回退，但保存的位置记录没能更新：${why}`],
    [/^Antigravity no longer offers (.+); this conversation now uses (.+)$/s, (gone, now) => `Antigravity 不再提供 ${gone}，这个对话现在改用 ${now}。`],
    [/^Grok Build 2\.x does not load a plugin folder for one conversation, so this one goes on without (.+): its skills, hooks and MCP servers are not there\.$/s, (dir) => `Grok Build 2.x 不会为单独一段对话加载插件文件夹，所以这段对话没有加载 ${dir}：里面的技能、钩子和 MCP 服务器都用不了。`],
    [/^Hook failed$/, () => "钩子失败"],
    [/^Hook stopped$/, () => "钩子已停止"],
  ],
  ja: [
    // Claude Code's fallback model taking a turn (its own words, claude_session/fallback.rs).
    [/^Switched to (.+) due to high demand for (.+)$/s, (fallback, model) => `${model} が混雑しているため、このターンは ${fallback} に切り替えました`],
    [/^(.+) was waiting for approval when this conversation closed; it was rejected\. Resend to try again\.$/s, (tool) => `${tool} はこの会話が閉じたとき承認待ちで、拒否されました。必要なら送り直してください。`],
    [/^(.+) was waiting for approval when this conversation closed; rejecting it failed and it was left pending\.$/s, (tool) => `${tool} はこの会話が閉じたとき承認待ちでした。拒否に失敗し、保留のままです。`],
    [/^(.+) was waiting for an answer when this conversation closed; it was cancelled\.$/s, (title) => `${title} はこの会話が閉じたとき回答待ちで、取り消されました。`],
    [/^Codex switched this turn from (.+) to (.+) because it flagged possible high-risk cybersecurity activity\.$/s, (from, to) => `Codex はこのターンに高リスクのサイバーセキュリティ活動の可能性があると判断し、モデルを ${from} から ${to} に切り替えました。`],
    [/^Blocked by hook: (.*)$/s, (said) => `フックによりブロック：${said}`],
    [/^Hook failed: (.*)$/s, (said) => `フックが失敗：${said}`],
    [/^Hook stopped: (.*)$/s, (said) => `フックが停止：${said}`],
    [/^Hook: (.*)$/s, (said) => `フック：${said}`],
    [/^Blocked by hook$/, () => "フックによりブロック"],
    [/^Allowed once\. The choice for the rest of this conversation could not be saved: (.*)$/s, (why) => `今回は許可しましたが、この会話全体への許可は保存できませんでした：${why}`],
    [/^The conversation was rewound, but its saved positions could not be updated: (.*)$/s, (why) => `会話は巻き戻しましたが、保存している位置を更新できませんでした：${why}`],
    [/^Antigravity no longer offers (.+); this conversation now uses (.+)$/s, (gone, now) => `Antigravity は ${gone} を提供しなくなりました。この会話は ${now} を使います。`],
    [/^Grok Build 2\.x does not load a plugin folder for one conversation, so this one goes on without (.+): its skills, hooks and MCP servers are not there\.$/s, (dir) => `Grok Build 2.x では、1 つの会話だけにプラグインフォルダーを読み込むことはできないため、この会話は ${dir} なしで続きます。その中のスキル、フック、MCP サーバーは使えません。`],
    [/^Hook failed$/, () => "フックが失敗"],
    [/^Hook stopped$/, () => "フックが停止"],
  ],
};

/**
 * The desktop tools' approvals -- the browser's and the Windows tool's -- as
 * the desktop host words them in English: a title's fixed start, and the
 * detail's labels and fixed lines. What follows a label (a page, a window's
 * title, a control's name, the text to type) is the target's own and keeps
 * its words.
 */
type Pairs = ReadonlyArray<readonly [string, string]>;
export const DESKTOP_TOOL_TITLES: Readonly<Record<Exclude<Locale, "en">, Pairs>> = {
  "zh-Hans": [
    ["Open browser page: ", "打开网页："], ["Read browser page: ", "读取网页："], ["Click page element: ", "点击网页元素："],
    ["Type into page element: ", "在网页元素中输入："], ["Capture browser page: ", "截取网页："],
    ["List open windows", "列出打开的窗口"], ["Read window: ", "读取窗口："], ["Capture window: ", "截取窗口："],
    ["Click in window: ", "在窗口中点击："], ["Type in window: ", "在窗口中输入："], ["Press keys in window: ", "在窗口中按键："],
  ],
  ja: [
    ["Open browser page: ", "ページを開く："], ["Read browser page: ", "ページを読み取る："], ["Click page element: ", "ページの要素をクリック："],
    ["Type into page element: ", "ページの要素に入力："], ["Capture browser page: ", "ページをキャプチャ："],
    ["List open windows", "開いているウィンドウを一覧表示"], ["Read window: ", "ウィンドウを読み取る："], ["Capture window: ", "ウィンドウをキャプチャ："],
    ["Click in window: ", "ウィンドウ内をクリック："], ["Type in window: ", "ウィンドウに入力："], ["Press keys in window: ", "ウィンドウでキーを押す："],
  ],
};
/** Whole lines first, then labels, the longer before the shorter. */
export const DESKTOP_TOOL_LINES: Readonly<Record<Exclude<Locale, "en">, Pairs>> = {
  "zh-Hans": [
    ["Action: read the titles of the windows open on this computer (Synchord's own left out)", "操作：读取这台电脑上打开的窗口的标题（不含 Synchord 自己的）"],
    ["Action: read its controls, with their names, values and states (password fields left out)", "操作：读取它的控件，包括名称、值和状态（不含密码框）"],
    ["Action: capture it as a picture", "操作：截取为图片"],
    ["Action: click it (its default action, through UI Automation rather than the mouse)", "操作：点击它（执行它的默认操作，通过 UI Automation，不动鼠标）"],
    ["Action: replace its text", "操作：替换其中的文字"],
    ["Action: send these keys to it as window messages (the window is not brought forward, and the keyboard is not used)", "操作：把这些按键以窗口消息发给它（不会把窗口调到前面，也不用真实键盘）"],
    ["Action: open", "操作：打开"], ["Action: inspect", "操作：读取"], ["Action: screenshot", "操作：截图"],
    ["This is your own page tab, lent to this conversation.", "这是你自己的网页标签页，已借给此对话。"],
    ["Replacement text:", "替换为："],
    ["Action: click ", "操作：点击 "], ["Action: type ", "操作：输入 "],
    ["Page: ", "网页："], ["Window: ", "窗口："], ["App: ", "应用："], ["Control: ", "控件："], ["Focused control: ", "有焦点的控件："], ["Keys: ", "按键："], ["Action: ", "操作："],
  ],
  ja: [
    ["Action: read the titles of the windows open on this computer (Synchord's own left out)", "操作：このコンピューターで開いているウィンドウのタイトルを読み取る（Synchord 自身のものは除く）"],
    ["Action: read its controls, with their names, values and states (password fields left out)", "操作：コントロールの名前・値・状態を読み取る（パスワード欄は除く）"],
    ["Action: capture it as a picture", "操作：画像としてキャプチャ"],
    ["Action: click it (its default action, through UI Automation rather than the mouse)", "操作：クリックする（既定の操作を、マウスではなく UI Automation で実行）"],
    ["Action: replace its text", "操作：テキストを置き換える"],
    ["Action: send these keys to it as window messages (the window is not brought forward, and the keyboard is not used)", "操作：これらのキーをウィンドウメッセージとして送る（ウィンドウは前面に出さず、キーボードも使わない）"],
    ["Action: open", "操作：開く"], ["Action: inspect", "操作：読み取る"], ["Action: screenshot", "操作：キャプチャ"],
    ["This is your own page tab, lent to this conversation.", "これはあなた自身のページタブで、この会話に貸し出されています。"],
    ["Replacement text:", "置き換えるテキスト："],
    ["Action: click ", "操作：クリック "], ["Action: type ", "操作：入力 "],
    ["Page: ", "ページ："], ["Window: ", "ウィンドウ："], ["App: ", "アプリ："], ["Control: ", "コントロール："], ["Focused control: ", "フォーカスのあるコントロール："], ["Keys: ", "キー："], ["Action: ", "操作："],
  ],
};

/** The names agentd gives allowance windows, and the parts it joins with " · ". */
export const QUOTA_WINDOW_TEXT: Translated = {
  "zh-Hans": {
    "Five hour": "5 小时", "Seven day": "7 天", "Weekly": "7 天", "Weekly limit": "7 天", "Daily limit": "每日限额",
    "Account limit": "账号限额", "Rolling window": "滚动窗口", "Primary limit": "主要限额", "All models": "全部模型", "Secondary limit": "次要限额", "Extra usage": "额外用量",
  },
  ja: {
    "Five hour": "5 時間", "Seven day": "7 日間", "Weekly": "7 日間", "Weekly limit": "7 日間", "Daily limit": "1 日の上限",
    "Account limit": "アカウントの上限", "Rolling window": "ローリング期間", "Primary limit": "メインの上限", "All models": "すべてのモデル", "Secondary limit": "サブの上限", "Extra usage": "追加利用分",
  },
};

/**
 * How an Agent is signed in, as agentd names it (`AgentHealth.authMethod`),
 * said as the kind of account it is: the card's second line reads "<this> ·
 * <the plan's whole name>" for every Agent. English
 * gives the account kinds their noun as well.
 */
export const AUTH_METHOD_TEXT: Readonly<Record<Locale, Readonly<Record<string, string>>>> = {
  en: {
    "ChatGPT": "ChatGPT account", "Claude account": "Claude account", "Google account": "Google account",
    "SpaceXSI account": "SpaceXSI account", "Meta account": "Meta account", "API key": "API key", "META_API_KEY": "API key (META_API_KEY)",
    "Stored API key": "Stored API key", "No sign-in needed": "No sign-in needed",
  },
  "zh-Hans": {
    "ChatGPT": "ChatGPT 账号", "Claude account": "Claude 账号", "Google account": "Google 账号",
    "SpaceXSI account": "SpaceXSI 账号", "Meta account": "Meta 账号", "API key": "API 密钥", "META_API_KEY": "API 密钥（META_API_KEY）",
    "Stored API key": "已保存的 API 密钥", "No sign-in needed": "无需登录",
  },
  ja: {
    "ChatGPT": "ChatGPT アカウント", "Claude account": "Claude アカウント", "Google account": "Google アカウント",
    "SpaceXSI account": "SpaceXSI アカウント", "Meta account": "Meta アカウント", "API key": "API キー", "META_API_KEY": "API キー（META_API_KEY）",
    "Stored API key": "保存済みの API キー", "No sign-in needed": "サインイン不要",
  },
};

/** The kind of account an Agent is signed in with, in the reader's language; a name agentd gives that is not listed is shown as given. */
export function authMethodLabel(locale: Locale, method: string): string {
  return AUTH_METHOD_TEXT[locale][method] ?? method;
}

/** Why agentd refused an extension change, when it says so for the reader. */
export const EXTENSION_REFUSAL_TEXT: Translated = {
  "zh-Hans": {
    "Muse Code removes only the skills it installed itself. Remove this one's folder yourself.": "Muse Code 只卸载它自己安装的技能，这个请手动删除它的文件夹。",
    "Antigravity could not install a plugin from that folder. It needs a plugin.json there, with the skills, rules, hooks or MCP servers the plugin brings beside it.": "Antigravity 没能从这个文件夹安装插件。文件夹里需要有 plugin.json，插件带来的技能、规则、钩子或 MCP 服务器放在它旁边。",
    "Antigravity already has a plugin of that name. Remove it first.": "Antigravity 已经有一个同名插件，请先移除它。",
    "Antigravity's plugins could not be read, so none was installed. Refresh before trying again.": "读不到 Antigravity 的插件列表，所以没有安装。请刷新后再试。",
    "Antigravity's MCP configuration could not be read as it is written, so it was not changed. Mend ~/.gemini/config/mcp_config.json, or remove it, and try again.": "Antigravity 的 MCP 配置按现在的写法读不出来，所以没有改动。请修好 ~/.gemini/config/mcp_config.json（或删掉它）后再试。",
    "Antigravity's MCP configuration could not be written.": "无法写入 Antigravity 的 MCP 配置。",
    "Antigravity's configuration does not hold that MCP server.": "Antigravity 的配置里没有这个 MCP 服务器。",
    "Antigravity's desktop server component is not installed": "Antigravity 的桌面服务组件还没有安装",
    "Muse Code could not install a plugin from that folder. It needs one plugin manifest there: .muse-plugin/plugin.json, or Codex's or Claude Code's (.codex-plugin, .claude-plugin).": "Muse Code 没能从这个文件夹安装插件。文件夹里需要有一份插件清单：.muse-plugin/plugin.json，或者 Codex、Claude Code 的（.codex-plugin、.claude-plugin）。",
    "Muse Code's settings.json has both mcpServers and the older mcp_servers, and Muse Code then loads neither. Keep one of them.": "Muse Code 的 settings.json 同时有 mcpServers 和旧写法 mcp_servers，这时 Muse Code 两个都不加载。请只保留其中一个。",
    "Muse Code is changing its settings. Try again in a moment.": "Muse Code 正在修改它的设置，请稍后再试。",
    "Muse Code's settings.json could not be read as JSON.": "无法把 Muse Code 的 settings.json 读成 JSON。",
    "Muse Code's settings.json could not be written, so it was left as it was.": "无法写入 Muse Code 的 settings.json，文件保持原样。",
    "Claude Code did not run the accepted command. Install this plugin from a terminal.": "Claude Code 没有运行你同意的命令。请在终端里安装这个插件。",
    "Claude Code did not save these settings.": "Claude Code 没有保存这些设置。",
    "This plugin is not installed.": "这个插件还没有安装。",
    "Enter a value for a setting first.": "先为一项设置填写值。",
    "This plugin does not declare that setting.": "这个插件没有这项设置。",
    "Write a rule as Claude Code does: a tool's name, with what it matches in parentheses, such as Bash(npm run test:*).": "请按 Claude Code 的写法填写规则：工具名，括号里写它匹配的内容，例如 Bash(npm run test:*)。",
    "The workspace folder is not there.": "工作区文件夹不存在。",
    "Claude Code's settings folder could not be found.": "找不到 Claude Code 的设置文件夹。",
    "Write the folder's full path.": "请填写文件夹的完整路径。",
    "There is no folder at that path.": "这个路径上没有文件夹。",
    "That folder is in the workspace, which the Agent reaches already.": "这个文件夹在工作区里，Agent 本来就能访问。",
    "A conversation reaches at most 32 extra folders.": "一段对话最多可以额外访问 32 个文件夹。",
    "Synchord no longer holds this denial, so it cannot be allowed. Ask Codex to try again; its new attempt is reviewed again.": "Synchord 已不再保留这次拒绝，无法再允许。请让 Codex 再试一次，新的尝试会重新审查。",
    "Codex did not answer the approval in time.": "Codex 没有及时回应这次允许。",
    "This Agent's conversations take no extra folders here.": "这个 Agent 的对话不能在这里添加文件夹。",
    "That file is not one the Agent listed for this conversation.": "这个文件不在 Agent 为这段对话列出的文件里。",
    "That is too much to save as an instruction file.": "内容太多，不能保存为说明文件。",
    "The file changed since it was opened, so nothing was saved.": "打开之后这个文件被改过，所以没有保存。",
    "This Agent's instruction files are not listed here.": "这里不列出这个 Agent 的说明文件。",
    "This file is not text this editor can show.": "这个文件不是这里能显示的文本。",
    "This file is too large to edit here.": "这个文件太大，不能在这里编辑。",
    "This is not a file.": "这不是一个文件。",
    "Live conversation not found; open it first.": "找不到运行中的对话，请先打开它。",
    "Sign in to Grok Build with an account to choose this.": "请先用账户登录 Grok Build，再做这个选择。",
  },
  ja: {
    "Muse Code removes only the skills it installed itself. Remove this one's folder yourself.": "Muse Code が削除できるのは自分でインストールしたスキルだけです。このスキルはフォルダーを手動で削除してください。",
    "Antigravity could not install a plugin from that folder. It needs a plugin.json there, with the skills, rules, hooks or MCP servers the plugin brings beside it.": "Antigravity はこのフォルダーからプラグインをインストールできませんでした。フォルダーには plugin.json と、その隣にプラグインが持ち込むスキル、ルール、フック、MCP サーバーが必要です。",
    "Antigravity already has a plugin of that name. Remove it first.": "Antigravity には同じ名前のプラグインがすでにあります。先にそれを削除してください。",
    "Antigravity's plugins could not be read, so none was installed. Refresh before trying again.": "Antigravity のプラグイン一覧を読み取れなかったため、インストールしませんでした。更新してからもう一度お試しください。",
    "Antigravity's MCP configuration could not be read as it is written, so it was not changed. Mend ~/.gemini/config/mcp_config.json, or remove it, and try again.": "Antigravity の MCP 設定を現在の書き方のまま読み取れなかったため、変更していません。~/.gemini/config/mcp_config.json を直すか削除してから、もう一度お試しください。",
    "Antigravity's MCP configuration could not be written.": "Antigravity の MCP 設定に書き込めませんでした。",
    "Antigravity's configuration does not hold that MCP server.": "Antigravity の設定にその MCP サーバーはありません。",
    "Antigravity's desktop server component is not installed": "Antigravity のデスクトップサーバーコンポーネントがインストールされていません",
    "Muse Code's settings.json has both mcpServers and the older mcp_servers, and Muse Code then loads neither. Keep one of them.": "Muse Code の settings.json に mcpServers と旧形式の mcp_servers の両方があり、この場合 Muse Code はどちらも読み込みません。どちらか一方だけを残してください。",
    "Muse Code could not install a plugin from that folder. It needs one plugin manifest there: .muse-plugin/plugin.json, or Codex's or Claude Code's (.codex-plugin, .claude-plugin).": "Muse Code はこのフォルダーからプラグインをインストールできませんでした。フォルダーにプラグインのマニフェストが 1 つ必要です：.muse-plugin/plugin.json、または Codex か Claude Code のもの（.codex-plugin、.claude-plugin）。",
    "Muse Code is changing its settings. Try again in a moment.": "Muse Code が設定を変更中です。少し待ってからもう一度お試しください。",
    "Muse Code's settings.json could not be read as JSON.": "Muse Code の settings.json を JSON として読み取れませんでした。",
    "Muse Code's settings.json could not be written, so it was left as it was.": "Muse Code の settings.json に書き込めなかったため、元のままです。",
    "Claude Code did not run the accepted command. Install this plugin from a terminal.": "Claude Code は承認したコマンドを実行しませんでした。このプラグインはターミナルからインストールしてください。",
    "Claude Code did not save these settings.": "Claude Code はこの設定を保存しませんでした。",
    "This plugin is not installed.": "このプラグインはインストールされていません。",
    "Enter a value for a setting first.": "まず設定の値を入力してください。",
    "This plugin does not declare that setting.": "このプラグインにその設定はありません。",
    "Write a rule as Claude Code does: a tool's name, with what it matches in parentheses, such as Bash(npm run test:*).": "Claude Code と同じ書き方でルールを入力してください。ツール名の後ろに、対象を括弧で書きます（例: Bash(npm run test:*)）。",
    "The workspace folder is not there.": "ワークスペースのフォルダーがありません。",
    "Claude Code's settings folder could not be found.": "Claude Code の設定フォルダーが見つかりません。",
    "Write the folder's full path.": "フォルダーのフルパスを入力してください。",
    "There is no folder at that path.": "そのパスにフォルダーはありません。",
    "That folder is in the workspace, which the Agent reaches already.": "そのフォルダーはワークスペース内にあり、Agent はすでに使えます。",
    "A conversation reaches at most 32 extra folders.": "1 つの会話で追加できるフォルダーは 32 個までです。",
    "Synchord no longer holds this denial, so it cannot be allowed. Ask Codex to try again; its new attempt is reviewed again.": "Synchord はこの拒否をもう保持していないため、許可できません。Codex にもう一度試すよう頼んでください。新しい試行は改めてレビューされます。",
    "Codex did not answer the approval in time.": "Codex が許可に時間内に応答しませんでした。",
    "This Agent's conversations take no extra folders here.": "この Agent の会話にはここでフォルダーを追加できません。",
    "That file is not one the Agent listed for this conversation.": "そのファイルは、この会話で Agent が一覧表示したものではありません。",
    "That is too much to save as an instruction file.": "指示ファイルとして保存するには大きすぎます。",
    "The file changed since it was opened, so nothing was saved.": "開いた後にファイルが変更されたため、保存しませんでした。",
    "This Agent's instruction files are not listed here.": "この Agent の指示ファイルはここには表示されません。",
    "This file is not text this editor can show.": "このファイルはここで表示できるテキストではありません。",
    "This file is too large to edit here.": "このファイルは大きすぎてここでは編集できません。",
    "This is not a file.": "これはファイルではありません。",
    "Live conversation not found; open it first.": "実行中の会話が見つかりません。先に会話を開いてください。",
    "Sign in to Grok Build with an account to choose this.": "これを選ぶには、Grok Build にアカウントでサインインしてください。",
  },
};

/** agentd's words for a listing it lets finish after answering
 * (`probe::STILL_REFRESHING`), which Tools & extensions waits out. */
export const STILL_REFRESHING = "The Agent is still refreshing what this lists. Refresh in a moment.";

/** Why a section of Tools & extensions or a plugin catalog lists nothing,
 * or what holds for all of it, as agentd says it. */
export const EXTENSION_DETAIL_TEXT: Translated = {
  "zh-Hans": {
    // Claude Code's built-in tools measured per installed version (claude_builtin_tools.rs).
    "Claude Code did not report its version, so its built-in tools were not measured": "Claude Code 没报出自己的版本，所以没有量它的内置工具",
    "The Agent executable is unavailable.": "找不到这个 Agent 的可执行文件。",
    "Antigravity lists its commands in a conversation: type / in its message box.": "Antigravity 的指令在对话里列出：在输入框里输入 / 即可。",
    "Antigravity's desktop server component is not installed": "Antigravity 的桌面服务组件还没有安装",
    "Open a conversation with this Agent to read its reported command catalog.": "打开与这个 Agent 的对话后，才能读取它报告的指令列表。",
    "This Agent's interface does not publish its terminal slash-command catalog.": "这个 Agent 的接口不公开它终端里的斜杠指令列表。",
    "This Agent's current interface does not report an MCP inventory.": "这个 Agent 目前的接口不报告 MCP 服务器列表。",
    "Skills are included in the Agent's combined command catalog.": "技能已包含在这个 Agent 的指令与技能合并列表里。",
    "Claude Code has not reported its command catalog yet.": "Claude Code 还没有报告它的指令列表。",
    "Hooks are turned off in these settings (disableAllHooks).": "这些设置关闭了全部钩子（disableAllHooks）。",
    "Muse Code's settings.json has both mcpServers and the older mcp_servers, and Muse Code then loads neither. Keep one of them.": "Muse Code 的 settings.json 同时有 mcpServers 和旧写法 mcp_servers，这时 Muse Code 两个都不加载。请只保留其中一个。",
    "Muse Code's settings.json could not be read as JSON.": "无法把 Muse Code 的 settings.json 读成 JSON。",
    "The Agent returned an unrecognized listing. No empty inventory was inferred.": "Agent 返回的列表无法识别，因此没有当作空列表。",
    "The Agent's listing timed out.": "读取 Agent 的列表超时了。",
    "The Agent is still refreshing what this lists. Refresh in a moment.": "Agent 还在更新这个列表的内容，稍后再刷新。",
    "The Agent could not provide this listing. Check its CLI for details.": "Agent 没能提供这个列表，详情请在它的命令行里查看。",
    "The Agent could not provide this listing through its current interface.": "Agent 目前的接口没能提供这个列表。",
    "The Agent did not return the expected JSON listing.": "Agent 没有返回预期的 JSON 列表。",
    "Could not start the Agent's listing command.": "无法启动 Agent 的列表命令。",
    "The Agent's listing exceeded the read limit.": "Agent 的列表超出了读取上限。",
    "This Agent's CLI offers no plugin catalog.": "这个 Agent 的命令行不提供插件目录。",
    "Codex's remote catalog could not be read.": "无法读取 Codex 的远程插件目录。",
    "The Agent did not answer.": "Agent 没有应答。",
    "The Agent did not return the expected catalog.": "Agent 没有返回预期的插件目录。",
    "Grok Build does not trust this folder yet, so it neither runs nor lists the project's own hooks. A Grok Build conversation opened in this folder asks whether to trust it.": "Grok Build 还没有信任这个文件夹，所以既不运行也不列出项目自己的钩子。在这个文件夹里打开 Grok Build 对话时，会问你是否信任它。",
  },
  ja: {
    // Claude Code's built-in tools measured per installed version (claude_builtin_tools.rs).
    "Claude Code did not report its version, so its built-in tools were not measured": "Claude Code が自分のバージョンを報告しなかったため、組み込みツールを測っていません",
    "The Agent executable is unavailable.": "この Agent の実行ファイルが見つかりません。",
    "Antigravity lists its commands in a conversation: type / in its message box.": "Antigravity のコマンドは会話の中で一覧表示されます。入力欄に / を入力してください。",
    "Antigravity's desktop server component is not installed": "Antigravity のデスクトップサーバーコンポーネントがインストールされていません",
    "Open a conversation with this Agent to read its reported command catalog.": "この Agent との会話を開くと、報告されたコマンド一覧を読み取れます。",
    "This Agent's interface does not publish its terminal slash-command catalog.": "この Agent のインターフェースは、ターミナルのスラッシュコマンド一覧を公開していません。",
    "This Agent's current interface does not report an MCP inventory.": "この Agent の現在のインターフェースは MCP サーバーの一覧を報告しません。",
    "Skills are included in the Agent's combined command catalog.": "スキルはこの Agent のコマンドとスキルの一覧に含まれています。",
    "Claude Code has not reported its command catalog yet.": "Claude Code はまだコマンド一覧を報告していません。",
    "Hooks are turned off in these settings (disableAllHooks).": "この設定ではすべてのフックがオフになっています（disableAllHooks）。",
    "Muse Code's settings.json has both mcpServers and the older mcp_servers, and Muse Code then loads neither. Keep one of them.": "Muse Code の settings.json に mcpServers と旧形式の mcp_servers の両方があり、この場合 Muse Code はどちらも読み込みません。どちらか一方だけを残してください。",
    "Muse Code's settings.json could not be read as JSON.": "Muse Code の settings.json を JSON として読み取れませんでした。",
    "The Agent returned an unrecognized listing. No empty inventory was inferred.": "Agent が返した一覧を認識できませんでした。空の一覧とはみなしていません。",
    "The Agent's listing timed out.": "Agent の一覧の読み取りがタイムアウトしました。",
    "The Agent is still refreshing what this lists. Refresh in a moment.": "Agent がこの一覧の内容をまだ更新しています。少ししてから更新してください。",
    "The Agent could not provide this listing. Check its CLI for details.": "Agent はこの一覧を提供できませんでした。詳細は CLI で確認してください。",
    "The Agent could not provide this listing through its current interface.": "Agent の現在のインターフェースではこの一覧を提供できませんでした。",
    "The Agent did not return the expected JSON listing.": "Agent は想定した JSON の一覧を返しませんでした。",
    "Could not start the Agent's listing command.": "Agent の一覧コマンドを起動できませんでした。",
    "The Agent's listing exceeded the read limit.": "Agent の一覧が読み取り上限を超えました。",
    "This Agent's CLI offers no plugin catalog.": "この Agent の CLI にはプラグインカタログがありません。",
    "Codex's remote catalog could not be read.": "Codex のリモートカタログを読み取れませんでした。",
    "The Agent did not answer.": "Agent から応答がありませんでした。",
    "The Agent did not return the expected catalog.": "Agent は想定したカタログを返しませんでした。",
    "Grok Build does not trust this folder yet, so it neither runs nor lists the project's own hooks. A Grok Build conversation opened in this folder asks whether to trust it.": "Grok Build はまだこのフォルダーを信頼していないため、プロジェクト独自のフックを実行も一覧表示もしません。このフォルダーで Grok Build の会話を開くと、信頼するかどうかを尋ねます。",
  },
};

const translate = (table: Translated, locale: Locale, text: string) => locale === "en" ? text : table[locale][text] ?? text;

/** A refusal agentd explains, in `locale`; nothing for any other error. */
export function extensionRefusal(locale: Locale, message: string): string | undefined {
  return message in EXTENSION_REFUSAL_TEXT["zh-Hans"] ? translate(EXTENSION_REFUSAL_TEXT, locale, message) : undefined;
}

/** A section's explanation in `locale`; one an Agent gives itself keeps its words. */
export function extensionDetail(locale: Locale, detail: string): string {
  return translate(EXTENSION_DETAIL_TEXT, locale, detail);
}

/** A command's description in `locale`: agentd's own English translated, anything else as reported. */
export function agentCommandDescription(locale: Locale, description: string): string {
  return translate(AGENT_COMMAND_TEXT, locale, description);
}

/** A notice in `locale` when its words are fixed; anything else as the Agent said it. */
/**
 * What agentd itself writes as a command's output in a conversation, not an
 * Agent: a Claude Code `/loop` it scheduled (main.rs), a Grok Build
 * compaction (acp_session.rs) and Muse Code's (muse_msp_session.rs). Any
 * other output -- an Agent's own -- keeps its words. They read English among
 * translated screens (seen in 00.67's acceptance).
 */
const COMMAND_OUTPUT_TEXT: Translated = {
  "zh-Hans": {
    "Conversation context compacted.": "对话上下文已压缩。",
    "Muse accepted the compaction request for this session.": "Muse 接受了这段对话的压缩请求，几秒内压完。",
  },
  ja: {
    "Conversation context compacted.": "会話のコンテキストを圧縮しました。",
    "Muse accepted the compaction request for this session.": "Muse がこの会話の圧縮を受け付けました。数秒で終わります。",
  },
};
const LOOP_SCHEDULED = /^### Claude Code \/loop\n\nScheduled in Synchord: this conversation runs the prompt every (\d+) (second|minute|hour|day)s? \(task `([^`]+)`\)\. The first run is at the next interval; pause, edit or delete it with the scheduled tasks for this conversation\.$/;
const LOOP_UNITS: Readonly<Record<Exclude<Locale, "en">, Readonly<Record<string, string>>>> = {
  "zh-Hans": { second: "秒", minute: "分钟", hour: "小时", day: "天" },
  ja: { second: "秒", minute: "分", hour: "時間", day: "日" },
};

export function commandOutputText(locale: Locale, text: string): string {
  if (locale === "en") return text;
  const loop = LOOP_SCHEDULED.exec(text);
  if (loop) {
    const [, count, unit, task] = loop;
    return locale === "ja"
      ? `### Claude Code /loop\n\nSynchord の定期タスクにしました。この会話でこのプロンプトを ${count}${LOOP_UNITS.ja[unit]}ごとに実行します（タスク \`${task}\`）。最初の実行は次の間隔のあとです。この会話の定期タスクから一時停止・編集・削除できます。`
      : `### Claude Code /loop\n\n已在 Synchord 里设为定时任务：这段对话每 ${count} ${LOOP_UNITS["zh-Hans"][unit]}运行一次这条提示（任务 \`${task}\`）。第一次在下一个间隔运行；可以在这段对话的定时任务里暂停、修改或删除。`;
  }
  return translate(COMMAND_OUTPUT_TEXT, locale, text);
}

export function agentNotice(locale: Locale, text: string): string {
  if (locale === "en") return text;
  for (const [pattern, words] of AGENT_NOTICE_PATTERNS[locale]) {
    const match = pattern.exec(text);
    if (match) return words(...match.slice(1));
  }
  return translate(AGENT_NOTICE_TEXT, locale, text);
}

/**
 * Why agentd could not preview a PDF or an Office file (`workspace/documents.rs`): its fixed refusals, and the ones naming a part,
 * a sheet or a limit. A system error keeps its own words.
 */
export const DOCUMENT_PREVIEW_TEXT: Translated = {
  "zh-Hans": {
    "preview reads PDF, Word, Excel and PowerPoint files": "预览只读取 PDF、Word、Excel 和 PowerPoint 文件。",
    "the file does not begin as a PDF does; it was not read": "这个文件的开头不是 PDF 的样子，没有读取。",
    "the file is not an Office Open XML package (a password-protected Office file is not one either); it was not read": "这不是 Office Open XML 文件（设了密码的 Office 文件也不是），没有读取。",
    "the preview stopped at its 10 second limit": "预览到了 10 秒的上限，已停下。",
    "the workbook has no worksheet": "这个工作簿里没有工作表。",
    "the worksheet's part is missing": "这张工作表的内容不在文件里。",
  },
  ja: {
    "preview reads PDF, Word, Excel and PowerPoint files": "プレビューで読めるのは PDF、Word、Excel、PowerPoint のファイルです。",
    "the file does not begin as a PDF does; it was not read": "このファイルは PDF の形式で始まっていないため、読み込みませんでした。",
    "the file is not an Office Open XML package (a password-protected Office file is not one either); it was not read": "Office Open XML のファイルではありません（パスワード付きの Office ファイルも同様です）。読み込みませんでした。",
    "the preview stopped at its 10 second limit": "プレビューが 10 秒の上限に達したため停止しました。",
    "the workbook has no worksheet": "このブックにはワークシートがありません。",
    "the worksheet's part is missing": "このワークシートの内容がファイルにありません。",
  },
};

const DOCUMENT_PREVIEW_PATTERNS: Readonly<Record<Exclude<Locale, "en">, ReadonlyArray<readonly [RegExp, (...parts: string[]) => string]>>> = {
  "zh-Hans": [
    [/^the file is over the (\d+) MiB preview limit; it was not read$/, (limit) => `文件超过 ${limit} MiB 的预览上限，没有读取。`],
    [/^the package's (.+) inflates past (\d+) MiB; it was not read$/, (part, limit) => `文件中的 ${part} 解压后超过 ${limit} MiB，没有读取。`],
    [/^the package inflates past (\d+) MiB; the preview stopped$/, (limit) => `文件解压后超过 ${limit} MiB，预览已停下。`],
    [/^the package holds over (\d+) parts; it was not read$/, (count) => `文件里的部件超过 ${count} 个，没有读取。`],
    [/^the package has no (.+); it is not the file its name says$/, (part) => `文件里没有 ${part}，它不是扩展名说的那种文件。`],
    [/^the workbook has no worksheet named (.+)$/, (name) => `这个工作簿里没有名为「${name}」的工作表。`],
  ],
  ja: [
    [/^the file is over the (\d+) MiB preview limit; it was not read$/, (limit) => `ファイルがプレビューの上限 ${limit} MiB を超えているため、読み込みませんでした。`],
    [/^the package's (.+) inflates past (\d+) MiB; it was not read$/, (part, limit) => `ファイル内の ${part} は展開すると ${limit} MiB を超えるため、読み込みませんでした。`],
    [/^the package inflates past (\d+) MiB; the preview stopped$/, (limit) => `ファイルを展開すると ${limit} MiB を超えるため、プレビューを停止しました。`],
    [/^the package holds over (\d+) parts; it was not read$/, (count) => `ファイルのパーツが ${count} 個を超えるため、読み込みませんでした。`],
    [/^the package has no (.+); it is not the file its name says$/, (part) => `ファイルに ${part} がありません。拡張子のとおりのファイルではありません。`],
    [/^the workbook has no worksheet named (.+)$/, (name) => `このブックに「${name}」という名前のワークシートはありません。`],
  ],
};

/** A document preview's refusal in `locale`; any other error as agentd said it. */
export function documentPreviewError(locale: Locale, message: string): string {
  if (locale === "en") return message;
  for (const [pattern, words] of DOCUMENT_PREVIEW_PATTERNS[locale]) {
    const match = pattern.exec(message);
    if (match) return words(...match.slice(1));
  }
  return translate(DOCUMENT_PREVIEW_TEXT, locale, message);
}

/** Why a subagent's row has no latest message, where agentd words it; an Agent's own error stays. */
export const SUBAGENT_PREVIEW_TEXT: Translated = {
  "zh-Hans": {
    "No message was found in the bounded history tail; older or unsupported content was omitted.": "最近的记录里没有找到消息；更早或不支持的内容已省略。",
    "Claude Code reported a different agent for this child": "Claude Code 对这个子代理报告了不一致的身份",
    "Muse Code has not started this child yet": "Muse Code 还没有启动这个子代理",
    "Muse Code records disagree about this child's owner": "Muse Code 的记录对这个子代理属于谁说法不一",
    "Muse Code session record has unreadable lines": "Muse Code 的会话记录里有读不出的行",
    "The child has not written anything yet": "这个子代理还没有写下任何内容",
  },
  ja: {
    "No message was found in the bounded history tail; older or unsupported content was omitted.": "直近の履歴にメッセージが見つかりませんでした。古い内容や未対応の内容は省略されています。",
    "Claude Code reported a different agent for this child": "Claude Code がこのサブエージェントについて異なるエージェントを報告しました",
    "Muse Code has not started this child yet": "Muse Code はまだこのサブエージェントを開始していません",
    "Muse Code records disagree about this child's owner": "Muse Code の記録で、このサブエージェントの所有者が一致していません",
    "Muse Code session record has unreadable lines": "Muse Code のセッション記録に読み取れない行があります",
    "The child has not written anything yet": "このサブエージェントはまだ何も書いていません",
  },
};

export function subagentPreviewReason(locale: Locale, reason: string): string {
  return translate(SUBAGENT_PREVIEW_TEXT, locale, reason);
}

/**
 * What agentd says about deleting from an Agent's own history: what each
 * removal covers, why one is not offered, and its refusals
 * (`native_history/mod.rs`, `removal.rs`). Anything else stays as written.
 */
export const NATIVE_HISTORY_TEXT: Translated = {
  "zh-Hans": {
    "Delete the selected Codex rollout and native history entry; Synchord's saved conversation remains": "删除这段对话在 Codex 里的记录文件和历史条目；Synchord 里保存的对话保留。",
    "Delete this Claude Code transcript and its subagent transcripts; project memory and auxiliary history remain": "删除这段 Claude Code 对话的记录和它的子代理记录；项目记忆和其它辅助历史保留。",
    "Delete this Grok Build conversation through its native owner; Synchord's saved conversation remains": "由 Grok Build 自己删除这段对话；Synchord 里保存的对话保留。",
    "Deleting Antigravity CLI or desktop history is not available: no verified store-wide exclusive lock or safe connection to its existing native writer; per-conversation presence locks do not exclude new writers, and another server can lose history": "Antigravity 的 CLI 和桌面版历史还不能删除：没法确认此刻没有别的程序在写这份历史，也没有安全的办法接到正在写它的那个程序上；这时去动它可能会丢历史。",
    "Delete this Muse Code conversation and its cached transcript view; Synchord's saved conversation remains": "删除这段 Muse Code 对话和它缓存的记录视图；Synchord 里保存的对话保留。",
    "Delete this server conversation, its subagents and artifacts through Synchord's server; a saved Synchord record remains read-only": "通过 Synchord 的服务删除这段对话，以及它的子代理和产物；Synchord 里保存的记录保留，但只能查看。",
    "Codex desktop history is read-only at its original store: agentd cannot verify exclusive ownership by the Windows desktop writer; deleting its rollout or databases while it runs is unverified": "Codex 桌面版的历史在原处只能读：无法确认 Windows 上的桌面版没有在写它，在它运行时删除记录文件或数据库没有验证过。",
    "Close this Muse Code conversation in Synchord before deleting its native history.": "请先在 Synchord 里关闭这段 Muse Code 对话，再删除它自己的历史。",
    "This Muse Code conversation is open in another client; close it there before deleting its native history.": "这段 Muse Code 对话正在别的客户端里打开着；请先在那边关闭，再删除它自己的历史。",
    "This Muse Code conversation was not found in its native history.": "在 Muse Code 自己的历史里没有找到这段对话。",
    "The conversation directory was already gone; only its cached view was removed.": "这段对话的目录早已不在，只删除了它缓存的视图。",
    "Antigravity's conversation or a subagent is running or awaiting a decision; finish it before deleting": "这段 Antigravity 对话或它的子代理正在运行，或在等你决定；请等它结束后再删除。",
    "Delete the parent conversation; a subagent is not independent history": "请删除它的父对话；子代理的对话不是独立的历史。",
    "Antigravity acknowledged deletion but its conversation database remains; the saved record was retained": "Antigravity 回报已删除，但它的对话数据库里还在；Synchord 保存的记录没有动。",
    "Close this Codex conversation in Synchord before deleting its native history": "请先在 Synchord 里关闭这段 Codex 对话，再删除它自己的历史。",
    "Close this Claude Code conversation in Synchord before deleting its native history": "请先在 Synchord 里关闭这段 Claude Code 对话，再删除它自己的历史。",
    "This native conversation is opening in Synchord; close it before deleting its native history": "这段对话正在 Synchord 里打开；请先关闭它，再删除它自己的历史。",
    // Antigravity's server history, as its lane listed them.
    "Antigravity can retain stale catalog summaries; rows with missing databases are omitted": "Antigravity 可能还留着旧的目录摘要；找不到数据库的那几行不会列出来。",
    "Close this Antigravity conversation in Synchord before deleting its server history; running turns cannot be deleted": "请先在 Synchord 里关闭这段 Antigravity 对话，再删除它在服务器上的历史；正在运行的轮次删不了。",
    "This server conversation is opening in Synchord; close it before deleting": "这段服务器上的对话正在 Synchord 里打开；请先关闭它再删除。",
    "Antigravity's conversation has running subagents; finish them before deleting": "这段 Antigravity 对话还有在跑的子代理；等它们结束后再删除。",
    "Close all Claude Code native clients and their children, then confirm nativeClientsClosed before deleting; an open CLI can write this history back": "请先关闭所有 Claude Code 客户端和它们的子代理并确认；开着的 CLI 可能把这段历史重新写回去。",
    "Deleting this Agent's CLI history is not available": "这个 Agent 的 CLI 历史不能删除。",
    "Native history deletion requires the canonical conversation UUID": "删除需要这段对话的标准 UUID。",
    "Codex auxiliary logs/databases and child histories are outside this measured deletion scope": "Codex 的辅助日志、数据库和子对话的历史不在这次删除的范围内。",
    "This desktop entry retains display history but its original rollout/model context is missing; it can be previewed, but cannot be copied for continuation": "这条桌面版记录只剩显示用的内容，原来的对话上下文已经不在了：能看，但不能复制过来接着聊。",
    "Codex desktop history is missing a predecessor rollout": "这段桌面版对话缺了它前面那一段的记录，不能复制过来接着聊。",
    "Codex desktop history has cyclic or excessive lineage": "这段桌面版对话的前后关系不对（绕成了圈，或者接得太长），不能复制过来接着聊。",
    "Preview reconstructed from a private rollout-only snapshot; the desktop store was not opened by a writer. Copying later takes a fresh snapshot.": "这里显示的是从一份私下拷贝重建的内容，没有往桌面版的历史里写任何东西；复制接着聊时会重新拷贝一次。",
    "A Codex desktop copy requires a host-mapped, available workspacePath": "复制接着聊需要一个这里能用的文件夹；这个文件夹找不到，请换一个。",
    "Codex desktop history changed during its snapshot; retry after the native turn finishes": "拷贝时 Codex 桌面版正好在改这段历史；等它这一轮结束后再试。",
    "A predecessor identity already exists in this Codex profile; copying cannot replace or archive that native conversation": "这段对话前面的一段已经在 Synchord 用的 Codex 里了；复制不会替换或归档那段对话，所以没有复制。",
    "Muse Code history search stopped reading message text after 8 seconds; later conversations matched on titles only.": "搜索读了 8 秒消息正文后停下了，后面的对话只按标题找。",
    "Muse Code history search stopped reading message text after its 32 MiB budget; later conversations matched on titles only.": "搜索读满 32 MiB 消息正文后停下了，后面的对话只按标题找。",
    "Muse Code history search reads only the newest 2 MiB of a conversation's message text; older parts were not searched.": "每段对话只搜了最新的 2 MiB 消息正文，更早的部分没有搜。",
    "Invalid Muse Code history search (maximum 1024 bytes)": "搜索词无效：最长 1024 字节，也不能有控制字符。",
    "Muse Code history cursor does not match this search; refresh the catalog": "翻页和这次搜索对不上，请刷新列表。",
    "Invalid Muse Code history cursor": "翻页位置无效，请刷新列表。",
    "The Muse Code history catalog exceeds the search scan limit.": "Muse Code 的历史太多，超过了搜索能查的上限。",
    "Muse Code data home is unavailable.": "找不到 Muse Code 的数据目录。",
    "Invalid Grok Build history search (maximum 1024 bytes)": "搜索词无效：最长 1024 字节，也不能有控制字符。",
    "Grok Build history cursor does not match this search; refresh the catalog": "翻页和这次搜索对不上，请刷新列表。",
    "Invalid Grok Build history cursor": "翻页位置无效，请刷新列表。",
    "Grok Build has no absolute home directory here": "这里找不到 Grok Build 的主目录。",
    "Invalid Claude Code history search (maximum 1024 bytes)": "搜索词无效：最长 1024 字节，也不能有控制字符。",
    "Invalid Claude Code history search cursor": "翻页位置无效，请刷新列表。",
    "Claude Code history cursor does not match this search; refresh the catalog": "翻页和这次搜索对不上，请刷新列表。",
    "Claude Code history search stopped while reading message text (time limit); remaining text was not searched.": "搜索读消息正文时到了时间上限，剩下的内容没有搜。",
    "Images in the Claude Code transcript are not copied.": "Claude Code 记录里的图片没有复制过来。",
    "Files in the Claude Code transcript are not copied.": "Claude Code 记录里的文件没有复制过来。",
    "Codex desktop history is no longer present": "这段对话已经不在 Codex 桌面版的记录里了。",
    // The notes of a history page's preview (native_history/**), which stood in
    // English in a Chinese History until 2026-10-24.
    "A native turn has no verified terminal; its completion is not inferred.": "Agent 自己的记录里有一轮没有确认结束，这里不替它判断完成没有。",
    "Native attachment bytes are not copied into this transcript.": "附件的内容没有复制到这份记录里。",
    "Native checkpoint, ephemeral and system context records are not replayed as messages.": "Agent 自己记录里的检查点、临时内容和系统上下文不作为消息显示。",
    "Native conversation-history context cannot reconstruct the earlier turns.": "Agent 自己记录里的上下文还原不出更早的几轮。",
    "Some native steps precede the first readable user turn.": "有些步骤在第一条能读出的用户消息之前。",
    "Native structured finish output is not decoded.": "结构化的收尾输出没有解读。",
    "Native external output and media are referenced only; their contents are not fetched.": "外部输出和媒体只列出引用，不读取内容。",
    "A native command contains only its recorded truncated output.": "有一条命令只存了截断后的输出。",
    "The transcript step count differs from its summary; earlier messages may be missing.": "记录里的步骤数和摘要对不上，更早的消息可能缺了。",
    "Continue can still use the native conversation once idle, without importing earlier messages.": "等它空闲后仍可以「继续」这段对话，只是不导入更早的消息。",
    "Native history is a snapshot, not a cross-client lock. Finish work in the CLI before continuing here.": "这里是 Agent 自己历史的快照，不会锁住别的客户端。先在命令行里做完，再到这里继续。",
    "Claude Code compacted earlier messages; this preview starts after the compaction.": "Claude Code 压缩过更早的消息，这里从压缩之后开始显示。",
    "Some tool calls have no recorded result in the transcript.": "记录里有些工具调用没有结果。",
    "Claude Code does not record whether another app has this conversation open; finish it there before continuing here.": "Claude Code 不记录这段对话是否在别的应用里开着；如果开着，先在那边做完，再到这里继续。",
    "Native attachment payloads are not included in this transcript.": "附件的内容不在这份记录里。",
    "Grok Build does not lock its sessions: if this conversation is still open in Grok, continuing it here and there writes both into one history.": "Grok Build 不锁定会话：如果这段对话还在 Grok 里开着，两边都接着聊会写进同一份历史。",
    "This Grok Build conversation is open in another Grok Build process, and Grok Build 2.x opens a conversation in one process at a time. Close it there to read it here.": "这段 Grok Build 对话正开在另一个 Grok Build 进程里。Grok Build 2.x 同一时间只让一个进程打开一段对话；先在那边关掉，才能在这里查看。",
    "Grok Build 2.x did not search its own conversations, so some may be missing here.": "Grok Build 2.x 没能搜索它自己的对话，这里可能缺了一些。",
    "This conversation is open in Synchord, and Grok Build 2.x opens a conversation in one process at a time. What is shown here is Synchord's own record of it.": "这段对话正开在 Synchord 里。Grok Build 2.x 同一时间只让一个进程打开一段对话，所以这里显示的是 Synchord 自己的记录。",
    "Only part of the native history was readable at its recorded boundary. Refresh before importing.": "Agent 自己的历史在记录的边界处只读出了一部分。导入前请先刷新。",
    "Some native deltas have no retained opening item; their text is unavailable. Refresh before importing.": "有些增量找不到开头那一项，文字读不出来。导入前请先刷新。",
    "Some native tool output or text is abbreviated; the complete output remains in the CLI history.": "有些工具输出或文字被缩短了，完整内容仍在命令行的历史里。",
  },
  ja: {
    "Delete the selected Codex rollout and native history entry; Synchord's saved conversation remains": "この会話の Codex 側の記録ファイルと履歴の項目を削除します。Synchord に保存した会話は残ります。",
    "Delete this Claude Code transcript and its subagent transcripts; project memory and auxiliary history remain": "この Claude Code の会話記録とサブエージェントの記録を削除します。プロジェクトのメモリーと補助的な履歴は残ります。",
    "Delete this Grok Build conversation through its native owner; Synchord's saved conversation remains": "Grok Build 自身にこの会話を削除させます。Synchord に保存した会話は残ります。",
    "Deleting Antigravity CLI or desktop history is not available: no verified store-wide exclusive lock or safe connection to its existing native writer; per-conversation presence locks do not exclude new writers, and another server can lose history": "Antigravity の CLI とデスクトップ版の履歴はまだ削除できません。ほかのプログラムが書き込んでいないことを確認できず、書き込んでいるプログラムに安全につなぐ方法もないため、履歴を失うおそれがあります。",
    "Delete this Muse Code conversation and its cached transcript view; Synchord's saved conversation remains": "この Muse Code の会話と、そのキャッシュされた記録ビューを削除します。Synchord に保存した会話は残ります。",
    "Delete this server conversation, its subagents and artifacts through Synchord's server; a saved Synchord record remains read-only": "Synchord のサーバーを通じて、この会話とそのサブエージェント、成果物を削除します。Synchord に保存した記録は読み取り専用で残ります。",
    "Codex desktop history is read-only at its original store: agentd cannot verify exclusive ownership by the Windows desktop writer; deleting its rollout or databases while it runs is unverified": "Codex デスクトップ版の履歴は、元の保存先では読み取り専用です。Windows のデスクトップ版が書き込んでいないことを確認できず、実行中に記録ファイルやデータベースを削除することは検証されていません。",
    "Close this Muse Code conversation in Synchord before deleting its native history.": "先に Synchord でこの Muse Code の会話を閉じてから、その履歴を削除してください。",
    "This Muse Code conversation is open in another client; close it there before deleting its native history.": "この Muse Code の会話は別のクライアントで開いています。そちらで閉じてから、その履歴を削除してください。",
    "This Muse Code conversation was not found in its native history.": "Muse Code 自身の履歴に、この会話は見つかりませんでした。",
    "The conversation directory was already gone; only its cached view was removed.": "会話のディレクトリはすでになく、キャッシュされたビューだけを削除しました。",
    "Antigravity's conversation or a subagent is running or awaiting a decision; finish it before deleting": "この Antigravity の会話またはサブエージェントが実行中か、判断を待っています。終わってから削除してください。",
    "Delete the parent conversation; a subagent is not independent history": "親の会話を削除してください。サブエージェントの会話は独立した履歴ではありません。",
    "Antigravity acknowledged deletion but its conversation database remains; the saved record was retained": "Antigravity は削除を受け付けましたが、会話のデータベースに残っています。保存した記録はそのままです。",
    "Close this Codex conversation in Synchord before deleting its native history": "先に Synchord でこの Codex の会話を閉じてから、その履歴を削除してください。",
    "Close this Claude Code conversation in Synchord before deleting its native history": "先に Synchord でこの Claude Code の会話を閉じてから、その履歴を削除してください。",
    "This native conversation is opening in Synchord; close it before deleting its native history": "この会話は Synchord で開いている途中です。閉じてから、その履歴を削除してください。",
    "Antigravity can retain stale catalog summaries; rows with missing databases are omitted": "Antigravity は古い一覧の要約を残すことがあります。データベースが見つからない行は表示しません。",
    "Close this Antigravity conversation in Synchord before deleting its server history; running turns cannot be deleted": "サーバー上の履歴を削除する前に、Synchord でこの Antigravity の会話を閉じてください。実行中のターンは削除できません。",
    "This server conversation is opening in Synchord; close it before deleting": "このサーバー上の会話は Synchord で開いている途中です。閉じてから削除してください。",
    "Antigravity's conversation has running subagents; finish them before deleting": "この Antigravity の会話には実行中のサブエージェントがあります。終わってから削除してください。",
    "Close all Claude Code native clients and their children, then confirm nativeClientsClosed before deleting; an open CLI can write this history back": "Claude Code のクライアントとそのサブエージェントをすべて閉じてから確認してください。開いたままの CLI がこの履歴を書き戻すことがあります。",
    "Deleting this Agent's CLI history is not available": "この Agent の CLI 履歴は削除できません。",
    "Native history deletion requires the canonical conversation UUID": "削除にはこの会話の正規の UUID が必要です。",
    "Codex auxiliary logs/databases and child histories are outside this measured deletion scope": "Codex の補助ログ、データベース、子の会話の履歴は、この削除の範囲に含まれません。",
    "This desktop entry retains display history but its original rollout/model context is missing; it can be previewed, but cannot be copied for continuation": "このデスクトップ版の記録には表示用の内容しか残っておらず、元の会話のコンテキストがありません。表示はできますが、コピーして続けることはできません。",
    "Codex desktop history is missing a predecessor rollout": "このデスクトップ版の会話は前の部分の記録が欠けているため、コピーして続けることはできません。",
    "Codex desktop history has cyclic or excessive lineage": "このデスクトップ版の会話は前後のつながりが正しくない（循環しているか、長すぎる）ため、コピーして続けることはできません。",
    "Preview reconstructed from a private rollout-only snapshot; the desktop store was not opened by a writer. Copying later takes a fresh snapshot.": "ここに表示しているのは、記録を別の場所にコピーして組み立て直したものです。デスクトップ版の履歴には何も書き込んでいません。コピーして続けるときは、改めてコピーを取ります。",
    "A Codex desktop copy requires a host-mapped, available workspacePath": "コピーして続けるには、ここで使えるフォルダーが必要です。このフォルダーが見つからないので、別のフォルダーを選んでください。",
    "Codex desktop history changed during its snapshot; retry after the native turn finishes": "コピー中に Codex デスクトップ版がこの履歴を書き換えました。そのターンが終わってから、もう一度試してください。",
    "A predecessor identity already exists in this Codex profile; copying cannot replace or archive that native conversation": "この会話の前の部分は、Synchord が使う Codex にすでにあります。その会話を置き換えたりアーカイブしたりはしないため、コピーしませんでした。",
    "Muse Code history search stopped reading message text after 8 seconds; later conversations matched on titles only.": "検索はメッセージ本文を 8 秒読んだところで止めました。それ以降の会話はタイトルだけで探しています。",
    "Muse Code history search stopped reading message text after its 32 MiB budget; later conversations matched on titles only.": "検索はメッセージ本文を上限の 32 MiB まで読んで止めました。それ以降の会話はタイトルだけで探しています。",
    "Muse Code history search reads only the newest 2 MiB of a conversation's message text; older parts were not searched.": "各会話のメッセージ本文は最新の 2 MiB だけを検索しました。それより前の部分は検索していません。",
    "Invalid Muse Code history search (maximum 1024 bytes)": "検索語が無効です。1024 バイトまでで、制御文字は使えません。",
    "Muse Code history cursor does not match this search; refresh the catalog": "ページ位置がこの検索と一致しません。一覧を更新してください。",
    "Invalid Muse Code history cursor": "ページ位置が無効です。一覧を更新してください。",
    "The Muse Code history catalog exceeds the search scan limit.": "Muse Code の履歴が多すぎて、検索で調べられる上限を超えています。",
    "Muse Code data home is unavailable.": "Muse Code のデータフォルダーが見つかりません。",
    "Invalid Grok Build history search (maximum 1024 bytes)": "検索語が無効です。1024 バイトまでで、制御文字は使えません。",
    "Grok Build history cursor does not match this search; refresh the catalog": "ページ位置がこの検索と一致しません。一覧を更新してください。",
    "Invalid Grok Build history cursor": "ページ位置が無効です。一覧を更新してください。",
    "Grok Build has no absolute home directory here": "ここでは Grok Build のホームフォルダーが見つかりません。",
    "Invalid Claude Code history search (maximum 1024 bytes)": "検索語が無効です。1024 バイトまでで、制御文字は使えません。",
    "Invalid Claude Code history search cursor": "ページ位置が無効です。一覧を更新してください。",
    "Claude Code history cursor does not match this search; refresh the catalog": "ページ位置がこの検索と一致しません。一覧を更新してください。",
    "Claude Code history search stopped while reading message text (time limit); remaining text was not searched.": "検索はメッセージ本文を読んでいる途中で時間の上限に達しました。残りは検索していません。",
    "Images in the Claude Code transcript are not copied.": "Claude Code の記録にある画像はコピーしていません。",
    "Files in the Claude Code transcript are not copied.": "Claude Code の記録にあるファイルはコピーしていません。",
    "Codex desktop history is no longer present": "この会話は Codex デスクトップ版の記録にもうありません。",
    // The notes of a history page's preview (native_history/**).
    "A native turn has no verified terminal; its completion is not inferred.": "Agent 自身の記録に、終わったことが確認できないターンがあります。完了したかどうかはここでは判断しません。",
    "Native attachment bytes are not copied into this transcript.": "添付の中身はこの記録にコピーしていません。",
    "Native checkpoint, ephemeral and system context records are not replayed as messages.": "Agent 自身の記録にあるチェックポイント、一時的な内容、システムのコンテキストはメッセージとして表示しません。",
    "Native conversation-history context cannot reconstruct the earlier turns.": "Agent 自身の記録にあるコンテキストからは、それより前のターンを復元できません。",
    "Some native steps precede the first readable user turn.": "最初に読めるユーザーのメッセージより前にあるステップがあります。",
    "Native structured finish output is not decoded.": "構造化された終了時の出力は解読していません。",
    "Native external output and media are referenced only; their contents are not fetched.": "外部の出力とメディアは参照だけを示し、中身は取得しません。",
    "A native command contains only its recorded truncated output.": "切り詰められた出力しか残っていないコマンドがあります。",
    "The transcript step count differs from its summary; earlier messages may be missing.": "記録のステップ数が要約と合いません。前のメッセージが欠けているかもしれません。",
    "Continue can still use the native conversation once idle, without importing earlier messages.": "手が空いたらこの会話を「続ける」ことはできますが、前のメッセージは取り込みません。",
    "Native history is a snapshot, not a cross-client lock. Finish work in the CLI before continuing here.": "ここにあるのは Agent 自身の履歴のスナップショットで、ほかのクライアントをロックしません。CLI で作業を終えてから、ここで続けてください。",
    "Claude Code compacted earlier messages; this preview starts after the compaction.": "Claude Code が前のメッセージを圧縮しました。ここは圧縮のあとから表示しています。",
    "Some tool calls have no recorded result in the transcript.": "記録には、結果の残っていないツール呼び出しがあります。",
    "Claude Code does not record whether another app has this conversation open; finish it there before continuing here.": "Claude Code はこの会話がほかのアプリで開いているかを記録しません。開いていれば、そちらで終えてからここで続けてください。",
    "Native attachment payloads are not included in this transcript.": "添付の中身はこの記録に含まれていません。",
    "Grok Build does not lock its sessions: if this conversation is still open in Grok, continuing it here and there writes both into one history.": "Grok Build はセッションをロックしません。この会話が Grok でまだ開いていると、両方で続けた内容が同じ履歴に書き込まれます。",
    "This Grok Build conversation is open in another Grok Build process, and Grok Build 2.x opens a conversation in one process at a time. Close it there to read it here.": "この Grok Build の会話は別の Grok Build プロセスで開いています。Grok Build 2.x では、1 つの会話を同時に開けるのは 1 つのプロセスだけです。ここで見るには、そちらで閉じてください。",
    "Grok Build 2.x did not search its own conversations, so some may be missing here.": "Grok Build 2.x が自身の会話を検索できなかったため、一部が表示されていない可能性があります。",
    "This conversation is open in Synchord, and Grok Build 2.x opens a conversation in one process at a time. What is shown here is Synchord's own record of it.": "この会話は Synchord で開いています。Grok Build 2.x では、1 つの会話を同時に開けるのは 1 つのプロセスだけなので、ここに表示しているのは Synchord 自身の記録です。",
    "Only part of the native history was readable at its recorded boundary. Refresh before importing.": "Agent 自身の履歴は、記録の区切りのところで一部しか読めませんでした。取り込む前に更新してください。",
    "Some native deltas have no retained opening item; their text is unavailable. Refresh before importing.": "最初の項目が残っていない差分があり、その文字は読めません。取り込む前に更新してください。",
    "Some native tool output or text is abbreviated; the complete output remains in the CLI history.": "ツールの出力や文字の一部は短くしてあります。完全な内容は CLI の履歴に残っています。",
  },
};

export function nativeHistoryText(locale: Locale, text: string): string {
  return translate(NATIVE_HISTORY_TEXT, locale, text);
}

/** How an Agent's memory stands, where agentd words it (Grok Build's); an Agent's own words stay. */
export const AGENT_MEMORY_STATUS: Translated = {
  "zh-Hans": {
    "on for this conversation": "这段对话已开启",
    "off for this conversation": "这段对话已关闭",
    "off in Grok Build's settings": "在 Grok Build 的设置里关闭了",
    "on in Grok Build's settings for new conversations": "在 Grok Build 的设置里已为新对话开启",
    "off for this Grok Build process (GROK_MEMORY=0 or --no-memory)": "这个 Grok Build 进程关闭了记忆（GROK_MEMORY=0 或 --no-memory）",
    "not offered for this conversation": "这段对话不提供",
    "experimental and off; [memory] enabled = true in ~/.grok/config.toml turns it on for new conversations": "这是实验功能，目前关闭；在 ~/.grok/config.toml 里写入 [memory] enabled = true，之后的新对话就会开启",
    "not reported by Grok Build": "Grok Build 没有报告",
  },
  ja: {
    "on for this conversation": "この会話でオン",
    "off for this conversation": "この会話でオフ",
    "off in Grok Build's settings": "Grok Build の設定でオフ",
    "on in Grok Build's settings for new conversations": "Grok Build の設定でオン（新しい会話に適用）",
    "off for this Grok Build process (GROK_MEMORY=0 or --no-memory)": "この Grok Build プロセスではオフ（GROK_MEMORY=0 または --no-memory）",
    "not offered for this conversation": "この会話では利用できません",
    "experimental and off; [memory] enabled = true in ~/.grok/config.toml turns it on for new conversations": "試験的な機能でオフです。~/.grok/config.toml に [memory] enabled = true を書くと、新しい会話でオンになります",
    "not reported by Grok Build": "Grok Build から報告がありません",
  },
};

export function agentMemoryStatus(locale: Locale, status: string): string {
  // Grok Build 1.0.89 adds its capture and dream after the state (grok_memory.rs).
  const [state, ...jobs] = status.split("; ");
  if (!jobs.length || !jobs.every((job) => MEMORY_JOBS[job])) return translate(AGENT_MEMORY_STATUS, locale, status);
  if (locale === "en") return status;
  return [translate(AGENT_MEMORY_STATUS, locale, state), ...jobs.map((job) => MEMORY_JOBS[job][locale])].join("；");
}

/** Grok's memory jobs: capturing notes as it works, and tidying them while idle (`dream`). */
const MEMORY_JOBS: Readonly<Record<string, Record<Exclude<Locale, "en">, string>>> = {
  "capture on": { "zh-Hans": "边做边记：开", ja: "作業中の記録：オン" },
  "capture off": { "zh-Hans": "边做边记：关", ja: "作業中の記録：オフ" },
  "dream on": { "zh-Hans": "空闲时整理：开", ja: "空き時間の整理：オン" },
  "dream off": { "zh-Hans": "空闲时整理：关", ja: "空き時間の整理：オフ" },
};

/** A form's words in `locale` when agentd worded them; an Agent's or a server's keep theirs. */
export function agentFormText(locale: Locale, text: string): string {
  if (locale === "en") return text;
  for (const [pattern, words] of AGENT_FORM_PATTERNS[locale]) {
    const match = pattern.exec(text);
    if (match) return words(...match.slice(1));
  }
  return translate(AGENT_FORM_TEXT, locale, text);
}

/** An approval's title in `locale` when agentd worded it; an Agent's keeps its words. */
export function agentApprovalTitle(locale: Locale, title: string): string {
  return translate(AGENT_APPROVAL_TITLES, locale, title);
}

/** An approval choice's label in `locale`; an Agent's own choices keep their words. */
export function approvalOptionLabel(locale: Locale, label: string): string {
  return translate(APPROVAL_OPTION_TEXT, locale, label);
}

/**
 * A desktop tool's approval in `locale`: its title and its text detail, up to
 * the replacement text, which is the Agent's own. Any other approval is the
 * Agent's and keeps its words.
 */
export function desktopToolApproval<T extends { title: string; detail?: ApprovalDetail }>(locale: Locale, request: T): T {
  if (locale === "en") return request;
  const title = DESKTOP_TOOL_TITLES[locale].find(([english]) => english.endsWith(": ") ? request.title.startsWith(english) : request.title === english);
  if (!title) return request;
  const [english, translated] = title;
  const translatedTitle = english.endsWith(": ") ? translated + request.title.slice(english.length) : translated;
  const tool = request.detail?.tool;
  if (tool?.type !== "text" || !tool.input) return { ...request, title: translatedTitle };
  let verbatim = false;
  const lines = tool.input.text.split("\n").map((line) => {
    if (verbatim) return line;
    if (line === "Replacement text:") verbatim = true;
    const known = DESKTOP_TOOL_LINES[locale].find(([from]) => from.endsWith(" ") ? line.startsWith(from) : line === from);
    return known ? known[1] + line.slice(known[0].length) : line;
  });
  return { ...request, title: translatedTitle, detail: { ...request.detail, tool: { ...tool, input: { ...tool.input, text: lines.join("\n") } } } };
}

/** An allowance window's name in `locale`, part by part: a group an Agent names keeps its name. */
/**
 * The same windows in English as the other languages say them: a week is "7
 * days" whichever Agent names it (Codex "7 days", Claude Code "Seven day",
 * Muse Code "Weekly", Grok Build "Weekly limit").
 */
const QUOTA_WINDOW_ENGLISH: Readonly<Record<string, string>> = {
  "Five hour": "5 hours", "Seven day": "7 days", "Weekly": "7 days", "Weekly limit": "7 days",
};

/** How long a window agentd names lasts, in hours, to put the shorter first. */
const WINDOW_HOURS: Record<string, number> = { "Five hour": 5, "Seven day": 168, "Weekly": 168, "Weekly limit": 168 };

/**
 * An account's windows with, among those of one group ("· Gemini Models"),
 * the shorter first: 5 hours, then 7 days, as every other Agent's read (Antigravity's came the other way round). Groups keep
 * their places, and a window of a length not named here keeps its own.
 */
export function shorterWindowsFirst<T extends { label: string }>(quotas: readonly T[]): T[] {
  const split = (label: string) => { const at = label.indexOf(" · "); return at < 0 ? undefined : { span: WINDOW_HOURS[label.slice(0, at)], group: label.slice(at + 3) }; };
  const places = new Map<string, number[]>();
  quotas.forEach((quota, index) => {
    const parts = split(quota.label);
    if (parts?.span !== undefined) places.set(parts.group, [...(places.get(parts.group) ?? []), index]);
  });
  const ordered = [...quotas];
  for (const indexes of places.values()) {
    const sorted = indexes.map((index) => quotas[index]).sort((a, b) => split(a.label)!.span! - split(b.label)!.span!);
    indexes.forEach((index, at) => { ordered[index] = sorted[at]; });
  }
  return ordered;
}

export function quotaWindowLabel(locale: Locale, label: string): string {
  if (locale === "en") return label.split(" · ").map((part) => QUOTA_WINDOW_ENGLISH[part] ?? part).join(" · ");
  return label.split(" · ").map((part) => {
    const known = QUOTA_WINDOW_TEXT[locale][part];
    if (known) return known;
    const length = /^(\d+) (day|hour|minute)( window)?$/.exec(part);
    if (!length) return part;
    const [, count, unit, window] = length;
    const words = locale === "ja" ? { day: "日間", hour: "時間", minute: "分" } : { day: "天", hour: "小时", minute: "分钟" };
    const measure = `${count} ${words[unit as "day" | "hour" | "minute"]}`;
    return window ? (locale === "ja" ? `${measure}の期間` : `${measure}窗口`) : measure;
  }).join(" · ");
}

/**
 * What agentd says of a side chat kept with its conversation, or not: why one is temporary, what deleting one
 * left of an Agent's own history, why one could not be opened again or
 * deleted, and why a conversation with saved side chats is not deleted yet.
 */
export const SIDE_SERVICE_TEXT: Translated = {
  "zh-Hans": {
    "This side was requested as temporary; it cannot be reopened after closing.": "这次要的是临时旁支，收起后不能再打开。",
    "Codex did not report a saved local paginated source; this side is temporary and cannot be reopened after closing.": "Codex 没有说这段对话保存在本机，所以这个旁支是临时的，收起后不能再打开。",
    "This is a read-only run; its side stays temporary and read-only.": "这是只读的运行，它的旁支也是临时、只读的。",
    "This Codex store does not support saved attached sides; this side is temporary and cannot be reopened after closing.": "这个 Codex 的存储不支持保存旁支，所以这个旁支是临时的，收起后不能再打开。",
    "The newest side transcript could not be confirmed saved; the older saved record was retained.": "无法确认最新的旁支记录已经保存，保留了较早保存的那份。",
    "This side's transcript could not be confirmed saved; it may be unavailable after closing.": "无法确认这个旁支的记录已经保存，收起后可能打不开。",
    "Any Agent-native side history is managed separately; this request removed Synchord's saved side transcript.": "删掉的是 Synchord 保存的旁支记录；Agent 自己的旁支历史由它自己管理，没有动。",
    "Saved side not found.": "找不到这个保存的旁支。",
    "This conversation is not a saved side.": "这段对话不是保存的旁支。",
    "This side is opening; wait and close it before deleting.": "这个旁支正在打开，等它开好、收起后再删。",
    "Safe native deletion of this Agent's saved side is not provided yet; its local record was retained.": "这个 Agent 还不支持安全地删除它自己的旁支历史，本机记录保留着。",
    "The native side is held by another conversation; it was not deleted.": "这个旁支正被另一段对话占用，没有删除。",
    "Codex side deletion timed out; its saved record was retained.": "Codex 删除旁支超时了，保存的记录还在。",
    "Close the current side before reopening another saved side.": "先收起正在开着的旁支，再打开另一个。",
    "Another saved side of this parent is opening; wait for it and close it first.": "这段对话的另一个旁支正在打开，等它开好并收起后再试。",
    "The saved side conversation does not belong to this parent.": "这个保存的旁支不属于这段对话。",
    "Delete the saved side conversations before their native parent. No history was deleted.": "先删除它保存的旁支对话，历史没有删除。",
    "Muse Code no longer has this side's native session. Its saved transcript was retained; no new side was opened in its place. Delete it, or open a new side.": "Muse Code 已经没有这个旁支的原生会话了。保存的记录还在，没有另开一个新的来顶替。可以删掉它，或者新开一个旁支。",
    "Antigravity side history was not deleted because another live Synchord conversation still holds its native session; its saved record was retained.": "这个旁支正被另一段开着的 Synchord 对话占用，Antigravity 那边的历史没有删，保存的记录还在。",
    "Antigravity acknowledged side deletion but its conversation database remains; its saved record was retained.": "Antigravity 说删了这个旁支，但它的对话数据库还在，所以保存的记录也留着。",
    "Antigravity did not confirm side deletion; its saved record was retained.": "Antigravity 没有确认删掉这个旁支，保存的记录还在。",
    "Antigravity side conversations inherit permissions from their parent conversation.": "Antigravity 的旁支沿用这段对话的权限，不能单独改。",
    "Saved side conversations accept text questions only.": "保存的旁支只能问文字问题，不能带图片或附件。",
    "Side conversations cannot be opened inside another side conversation.": "旁支里不能再开旁支。",
    "Antigravity side conversations cannot be forked.": "Antigravity 的旁支不能分叉。",
    "Antigravity side conversations cannot be rewound.": "Antigravity 的旁支不能回退。",
    "Antigravity side conversations do not support turn steering.": "Antigravity 的旁支回答时不能插话，等它答完再问。",
    "Wait for a turn in the parent conversation to finish before opening a side conversation.": "等这段对话答完一轮，再开旁支。",
    "Side conversations cannot be compacted.": "旁支不能压缩。",
  },
  ja: {
    "This side was requested as temporary; it cannot be reopened after closing.": "一時的なサイド会話として開いたため、閉じると開き直せません。",
    "Codex did not report a saved local paginated source; this side is temporary and cannot be reopened after closing.": "Codex がこの会話を手元に保存していると報告しなかったため、このサイド会話は一時的で、閉じると開き直せません。",
    "This is a read-only run; its side stays temporary and read-only.": "読み取り専用の実行のため、サイド会話も一時的で読み取り専用です。",
    "This Codex store does not support saved attached sides; this side is temporary and cannot be reopened after closing.": "この Codex の保存先はサイド会話の保存に対応していないため、一時的で、閉じると開き直せません。",
    "The newest side transcript could not be confirmed saved; the older saved record was retained.": "最新のサイド会話の記録が保存されたか確認できなかったため、以前に保存した記録を残しました。",
    "This side's transcript could not be confirmed saved; it may be unavailable after closing.": "このサイド会話の記録が保存されたか確認できません。閉じると開けなくなるかもしれません。",
    "Any Agent-native side history is managed separately; this request removed Synchord's saved side transcript.": "削除したのは Synchord が保存したサイド会話の記録です。Agent 自身のサイド会話の履歴は Agent が管理しており、そのままです。",
    "Saved side not found.": "保存されたサイド会話が見つかりません。",
    "This conversation is not a saved side.": "この会話は保存されたサイド会話ではありません。",
    "This side is opening; wait and close it before deleting.": "このサイド会話は開いている途中です。開き終わって閉じてから削除してください。",
    "Safe native deletion of this Agent's saved side is not provided yet; its local record was retained.": "この Agent は自身のサイド会話の履歴を安全に削除する方法をまだ提供していません。手元の記録は残してあります。",
    "The native side is held by another conversation; it was not deleted.": "このサイド会話は別の会話が使用中のため、削除しませんでした。",
    "Codex side deletion timed out; its saved record was retained.": "Codex のサイド会話の削除が時間切れになりました。保存した記録は残っています。",
    "Close the current side before reopening another saved side.": "開いているサイド会話を閉じてから、別のサイド会話を開いてください。",
    "Another saved side of this parent is opening; wait for it and close it first.": "この会話の別のサイド会話が開いている途中です。開き終わって閉じてから試してください。",
    "The saved side conversation does not belong to this parent.": "この保存されたサイド会話は、この会話のものではありません。",
    "Delete the saved side conversations before their native parent. No history was deleted.": "先に保存されたサイド会話を削除してください。履歴は削除していません。",
    "Muse Code no longer has this side's native session. Its saved transcript was retained; no new side was opened in its place. Delete it, or open a new side.": "Muse Code にはこのサイド会話のネイティブセッションがもうありません。保存した記録は残してあり、代わりの新しいサイド会話は開いていません。削除するか、新しいサイド会話を開いてください。",
    "Antigravity side history was not deleted because another live Synchord conversation still holds its native session; its saved record was retained.": "開いている別の Synchord の会話がこのサイド会話を使用中のため、Antigravity 側の履歴は削除していません。保存した記録は残っています。",
    "Antigravity acknowledged side deletion but its conversation database remains; its saved record was retained.": "Antigravity はサイド会話を削除したと答えましたが、会話のデータベースが残っているため、保存した記録も残してあります。",
    "Antigravity did not confirm side deletion; its saved record was retained.": "Antigravity がサイド会話の削除を確認しなかったため、保存した記録は残っています。",
    "Antigravity side conversations inherit permissions from their parent conversation.": "Antigravity のサイド会話は元の会話の権限を引き継ぐため、個別には変更できません。",
    "Saved side conversations accept text questions only.": "保存されるサイド会話では、テキストの質問だけを受け付けます。画像や添付ファイルは使えません。",
    "Side conversations cannot be opened inside another side conversation.": "サイド会話の中で、さらにサイド会話は開けません。",
    "Antigravity side conversations cannot be forked.": "Antigravity のサイド会話は分岐できません。",
    "Antigravity side conversations cannot be rewound.": "Antigravity のサイド会話は巻き戻せません。",
    "Antigravity side conversations do not support turn steering.": "Antigravity のサイド会話は回答中に指示を追加できません。答え終わってから質問してください。",
    "Wait for a turn in the parent conversation to finish before opening a side conversation.": "この会話のターンが終わってから、サイド会話を開いてください。",
    "Side conversations cannot be compacted.": "サイド会話は圧縮できません。",
  },
};

/** The worded refusals that carry what agentd found: ids, a count, a cause. */
const SIDE_SERVICE_PATTERNS: Readonly<Record<Exclude<Locale, "en">, ReadonlyArray<readonly [RegExp, (...parts: string[]) => string]>>> = {
  "zh-Hans": [
    [/^Delete this conversation's saved side conversations first \((.+)\)\. No conversation was deleted\.$/, (ids) => `先删除这段对话保存的 ${ids.split(", ").length} 个旁支对话；对话没有删除。`],
    [/^Delete the saved side conversations before their native parent \((.+)\)\. No history was deleted\.$/, (ids) => `先删除它保存的 ${ids.split(", ").length} 个旁支对话；历史没有删除。`],
    [/^Saved side history is unreadable: (.+)\. No conversation was deleted; restore its record before deleting the parent\.$/, (cause) => `读不了保存的旁支记录：${cause}。对话没有删除；先恢复这份记录再删这段对话。`],
    [/^Saved-side storage could not be verified: (.+)$/, (cause) => `无法确认旁支的保存：${cause}`],
    [/^Antigravity side history was not confirmed deleted; its saved record was retained\. Native reason: (.+)$/s, (why) => `无法确认 Antigravity 已删掉这个旁支的历史，保存的记录还在。Antigravity 说：${why}`],
    [/^Codex side history was not confirmed deleted; its saved record was retained\. Close any native client holding this side and retry\. Native reason: (.+)$/s, (why) => `无法确认 Codex 已删掉这个旁支的历史，保存的记录还在。先关掉占用它的 Codex 客户端再试。Codex 说：${why}`],
  ],
  ja: [
    [/^Delete this conversation's saved side conversations first \((.+)\)\. No conversation was deleted\.$/, (ids) => `先にこの会話の保存されたサイド会話 ${ids.split(", ").length} 件を削除してください。会話は削除していません。`],
    [/^Delete the saved side conversations before their native parent \((.+)\)\. No history was deleted\.$/, (ids) => `先に保存されたサイド会話 ${ids.split(", ").length} 件を削除してください。履歴は削除していません。`],
    [/^Saved side history is unreadable: (.+)\. No conversation was deleted; restore its record before deleting the parent\.$/, (cause) => `保存されたサイド会話の記録を読めません：${cause}。会話は削除していません。記録を戻してから削除してください。`],
    [/^Saved-side storage could not be verified: (.+)$/, (cause) => `サイド会話の保存を確認できません：${cause}`],
    [/^Antigravity side history was not confirmed deleted; its saved record was retained\. Native reason: (.+)$/s, (why) => `Antigravity がサイド会話の履歴を削除したか確認できませんでした。保存した記録は残っています。Antigravity の返答：${why}`],
    [/^Codex side history was not confirmed deleted; its saved record was retained\. Close any native client holding this side and retry\. Native reason: (.+)$/s, (why) => `Codex がサイド会話の履歴を削除したか確認できませんでした。保存した記録は残っています。使用中の Codex クライアントを閉じてから試してください。Codex の返答：${why}`],
  ],
};

/** agentd's words about saved side chats in `locale`; anything else keeps its own. */
export function sideServiceText(locale: Locale, text: string): string {
  if (locale === "en") return text;
  for (const [pattern, words] of SIDE_SERVICE_PATTERNS[locale]) {
    const match = pattern.exec(text);
    if (match) return words(...match.slice(1));
  }
  return translate(SIDE_SERVICE_TEXT, locale, text);
}

/** How many saved side chats keep a conversation from being deleted, when that is why; undefined otherwise. */
export function savedSidesBlockingDelete(message: string): number | undefined {
  const match = /^Delete this conversation's saved side conversations first \((.+)\)\. No conversation was deleted\.$/.exec(message);
  return match ? match[1].split(", ").length : undefined;
}
