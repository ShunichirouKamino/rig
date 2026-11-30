//! 検証 3: rig + rig-candle のエージェントを Tauri 2 のデスクトップアプリに組み込む。
//! 推論はすべてこのプロセス内 (CPU) で行う。ポータルから次の機能を選ぶ:
//! - チャット (ツール呼び出し付きエージェント)
//! - Claude Code ウォッチャー (`watch.rs`)
//! - フォルダ整理アシスタント (`folder.rs`)

// リリースビルドではコンソールウィンドウを出さない
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod decider;
mod folder;
mod llm;
mod model;
mod tools;
mod watch;

use std::collections::VecDeque;
use std::time::Instant;

use futures::StreamExt;
use rig::agent::MultiTurnStreamItem;
use rig::candle::CandleModel;
use rig::message::Message;
use rig::prelude::*;
use rig::streaming::{Item, StreamEvent};
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{Mutex, RwLock};

// 4B モデルは日付を聞かれるとツールを使わず推測で答えがちなので、知らないことを明示する
const PREAMBLE: &str = "You are a helpful assistant running locally on the user's computer. \
     Answer in Japanese and keep answers concise. \
     You do NOT know today's date, the current time or the weekday: whenever the question depends on them, \
     you MUST call the current_datetime tool first and answer from its result. \
     For arithmetic, call the add / multiply tools step by step, waiting for each result \
     before using it in the next call, instead of calculating in your head. \
     For recent events or facts you are not sure about, call web_search, answer only from its results \
     and show the source URLs.";

/// GGUF のコンテキスト上限は 4096 トークン (Candle 0.11)。直近の数往復だけを履歴として渡す
const MAX_TURNS_IN_HISTORY: usize = 3;

/// モデルの読み込み状態。画面には `model-status` イベントで知らせる。
/// 読み込みは 6GB 強のメモリを使うので、起動時ではなく画面の操作 (load_model) で始める
#[derive(Clone, Serialize)]
// rename_all はバリアント名にしか効かない。フィールド (load_secs 等) も JS 側に合わせて camelCase にする
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum ModelStatus {
    NotLoaded,
    Loading,
    Ready { model_id: String, load_secs: f64 },
    Failed { message: String },
}

/// 1 回の送信に対して画面へ流すイベント (Tauri の Channel で順序どおりに届く)
#[derive(Clone, Serialize)]
#[serde(tag = "event", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum ChatEvent {
    /// 応答テキストの断片
    Text { text: String },
    /// ツールを呼び出した
    ToolCall { name: String, arguments: String },
    /// ツールの結果
    ToolResult {
        name: String,
        output: String,
        is_error: bool,
    },
    /// 応答が終わった
    Done { elapsed_secs: f64 },
}

pub(crate) struct AppState {
    status: RwLock<ModelStatus>,
    model: RwLock<Option<CandleModel>>,
    /// 1 往復ぶんの transcript (prompt + アシスタント + ツール結果) を 1 要素として持つ
    history: Mutex<VecDeque<Vec<Message>>>,
    /// フォルダ整理: 直近の走査結果 (LLM の材料と、エクスプローラーで開いてよい場所の判定に使う)
    last_scan: Mutex<Option<folder::ScanReport>>,
}

impl AppState {
    /// 読み込み済みのモデル (未読み込みなら画面に出すメッセージを返す)
    pub(crate) async fn current_model(&self) -> Result<CandleModel, String> {
        self.model
            .read()
            .await
            .clone()
            .ok_or_else(|| "モデルがまだ読み込まれていません。右上の「モデルを読み込む」を押してください".to_string())
    }
}

#[tauri::command]
async fn model_status(state: State<'_, AppState>) -> Result<ModelStatus, String> {
    Ok(state.status.read().await.clone())
}

#[tauri::command]
async fn load_model(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    {
        let mut status = state.status.write().await;
        if matches!(*status, ModelStatus::Loading | ModelStatus::Ready { .. }) {
            return Ok(());
        }
        *status = ModelStatus::Loading;
    }
    let _ = app.emit("model-status", ModelStatus::Loading);
    tauri::async_runtime::spawn(load_model_in_background(app.clone()));
    Ok(())
}

#[tauri::command]
async fn reset_conversation(state: State<'_, AppState>) -> Result<(), String> {
    state.history.lock().await.clear();
    Ok(())
}

#[tauri::command]
async fn send_message(message: String, on_event: Channel<ChatEvent>, state: State<'_, AppState>) -> Result<(), String> {
    let model = state.current_model().await?;
    // 同時に 1 つの会話だけを流す (rig-candle の既定の同時実行数も 1)
    let mut history = state.history.lock().await;
    let flat_history: Vec<Message> = history.iter().flatten().cloned().collect();

    let agent = AgentBuilder::new(model.completion())
        .preamble(PREAMBLE)
        .tool(tools::Add)
        .tool(tools::Multiply)
        .tool(tools::CurrentDatetime)
        .tool(tools::WebSearch)
        .build();

    let started = Instant::now();
    let mut stream = agent
        .prompt(message.as_str())
        .history(flat_history)
        .max_turns(6)
        .stream();
    let send = |event: ChatEvent| on_event.send(event).map_err(|e| e.to_string());

    while let Some(item) = stream.next().await {
        match item.map_err(|e| format!("推論に失敗しました: {e}"))? {
            MultiTurnStreamItem::StreamAssistantItem(Item::Event(StreamEvent::Text { text, .. })) => {
                send(ChatEvent::Text { text })?;
            }
            MultiTurnStreamItem::ToolExecutionStarted { tool_call } => {
                send(ChatEvent::ToolCall {
                    name: tool_call.function.name.to_string(),
                    arguments: serde_json::Value::Object(tool_call.function.arguments.clone()).to_string(),
                })?;
            }
            MultiTurnStreamItem::ToolResult { tool_result } => {
                let output = tool_result
                    .content
                    .iter()
                    .map(|content| content.to_text("[image]"))
                    .collect::<Vec<_>>()
                    .join("\n");
                send(ChatEvent::ToolResult {
                    name: tool_result.name.to_string(),
                    output,
                    is_error: tool_result.is_error,
                })?;
            }
            MultiTurnStreamItem::FinalResponse(response) => {
                history.push_back(response.messages().to_vec());
                while history.len() > MAX_TURNS_IN_HISTORY {
                    history.pop_front();
                }
                send(ChatEvent::Done {
                    elapsed_secs: started.elapsed().as_secs_f64(),
                })?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// バックグラウンドでモデルを読み込み、終わったら画面に知らせる
async fn load_model_in_background(app: AppHandle) {
    let state = app.state::<AppState>();
    let started = Instant::now();
    let result = match model::resolve_model_dir() {
        Ok(dir) => model::load(dir).await,
        Err(error) => Err(error),
    };
    let status = match result {
        Ok(loaded) => {
            let status = ModelStatus::Ready {
                model_id: loaded.model_id().to_string(),
                load_secs: started.elapsed().as_secs_f64(),
            };
            *state.model.write().await = Some(loaded);
            status
        }
        Err(error) => ModelStatus::Failed {
            message: format!("{error:#}"),
        },
    };
    *state.status.write().await = status.clone();
    let _ = app.emit("model-status", status);
}

/// リリースビルドはコンソールを持たないので、panic は記録なしで静かに終了してしまう。
/// `%LOCALAPPDATA%\rig-local-chat\panic.log` に追記して、落ちた原因を後から追えるようにする
fn install_panic_log() {
    let Some(dir) = std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("rig-local-chat")) else {
        return;
    };
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("panic.log"))
        {
            let backtrace = std::backtrace::Backtrace::force_capture();
            let _ = writeln!(file, "[{}] {info}\n{backtrace}\n", chrono::Local::now().to_rfc3339());
        }
        default_hook(info);
    }));
}

fn main() {
    install_panic_log();
    tauri::Builder::default()
        .setup(|app| {
            // ウィンドウは設定ファイルではなくここで作る (起動時の環境変数で WebView2 の引数を足せるようにするため)
            let mut args = String::from(
                // tauri の既定値に --disable-gpu を足す。GPU 合成が固まって画面が真っ白になる環境があった
                "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disable-gpu",
            );
            // RIG_CHAT_DEBUG_PORT=9333 で起動すると Chrome DevTools Protocol で画面を操作・検査できる
            if let Ok(port) = std::env::var("RIG_CHAT_DEBUG_PORT") {
                args.push_str(&format!(" --remote-debugging-port={port}"));
            }
            tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::default())
                .title("Rig Local Chat")
                .inner_size(880.0, 720.0)
                .min_inner_size(480.0, 480.0)
                .additional_browser_args(&args)
                .build()?;
            Ok(())
        })
        .manage(AppState {
            status: RwLock::new(ModelStatus::NotLoaded),
            model: RwLock::new(None),
            history: Mutex::new(VecDeque::new()),
            last_scan: Mutex::new(None),
        })
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            model_status,
            load_model,
            reset_conversation,
            send_message,
            watch::claude_sessions,
            watch::claude_insight,
            folder::known_folders,
            folder::scan_folder,
            folder::analyze_folder,
            folder::decide_folder,
            folder::open_in_explorer
        ])
        .run(tauri::generate_context!())
        .expect("Tauri アプリの起動に失敗しました");
}
