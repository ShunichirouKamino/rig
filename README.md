# rig

[Rig](https://rig.rs/) で「推論環境まで含めて完全ローカルで動くデスクトップ AI エージェント」を作る技術検証。
Ollama などの外部サーバーを立てず、アプリのバイナリの中で LLM を動かし、ツール呼び出しまでさせるのがゴール。

## 検証ロードマップ

| # | 問い | 場所 | 状態 |
|---|---|---|---|
| 1 | Candle (rig-candle) でプロセス内推論し、Agent にツールを呼ばせられるか。速度とメモリは？ | `spikes/candle-agent` | 着手 |
| 2 | ローカル埋め込み + SQLite (sqlite-vec) で RAG が組めるか | — | 未着手 |
| 3 | Tauri 2 に組み込み、ストリーミングでチャット UI に流せるか | — | 未着手 |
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
Docker Desktop に割り当てるメモリは 8GB 以上を推奨 (WSL2 なら `%UserProfile%\.wslconfig` の `memory`)。

```bash
mise run model:download   # 約 2.3GiB。SHA-256 で検証する
mise run spike:candle     # 既定のプロンプトで実行
mise run spike:candle -- "17 と 25 を掛けて"
```

## 検証ログ

### 1. Candle によるプロセス内推論 + ツール呼び出し

環境: i7-13700 / Docker Desktop (WSL2、割り当て約 5.7GB) / rig 0.47.1 / release ビルド

- `rig` を `default-features = false` + `agent, derive, candle` で依存させると、HTTP クライアントを含まない構成で一発でビルドが通った (release で初回 1 分 20 秒、バイナリ 19MB)
- **試行 1: 所有バッファ (`ModelArtifacts::Gguf`) で読み込み** → 読み込み中に OOM kill (ピーク RSS 5.2GB)。
  upstream README の「読み込み時はチェックポイントの 2 倍以上を見込め」のとおり
- **試行 2: GGUF を mmap して `builder_from_gguf_bytes` に借用で渡す** → 読み込みは 19.8 秒で成功。
  ただし推論に入ったところで OOM kill (ピーク RSS 5.2GB)。量子化テンソル + KV キャッシュ + 作業領域で常駐 5GB 超になる
- 次: WSL2 の割り当てを増やして (`.wslconfig` の `memory=12GB` 程度) 再計測する
