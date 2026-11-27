//! 検証 1: 外部サーバー (Ollama 等) なしで、アプリのプロセス内で LLM を動かしツールを呼ばせる。
//!
//! Qwen3-4B (Q4_K_M GGUF) を rig-candle で読み込み、rig の Agent に足し算・掛け算ツールを渡す。
//! モデルは `mise run model:download` で `MODEL_DIR` に取得しておく。

use std::path::PathBuf;
use std::time::Instant;

use anyhow::Context;
use memmap2::Mmap;
use rig::candle::{CandleModel, GgufModelData};
use rig::prelude::*;
use rig::tool::ToolExecutionError;

const DEFAULT_PROMPT: &str = "123 と 456 を足して、その結果に 7 を掛けるといくつ？";

/// Add two integers and return the sum.
#[rig::rig_tool]
fn add(x: i64, y: i64) -> Result<i64, ToolExecutionError> {
    eprintln!("  [tool] add({x}, {y})");
    Ok(x + y)
}

/// Multiply two integers and return the product.
#[rig::rig_tool]
fn multiply(x: i64, y: i64) -> Result<i64, ToolExecutionError> {
    eprintln!("  [tool] multiply({x}, {y})");
    Ok(x * y)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let model_dir =
        PathBuf::from(std::env::var_os("MODEL_DIR").context("MODEL_DIR が未設定です (mise 経由で実行してください)")?);
    let prompt = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let prompt = if prompt.is_empty() {
        DEFAULT_PROMPT.to_string()
    } else {
        prompt
    };

    // rig-candle 自体はファイル I/O をしない。バイト列の調達はアプリ側の責務。
    // 重み (2.3GiB) は Vec に読み込まず mmap して借用で渡す。所有バッファ版 (ModelArtifacts::Gguf) だと
    // 「入力バッファ + 構築済みテンソル」が同時にヒープに載り、読み込みピークがチェックポイントの 2 倍を超える
    let started = Instant::now();
    let model = tokio::task::spawn_blocking(move || -> anyhow::Result<CandleModel> {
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
    .await??;
    let load_elapsed = started.elapsed();
    eprintln!(
        "model: {} ({:?}/{:?}) load={load_elapsed:.2?}",
        model.model_id(),
        model.architecture(),
        model.quantization(),
    );

    let agent = AgentBuilder::new(model.completion())
        .preamble(
            "You are a careful assistant. Always use the provided tools for arithmetic \
             instead of calculating in your head. Answer in Japanese.",
        )
        .tool(Add)
        .tool(Multiply)
        .build();

    eprintln!("prompt: {prompt}");
    let started = Instant::now();
    let answer = agent.prompt(prompt.as_str()).max_turns(6).await?.output();
    eprintln!("answered in {:.2?}", started.elapsed());
    println!("{answer}");
    Ok(())
}
