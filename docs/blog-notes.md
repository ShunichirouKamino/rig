# ブログネタ帳

「推論環境まで含めて完全ローカルで動くデスクトップ AI エージェントの現在地」記事のための素材置き場。
検証の一次記録は `README.md` の検証ログ。ここには記事に使える切り口・数字・ハマりどころ・コード片を貯める。

## タイトル案

- Ollama すら要らない。Rust 製 Rig で "インストールするだけで動く" 完全ローカル AI エージェントを作った
- Python 不要・サーバー不要・API 料金ゼロ。Rig + Candle でデスクトップに "内蔵" する AI エージェントの現在地
- Strands 使いが Rust の Rig に浮気したら、AI エージェントが 21MB の exe になった
- 4B モデルを exe に抱かせてみた — 16GB の Windows で動く "オフライン AI エージェント" の実測値

## 記事の軸 (言いたいこと)

1. Rig を使うと、LLM プロバイダの差し替えと同じ API でローカル推論 (Candle) にも切り替えられる
2. 外部サーバー (Ollama 等) なしで、アプリのプロセス内で LLM を動かしツール呼び出しまでできる
3. ただし「動く」と「実用」の間には、メモリ・速度・小型モデルの賢さという現実的な壁がある (= 現在地)

## Rig の紹介ネタ

- Rust 製の LLM / エージェントライブラリ。MIT、GitHub 9.3k stars、pre-1.0 (検証時 0.47.1)
- 20+ プロバイダを同じ API で扱う。Anthropic / Bedrock / Ollama / llama.cpp / Candle (プロセス内推論)
- ツールは `#[rig::rig_tool]` で関数に付けるだけ。引数がそのまま JSON Schema になる (Strands の `@tool` に相当)
- pre-1.0 でリリースごとに API が壊れる。**記事には必ずバージョンを書く**。公式ドキュメントがリリースより数版遅れている点も注意
- `default-features` を切ると coding agent CLI や HTTP クライアントを引かない。ローカル推論だけなら HTTP なしの構成でビルドできた

### Strands との比較表 (案)

| 観点 | Strands Agents | Rig |
|---|---|---|
| 言語 | Python / TypeScript | Rust |
| 配布 | ランタイム + venv 等 | 単一バイナリ (今回 exe 21MB) |
| ツール定義 | `@tool` デコレータ | `#[rig::rig_tool]` マクロ (型 = スキーマ) |
| ローカル推論 | Ollama 経由など | Ollama / llama.cpp に加え、Candle でプロセス内推論 |
| 成熟度 | 安定 | pre-1.0、破壊的変更あり |

## 構成 (図にする)

```
Tauri 2 (WebView2 の画面: 素の HTML/JS)
   │ invoke / Channel (テキスト・ツール呼び出し・結果・完了を順に流す)
Rust バックエンド
   ├─ rig Agent (preamble + tools + 会話履歴)
   ├─ rig-candle: Qwen3-4B Q4_K_M GGUF をプロセス内で CPU 推論
   └─ ツール: add / multiply / current_datetime (Rust の関数)
```

開発フロー: **ビルドは devcontainer (Linux)、実行は Windows 実機**。`cargo xwin` で Windows 向け exe をクロスビルドする。

## 実測値 (i7-13700 / メモリ 16GB / Windows 11 / rig 0.47.1)

| 実行環境 | モデル読み込み | prefill (28 tok) | 生成 | ピークメモリ |
|---|---:|---:|---:|---:|
| devcontainer (WSL2 割り当て 5.7GB) | OOM kill | — | — | 5.2GB で kill |
| devcontainer (WSL2 割り当て 12GB) | 214〜406 秒 | 約 240 秒 | 約 3.3 tok/s | RSS 7.4GB |
| **Windows ネイティブ** | **8.5〜25 秒** | **3.5〜4.5 秒** | **約 11 tok/s** | **6.1GB** |

- チャットアプリでの体感: 曜日の質問 (ツール 1 回) 24 秒、足し算→掛け算 (ツール 2 回) 31 秒
- スレッド数 8 / 16 で速度はほぼ同じ → メモリ帯域律速
- exe サイズ: チャットアプリ 21MB、CLI の spike 13MB (Windows) / 19MB (Linux)。モデルは別に 2.3GB

## ハマりどころ (記事の山場候補)

### 1. 4B モデルでも読み込み時に「チェックポイントの 2 倍」のメモリを食う

- GGUF を `Vec<u8>` に読んで渡す (`ModelArtifacts::Gguf`) と、入力バッファ + 構築済みテンソルが同時に載り OOM
- **mmap して `builder_from_gguf_bytes` に借用で渡す**と入力バッファ分が消える (`apps/desktop/src/model.rs`)
- それでも常駐は 6GB 強 (量子化テンソル + KV キャッシュ + 作業領域)。配布するなら最低メモリ要件の設計が要る

### 2. コンテナの中で推論すると 10 倍以上遅い

- 16GB マシンで WSL2 に 12GB を渡すと、ホスト側がページングして読み込み 400 秒・prefill 240 秒
- 「ビルドはコンテナ、実行はネイティブ」に分けた。cargo-xwin なら Windows に Build Tools を入れずに exe が作れる
- 小ネタ: `.wslconfig` の `autoMemoryReclaim=gradual` がページキャッシュを回収するので、2 回目の読み込みも速くならない

### 3. 「SIMD が効いてないのでは？」は外れだった

- Rust の既定ターゲットは AVX2 なしなので `target-cpu` を疑ったが、Candle 0.11 は AVX2/FMA を実行時判定していた
- 遅さの原因はメモリ (上の 2)。推測で直さず計測で切り分ける話として書ける

### 4. Tauri の画面が真っ白 (2 段階)

- その 1: tauri CLI を使わず `cargo build` すると `custom-protocol` feature が付かず、devUrl (開発サーバー) を読みに行く → `Cargo.toml` で明示
- その 2 (この PC 固有): DOM / CSS / JS は正常なのに WebView2 の GPU 合成がフレームを出さない
  - 切り分け: WebView2 に `--remote-debugging-port` を付けて CDP で接続 → `document.body.innerText` は取れるのに `Page.captureScreenshot` がタイムアウト
  - `--disable-gpu` で解消。設定の `additionalBrowserArgs` は環境変数 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` より優先される
- 最終的に `RIG_CHAT_DEBUG_PORT=9333` で起動すると CDP で画面を操作・検査できるようにした (自動テストにも使える)

### 5. serde の `rename_all` はタグ付き enum のフィールドに効かない

- `#[serde(tag = "state", rename_all = "camelCase")]` はバリアント名だけ camelCase。`load_secs` はそのまま
- JS 側の `status.loadSecs.toFixed` で例外 → 状態表示が「読み込み中」のまま固まった
- `rename_all_fields = "camelCase"` を併用して解決

### 6. 4B モデルは平気で嘘をつく (履歴があるとツールを使わなくなる？)

- 「今日は何曜日？」に、時刻ツールがあるのに使わず「火曜日」と回答 (実際は金曜)
- 計算の往復が履歴にある状態で聞くと嘘、履歴が空の状態で聞くと `current_datetime` を呼んで正答した
- preamble に「あなたは今日の日付を知らない。日付に依存する質問では必ず current_datetime を呼べ」と足した。効果は再検証が必要
  (自分のミス談: 最初の preamble 変更は Python の文字列置換がエスケープの違いで空振りしており、「直った」と誤認していた。検証結果は差分で確かめる教訓)
- 「足して→掛けて」は、`add` の結果を待たずに同じターンで `multiply(579, 7)` を並列に呼ぶ (先に暗算している)。答えは合うが「ツールに任せる」設計意図は守られていない

### 7. ローカルモデルではトークン単位のストリーミングにならない

- rig-candle の Qwen3 は、ツール呼び出しの構文がトークン境界をまたぐため 1 ターン分をバッファしてから流す
- UI は「考え中…」→ ツールのチップ → 回答、のターン単位表示にした

## rig-candle の制約 (upstream README より、記事で触れる)

- CPU のみ。CUDA / Metal は選べない
- GGUF のコンテキストは 4096 トークンまで (Candle 0.11 の量子化 KV キャッシュ上限) → 会話履歴は直近 3 往復だけ渡している
- ツール呼び出し対応として検証済みなのは Qwen3-4B Q4_K_M だけ
- ライブラリ自体はファイル I/O をしない (バイト列を渡す設計)。モデルの調達・検証はアプリの責務

## 使えるコード片

ツール定義 (`apps/desktop/src/tools.rs`):

```rust
/// Get the current local date, time and weekday of this computer.
#[rig::rig_tool]
pub fn current_datetime() -> Result<String, ToolExecutionError> {
    Ok(chrono::Local::now().format("%Y-%m-%d %H:%M:%S (%A)").to_string())
}
```

エージェントのストリームを画面へ流す (`apps/desktop/src/main.rs` の要約):

```rust
let mut stream = agent.prompt(message.as_str()).history(flat_history).max_turns(6).stream();
while let Some(item) = stream.next().await {
    match item? {
        MultiTurnStreamItem::StreamAssistantItem(Item::Event(StreamEvent::Text { text, .. })) => send(ChatEvent::Text { text })?,
        MultiTurnStreamItem::ToolExecutionStarted { tool_call } => send(ChatEvent::ToolCall { /* name, arguments */ })?,
        MultiTurnStreamItem::ToolResult { tool_result } => send(ChatEvent::ToolResult { /* name, output */ })?,
        MultiTurnStreamItem::FinalResponse(response) => history.push_back(response.messages().to_vec()), // 追記分だけが返る
        _ => {}
    }
}
```

### 8. fastembed (ONNX Runtime) を cargo-xwin で Windows 向けにリンクする

- `DirectML.lib` が無い → NuGet (Microsoft.AI.DirectML) から取り出して xwin の SDK 置き場へ
- `PathCch.lib` が無い → SDK は `pathcch.lib` (小文字)。Linux は大文字小文字を区別するのでシンボリックリンク
- 「Windows に Build Tools を入れない」方針の代償として、C/C++ 依存が増えるたびにリンク問題を個別に潰すことになる

### 9. RAG の実測 (検証 2)

- 32 断片の埋め込み 4.2 秒、検索 42ms、埋め込みモデル (multilingual-e5-small) 読み込み 2 秒 / 初回ダウンロード 70 秒
- e5 系は `passage: ` / `query: ` の接頭辞が必要

## デモ: 「重いがローカルに閉じて価値がある」もの (記事の後半の山)

切り口: ローカル LLM は遅いし賢くない。それでも使う理由は「外に出したくないデータ」を読めること。

### Claude Code ウォッチャー

- 材料: `~/.claude/sessions/<pid>.json` と会話の記録 (jsonl)。ここには指示・コード・社内情報がそのまま入っている → クラウドに投げにくい
- LLM ならでは: 作業サマリ / 次の指示の提案 / 詰まり検出 / 日報ドラフト。一覧 (ルール) と読み解き (LLM) の分業
- 実測: 3 セッションのサマリ 43 秒、提案 29 秒。サマリは的確。提案は中国語混入・記録との矛盾あり
- 書けるネタ: AI エージェントを AI エージェントが見張る構図、Claude Code のローカルの記録の構造 (sessions / projects / subagents)

### フォルダ整理アシスタント

- ファイル名・フォルダ構成は私的な情報 (取引先名、人名、プロジェクト名)。ローカルで判断する価値
- ルールで候補を出し、LLM は判定と理由づけだけ。削除はせず「場所を開く」まで
- **小さいモデルには固定形式で答えさせて、整形は画面側でやる**: 自由記述 → 見出し欠落・理由の丸写し。`[番号] 判定 理由` に変えたら 13/13 が形式どおり
- それでも会議録画を「消す」と判定 → 「AI は提案、実行は人」を UI で担保する設計の話に繋がる
- 実測: 走査 0.0 秒 (17 ファイル)、判定 49 秒

### 共通

- 1 つのモデルを全機能で共有。コンテキスト 4096 トークンなので、材料は 2600 文字に圧縮して渡す
- 画面の自動テストは WebView2 の CDP (`RIG_CHAT_DEBUG_PORT`) でボタンを押して結果を読む

## スクリーンショット

- `docs/images/chat.png`: チャット画面 (曜日 → current_datetime、足し算→掛け算 → add / multiply)
- `docs/images/portal.png`: ポータル
- `docs/images/folder-llm.png`: フォルダ整理 (デモフォルダを LLM が仕分け)
- ウォッチャーの画面は実際の作業記録が写るので撮っていない (記事用には架空のセッションで撮り直す)

![チャット画面](images/chat.png)

## まだ書けていない (今後の検証で埋める)

- 検証 2 の続き: RAG をチャットアプリのツール (`search_notes`) に組み込む
- 検証 4: 配布 (MSI、モデル同梱 or 初回ダウンロード、最低スペック)。現状 exe (21MB) にモデルは入っておらず、2.3GB の GGUF を別フォルダから読む。`include_bytes!` で exe に埋め込めるか (rig-candle は `builder_from_gguf_bytes` で static バッファも受ける) も試したい
- 検証 5: 同じ Agent を Ollama / クラウド LLM (Anthropic / Bedrock) に差し替えて比較 (速度・賢さ・コスト)
- 「まとめ: 完全ローカルはどこまで実用か」の結論
