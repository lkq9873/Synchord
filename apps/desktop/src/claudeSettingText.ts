import type { Locale } from "./i18n";

/**
 * What each of Claude Code's settings does, in the reader's language. The
 * service hands each key's and field's description over as Claude Code's
 * own schema words it (claude_settings.rs and its controls.rs), in English;
 * these are keyed by that exact English, as choiceText.ts is, so a
 * description that changes shows its new English rather than a stale
 * translation. The keys themselves stay as the files spell them.
 */
type Table = Readonly<Record<string, string>>;

const zhHans: Table = {
  "Request API-side thinking summaries and show them in the conversation and in the transcript view (ctrl+o). Set explicitly to override the default for your install.":
    "请求 API 端的思考摘要，显示在对话和记录视图（Ctrl+O）里。明确设置后会覆盖这台机器上的默认值。",
  "When false, thinking is disabled. When absent or true, thinking is enabled automatically for supported models.":
    "设为 false 时关闭思考；不设或设为 true 时，支持的模型自动开启思考。",
  "Enable auto-memory for this project. When false, Claude will not read from or write to the auto-memory directory.":
    "为这个项目开启自动记忆。设为 false 时，Claude 不读也不写自动记忆目录。",
  "Enable or disable the Workflows feature for this user. Unset = default by plan once the feature is available.":
    "为当前用户开启或关闭「工作流」功能。不设时，功能上线后按套餐的默认值。",
  "Automatically compact conversation when context fills": "上下文快满时自动压缩对话。",
  "Disable all hooks and statusLine execution: the hooks defined in settings files and by installed plugins.":
    "停用所有钩子和状态栏命令：设置文件里定义的，以及已安装插件带来的。",
  "Deprecated: Use attribution instead. Whether to include Claude's co-authored by attribution in commits and PRs (defaults to true)":
    "已弃用，请改用 attribution。是否在提交和 PR 里加上 Claude 的共同作者署名（默认加）。",
  "Include built-in commit and PR workflow instructions in Claude's system prompt (default: true)":
    "在 Claude 的系统提示里带上内置的提交和 PR 流程说明（默认带）。",
  "Whether file picker should respect .gitignore files (default: true). Note: .ignore files are always respected.":
    "选文件时是否遵守 .gitignore（默认遵守）。.ignore 文件总是遵守。",
  "Whether to show tips in the spinner": "等待动画旁是否显示小提示。",
  "Whether to disable syntax highlighting in diffs": "是否关闭差异里的语法高亮。",
  "Reduce or disable animations for accessibility (spinner shimmer, flash effects, etc.)": "减少或关闭动画（等待动画的闪烁、闪光效果等），便于无障碍使用。",
  "Auto-scroll the conversation view to bottom (fullscreen mode only)": "对话视图自动滚到底部（仅全屏模式）。",
  "Snapshot files before edits so /rewind can restore them": "编辑前给文件拍快照，以便 /rewind 恢复。",
  "Enable the todo / task tracking panel": "开启待办／任务跟踪面板。",
  "Emit OSC 9;4 progress sequences during long operations": "耗时操作时向终端发送 OSC 9;4 进度序列。",
  "Push to mobile when a permission prompt or question is waiting": "有权限请求或问题在等你时推送到手机。",
  "Allow Claude to push proactive mobile notifications": "允许 Claude 主动向手机推送通知。",
  "When true, fast mode is enabled. When absent or false, fast mode is off.": "设为 true 时开启快速模式；不设或设为 false 时关闭。",
  "Override the default model used by Claude Code": "替换 Claude Code 默认使用的模型。",
  "Controls the output style for assistant responses": "回复使用的输出风格。",
  "Preferred language for Claude responses and voice dictation (e.g., \"japanese\", \"spanish\")": "Claude 回复和语音听写的首选语言（例如 \"japanese\"、\"spanish\"）。",
  "Advisor model for the server-side advisor tool.": "服务端顾问工具使用的模型。",
  "Custom directory path for auto-memory storage.": "自动记忆的存放目录。",
  "Number of days to retain chat transcripts before automatic cleanup (default: 30). Minimum 1.": "对话记录保留多少天后自动清理（默认 30），最少 1 天。",
  "Persisted effort level for supported models.": "支持的模型所用的推理强度，会保存下来。",
  "Release channel for auto-updates (latest or stable)": "自动更新的发布渠道（latest 或 stable）。",
  "Default shell for input-box ! commands. Defaults to 'bash' on all platforms (no Windows auto-flip).": "输入框里 ! 命令默认用的 shell。所有平台默认都是 bash（Windows 也不会自动换）。",
  "Default transcript view mode on startup": "启动时默认的记录视图模式。",
  "Advisory size guideline for workflows.": "工作流的规模建议（只作参考）。",
  "Fallback model(s) tried in order when the primary model is overloaded or unavailable. Each element accepts a model name or alias.":
    "主模型过载或不可用时依次尝试的备用模型；每项可以写模型名或别名。",
  // 2.1.329's.
  "Auto-compact window size, in tokens: at least 100000.": "上下文涨到多少 token 时自动压缩，至少 100000。",
  "Custom directory for plan files, relative to project root. If not set, defaults to ~/.claude/plans/": "计划文件存放的目录，相对项目根目录。不设时放在 ~/.claude/plans/。",
  "When a claude.ai usage limit stops your session, wait for the limit to reset and continue the task automatically. When off, the limit dialog offers the wait as a choice instead.":
    "claude.ai 的额度用完、对话停下时，等额度恢复后自动接着做。关掉时，额度提示里把「等一等」作为一个选项给你选。",
  "Attribution for git commits and pull requests.": "git 提交和拉取请求里的署名。",
  "Attribution text for git commits, including any trailers. Empty string hides attribution.": "git 提交的署名文字，包括末尾的 trailer 行。留空就不署名。",
  "Attribution text for pull request descriptions. Empty string hides attribution.": "拉取请求描述里的署名文字。留空就不署名。",
  "Whether to append the claude.ai session link to commits and PRs created from web or Remote Control sessions (default: true).": "从网页或远程控制的会话里创建提交和 PR 时，是否附上 claude.ai 的会话链接（默认附上）。",
  "Per-skill listing overrides keyed by skill name. \"name-only\" lists the skill without its description; \"user-invocable-only\" hides it from the model but keeps /name; \"off\" hides it from both. Absent = on.":
    "按技能名单独设置怎么列出：name-only 只列名字不带说明；user-invocable-only 不给模型看，但你仍能用 /名字；off 两边都不列。不设就是 on。",
  // 2.1.329's Auto mode and sandbox (claude_settings/controls.rs).
  "Natural-language rules for Claude Code's Auto permission mode. Include $defaults in a list to retain its built-in rules.": "Claude Code 的 Auto 权限模式用的自然语言规则。列表里写上 $defaults 才会保留它的内置规则。",
  "Trusted infrastructure and environments the classifier should recognize.": "分类器应当认得的可信基础设施和环境。",
  "Exceptions to the classifier's soft blocks.": "分类器软拦截的例外。",
  "Block these actions unless there is explicit user intent or an allow exception.": "拦下这些操作，除非用户明确要做，或 allow 里有例外。",
  "Block these actions even when explicitly requested.": "即使明确要求也拦下这些操作。",
  "Review Bash and PowerShell commands in Auto mode even when a narrow shell allow rule matches.": "在 Auto 模式下，即使命中了一条范围很窄的 shell 允许规则，也照样审查 Bash 和 PowerShell 命令。",
  "Claude Code's native Bash sandbox. Linux and WSL2 require bubblewrap and socat.": "Claude Code 自带的 Bash 沙箱。Linux 和 WSL2 上要装 bubblewrap 和 socat。",
  "Enable native Bash sandboxing on supported hosts.": "在支持的系统上开启自带的 Bash 沙箱。",
  "Automatically allow Bash commands that run inside the sandbox.": "在沙箱里运行的 Bash 命令自动放行。",
  "Allow Claude Code to request running a command outside the sandbox.": "允许 Claude Code 请求在沙箱外运行命令。",
  "Require the sandbox when it is enabled and refuse commands if it is unavailable.": "开启沙箱后必须用它；沙箱用不了时拒绝运行命令。",
  "Command patterns to run outside the sandbox.": "在沙箱外运行的命令模式。",
  "Filesystem read and write rules for sandboxed commands.": "沙箱里的命令读写文件的规则。",
  "Paths the sandbox can read.": "沙箱可以读的路径。",
  "Paths the sandbox cannot read.": "沙箱不能读的路径。",
  "Paths the sandbox can write.": "沙箱可以写的路径。",
  "Paths the sandbox cannot write.": "沙箱不能写的路径。",
  "Turn off filesystem isolation. Claude Code honors this in user settings when managed policy permits it.": "关掉文件隔离。只有写在用户设置里、管理策略也允许时，Claude Code 才照做。",
  "Network access and proxy settings for sandboxed commands.": "沙箱里的命令联网和走代理的设置。",
  "Allowed domains and IP addresses, with an optional :port.": "允许访问的域名和 IP 地址，可以带 :端口。",
  "Blocked domains and IP addresses, with an optional :port.": "禁止访问的域名和 IP 地址，可以带 :端口。",
  "Unix socket paths the sandbox can reach where individual paths are supported.": "沙箱能连的 Unix 套接字路径（在能按单个路径放行的系统上）。",
  "Allow access to all Unix sockets.": "允许连所有 Unix 套接字。",
  "On macOS, allow local network binding and direct localhost access.": "在 macOS 上允许绑定本地网络端口、直接访问 localhost。",
  "In user settings, block domains outside the allowlist without asking.": "写在用户设置里时，不在允许列表里的域名直接拦下，不再询问。",
  "Local port of an external HTTP proxy that filters sandbox traffic.": "过滤沙箱流量的外部 HTTP 代理在本机的端口。",
  "Local port of an external SOCKS proxy that filters sandbox traffic.": "过滤沙箱流量的外部 SOCKS 代理在本机的端口。",
  "Enable TLS termination by the sandbox proxy in user settings. An empty object uses an ephemeral certificate authority.": "写在用户设置里时，由沙箱代理做 TLS 终止。设成空对象时用临时生成的 CA。",
  "Path to a custom certificate authority certificate.": "自定义 CA 证书的路径。",
  "Path to the custom certificate authority's private key.": "自定义 CA 私钥的路径。",
  "Protect credential files and environment variables. Claude Code honors mask entries in user settings.": "保护凭据文件和环境变量。mask 条目只有写在用户设置里，Claude Code 才照做。",
  "File path to hide or mask inside the sandbox.": "在沙箱里要隐藏、或换成占位内容的文件路径。",
  "Environment variable name to hide or mask inside the sandbox.": "在沙箱里要隐藏、或换成占位内容的环境变量名。",
  "Deny access or substitute a placeholder for the credential.": "拒绝访问，或把凭据换成占位内容。",
  "Hosts where the proxy may substitute the real credential.": "代理可以在这些主机上换回真实凭据。",
  "Pattern with a capture group for the credential value.": "带捕获组的模式，用来取出凭据的值。",
};

const ja: Table = {
  "Request API-side thinking summaries and show them in the conversation and in the transcript view (ctrl+o). Set explicitly to override the default for your install.":
    "API 側の思考の要約を求め、会話とトランスクリプト表示（Ctrl+O）に出します。明示的に設定すると、この環境の既定値を上書きします。",
  "When false, thinking is disabled. When absent or true, thinking is enabled automatically for supported models.":
    "false で思考を無効にします。未設定または true のときは、対応モデルで自動的に有効になります。",
  "Enable auto-memory for this project. When false, Claude will not read from or write to the auto-memory directory.":
    "このプロジェクトで自動メモリーを有効にします。false のとき、Claude は自動メモリーのディレクトリを読み書きしません。",
  "Enable or disable the Workflows feature for this user. Unset = default by plan once the feature is available.":
    "このユーザーのワークフロー機能を有効または無効にします。未設定なら、提供開始後にプランの既定に従います。",
  "Automatically compact conversation when context fills": "コンテキストがいっぱいになったら会話を自動で圧縮します。",
  "Disable all hooks and statusLine execution: the hooks defined in settings files and by installed plugins.":
    "設定ファイルとインストール済みプラグインのフック、ステータスラインの実行をすべて無効にします。",
  "Deprecated: Use attribution instead. Whether to include Claude's co-authored by attribution in commits and PRs (defaults to true)":
    "非推奨：代わりに attribution を使います。コミットと PR に Claude の共同作成者表記を入れるか（既定は入れる）。",
  "Include built-in commit and PR workflow instructions in Claude's system prompt (default: true)":
    "組み込みのコミットと PR の手順を Claude のシステムプロンプトに含めます（既定：含める）。",
  "Whether file picker should respect .gitignore files (default: true). Note: .ignore files are always respected.":
    "ファイル選択で .gitignore に従うか（既定：従う）。.ignore ファイルには常に従います。",
  "Whether to show tips in the spinner": "スピナーにヒントを表示するか。",
  "Whether to disable syntax highlighting in diffs": "差分の構文ハイライトを無効にするか。",
  "Reduce or disable animations for accessibility (spinner shimmer, flash effects, etc.)": "アクセシビリティのため、アニメーション（スピナーのきらめき、フラッシュなど）を減らすか無効にします。",
  "Auto-scroll the conversation view to bottom (fullscreen mode only)": "会話表示を自動で最下部までスクロールします（全画面モードのみ）。",
  "Snapshot files before edits so /rewind can restore them": "編集前にファイルのスナップショットを取り、/rewind で戻せるようにします。",
  "Enable the todo / task tracking panel": "ToDo／タスク管理パネルを有効にします。",
  "Emit OSC 9;4 progress sequences during long operations": "時間のかかる処理中に OSC 9;4 の進捗シーケンスを出力します。",
  "Push to mobile when a permission prompt or question is waiting": "権限の確認や質問が待っているときにモバイルへ通知します。",
  "Allow Claude to push proactive mobile notifications": "Claude が自分からモバイル通知を送ることを許可します。",
  "When true, fast mode is enabled. When absent or false, fast mode is off.": "true で高速モードが有効になります。未設定または false なら無効です。",
  "Override the default model used by Claude Code": "Claude Code が既定で使うモデルを置き換えます。",
  "Controls the output style for assistant responses": "応答の出力スタイルを決めます。",
  "Preferred language for Claude responses and voice dictation (e.g., \"japanese\", \"spanish\")": "Claude の応答と音声入力の優先言語（例：\"japanese\"、\"spanish\"）。",
  "Advisor model for the server-side advisor tool.": "サーバー側のアドバイザーツールが使うモデル。",
  "Custom directory path for auto-memory storage.": "自動メモリーを保存するディレクトリのパス。",
  "Number of days to retain chat transcripts before automatic cleanup (default: 30). Minimum 1.": "会話の記録を自動削除するまでの保持日数（既定 30、最小 1）。",
  "Persisted effort level for supported models.": "対応モデルで使う推論の強さ。保存されます。",
  "Release channel for auto-updates (latest or stable)": "自動更新のリリースチャンネル（latest または stable）。",
  "Default shell for input-box ! commands. Defaults to 'bash' on all platforms (no Windows auto-flip).": "入力欄の ! コマンドの既定のシェル。どのプラットフォームでも既定は bash です（Windows でも自動では切り替わりません）。",
  "Default transcript view mode on startup": "起動時のトランスクリプト表示モード。",
  "Advisory size guideline for workflows.": "ワークフローの規模の目安（参考）。",
  "Fallback model(s) tried in order when the primary model is overloaded or unavailable. Each element accepts a model name or alias.":
    "主モデルが混雑または利用できないときに順に試す予備モデル。各要素にモデル名か別名を書けます。",
  "Auto-compact window size, in tokens: at least 100000.": "自動圧縮を始めるコンテキストの大きさ（トークン数、100000 以上）。",
  "Custom directory for plan files, relative to project root. If not set, defaults to ~/.claude/plans/": "プランファイルを置くフォルダー（プロジェクトのルートからの相対パス）。未設定なら ~/.claude/plans/ です。",
  "When a claude.ai usage limit stops your session, wait for the limit to reset and continue the task automatically. When off, the limit dialog offers the wait as a choice instead.":
    "claude.ai の利用上限で会話が止まったとき、上限が戻るのを待って自動的に続けます。オフのときは、上限のダイアログで待つかどうかを選べます。",
  "Attribution for git commits and pull requests.": "git のコミットとプルリクエストの署名。",
  "Attribution text for git commits, including any trailers. Empty string hides attribution.": "git のコミットの署名（末尾の trailer 行を含む）。空にすると署名しません。",
  "Attribution text for pull request descriptions. Empty string hides attribution.": "プルリクエストの説明に入れる署名。空にすると署名しません。",
  "Whether to append the claude.ai session link to commits and PRs created from web or Remote Control sessions (default: true).": "Web やリモート操作のセッションから作ったコミットと PR に、claude.ai のセッションへのリンクを付けるかどうか（既定は付ける）。",
  "Per-skill listing overrides keyed by skill name. \"name-only\" lists the skill without its description; \"user-invocable-only\" hides it from the model but keeps /name; \"off\" hides it from both. Absent = on.":
    "スキル名ごとの一覧の出し方。name-only は名前だけで説明なし、user-invocable-only はモデルには見せず /名前 だけ残し、off はどちらにも出しません。未設定は on です。",
  // 2.1.329's Auto mode and sandbox (claude_settings/controls.rs).
  "Natural-language rules for Claude Code's Auto permission mode. Include $defaults in a list to retain its built-in rules.": "Claude Code の Auto 権限モードで使う自然言語のルール。リストに $defaults を入れると組み込みのルールが残ります。",
  "Trusted infrastructure and environments the classifier should recognize.": "分類器に信頼できるものとして認識させるインフラと環境。",
  "Exceptions to the classifier's soft blocks.": "分類器のソフトブロックの例外。",
  "Block these actions unless there is explicit user intent or an allow exception.": "ユーザーの明確な意図か allow の例外がない限り、これらの操作をブロックします。",
  "Block these actions even when explicitly requested.": "明示的に求められても、これらの操作をブロックします。",
  "Review Bash and PowerShell commands in Auto mode even when a narrow shell allow rule matches.": "Auto モードでは、範囲の狭いシェルの許可ルールに一致しても、Bash と PowerShell のコマンドを審査します。",
  "Claude Code's native Bash sandbox. Linux and WSL2 require bubblewrap and socat.": "Claude Code 組み込みの Bash サンドボックス。Linux と WSL2 では bubblewrap と socat が必要です。",
  "Enable native Bash sandboxing on supported hosts.": "対応する環境で組み込みの Bash サンドボックスを有効にします。",
  "Automatically allow Bash commands that run inside the sandbox.": "サンドボックス内で実行する Bash コマンドを自動で許可します。",
  "Allow Claude Code to request running a command outside the sandbox.": "Claude Code がサンドボックスの外でのコマンド実行を求められるようにします。",
  "Require the sandbox when it is enabled and refuse commands if it is unavailable.": "有効にしたサンドボックスを必須にし、使えないときはコマンドを拒否します。",
  "Command patterns to run outside the sandbox.": "サンドボックスの外で実行するコマンドのパターン。",
  "Filesystem read and write rules for sandboxed commands.": "サンドボックス内のコマンドによるファイルの読み書きのルール。",
  "Paths the sandbox can read.": "サンドボックスが読めるパス。",
  "Paths the sandbox cannot read.": "サンドボックスが読めないパス。",
  "Paths the sandbox can write.": "サンドボックスが書き込めるパス。",
  "Paths the sandbox cannot write.": "サンドボックスが書き込めないパス。",
  "Turn off filesystem isolation. Claude Code honors this in user settings when managed policy permits it.": "ファイルシステムの分離を無効にします。ユーザー設定にあり、管理ポリシーが許す場合にだけ Claude Code はこれに従います。",
  "Network access and proxy settings for sandboxed commands.": "サンドボックス内のコマンドのネットワークアクセスとプロキシの設定。",
  "Allowed domains and IP addresses, with an optional :port.": "許可するドメインと IP アドレス。:ポート を付けられます。",
  "Blocked domains and IP addresses, with an optional :port.": "ブロックするドメインと IP アドレス。:ポート を付けられます。",
  "Unix socket paths the sandbox can reach where individual paths are supported.": "サンドボックスが接続できる Unix ソケットのパス（個別のパスを指定できる環境で）。",
  "Allow access to all Unix sockets.": "すべての Unix ソケットへのアクセスを許可します。",
  "On macOS, allow local network binding and direct localhost access.": "macOS で、ローカルネットワークへのバインドと localhost への直接アクセスを許可します。",
  "In user settings, block domains outside the allowlist without asking.": "ユーザー設定にあるとき、許可リストにないドメインを確認せずにブロックします。",
  "Local port of an external HTTP proxy that filters sandbox traffic.": "サンドボックスの通信をフィルターする外部 HTTP プロキシのローカルポート。",
  "Local port of an external SOCKS proxy that filters sandbox traffic.": "サンドボックスの通信をフィルターする外部 SOCKS プロキシのローカルポート。",
  "Enable TLS termination by the sandbox proxy in user settings. An empty object uses an ephemeral certificate authority.": "ユーザー設定にあるとき、サンドボックスのプロキシで TLS を終端します。空のオブジェクトなら一時的な認証局を使います。",
  "Path to a custom certificate authority certificate.": "独自の認証局（CA）の証明書のパス。",
  "Path to the custom certificate authority's private key.": "独自の認証局（CA）の秘密鍵のパス。",
  "Protect credential files and environment variables. Claude Code honors mask entries in user settings.": "認証情報のファイルと環境変数を保護します。mask の項目には、ユーザー設定にある場合にだけ Claude Code が従います。",
  "File path to hide or mask inside the sandbox.": "サンドボックス内で隠すか、プレースホルダーに置き換えるファイルのパス。",
  "Environment variable name to hide or mask inside the sandbox.": "サンドボックス内で隠すか、プレースホルダーに置き換える環境変数の名前。",
  "Deny access or substitute a placeholder for the credential.": "アクセスを拒否するか、認証情報をプレースホルダーに置き換えます。",
  "Hosts where the proxy may substitute the real credential.": "プロキシが本物の認証情報に置き換えてよいホスト。",
  "Pattern with a capture group for the credential value.": "認証情報の値を取り出す、キャプチャグループ付きのパターン。",
};

export const CLAUDE_SETTING_TEXT: Readonly<Record<Exclude<Locale, "en">, Table>> = { "zh-Hans": zhHans, ja };

/** A setting's description in the reader's language; its English when unknown or changed. */
export function settingDescription(locale: Locale, english: string): string {
  return locale === "en" ? english : CLAUDE_SETTING_TEXT[locale][english] ?? english;
}
