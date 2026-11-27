//! ローカルモデル (Qwen3-4B Q4_K_M GGUF) の場所探しと読み込み。

use std::path::{Path, PathBuf};

use anyhow::Context;
use memmap2::Mmap;
use rig::candle::{CandleModel, GgufModelData};

const MODEL_SUBDIR: &str = "qwen3-4b-q4-k-m";

/// モデルの置き場所を次の順で探す。
///
/// 1. 環境変数 `MODEL_DIR`
/// 2. exe と同じフォルダの `models/qwen3-4b-q4-k-m` (配布時の想定)
/// 3. リポジトリの `.host-models/qwen3-4b-q4-k-m` (`dist/windows/` から実行する開発時)
pub fn resolve_model_dir() -> anyhow::Result<PathBuf> {
    if let Some(dir) = std::env::var_os("MODEL_DIR") {
        return Ok(PathBuf::from(dir));
    }
    let exe = std::env::current_exe().context("実行ファイルの場所が分かりません")?;
    let exe_dir = exe.parent().context("実行ファイルの親フォルダがありません")?;
    let candidates = [
        exe_dir.join("models").join(MODEL_SUBDIR),
        exe_dir.join("../../.host-models").join(MODEL_SUBDIR),
    ];
    candidates
        .iter()
        .find(|dir| dir.join("model.gguf").is_file())
        .cloned()
        .with_context(|| {
            format!(
                "モデルが見つかりません。{} に config.json / tokenizer.json / model.gguf を置いてください",
                candidates[0].display()
            )
        })
}

/// モデルを読み込む (CPU で 10〜20 秒かかるので blocking pool で行う)。
///
/// rig-candle 自体はファイル I/O をしない。重み (2.3GiB) は mmap して借用で渡し、
/// 「入力バッファ + 構築済みテンソル」が同時にヒープに載るのを避ける (spikes/candle-agent の検証結果)。
pub async fn load(model_dir: PathBuf) -> anyhow::Result<CandleModel> {
    tokio::task::spawn_blocking(move || load_blocking(&model_dir)).await?
}

fn load_blocking(model_dir: &Path) -> anyhow::Result<CandleModel> {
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
    .max_tokens(768)
    .build()?;
    Ok(model)
}
