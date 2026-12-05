# Synchord

[English](README.md) · [简体中文](README.zh-CN.md)

Synchord は、コーディング Agent のためのデスクトップワークベンチです。現在は Codex、Claude Code、Antigravity、Grok Build（ターミナル版）、Muse Code に対応しており、1 つのウィンドウに並べて、会話・承認・ファイル・ターミナル・Git を同じ場所で扱えます。ある Agent の作業を別の Agent に引き継ぐこともできます。対応する Agent の一覧は固定ではなく、同じ方法でさらに追加できます。各 Agent は各社自身のプログラム（CLI、または Antigravity の言語サーバー）をご自身のアカウントでサインインして使う仕組みで、Synchord がモデルを再販したり中継したりすることはありません。

個人のプロジェクトとして現状のまま公開しており、サポートはお約束できません。主に Windows 11 向けに作っており、初回起動時に Agent を Windows 上で動かすか、WSL 2 の中で動かすかを選べます。Linux 版のデスクトップアプリも同じソースからビルドできますが、ほとんど試していません。画面は英語・簡体字中国語・日本語に対応しています。

![Synchord で Claude Code と会話している画面。横には Claude Code、Codex、Grok Build によるコンペの結果が並び、審査役の Codex が順位を付けています](images/competition.png)

## ダウンロードとセットアップ

Windows 版のインストーラーは [Releases ページ](https://github.com/lkq9873/Synchord/releases) で配布しています。コード署名をしていないため、初回起動時に Windows SmartScreen の警告が出ます。**詳細情報** をクリックしてから **実行** を選んでください。

使いたい Agent をインストールし、それぞれご自身のアカウントでサインインしておけば、Synchord が自動で検出します。Android アプリのビルド済みファイルは配布していないため、`apps/mobile` をご自身の署名鍵でソースからビルドしてください（手順は[開発ドキュメント](docs/DEVELOPMENT.md)にあります）。

新しい会話は、入力欄の下で別の権限モードを選ばない限り、各 Agent 自身のフルアクセスモード（承認の確認なし、サンドボックスなし）で始まります。ある Agent が初めてこの状態で始まるときは、Synchord が確認を求めます。

## できること

- **Agent ごとの永続的な会話**：ストリーミング応答、各 Agent 固有の操作（モデル、推論の強さ、権限モードに加え、コマンドとスキルを 1 つの `/` に集約）、中断、再起動後の復元に対応しています。各 Agent でできることは、各社のプロトコルが提供する内容によって決まります。
- **内容が明確な承認**：実行するコマンドとフォルダー、変更されるファイルと、わかる場合はその差分（Agent 自身が示す差分、Claude Code では現在のファイルに編集内容を当てて求めた差分）、その呼び出しを超えて与えられる権限まで、何に対する承認かがはっきりわかります。
- **作業内容の可視化**：各 Agent のコマンドと出力、ファイルの変更と差分、MCP 呼び出し、計画、サブエージェント、ツールの画像を、Agent が報告する範囲でそのまま確認できます。
- **ワークスペースと Git のツール**：ワークスペースのファイル閲覧とプレビュー、ターミナル、ローカル Git のレビューとコミット、管理されたワークツリーを備えています。
- **複数 Agent の協働**（名前は画面の表記どおりです）：
  - **チーム**：1 つの会話がリーダーとなり、タスクをメンバーに割り振って報告をまとめます。
  - **レビュー**：別の Agent が作業を確認し、必要に応じて数ラウンドやり取りします。
  - **コンペ**：複数の Agent がそれぞれ版を作り、チェックと審査役が順位を付けたうえで、いちばん良いものを採用できます。
  - **ディスカッション**：Agent が順番に発言し、次の発言者はあなたが指名します。
  - **バトン**：既存の会話が順番に作業を引き継ぎます。
  - **一斉送信**：1 つのメッセージを複数の会話にまとめて送ります。
  - **比較**：複数の会話を並べて見比べます。
- **状態・利用量・本来の履歴**：各 Agent のバージョン、サインイン状態、プランの利用枠（各社が提供する場合）、使用したトークンを確認でき、Synchord の外で始めた過去の会話も読み込んで続けられます。
- **スマートフォン連携**：ソースからビルドする Android アプリ（`apps/mobile`）から、ご自身の Cloudflare アカウントにデプロイした中継サービス（`services/relay`）経由でデスクトップとつながり、会話を追ったり承認や質問に答えたりできます。
- **デスクトップマスコット**：Agent の作業状況を見せてくれる小さなキャラクターです。Synchordちゃんはアプリに同梱されており、ほかのキャラクターは選んだときにダウンロードされます。

![Claude Code がコマンドを実行する前に承認を求めている画面：コマンド、実行フォルダー、選択肢](images/approval.png)

## 構成

Electron のデスクトップアプリ（React と TypeScript、`apps/desktop`）は、Rust のサービス `agentd`（`crates/agentd`）と通信します。`agentd` が Agent のプロセスを動かし、会話を保存し、すべての承認を管理します。Windows では、Agent を Windows 上で動かす場合は `agentd.exe` を、WSL で動かす場合は WSL 内の Linux 版 `agentd` を起動します。Linux ではそのまま起動します。コードの全体像は[アーキテクチャ](docs/ARCHITECTURE.md)、ビルド・テスト・パッケージングのコマンドは[開発ドキュメント](docs/DEVELOPMENT.md)にあります。

ビルドにもテストにも Agent 本体は必要ありません。テストはフィクスチャを使い、モデルを呼び出しません。コードの大半は、Synchord が動かしているコーディング Agent たち自身が書いたものです。

## マスコットキャラクター

![設定のマスコット選択画面：Synchordちゃんと 5 人のファンキャラクター](images/companion.png)

Synchordちゃんは Synchord オリジナルのキャラクターです。Claudeちゃん、GPTちゃん、Geminiちゃん、Grokちゃん、Museちゃんは、同名の AI 製品から着想を得た非公式のファンキャラクターであり、Anthropic、OpenAI、Google、SpaceXSI、Meta が制作・承認・推奨したものではありません。権利者の方が削除を希望される場合は、Issue でお知らせください。削除します。

6 人はいずれも AI の画像・動画生成ツールで作りました。画像と動画は MIT ライセンスの対象外であり、Synchord の一部としてのみ、非商用で利用できます（[ASSETS.md](ASSETS.md)）。

## 既知の問題

Synchord は Anthropic の `claude` CLI を公式の非対話型モード（`claude -p`）で動かし、公式クライアントと同じリクエストを送ります。Claude Code 自身が `sdk-cli` と付け、実測と公開報告（[anthropics/claude-code#97074](https://github.com/anthropics/claude-code/issues/97074)）では Anthropic が現在 5 時間枠に約 2 倍で計上しています。**設定 → Agent → Claude Code** の **Synchord 自身の名前で Claude Code を呼び出す**（既定ではオフ）をオンにすると `synchord` になり、実測ではターミナルと同等です。名前は Claude Code が文書化していない `CLAUDE_CODE_ENTRYPOINT` で設定し、Anthropic は計上が意図的かも改名の可否も説明していません。意図的であれば制限の回避と見なされるおそれがあり、切り替えはご自身の判断です。

## 商標

Codex と OpenAI は OpenAI の商標です。Claude と Claude Code は Anthropic の商標です。Antigravity、Gemini、Google は Google LLC の商標です。Grok は SpaceX Super Intelligence LLC の商標です。Muse と Meta は Meta Platforms, Inc. の商標です。Synchord は独立したプロジェクトであり、これらの企業との提携や推奨はありません。これらの名称とマークは、会話がどの Agent を使っているかを示すためだけに使用しています。商標権者の方がマークの削除を希望される場合は、Issue でお知らせください。削除します。

## Issue と Pull Request

Issue は歓迎します。個人のプロジェクトのため、Pull Request は目を通してもマージしない場合があります。

## ライセンス

コードとドキュメントは [MIT ライセンス](LICENSE) のもとで公開しています。マスコットキャラクターの画像と動画、各 Agent の名称とマークは対象外です。何に使えるかは [ASSETS.md](ASSETS.md) に記載しています。
