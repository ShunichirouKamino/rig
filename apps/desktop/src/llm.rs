//! ツールを使わない 1 回きりの生成 (要約・提案・分類など) を画面へ流す共通処理。

use std::time::Instant;

use futures::StreamExt;
use rig::agent::MultiTurnStreamItem;
use rig::candle::CandleModel;
use rig::prelude::*;
use rig::streaming::{Item, StreamEvent};
use tauri::ipc::Channel;

use crate::ChatEvent;

/// GGUF のコンテキストは 4096 トークン。出力ぶん (max_tokens) を残すため、入力の材料はこの文字数に収める
pub const INPUT_BUDGET_CHARS: usize = 2600;

/// `preamble` と `prompt` で 1 回だけ生成し、テキストを `on_event` に流す
pub async fn stream_oneshot(
    model: CandleModel,
    preamble: &str,
    prompt: String,
    on_event: &Channel<ChatEvent>,
) -> Result<(), String> {
    let agent = AgentBuilder::new(model.completion()).preamble(preamble).build();
    let started = Instant::now();
    let mut stream = agent.prompt(prompt.as_str()).max_turns(1).stream();
    while let Some(item) = stream.next().await {
        match item.map_err(|e| format!("推論に失敗しました: {e}"))? {
            MultiTurnStreamItem::StreamAssistantItem(Item::Event(StreamEvent::Text { text, .. })) => {
                on_event.send(ChatEvent::Text { text }).map_err(|e| e.to_string())?;
            }
            MultiTurnStreamItem::FinalResponse(_) => {
                on_event
                    .send(ChatEvent::Done {
                        elapsed_secs: started.elapsed().as_secs_f64(),
                    })
                    .map_err(|e| e.to_string())?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// `text` を `max` 文字で切り、切ったら末尾に「…」を付ける
pub fn clip(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        text
    } else {
        format!("{}…", text.chars().take(max).collect::<String>())
    }
}
