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

## 用語の説明 (読者が詰まりやすい所。記事の前半で図にする)

### GGUF = 数値の入れ物。計算方法は読む側が知っている

- LLM の重み (学習済みの数値の塊) を 1 ファイルにまとめる形式。llama.cpp のプロジェクトが作った
- 中身: モデルの数値 (数十億個)、構造の情報 (層の数など)、トークナイザー
- 多くは**量子化**して入れる。本来 16bit の数値を 4bit ほどに丸め、サイズを 1/3〜1/4 にする。
  `Q4_K_M` は「4bit 系の量子化方式の一種」。精度は少し落ちるが、CPU と少ないメモリで動くようになる
- 例: Qwen3-4B の Q4_K_M 版 2.3GB、d1-2B の Q4_K_M 版 1.1GB
- llama.cpp / Ollama / Candle などが読める → ローカル LLM 配布の事実上の標準
- **ただし GGUF は入れ物にすぎない**。読んだ数値をどう計算するか (モデルの構造) は、読む側のプログラムが知っている必要がある。
  Candle は Qwen3 の計算方法を知っているが、LFM3 (d1-2B) は知らない (と思われる)。
  → 「同じ GGUF なのに Candle では動かない」が起きる。決定モデルをサイドカーにした理由 (検証 6) の前振りになる

### ONNX = 計算方法ごと入った形式

- 重みに加えて、**計算の手順 (計算グラフ) まで**ファイルに入れる形式。Microsoft / Meta などが作った業界標準
- 読む側 (ONNX Runtime) はモデルの構造を知らなくてよい。ファイルに書かれた手順を順に実行するだけ
- 今回は RAG の埋め込みモデル (fastembed → ONNX Runtime) で既に使っている
- GGUF との違い:

| | GGUF | ONNX |
|---|---|---|
| 中身 | 重み + 構造の情報 (名前と寸法) | 重み + 計算グラフ |
| 新しい構造のモデル | 読む側 (llama.cpp / Candle) の対応待ち | ファイルさえあれば ONNX Runtime で動く |
| 得意 | LLM の文章生成 (KV キャッシュ、量子化の種類が豊富) | 分類・埋め込みなど 1 回で答えが出る推論 |
| 今回 | Qwen3-4B (Candle)、d1-2B (llama.cpp) | multilingual-e5-small (fastembed) |

- 決定モデルは「1 回の推論で確率を返す」ので、本来 ONNX と相性がよい → d1 の ONNX 版を調べた (下記)

### d1-2B の ONNX 版 (2026-11-30 調査)

- **公式にある**: [LiquidAI/d1-2B-ONNX](https://huggingface.co/LiquidAI/d1-2B-ONNX)。CPU 向けは `decoder_q4` (データ 1.74GB) / `decoder_q8` (2.13GB)。画像用の vision encoder は別ファイルなので、文字だけなら decoder だけでよい
  - 有志のテキスト専用版もある: [electroglyph/d1-2B-onnx](https://huggingface.co/electroglyph/d1-2B-onnx) (cpu-int8 約 2.3GB、noul / choice / score のみ)
- **ただし「計算方法ごと入っている」のは前向き計算 (decoder) まで**。グラフの入出力は
  `input_ids` / `attention_mask` / `position_ids` / `question_ids` (状態は -1、k 番目の質問は k) / `slot_positions` → 答えの位置の `logits`
- 「状態と質問を 1 行に詰める」前処理と、「logits を選択肢の確率にする」後処理はグラフの外 (同梱の Python: `prompt.py` 761 行、`slots.py`、`calibration.py` + `calibration.json`)。
  Rust でプロセス内に戻すには、この部分を移植する必要がある。choice だけなら一部で済むが、選択肢の符号 (option codes) と別名、較正 (温度) を正しく再現しないと**黙って確率がずれる**
- 確かめ方はある: 同じ質問を llama-server (正解役) と ONNX 版に投げて確率を突き合わせる → 記事ネタ「サイドカーをテストの正解役にして移植する」
- サイズはむしろ増える (GGUF Q4_K_M 1.1GB → ONNX q4 1.74GB)

### 実際に読み込んでみた (検証 7)

- **ONNX にも「版の壁」がある**: ONNX Runtime 1.20 / 1.22 では読み込みで失敗 (`GatherBlockQuantized` の `bits` 属性を知らない)。1.23 以降なら動く。
  「ONNX なら計算方法ごと入っているから、どこでも動く」は半分だけ正しい。グラフが使う拡張演算に、実行側の版が追いついている必要がある
  → GGUF の「読む側がモデルの構造を知らないと動かない」と同じ構図が、ONNX では演算子の単位で起きる
- **今のワークスペースの ort (rc.9 = ONNX Runtime 1.20) は fastembed 経由で固定されている**。rig 0.47.1 の fastembed 連携 → fastembed 4.x → ort `=rc.9`。
  ort は 1 つの lockfile に 1 版しか置けないので、d1 用に新しい ort を足すと解決に失敗する。依存の奥で版が決まる Rust らしいハマり方
- 別建て (ワークスペース外) にした spike で、ort rc.15 (ONNX Runtime 1.31) なら**Rust の exe の中で読み込み・計算できた**: 読み込み 6.3 秒、1 問 約 1 秒、2.2〜2.4GB。exe は 22MB (ONNX Runtime を静的リンク)
- 速度・メモリは llama-server とほぼ同じか少し重い。得られるのは「別プロセスなし」という構成のきれいさだけ。
  代わりに前後処理 (状態と質問の詰め方、選択肢の符号、温度での較正) を自前で移植する必要があり、ずれても黙って確率が狂う
- 判断材料として書ける: 「プロセス内で完結」にどこまでこだわるか。今回のアプリでは、サイドカーで実用上困らない
- 「GGUF は入れ物、ONNX は計算方法ごと」の例外として書ける: ONNX でも**モデル固有の前後処理はファイルに入らない**ことがある

### サイドカー = アプリ専用の付き人プロセス

- Kubernetes のサイドカー (本体コンテナの横に付けるログ収集やプロキシ) と同じ発想。本体と一緒に起動・停止し、localhost で通信する
- 今回: `rig-local-chat.exe` (親) が、仕分けのときだけ `llama-server.exe` (子) を起動し、HTTP で質問して確率を受け取り、終わったら止める
- プロセス内 (Candle) との違い: 関数呼び出しではなく HTTP 通信になる。ただし同じ PC の中だけで、外には出ない
- Ollama との違い: ユーザーが別途インストール・常駐させる必要がない。アプリが勝手に起動し、勝手に片付ける
- Tauri にも同梱 exe を起動する「sidecar」機能がある (今回は使わず Rust から直接起動)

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

## 決定モデル (System 1) で軽くする (検証 6)

切り口: 4B の LLM に「消す / 確認 / 残す」を選ばせるのは、選択問題を作文で解かせているようなもの。
49 秒かけて書かせ、固定形式を画面で解析し、それでも形式が崩れる心配をしている。
2026 年に入って「文章を生成せず、選択肢ごとの確率を 1 回の推論で返す」**決定モデル**が OSS で出揃ってきたので、置き換えられるかを調べた。

### 決定モデルとは

- 入力は「状態」(文章 / JSON) と「質問」(はい・いいえ = `noul`、選択 = `choice`、段階評価 = `score`)。出力は各選択肢の確率 (較正済み)
- 生成しないので、出力の解析が要らず、ハルシネーションも起きない。そのかわり要約や作文はできない
- 各社ほぼ同じ API (`POST /v1/systemone`)。もとは TypeSafe の Jev (クローズド) の形式

```json
{"state": "...", "questions": {"verdict": {"type": "choice", "instructions": "...",
  "criteria": {"delete": "...", "check": "...", "keep": "..."}}}}
```

- Kahneman の System 1 / System 2 の比喩で語られる: 速い直感 (決定モデル) と遅い熟考 (LLM) の分業

### 候補の比較 (2026-11-30 時点、公開情報から)

| | LiquidAI d1-2B | Strands Decider v2 | Laya | Jev |
|---|---|---|---|---|
| 提供 | Liquid AI | AWS Strands Labs | Convai Innovations | TypeSafe |
| ベース / 規模 | LFM3-VL-2B / 1.92B | Gemma 4 / E2B〜31B の 5 サイズ (v1 は Qwen3.5-2B) | ModernBERT / mmBERT (エンコーダー) / 322M〜421M | 非公開 |
| ライセンス | LFM Open License v1.0 (年商 1,000 万ドル以上の組織の商用利用は対象外) | Apache-2.0 | Apache-2.0 | クローズド (SDK のみ MIT) |
| ローカル実行 | **GGUF (Q4_K_M 1.1GB) を素の llama.cpp で** | Python (`pip install strands-decider`)、独自の読み出し層。GGUF / ONNX なし | safetensors + ONNX | 不可 (API のみ) |
| 日本語 | 対応 (16 言語) | 記載なし | 100 言語以上 (日本語の明記なし) | — |
| コンテキスト | 128K (64K 超で精度低下) | 32K | 512〜8K | — |
| 注意点 | CPU の速度は非公表。llama.cpp では multi-choice / 抽出は未対応 | Rust から使うには Python のサーバーを抱える | ゼロショットでは型付き判定がほぼ当て推量 → 微調整が前提 | 完全ローカルの趣旨に合わない |

- 補足: [Ollaya](https://github.com/ollaya-dev/ollaya) は「決定モデル版 Ollama」(Rust 製、Apache-2.0)。上の 3 つを同じ API で配信できる。サイドカーにするならこれも候補
- Strands 使いとしては Strands Decider を使いたかったが、Python のサーバーを同梱すると「Rust の単一バイナリ」の良さが消える

### 判断: 「このユースケースなら d1-2B でいける」

置き換えたいのは「選択肢が決まっている判断」だけ。要約・次の指示の推測などの作文は Qwen3-4B に残す。

| 機能 | 今 (Qwen3-4B) | 決定モデルに向くか |
|---|---|---|
| フォルダ整理の 消す / 確認 / 残す | 49 秒 + 固定形式の解析 | ◎ そのまま `choice`。確率が低いものを「確認」に倒せる |
| ウォッチャーの状態分類 (詰まり / ユーザー待ち / 順調) | 未実装 (サマリに混ぜている) | ○ `choice` / `noul` |
| チャットのツール選択 | rig の Agent が LLM に任せている | △ 前段のルーター。今回は対象外 |
| 作業サマリ / 次の指示 / 日報 | 29〜43 秒 | ✕ 生成が要る |

d1-2B を選んだ理由:

1. **日本語対応が明記されている** (ファイル名・作業記録は日本語)。Laya / Strands Decider は不明
2. **素の llama.cpp で動く GGUF がある**。Python を同梱しなくてよい。Q4_K_M で 1.1GB → Qwen3-4B (6GB) を読まずにフォルダ整理を回せるかもしれない
3. 微調整なしで使える (Laya は微調整が前提)
4. ライセンスは個人の検証・記事なら問題ない。業務で使うなら要確認、と記事に書く

捨てたもの: 「推論も含めてアプリのプロセス内で完結」。d1 は LFM3 で Candle に実装がないので、llama-server をサイドカーで起動する。
→ 構成は「System 2 (Qwen3-4B) はプロセス内の Candle、System 1 (d1-2B) は同梱の llama-server」の 2 層になる

### 実測: 49 秒 → 15 秒、6.1GB → 1.9GB

数字の表は `README.md` の検証ログ 6。記事で使う部分:

- 同じデモフォルダ 13 件で、Qwen3-4B 49 秒 (6.1GB) → d1-2B 12.5 秒 (1.9GB)。1 回で 13 問まとめて送ると 7.3 秒 (2.3GB)
- **Qwen3-4B が「消す」にした会議録画を、d1-2B は「残す 0.44 / 確認 0.38 / 消す 0.18」と答えた** (スクショの回。別の回では 0.45)。確率が割れているので UI では「確認」に回す。
  「迷いを数字で出してくれる」のが LLM との一番の違い。LLM の自由記述からは迷いが読めない
- 最初の 1 問 (3 種類の質問をまとめて) は CPU で 0.93 秒。読み込みは 1.1〜1.8 秒 (Qwen3-4B は 8.5〜25 秒)
- Qwen3-4B を読み込まなくても使える → 「フォルダ整理だけしたい人」に 6GB を要求しなくてよくなった
- 応答は JSON (`{"verdict": {"choice": "keep", "probabilities": {...}, "confidence": 0.41}}`)。
  「小さいモデルには固定形式で答えさせて画面で解析」という工夫 (前半の山場) が、決定モデルでは最初から要らない

### 記事の流れ (案)

1. LLM に選択問題を作文で解かせていた (49 秒、形式崩れ対策、会議録画を消す判定)
2. OSS の決定モデルを比較 (上の表)。「このユースケースなら d1-2B でいける」と判断: 日本語・素の llama.cpp・微調整不要
3. 失うもの (プロセス内で完結) と得るもの (速度・メモリ・確率) を天秤にかけ、サイドカーで組み込む
4. 結果: 49 秒 → 15 秒、6.1GB → 1.9GB、迷いが数字で見える
5. 結論: 「全部 LLM」ではなく **System 1 (決定モデル) + System 2 (LLM) の分業** がローカル AI の現実解。作文が要る所だけ LLM

### ハマりどころ (決定モデル)

- d1 は質問ごとに「状態 + 質問」を 1 バッチで読む。まとめて送ると物理バッチ (`-b` / `-ub`) 不足で 500 エラー。候補ごとに分けると 512 でも動く
- `-c` を指定しないとモデルの 128K で KV キャッシュを確保する
- サイドカーの寿命管理: 起動が 1〜2 秒と軽いので常駐させず、使うたびに起動・停止。アプリが落ちても孤児が 1.9GB 握り続けない
- Windows で子プロセスのコンソールウィンドウが出る → `CREATE_NO_WINDOW`
- ダウンロードは途中で切れることがある (HF の 1.8GB が 63% で connection reset)。取得スクリプトは `.part` に落としてから改名
- 確率は「較正済み」でも、閾値は自分のデータで決めるよう model card にある。今回は 0.5 未満を「確認」に回した (デモフォルダ 13 件で決めただけ)

## スクリーンショット

- `docs/images/chat.png`: チャット画面 (曜日 → current_datetime、足し算→掛け算 → add / multiply)
- `docs/images/portal.png`: ポータル
- `docs/images/folder-llm.png`: フォルダ整理 (デモフォルダを LLM が仕分け)
- `docs/images/folder-decider.png`: フォルダ整理 (同じデモフォルダを決定モデル d1-2B が仕分け。確率付き。会議録画が「確認」に回った行まで写す)
- ウォッチャーの画面は実際の作業記録が写るので撮っていない (記事用には架空のセッションで撮り直す)

![チャット画面](images/chat.png)

## まだ書けていない (今後の検証で埋める)

- 検証 2 の続き: RAG をチャットアプリのツール (`search_notes`) に組み込む
- 検証 4: 配布 (MSI、モデル同梱 or 初回ダウンロード、最低スペック)。現状 exe (21MB) にモデルは入っておらず、2.3GB の GGUF を別フォルダから読む。`include_bytes!` で exe に埋め込めるか (rig-candle は `builder_from_gguf_bytes` で static バッファも受ける) も試したい
- 検証 5: 同じ Agent を Ollama / クラウド LLM (Anthropic / Bedrock) に差し替えて比較 (速度・賢さ・コスト)
- 「まとめ: 完全ローカルはどこまで実用か」の結論
