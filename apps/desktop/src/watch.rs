//! デモ ①: ローカルで動いている Claude Code のセッションを一覧化し、作業状況をローカル LLM で読み解く。
//!
//! 読むのは `~/.claude/sessions/<pid>.json` (実行中セッションの登録) と
//! `~/.claude/projects/<dir>/<sessionId>.jsonl` (会話の記録) だけ。会話の記録は機密を含みうるので、
//! 外部 API に送らずローカル推論で要約する価値がある。

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;
use serde_json::Value;
use tauri::State;
use tauri::ipc::Channel;

use crate::llm::{INPUT_BUDGET_CHARS, clip, stream_oneshot};
use crate::{AppState, ChatEvent};

/// 会話の記録は数 MB になるので末尾だけ読む
const TAIL_BYTES: u64 = 1_500_000;
const RECENT_TOOLS: usize = 8;
/// サブエージェントの記録がこの時間内に更新されていれば「稼働中」とみなす
const SUBAGENT_ACTIVE_WINDOW: Duration = Duration::from_secs(120);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolUse {
    name: String,
    detail: String,
    at: String,
    is_error: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pid: u32,
    alive: bool,
    memory_mb: Option<u64>,
    session_id: String,
    name: String,
    cwd: String,
    status: String,
    started_at: Option<i64>,
    updated_at: Option<i64>,
    title: Option<String>,
    last_prompt: Option<String>,
    last_assistant: Option<String>,
    last_activity: Option<String>,
    recent_tools: Vec<ToolUse>,
    tool_count: usize,
    tool_errors: usize,
    subagents_total: usize,
    subagents_active: usize,
    transcript_found: bool,
}

#[tauri::command]
pub async fn claude_sessions() -> Result<Vec<SessionInfo>, String> {
    tokio::task::spawn_blocking(collect_sessions)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

/// LLM で読み解く。`kind`: summary (全体サマリ) / next (次の指示の提案) / blockers (詰まり検出) / report (日報ドラフト)
#[tauri::command]
pub async fn claude_insight(
    kind: String,
    pid: Option<u32>,
    on_event: Channel<ChatEvent>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let model = state.current_model().await?;
    let sessions = claude_sessions().await?;
    let targets: Vec<&SessionInfo> = match pid {
        Some(pid) => sessions.iter().filter(|s| s.pid == pid).collect(),
        None => sessions.iter().filter(|s| s.alive).collect(),
    };
    if targets.is_empty() {
        return Err("対象のセッションがありません".into());
    }
    let digest = digest(&targets, INPUT_BUDGET_CHARS);
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M (%a)");
    let (preamble, task) = match kind.as_str() {
        "summary" => (
            "あなたはソフトウェア開発チームの進行管理役です。複数の AI コーディングエージェント (Claude Code) の作業記録を読み、\
             日本語で簡潔に報告します。記録に無いことは推測だと明示してください。",
            "各セッションについて「何をしているか」を 1〜2 行でまとめ、最後に全体として今どこまで進んでいるか、\
             人が気にするべき点を 3 つ以内で挙げてください。",
        ),
        "next" => (
            "あなたは経験豊富なテックリードです。AI コーディングエージェント (Claude Code) の作業記録を読み、\
             ユーザーが次にエージェントへ出すべき指示を日本語で提案します。",
            "このセッションでユーザーが次に送るとよい指示文を 3 案、そのまま貼れる形で書いてください。\
             それぞれに 1 行で理由を添えてください。",
        ),
        "blockers" => (
            "あなたは注意深いレビュアーです。AI コーディングエージェント (Claude Code) の作業記録から、\
             詰まり・手戻り・リスクの兆候を日本語で指摘します。",
            "ツールのエラー、同じ操作の繰り返し、長時間の busy、ユーザーの返答待ちらしき状態などを根拠に、\
             詰まっている／詰まりそうなセッションと、その解消のために人がすべきことを挙げてください。問題が無ければそう書いてください。",
        ),
        "report" => (
            "あなたは開発者の日報を書くアシスタントです。AI コーディングエージェント (Claude Code) の作業記録から、\
             上司に出せる日本語の日報を作ります。",
            "「今日やったこと」「進行中」「明日やること」「相談事項」の見出しで箇条書きの日報ドラフトを書いてください。",
        ),
        other => return Err(format!("未知の種類です: {other}")),
    };
    let prompt = format!("現在時刻: {now}\n\n# 作業記録\n{digest}\n\n# 依頼\n{task}");
    stream_oneshot(model, preamble, prompt, &on_event).await
}

fn claude_home() -> anyhow::Result<PathBuf> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .ok_or_else(|| anyhow::anyhow!("ホームフォルダが分かりません"))?;
    Ok(PathBuf::from(home).join(".claude"))
}

fn collect_sessions() -> anyhow::Result<Vec<SessionInfo>> {
    let home = claude_home()?;
    // sysinfo 0.40 から System::new は Result を返す (取れなければ生死・メモリは不明として扱う)
    let mut system = sysinfo::System::new().ok();
    if let Some(system) = system.as_mut() {
        system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    }

    let mut sessions = Vec::new();
    let Ok(entries) = std::fs::read_dir(home.join("sessions")) else {
        return Ok(sessions);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let Ok(meta) = std::fs::read_to_string(&path)
            .map_err(anyhow::Error::from)
            .and_then(|text| serde_json::from_str::<Value>(&text).map_err(anyhow::Error::from))
        else {
            continue;
        };
        let pid = meta["pid"].as_u64().unwrap_or_default() as u32;
        let process = system.as_ref().and_then(|s| s.process(sysinfo::Pid::from_u32(pid)));
        let session_id = meta["sessionId"].as_str().unwrap_or_default().to_string();
        let mut info = SessionInfo {
            pid,
            alive: process.is_some(),
            memory_mb: process.map(|p| p.memory() / 1024 / 1024),
            session_id: session_id.clone(),
            name: meta["name"].as_str().unwrap_or_default().to_string(),
            cwd: meta["cwd"].as_str().unwrap_or_default().to_string(),
            status: meta["status"].as_str().unwrap_or("unknown").to_string(),
            started_at: meta["startedAt"].as_i64(),
            updated_at: meta["updatedAt"].as_i64(),
            title: None,
            last_prompt: None,
            last_assistant: None,
            last_activity: None,
            recent_tools: Vec::new(),
            tool_count: 0,
            tool_errors: 0,
            subagents_total: 0,
            subagents_active: 0,
            transcript_found: false,
        };
        if let Some(transcript) = find_transcript(&home, &session_id) {
            read_transcript(&transcript, &mut info);
            count_subagents(&transcript.with_extension(""), &mut info);
        }
        sessions.push(info);
    }
    // 生きているもの → 最近更新されたもの の順
    sessions.sort_by(|a, b| b.alive.cmp(&a.alive).then(b.updated_at.cmp(&a.updated_at)));
    Ok(sessions)
}

fn find_transcript(home: &Path, session_id: &str) -> Option<PathBuf> {
    if session_id.is_empty() {
        return None;
    }
    std::fs::read_dir(home.join("projects"))
        .ok()?
        .flatten()
        .map(|project| project.path().join(format!("{session_id}.jsonl")))
        .find(|path| path.is_file())
}

/// 会話の記録の末尾を読み、タイトル・最後の指示・最後の返答・直近のツール呼び出しを拾う
fn read_transcript(path: &Path, info: &mut SessionInfo) {
    let Ok(mut file) = std::fs::File::open(path) else {
        return;
    };
    info.transcript_found = true;
    let len = file.metadata().map(|m| m.len()).unwrap_or_default();
    let start = len.saturating_sub(TAIL_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return;
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return;
    }
    let text = String::from_utf8_lossy(&bytes);
    // 途中から読んだ場合、最初の行は欠けているので捨てる
    let lines = text.lines().skip(usize::from(start > 0));

    // tool_use_id → 直近ツール一覧での位置 (結果がエラーだったかを後から付ける)
    let mut pending: BTreeMap<String, usize> = BTreeMap::new();
    let mut tools: Vec<ToolUse> = Vec::new();
    for line in lines {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let timestamp = record["timestamp"].as_str().map(str::to_string);
        match record["type"].as_str() {
            Some("ai-title") => info.title = record["aiTitle"].as_str().map(str::to_string),
            Some("last-prompt") => info.last_prompt = record["lastPrompt"].as_str().map(|p| clip(p, 300)),
            Some("assistant") => {
                if timestamp.is_some() {
                    info.last_activity = timestamp.clone();
                }
                for content in record["message"]["content"].as_array().into_iter().flatten() {
                    match content["type"].as_str() {
                        Some("text") => {
                            if let Some(text) = content["text"].as_str().filter(|t| !t.trim().is_empty()) {
                                info.last_assistant = Some(clip(text, 300));
                            }
                        }
                        Some("tool_use") => {
                            info.tool_count += 1;
                            if let Some(id) = content["id"].as_str() {
                                pending.insert(id.to_string(), tools.len());
                            }
                            tools.push(ToolUse {
                                name: content["name"].as_str().unwrap_or("?").to_string(),
                                detail: tool_detail(&content["input"]),
                                at: timestamp.clone().unwrap_or_default(),
                                is_error: false,
                            });
                        }
                        _ => {}
                    }
                }
            }
            Some("user") => {
                if timestamp.is_some() {
                    info.last_activity = timestamp.clone();
                }
                for content in record["message"]["content"].as_array().into_iter().flatten() {
                    if content["type"] == "tool_result" && content["is_error"] == true {
                        info.tool_errors += 1;
                        if let Some(&index) = content["tool_use_id"].as_str().and_then(|id| pending.get(id)) {
                            tools[index].is_error = true;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let skip = tools.len().saturating_sub(RECENT_TOOLS);
    info.recent_tools = tools.into_iter().skip(skip).collect();
}

/// ツール入力から、人が読んで分かる短い説明を取り出す
fn tool_detail(input: &Value) -> String {
    for key in [
        "description",
        "command",
        "file_path",
        "pattern",
        "url",
        "query",
        "prompt",
        "skill",
    ] {
        if let Some(value) = input[key].as_str() {
            return clip(value, 80);
        }
    }
    String::new()
}

/// `<sessionId>/subagents/agent-*.jsonl` を数え、最近更新されたものを稼働中とみなす
fn count_subagents(session_dir: &Path, info: &mut SessionInfo) {
    let Ok(entries) = std::fs::read_dir(session_dir.join("subagents")) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        if entry.path().extension().is_none_or(|ext| ext != "jsonl") {
            continue;
        }
        info.subagents_total += 1;
        let recent = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age < SUBAGENT_ACTIVE_WINDOW);
        if recent {
            info.subagents_active += 1;
        }
    }
}

/// LLM に渡す材料。セッション数で文字数の予算を割り振る
fn digest(sessions: &[&SessionInfo], budget: usize) -> String {
    let per_session = budget / sessions.len().max(1);
    sessions
        .iter()
        .map(|s| {
            let tools = s
                .recent_tools
                .iter()
                .rev()
                .take(5)
                .rev()
                .map(|t| {
                    format!(
                        "{}{}({})",
                        if t.is_error { "✗" } else { "" },
                        t.name,
                        clip(&t.detail, 40)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            let body = format!(
                "## {} [{}] {}\n作業フォルダ: {}\n題: {}\n最後の指示: {}\n最後の返答: {}\n直近のツール: {}\n\
                 ツール呼び出し {} 回 (エラー {} 回)、サブエージェント {} (稼働中 {})、最終活動: {}",
                s.name,
                s.status,
                if s.alive { "実行中" } else { "終了" },
                s.cwd,
                s.title.as_deref().unwrap_or("-"),
                s.last_prompt
                    .as_deref()
                    .map(|p| clip(p, 160))
                    .unwrap_or_else(|| "-".into()),
                s.last_assistant
                    .as_deref()
                    .map(|p| clip(p, 160))
                    .unwrap_or_else(|| "-".into()),
                tools,
                s.tool_count,
                s.tool_errors,
                s.subagents_total,
                s.subagents_active,
                s.last_activity.as_deref().unwrap_or("-"),
            );
            clip_lines(&body, per_session)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// 改行を保ったまま `max` 文字に収める
fn clip_lines(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        format!("{}…", text.chars().take(max).collect::<String>())
    }
}
