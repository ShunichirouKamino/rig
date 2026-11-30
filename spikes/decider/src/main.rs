//! 検証 6: 決定モデル d1-2B にフォルダ整理の候補を「消す / 確認 / 残す」で仕分けさせる。
//!
//! d1-2B (LFM3) は Candle に実装が無いので、llama.cpp の `llama-server` をサイドカーとして起動し、
//! `POST /v1/systemone` (状態 + 選択肢付きの質問 → 各選択肢の確率) で問い合わせる。
//!
//! 使い方: `decider <走査結果.json> [batch|each|both]`
//! 走査結果はデスクトップアプリの `scan_folder` が返す JSON。
//! - batch: 1 回の呼び出しで、フォルダ全体を状態にして候補ごとの質問を並べる
//! - each : 候補ごとに 1 回ずつ呼ぶ (状態は概要 + その候補 1 行)

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};

const PORT: u16 = 18931;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScanReport {
    root: String,
    total_files: usize,
    total_bytes: u64,
    candidates: Vec<Candidate>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    id: usize,
    relative: String,
    is_dir: bool,
    category_label: String,
    size: u64,
    age_days: Option<u64>,
    reason: String,
}

impl Candidate {
    fn line(&self) -> String {
        format!(
            "[{}] {} | {}{} | {} | {} | {}",
            self.id,
            self.category_label,
            self.relative,
            if self.is_dir { "\\" } else { "" },
            human(self.size),
            self.age_days.map(|d| format!("{d}日前")).unwrap_or_else(|| "-".into()),
            self.reason,
        )
    }
}

fn human(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    match bytes {
        b if b >= 1024 * MB => format!("{:.1}GB", b as f64 / (1024 * MB) as f64),
        b if b >= MB => format!("{}MB", b / MB),
        b => format!("{}KB", b / 1024),
    }
}

/// 選択肢と、その意味 (モデルはこの説明を読んで確率を付ける)
fn criteria() -> Value {
    json!({
        "delete": "消してよい。再生成できる依存・ビルド成果物、展開済みのアーカイブ、インストール済みのインストーラ、途中で止まったダウンロード、ロックファイルなどの残骸",
        "check": "人が確認してから決める。重複 (どちらが原本か分からない)、個人が作ったかもしれないデータ",
        "keep": "残す。写真・書類・録画など、個人が作った大事なデータ",
    })
}

fn overview(report: &ScanReport) -> String {
    format!(
        "ユーザーの PC のフォルダ走査結果。削除は人が手で行う。\n対象: {}\nファイル {} 個 / 合計 {}\n候補 (番号 | 種類 | 場所 | サイズ | 最終更新 | 機械的な判定理由):\n",
        report.root,
        report.total_files,
        human(report.total_bytes)
    )
}

fn question(c: &Candidate) -> Value {
    json!({
        "type": "choice",
        "instructions": format!("候補 [{}] 「{}」をどうすべきか", c.id, c.relative),
        "criteria": criteria(),
    })
}

fn find_upward(relative: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(relative))
        .find(|p| p.exists())
}

fn resolve(var: &str, relative: &str) -> Result<PathBuf> {
    if let Some(path) = std::env::var_os(var) {
        return Ok(path.into());
    }
    find_upward(relative).with_context(|| format!("{relative} が見つかりません ({var} で指定できます)"))
}

struct Server {
    child: tokio::process::Child,
    client: reqwest::Client,
}

impl Server {
    async fn start(exe: &Path, model: &Path) -> Result<Self> {
        // -b / -ub: d1 は 1 つの質問を 1 バッチで読むので、状態 + 質問が収まる大きさにする (model card の指定)
        // -c: 既定はモデルの 128K で KV キャッシュが膨らむため、今回の用途に足りる 8K に絞る
        // DECIDER_BATCH でバッチの大きさを変えて、メモリとの兼ね合いを測る
        let batch = std::env::var("DECIDER_BATCH").unwrap_or_else(|_| "8192".into());
        let child = tokio::process::Command::new(exe)
            .args(["-m"])
            .arg(model)
            .args(["--host", "127.0.0.1", "--port", &PORT.to_string()])
            .args(["-c", "8192", "-b", &batch, "-ub", &batch, "-np", "1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("{} を起動できません", exe.display()))?;
        let server = Self {
            child,
            client: reqwest::Client::new(),
        };
        let started = Instant::now();
        loop {
            let ok = server
                .client
                .get(format!("http://127.0.0.1:{PORT}/health"))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success());
            if ok {
                break;
            }
            if started.elapsed() > Duration::from_secs(120) {
                bail!("llama-server が 120 秒以内に起動しませんでした");
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        Ok(server)
    }

    async fn ask(&self, state: String, questions: Value) -> Result<Value> {
        let response = self
            .client
            .post(format!("http://127.0.0.1:{PORT}/v1/systemone"))
            .json(&json!({ "state": state, "questions": questions }))
            .send()
            .await?;
        let status = response.status();
        let body: Value = response.json().await?;
        if !status.is_success() {
            bail!("{status}: {body}");
        }
        Ok(body)
    }

    fn memory_mb(&self) -> Option<u64> {
        let pid = sysinfo::Pid::from_u32(self.child.id()?);
        let mut system = sysinfo::System::new().ok()?;
        system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        system.process(pid).map(|p| p.memory() / 1024 / 1024)
    }
}

fn print_answer(c: &Candidate, answer: &Value) {
    let choice = answer["choice"].as_str().unwrap_or("?");
    let probs = answer["probabilities"]
        .as_object()
        .map(|m| {
            ["delete", "check", "keep"]
                .iter()
                .map(|k| format!("{k} {:.2}", m.get(*k).and_then(Value::as_f64).unwrap_or(f64::NAN)))
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();
    println!("[{:>2}] {:<6} ({probs})  {}", c.id, choice, c.relative);
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let scan_path = args
        .next()
        .context("使い方: decider <走査結果.json> [batch|each|both]")?;
    let mode = args.next().unwrap_or_else(|| "both".into());
    let report: ScanReport = serde_json::from_str(&std::fs::read_to_string(&scan_path)?)?;

    let exe = resolve("LLAMA_SERVER", ".host-models/llama.cpp/b12774/llama-server.exe")?;
    let model = resolve("DECIDER_MODEL", ".host-models/d1-2b/d1-2B-Q4_K_M.gguf")?;
    println!("モデル: {}", model.display());

    let started = Instant::now();
    let server = Server::start(&exe, &model).await?;
    println!(
        "起動: {:.1} 秒 / メモリ {} MB",
        started.elapsed().as_secs_f64(),
        server.memory_mb().unwrap_or_default()
    );

    if mode == "batch" || mode == "both" {
        let mut state = overview(&report);
        for c in &report.candidates {
            state.push_str(&c.line());
            state.push('\n');
        }
        let questions: serde_json::Map<String, Value> = report
            .candidates
            .iter()
            .map(|c| (format!("c{}", c.id), question(c)))
            .collect();
        let started = Instant::now();
        let body = server.ask(state, Value::Object(questions)).await?;
        let elapsed = started.elapsed().as_secs_f64();
        println!(
            "\n## batch: 1 回の呼び出しで {} 問 ({elapsed:.2} 秒)",
            report.candidates.len()
        );
        for c in &report.candidates {
            print_answer(c, &body["answers"][format!("c{}", c.id)]);
        }
        println!("usage: {}", body["usage"]);
    }

    if mode == "each" || mode == "both" {
        println!("\n## each: 候補ごとに 1 回ずつ呼ぶ");
        let started = Instant::now();
        for c in &report.candidates {
            let state = format!("{}{}\n", overview(&report), c.line());
            let one = Instant::now();
            let body = server.ask(state, json!({ "verdict": question(c) })).await?;
            print_answer(c, &body["answers"]["verdict"]);
            println!("      {:.2} 秒", one.elapsed().as_secs_f64());
        }
        println!("合計 {:.2} 秒", started.elapsed().as_secs_f64());
    }

    println!("\nサーバーのメモリ: {} MB", server.memory_mb().unwrap_or_default());
    // 最初の応答をそのまま見たいとき用
    if std::env::var_os("DECIDER_RAW").is_some() {
        let c = &report.candidates[0];
        let body = server
            .ask(
                format!("{}{}\n", overview(&report), c.line()),
                json!({ "verdict": question(c) }),
            )
            .await?;
        println!("{}", serde_json::to_string_pretty(&body)?);
    }
    Ok(())
}
