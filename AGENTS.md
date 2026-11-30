# rig

[Rig](https://rig.rs/) (Rust の LLM / エージェントライブラリ) で「推論環境まで含めて完全ローカルで動くデスクトップ AI エージェント」を作るための技術検証リポジトリ。
検証の目的と結果は `README.md` に置く。ここには作業時の約束だけを置く。

## 構成

- `spikes/<name>/`: 検証ごとの使い捨て crate。1 つの検証で 1 つの問いに答える
- `apps/desktop/`: Tauri 2 のデスクトップアプリ (Rust: `src/`、画面: `ui/` の素の HTML/JS。ビルドなしでそのまま埋め込む)
  - ポータルから チャット (`main.rs`) / Claude Code ウォッチャー (`watch.rs`) / フォルダ整理 (`folder.rs`) を選ぶ。LLM の 1 回生成は `llm.rs`
  - 選択肢が決まっている判断は決定モデル d1-2B (`decider.rs`) に任せる。llama-server をサイドカーとして使うたびに起動・停止する
  - 小さいモデルの出力を画面で使うときは、固定形式で答えさせて画面側で解析する (自由記述の Markdown は崩れる)
  - フォルダ整理はファイルを消さない。開くのは直近の走査結果に含まれるパスだけ
- `scripts/`: モデル取得などの補助スクリプト
- `models/`: ローカルモデルの置き場 (git 管理外、devcontainer では名前付きボリューム)
- `.host-models/` / `dist/windows/`: Windows 実機で動かすためのモデルと exe (git 管理外)

## コマンド

タスクの正は `mise.toml` の `[tasks]`。ここに複製せず `mise.toml` を読む。

```bash
mise run model:download   # Qwen3-4B GGUF を取得 (約 2.3GiB)
mise run spike:candle     # 検証 1 をコンテナ内で実行 (遅い。計測は Windows 実機で)
mise run build:windows    # Windows 向け exe を dist/windows/ に作る
mise run model:export     # モデルを .host-models/ (Windows から見える) に書き出す
mise run decider:download # 決定モデル d1-2B と llama.cpp (Windows CPU 版) を .host-models/ に取得
mise run lint
mise run format
mise run test
```

## 公開リポジトリでの注意

- ウォッチャーの画面やスクリーンショットには実際の作業記録が写る。コミットしない

## 書き方

- コメント・文書・コミットメッセージは日本語。識別子は英語
- `rig` は pre-1.0 でリリースごとに API が壊れる。版は `Cargo.toml` の `workspace.dependencies` で exact 固定し、上げるときは upstream の `MIGRATING.md` を読む
- `rig` の default features は使わない (coding agent CLI や HTTP クライアントを引く)。必要な feature を明示する
- Candle の推論は CPU のみ (CUDA/Metal 選択なし)。速度を測るときは必ず release ビルド
- Tauri は tauri CLI を使わず `cargo xwin build` で直接ビルドする (`custom-protocol` feature を Cargo.toml で有効化済み)
- 推論の計測は Windows 実機で行う。コンテナ内は WSL2 とホストのメモリ取り合いで桁違いに遅くなる
- `cargo clippy -- -D warnings` が通る状態を保つ
