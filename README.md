# rig

[Rig](https://rig.rs/) で「推論環境まで含めて完全ローカルで動くデスクトップ AI エージェント」を作る技術検証。
Ollama などの外部サーバーを立てず、アプリのバイナリの中で LLM を動かし、ツール呼び出しまでさせるのがゴール。

## 検証ロードマップ

| # | 問い | 場所 | 状態 |
|---|---|---|---|
| 1 | Candle (rig-candle) でプロセス内推論し、Agent にツールを呼ばせられるか。速度とメモリは？ | `spikes/candle-agent` | 済 (動く。下記) |
| 2 | ローカル埋め込み + SQLite (sqlite-vec) で RAG が組めるか | — | 未着手 |
| 3 | Tauri 2 に組み込み、ストリーミングでチャット UI に流せるか | `apps/desktop` | 済 (動く。下記) |
| 4 | モデルの配布方法 (同梱 / 初回 DL) とバイナリサイズ | — | 未着手 |
| 5 | 比較: 同じ Agent を Ollama / クラウド LLM に差し替える | — | 未着手 |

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
- **4B モデルは「今日は何曜日？」にツールを使わず嘘をつく** (「火曜日」と回答。実際は金曜)。preamble で「日付は知らない、必ずツールを呼べ」と明示したら `current_datetime` を呼ぶようになった
- 「足して→掛けて」で、`add` の結果を待たずに同じターンで `multiply(579, 7)` を並列に呼ぶ (先に暗算している)。結果は正しいが、ツールに任せきれてはいない
- rig-candle の Qwen3 はツール構文を正しく解析するため 1 ターン分をバッファしてから流す。トークン単位のストリーミングにはならない
- デバッグ: `RIG_CHAT_DEBUG_PORT=9333` で起動すると WebView2 に CDP で接続でき、画面操作・DOM 検査・スクリーンショットができる
