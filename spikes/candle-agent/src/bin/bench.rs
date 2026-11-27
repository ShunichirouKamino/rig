//! エージェントを介さず 1 回の生成だけを流し、Candle 自身の計測値 (prefill / TTFT / tokens/s) を出す。
//! スレッド数は `CANDLE_NUM_THREADS` で変えられる (既定は物理コア数)。

use std::io::Write;
use std::time::Instant;

use anyhow::Context;
use futures::StreamExt;
use rig::candle::extension::CandleExt;
use rig::completion::CompletionRequest;
use rig::streaming::{Item, StreamEvent};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let started = Instant::now();
    let model = candle_agent::load_model(candle_agent::model_dir()?).await?;
    eprintln!("load={:.2?}", started.elapsed());

    let request = CompletionRequest::new("Rust の所有権を 3 文で説明して。")
        .temperature(0.0)
        .max_tokens(128);
    let mut stream = model.completion().stream(request)?;
    while let Some(item) = stream.next().await {
        if let Item::Event(StreamEvent::Text { text, .. }) = item? {
            eprint!("{text}");
            std::io::stderr().flush()?;
        }
    }
    eprintln!();
    let response = stream.finish().await?;
    let extras = response
        .extras::<CandleExt>()
        .context("Candle 以外の応答です")?
        .context("Candle の終端レコードを読めません")?;
    println!(
        "threads={} prompt_tokens={:?} generated={:?} prefill_ms={:?} ttft_ms={:?} total_ms={:?} tok/s={:.2}",
        std::env::var("CANDLE_NUM_THREADS").unwrap_or_else(|_| "default".into()),
        extras.prompt_tokens,
        extras.generated_tokens,
        extras.prefill_duration_ms,
        extras.time_to_first_token_ms,
        extras.generation_duration_ms,
        extras.tokens_per_second.unwrap_or_default(),
    );
    Ok(())
}
