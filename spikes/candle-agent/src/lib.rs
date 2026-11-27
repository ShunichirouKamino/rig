//! 検証用バイナリ (main / bench) で共有するモデル読み込み。

use std::path::PathBuf;

use anyhow::Context;
use memmap2::Mmap;
use rig::candle::{CandleModel, GgufModelData};

/// `model_dir` の config.json / tokenizer.json / model.gguf から Qwen3-4B を読み込む。
///
/// rig-candle 自体はファイル I/O をしない。バイト列の調達はアプリ側の責務。
/// 重み (2.3GiB) は Vec に読み込まず mmap して借用で渡す。所有バッファ版 (`ModelArtifacts::Gguf`) だと
/// 「入力バッファ + 構築済みテンソル」が同時にヒープに載り、読み込みピークがチェックポイントの 2 倍を超える。
pub async fn load_model(model_dir: PathBuf) -> anyhow::Result<CandleModel> {
    tokio::task::spawn_blocking(move || {
        let read = |name: &str| {
            let path = model_dir.join(name);
            std::fs::read(&path).with_context(|| format!("{} が読めません", path.display()))
        };
        let config = read("config.json")?;
        let tokenizer = read("tokenizer.json")?;
        let weights_path = model_dir.join("model.gguf");
        let weights_file =
            std::fs::File::open(&weights_path).with_context(|| format!("{} が開けません", weights_path.display()))?;
        // SAFETY: 読み込み中にモデルファイルが書き換えられない前提 (models/ はアプリ専用)
        let weights = unsafe { Mmap::map(&weights_file)? };
        let model = CandleModel::builder_from_gguf_bytes(GgufModelData {
            config: &config,
            tokenizer: &tokenizer,
            weights: &weights,
        })
        .temperature(0.0)
        .seed(42)
        .max_tokens(512)
        .build()?;
        Ok(model)
    })
    .await?
}

/// 環境変数 `MODEL_DIR` (mise.toml で設定) を読む。
pub fn model_dir() -> anyhow::Result<PathBuf> {
    std::env::var_os("MODEL_DIR")
        .map(PathBuf::from)
        .context("MODEL_DIR が未設定です (mise 経由で実行してください)")
}
