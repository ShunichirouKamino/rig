# rig

[Rig](https://rig.rs/) で「推論環境まで含めて完全ローカルで動くデスクトップ AI エージェント」を作る技術検証。
Ollama などの外部サーバーを立てず、アプリのバイナリの中で LLM を動かし、ツール呼び出しまでさせるのがゴール。

## 検証ロードマップ

| # | 問い | 場所 | 状態 |
|---|---|---|---|
| 1 | Candle (rig-candle) でプロセス内推論し、Agent にツールを呼ばせられるか。速度とメモリは？ | `spikes/candle-agent` | 済 (動く。下記) |
| 2 | ローカル埋め込み + SQLite (sqlite-vec) で RAG が組めるか | `spikes/rag-sqlite` | 検索部分は済 (下記) |
| 3 | Tauri 2 に組み込み、ストリーミングでチャット UI に流せるか | `apps/desktop` | 済 (動く。下記) |
| 4 | モデルの配布方法 (同梱 / 初回 DL) とバイナリサイズ | — | 未着手 |
| — | ポータル + デモ (Claude Code ウォッチャー / フォルダ整理) | `apps/desktop` | 済 (下記「4.」) |
| 5 | 比較: 同じ Agent を Ollama / クラウド LLM に差し替える | — | 未着手 |
| 6 | 選択肢が決まった判断を決定モデル (d1-2B) に任せ、LLM より速く・軽くできるか | `spikes/decider`, `apps/desktop` | 済 (下記「6.」) |
| 7 | d1-2B の ONNX 版を ort でプロセス内に読み込めるか (サイドカーをやめられるか) | `spikes/d1-onnx` | 読み込み・計算は済。前後処理の移植は未着手 (下記「7.」) |

## 前提

- rig `0.47.1` (pre-1.0。版は exact 固定)
- モデル: Qwen3-4B Q4_K_M GGUF (rig-candle で **ツール呼び出しが検証済み** の唯一のプロファイル)
- rig-candle の制約 (upstream README より)
  - CPU 推論のみ。CUDA / Metal の選択はできない
  - GGUF のコンテキストは 4096 トークンまで (Candle 0.11 の量子化 KV キャッシュの上限)
  - 読み込み時はチェックポイントの 2 倍以上のメモリを見込む (Qwen3-4B なら 5GB 超)

## 開発環境

VS Code の Dev Containers (Docker Desktop / WSL2 前提) で開く。初回は apt と mise の導入で数分かかる。
**ビルドはコンテナ、推論の実行は Windows 実機** という分担にする (理由は検証ログ参照)。

```bash
# devcontainer 内
mise run model:download   # Qwen3-4B を取得 (約 2.3GiB、SHA-256 で検証)
mise run build:windows    # cargo-xwin で Windows 向け exe を dist/windows/ に作る (Windows 側に Build Tools 不要)
mise run model:export     # モデルを Windows から見える .host-models/ に書き出す
```

```powershell
# Windows 側: デスクトップアプリ (ダブルクリックでも可)。モデルは exe 隣の models\ か .host-models\ を探す
.\dist\windows\rig-local-chat.exe

# Windows 側: CLI の spike (メモリ 6GB 強を使うので、Docker Desktop / WSL は止めておくと安全)
powershell -ExecutionPolicy Bypass -File scripts\run-windows.ps1                       # エージェント
powershell -ExecutionPolicy Bypass -File scripts\run-windows.ps1 "17 と 25 を掛けて"   # プロンプト指定
powershell -ExecutionPolicy Bypass -File scripts\run-windows.ps1 -Bench                # 計測
```

## 検証ログ

### 1. Candle によるプロセス内推論 + ツール呼び出し

環境: i7-13700 (8P+8E / 24 スレッド) / メモリ 16GB / Windows 11 / rig 0.47.1 / release ビルド

**結論: 外部サーバーなし・13MB の exe + 2.3GB のモデルで、ツール呼び出し付きエージェントが Windows 上で実用的な速度で動く。**

| 実行環境 | モデル読み込み | prefill (28 tok) | 生成速度 | ピークメモリ |
|---|---:|---:|---:|---:|
| devcontainer (WSL2 割り当て 5.7GB) | OOM kill | — | — | 5.2GB で kill |
| devcontainer (WSL2 割り当て 12GB) | 214〜406 秒 | 約 240 秒 | 約 3.3 tok/s | RSS 7.4GB |
| **Windows ネイティブ (exe)** | **8.5〜20 秒** | **3.5〜4.5 秒** | **約 11 tok/s** | **ワーキングセット 6.1GB** |

エージェント (足し算 → 掛け算の 2 ツール呼び出し、計 3 ターン) は Windows ネイティブで **23〜25 秒** で正答。

ハマりどころと分かったこと:

- `rig` を `default-features = false` + `agent, derive, candle` で依存させると、HTTP クライアントを含まない構成で一発でビルドが通る
- **所有バッファ (`ModelArtifacts::Gguf`) で読むとピークがチェックポイントの 2 倍を超える** (upstream README の注意どおり)。
  GGUF を mmap して `builder_from_gguf_bytes` に借用で渡すと入力バッファ分が消える (`spikes/candle-agent/src/lib.rs`)
- 4B (Q4_K_M) でも常駐は 6GB 強。量子化テンソルに加え、KV キャッシュと作業領域が載る
- **16GB マシンで WSL2 に 12GB 渡してコンテナ内で推論すると、ホストがページングして 10 倍以上遅くなる**。
  ビルドはコンテナ (cargo-xwin で Windows 向けクロスビルド)、実行は Windows ネイティブに分けた
- Candle 0.11 は AVX2/FMA を実行時判定するので `target-cpu` 指定は不要。スレッド数 (`CANDLE_NUM_THREADS` 8 / 16) で速度はほぼ変わらず、メモリ帯域律速
- exe サイズ: Windows (MSVC) 13.3MB / Linux 19MB

### 3. Tauri 2 のチャット画面に組み込む

`apps/desktop` (Rust 側は `src/main.rs`、画面は `ui/` の素の HTML/JS)。exe 21MB。

- 起動時はモデルを読まず、画面の「モデルを読み込む」で読む (起動だけならメモリ数十 MB)
- `send_message` command が rig の `stream()` を回し、テキスト・ツール呼び出し・ツール結果・完了を Tauri の `Channel` で画面へ流す
- 会話履歴は直近 3 往復だけ渡す (GGUF のコンテキスト上限 4096 トークン)。`PromptResponse::messages()` は入力履歴を含まない「追記分」なので、そのまま積める
- Windows 実機 (Docker 停止時) で: 読み込み 25 秒、曜日の質問 (ツール 1 回) 24 秒、足し算→掛け算 (ツール 2 回) 31 秒

ハマりどころ:

- **tauri CLI を使わず `cargo build` すると画面が真っ白**: `custom-protocol` feature が無いと devUrl を読みに行く。`Cargo.toml` で明示した
- **それでも真っ白 (この PC 固有)**: DOM / CSS / JS は正常なのに WebView2 の GPU 合成がフレームを出さない (CDP の `Page.captureScreenshot` もタイムアウト)。
  `--disable-gpu` を WebView2 の引数に足して解消。設定ファイルの `additionalBrowserArgs` は環境変数 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` より優先される
- **serde の `rename_all` はタグ付き enum のバリアント名にしか効かない**。フィールド (`load_secs`) が snake_case のまま JS に届いて画面が固まった。`rename_all_fields` を併用
- **4B モデルは「今日は何曜日？」にツールを使わず嘘をつく** (「火曜日」と回答。実際は金曜)。直前に計算の往復が履歴にあった状態での結果。
  履歴が空の状態で同じ質問をしたときは `current_datetime` を呼んで正答した。
  (訂正: 当初「preamble で縛ったら直った」と書いたが、その preamble 変更は置換に失敗して反映されていなかった。preamble の効果は未検証)
- 「足して→掛けて」で、`add` の結果を待たずに同じターンで `multiply(579, 7)` を並列に呼ぶ (先に暗算している)。結果は正しいが、ツールに任せきれてはいない
- rig-candle の Qwen3 はツール構文を正しく解析するため 1 ターン分をバッファしてから流す。トークン単位のストリーミングにはならない
- デバッグ: `RIG_CHAT_DEBUG_PORT=9333` で起動すると WebView2 に CDP で接続でき、画面操作・DOM 検査・スクリーンショットができる

### 2. ローカル埋め込み + SQLite で RAG (検索部分)

`spikes/rag-sqlite`。fastembed (multilingual-e5-small, 384 次元) + `rig::sqlite` (sqlite-vec)。
リポジトリの README / AGENTS / docs/*.md を Markdown の見出し単位 (最大 800 文字) に分割して取り込む。

- Windows ネイティブ: 32 断片の埋め込みは 4.2 秒、検索は 42ms。埋め込みモデルの読み込みは 2 秒 (初回は約 470MB のダウンロードで 70 秒)
- 「画面が真っ白になった原因は？」で、ネタ帳の該当節がスコア 0.851 で 1 位
- e5 系は文書側に `passage: `、質問側に `query: ` を付ける約束がある

ハマりどころ (cargo-xwin で Windows 向けにリンクする):

- **`DirectML.lib` が無い**: ort (pyke) の Windows 向けビルド済み onnxruntime.lib は DirectML へのリンクが必須。xwin の SDK には含まれない。
  NuGet の Microsoft.AI.DirectML からインポートライブラリを取り出して置く (`scripts/fetch-directml-lib.sh`)。実行時の DirectML.dll は Windows 標準
- **`PathCch.lib` が無い**: SDK には `pathcch.lib` / `PATHCCH.lib` しかなく、大文字小文字を区別する Linux で見つからない。シンボリックリンクで別名を作る

### 補足: Web 検索ツール (個人検証用)

チャットアプリに `web_search` ツールを追加。DuckDuckGo の HTML 版 (`html.duckduckgo.com`) を取得して上位 3 件 (タイトル / URL / 要約 200 文字) を渡す。
公式 API ではないので配布物には向かない。推論はローカルのまま、検索だけネットに出る構成。

### 4. ポータル + 「重いがローカルに閉じて価値がある」デモ 2 つ

起動するとポータル (機能の選択) が出る。LLM は 1 つのモデル (Qwen3-4B) をすべての機能で共有する。

**Claude Code ウォッチャー** (`apps/desktop/src/watch.rs`)

- `~/.claude/sessions/<pid>.json` (実行中セッションの登録) と `~/.claude/projects/<dir>/<sessionId>.jsonl` (会話の記録、末尾 1.5MB だけ読む) から、
  PID の生死・メモリ・busy/idle・AI が付けたタイトル・最後の指示/返答・直近のツール呼び出し・エラー数・サブエージェント (`<sessionId>/subagents/`) を一覧化
- LLM: 作業サマリ / 次の指示の提案 (セッションごと) / 詰まり検出 / 日報ドラフト。材料は 2600 文字に圧縮して渡す (コンテキスト 4096 トークン)
- 実測 (Windows ネイティブ): 3 セッションの作業サマリ 43 秒、次の指示の提案 29 秒。サマリは各セッションの状況を正しく拾えていた。
  提案は使えるが「当前」(中国語) が混ざる、記録と矛盾する案が出る、など 4B の限界も見える
- 会話の記録は機密を含むので、外部 API に送らずに要約できることに価値がある

**フォルダ整理アシスタント** (`apps/desktop/src/folder.rs`)

- 走査はルールベース: 依存・ビルド成果物 (隣の `Cargo.toml` / `package.json` 等で確認)、一時ファイル、インストーラ・アーカイブ (展開済みか)、
  同名・同サイズの重複、大きい / 長く触っていないファイル、空フォルダ
- LLM は「`[番号] 消す|確認|残す 理由`」の 1 行 1 判定で答え、仕分け (グループ化・各行のバッジ) は画面側で行う。
  最初は自由記述の Markdown で書かせたが、見出しを落とす・機械的な理由を写す・node_modules を「残す」にする、と崩れた
- 削除はしない。「場所を開く」でエクスプローラーをその項目を選択した状態で開くだけ。直近の走査結果に無いパスは開かない
- 実測: デモフォルダ (17 ファイル / 246MB) の走査 0.0 秒、LLM の判定 49 秒。13 件すべて形式どおりに判定。
  ただし「会議録画_2022.mp4」を指示 (録画は「確認」か「残す」) に反して「消す」に入れた → 削除を人の手に残す設計が要る理由そのもの

![ポータル](docs/images/portal.png)
![フォルダ整理](docs/images/folder-llm.png)

### 6. 決定モデル (d1-2B) で選択式の判断を軽くする

`spikes/decider` → `apps/desktop/src/decider.rs`。候補の比較と d1-2B を選んだ理由は `docs/blog-notes.md` の「決定モデル」の節。

- LiquidAI d1-2B (LFM3-VL-2B ベースの決定モデル、Q4_K_M GGUF 1.1GB) を llama.cpp b12774 (v1.1.0) の `llama-server` で動かし、
  `POST /v1/systemone` に「状態 + 選択肢付きの質問」を送ると、文章を生成せず選択肢ごとの確率が返る
- Candle には LFM3 の実装が無いので、**推論はサイドカー (別プロセス)**。起動は 1〜2 秒なので常駐させず、仕分けのたびに起動して終わったら止める
- 取得: `mise run decider:download` (Windows 側の Git Bash でも可)

実測 (Windows ネイティブ、フォルダ整理のデモフォルダ 13 件、Qwen3-4B は読み込まない状態):

| | Qwen3-4B (検証 4) | d1-2B: 1 回で 13 問 | d1-2B: 候補ごとに 1 問ずつ |
|---|---:|---:|---:|
| 所要 | 49 秒 | 7.3 秒 | 12.5 秒 (1 件 約 1 秒) |
| メモリ | 6.1GB (プロセス全体) | 2.3GB (`-b 8192`) | 1.9GB (`-b 512`〜`1024`) |
| 会議録画_2022.mp4 | 消す (誤り) | 確認 (確認 0.46 / 残す 0.40) | 残す 0.44〜0.45 (確認 0.38) |
| 出力の解析 | 固定形式で書かせて画面で解析 | 不要 (JSON) | 不要 (JSON) |

- アプリには「候補ごとに 1 問」を採用。メモリが小さく、1 件ずつ結果を画面に流せる。アプリ全体では起動込みで 15 秒 (2 回目以降)、初回は 23〜28 秒 (モデルファイルがキャッシュに無い)
- 最も高い確率が 0.5 未満なら「迷っている」とみなして「確認」に回す (会議録画・空フォルダがこれに該当)
- 13 件中 9〜10 件が「消す」、残りが「確認」。確率は実行ごとに 0.01〜0.05 ほどぶれ、境目にある `企画書_old.bak` (消す 0.49〜0.54) は実行によって「確認」に回る。Qwen3-4B のように理由は書かない (確率だけ)。理由が要るなら LLM のボタンを使う
- ハマりどころ:
  - 1 回で多くの質問を送ると、状態 + 全質問が `-b` / `-ub` (物理バッチ) に収まらないと 500 エラー (`input (2299 tokens) is too large to process`)
  - `-c` の既定はモデルの 128K。KV キャッシュが膨らむので用途に合わせて絞る
  - llama-server は Windows ではコンソールウィンドウを出すので `CREATE_NO_WINDOW` で起動する

![決定モデルで仕分け](docs/images/folder-decider.png)

### 7. d1-2B の ONNX 版をプロセス内 (ort) で動かせるか

`spikes/d1-onnx` (ワークスペース外、下記)。検証 6 のサイドカー (llama-server) をやめ、exe の中に戻せるかの下調べ。

- [LiquidAI/d1-2B-ONNX](https://huggingface.co/LiquidAI/d1-2B-ONNX) の `decoder_q4` (1.74GB) を使う。グラフは opset 21 + `com.microsoft` の拡張演算
  (`GroupQueryAttention` / `MultiHeadAttention` / `MatMulNBits` / `GatherBlockQuantized` / `RotaryEmbedding`)
- **ONNX Runtime の版で読めるかが決まる** (Python の onnxruntime で確認):

| ONNX Runtime | 結果 | 対応する Rust の ort |
|---|---|---|
| 1.20.1 | 読めない (`GatherBlockQuantized` の `bits` 属性を知らない) | rc.9 (今の fastembed 経由) |
| 1.22.1 | 読めない (同上) | rc.10 |
| 1.23.2 / 1.24.4 / 1.25.1 / 1.26.0 / 1.32.0 | 読めて計算できる | rc.11 以降 (rc.15 は 1.31) |

- **Rust (ort `=2.0.0-rc.15`、ONNX Runtime 1.31 を静的リンク) で exe の中に読み込めた**。cargo-xwin でそのままビルドでき、exe は 22MB
  - 読み込み 6.3 秒、ワーキングセット 2.2〜2.4GB
  - 256 トークン (状態 + 質問 1 つ) の前向き計算 0.9〜1.2 秒、logits `[1, 128000]` が有限値で出る
  - 入力はダミー (適当なトークン列)。**答えが正しいかはまだ見ていない**
- **同じワークスペースには置けない**: rig-fastembed 0.47.1 → fastembed 4.x が ort を `=2.0.0-rc.9` に固定している。
  ort-sys は 1 つの lockfile に 1 版しか置けないので、`spikes/d1-onnx` は `exclude` して単独でビルドする。
  アプリに入れるなら、RAG (fastembed) 側を fastembed 7.x (ort rc.15) に上げ、rig の fastembed 連携を使わず自前でつなぐ必要がある
- 残る仕事 (前後処理の移植、`prompt.py` などの Python から):
  - 前処理: 状態と質問を所定の書式 (チャットテンプレート、選択肢に A/B/C の符号) で 1 行に詰め、`question_ids` (状態は -1、k 番目の質問は k) と答えを読む位置 `slot_positions` を作る
  - 後処理 (choice の場合は小さい): 答えの位置の logits から各符号のトークン (`A` と ` A` など) の最大値を取り、温度 (`calibration.json` の既定 1.337) で割って softmax
  - 書式が 1 文字でもずれるとエラーにならず確率がずれるので、llama-server (検証 6) を正解役にして同じ質問の確率を突き合わせる
- 比較 (デモフォルダ 1 件あたり):

| | llama-server (サイドカー、GGUF Q4_K_M) | ort (プロセス内、ONNX q4) |
|---|---:|---:|
| 配布物 | llama-server.exe + DLL 群 + 1.1GB | exe に同梱 (22MB) + 1.74GB |
| 読み込み | 1.1〜1.8 秒 | 6.3 秒 |
| 1 問 | 約 1 秒 | 0.9〜1.2 秒 (ダミー入力) |
| メモリ | 1.9GB | 2.2〜2.4GB |
| 前後処理 | llama.cpp が持っている | 自前で移植 |

ビルド (devcontainer): `cd spikes/d1-onnx && CARGO_TARGET_DIR=../../target/d1-onnx cargo xwin build --release --target x86_64-pc-windows-msvc`
