# Synchord

[English](README.md) · [日本語](README.ja.md)

Synchord 是一个面向编程 Agent 的桌面工作台。它把 Codex、Claude Code、Antigravity、Grok Build（终端版）和 Muse Code 放进同一个窗口里并排使用，将对话、审批、文件、终端和 Git 集中在同一处，还能把一个 Agent 的工作交给另一个继续。支持的 Agent 列表是开放的，以后还可以用同样的方式继续加入。每个 Agent 运行的都是厂商自己的程序（命令行工具，或 Antigravity 的语言服务器），直接使用你自己的账号登录；Synchord 不转售也不代理任何模型。

这是一个按现状分享的个人项目，不承诺提供支持。它主要为 Windows 11 开发：首次启动时，你可以选择让 Agent 直接运行在 Windows 上，还是运行在 WSL 2 里。Linux 桌面端使用同一份源码构建，但很少测试。界面提供英文、简体中文和日文。

![Synchord 里的一段 Claude Code 对话，旁边是 Claude Code、Codex 和 Grok Build 刚比完的一场竞争，由 Codex 当裁判排名](images/competition.png)

## 下载与安装

Windows 安装包发布在 [Releases 页面](https://github.com/lkq9873/Synchord/releases)。由于安装包没有代码签名，首次运行时 Windows SmartScreen 会弹出提示：点击**更多信息**，再点击**仍要运行**。

安装好你要用的 Agent 并用自己的账号登录，Synchord 会自动找到它们。Android 应用不提供安装包，`apps/mobile` 需要使用你自己的签名密钥从源码构建（参见[开发文档](docs/DEVELOPMENT.md)）。

新对话默认使用各家 Agent 自己的完全访问模式：不弹审批，也不用沙箱；想换成别的，在输入框下面选别的权限模式。某个 Agent 第一次要这样开始时，Synchord 会先请你确认。

## 功能

- **与每个 Agent 的持久对话**：支持流式回复、各 Agent 自带的控制项（模型、推理强度、权限模式，以及收在一个 `/` 里的命令和技能）、随时中断以及重启后恢复。每个 Agent 具体具备哪些功能，取决于厂商协议提供了什么。
- **一目了然的审批**：每次审批都会说明具体用途，包括要执行的命令和所在文件夹、要修改的文件，以及能知道时的具体改动（Agent 自己给的差异；Claude Code 的修改按文件现在的内容算出来），以及除本次调用之外额外授予的权限。
- **Agent 的活动记录**：展示每个 Agent 的命令和输出、文件改动与差异、MCP 调用、计划、子代理以及工具图片，具体以 Agent 实际上报的内容为准。
- **工作区与 Git 工具**：浏览和预览工作区文件、打开终端、审查并提交本地 Git 改动，以及使用托管工作树。
- **多 Agent 协作**（以下名称均与界面一致）：
  - **团队**：由一段对话担任队长，把任务分配给成员，再汇总他们的报告。
  - **审查**：由另一个 Agent 检查工作，需要时可来回几轮。
  - **竞争**：多个 Agent 各自完成一版，经检查和裁判排名后，由你采纳最好的那一版。
  - **讨论**：Agent 轮流发言，由你点名下一位。
  - **接力**：让已有的几段对话依次接手工作。
  - **群发**：将同一段话同时发给几段对话。
  - **比较**：将多段对话并排对照查看。
- **状态、用量与原生历史**：查看每个 Agent 的版本、登录状态、套餐额度（厂商提供时）以及消耗的 Token；在 Synchord 之外开始的对话也能读取并继续。
- **手机端**：从源码构建的 Android 应用（`apps/mobile`）通过部署在你自己 Cloudflare 账号上的中转服务（`services/relay`）连接桌面，可以在手机上跟进对话、回答审批和提问。
- **桌宠**：一个用来展示 Agent 工作状态的小角色。Synchord 娘随软件自带，其他角色会在你选用时下载。

![Claude Code 运行命令前先请求批准：要执行的命令、所在文件夹和可选的答复](images/approval.png)

## 技术结构

Electron 桌面端（使用 React 和 TypeScript，`apps/desktop`）与 Rust 服务 `agentd`（`crates/agentd`）通信；`agentd` 负责运行 Agent 进程、保存对话并掌管每一次审批。在 Windows 上，Agent 运行在 Windows 上时桌面端会启动 `agentd.exe`，运行在 WSL 里时则启动 WSL 中的 Linux 版 `agentd`；在 Linux 上会直接启动。代码结构见[架构文档](docs/ARCHITECTURE.md)，构建、测试和打包命令见[开发文档](docs/DEVELOPMENT.md)。

构建和运行测试都不需要安装任何 Agent：测试使用夹具，不调用模型。项目的大部分代码正是由 Synchord 所运行的这些编程 Agent 编写的。

## 桌宠角色

![设置里的桌宠选择页：Synchord 娘和五个同人角色](images/companion.png)

Synchord 娘是 Synchord 自己的角色。Claude 娘、GPT 娘、Gemini 娘、Grok 娘和 Muse 娘是非官方的同人角色，灵感来自同名的 AI 产品，并非由 Anthropic、OpenAI、Google、SpaceXSI 或 Meta 制作、批准或背书。如果权利方希望移除某个角色，可以提交 Issue，我们会将其移除。

这六个角色均由 AI 图像和视频工具制作。它们的图片和片段不在 MIT 许可证范围内：只能作为 Synchord 的一部分使用，不得用于商业用途（参见 [ASSETS.md](ASSETS.md)）。

## 已知问题

Synchord 以官方非交互模式（`claude -p`）运行 Anthropic 的 `claude` 命令行程序，请求与官方客户端相同，由 Claude Code 自行标为 `sdk-cli`。据实测和公开报告（[anthropics/claude-code#97074](https://github.com/anthropics/claude-code/issues/97074)），Anthropic 目前对 `sdk-cli` 按约两倍计入五小时额度。**设置 → Agent → Claude Code** 中的**让 Synchord 用自己的名字调用 Claude Code**（默认关闭）会改标 `synchord`，实测与终端一致。改名用的是 Claude Code 没有写进文档的 `CLAUDE_CODE_ENTRYPOINT`，Anthropic 也尚未说明这种计法是否有意、是否允许改名；若是有意，改名可能被视为绕开限制，是否打开由你决定。

## 商标

Codex 和 OpenAI 是 OpenAI 的商标。Claude 和 Claude Code 是 Anthropic 的商标。Antigravity、Gemini 和 Google 是 Google LLC 的商标。Grok 是 SpaceX Super Intelligence LLC 的商标。Muse 和 Meta 是 Meta Platforms, Inc. 的商标。Synchord 是独立项目，与上述任何公司均无关联，也未获得它们的背书。这些名称和标志仅用于说明对话使用的是哪个 Agent；如果商标权利人希望移除标志，可以提交 Issue，我们会将其移除。

## Issue 和 Pull Request

欢迎提交 Issue。由于这是个人项目，Pull Request 可能会被阅读，但不一定会合并。

## 许可证

代码和文档采用 [MIT 许可证](LICENSE)。桌宠角色的图片和片段、各 Agent 的名称和标志不在其内，具体使用方式见 [ASSETS.md](ASSETS.md)。
