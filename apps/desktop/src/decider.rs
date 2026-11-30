//! 決定モデル (d1-2B) への問い合わせ。選択肢が決まっている判断を、LLM より速く・軽く済ませる (検証 6)。
//!
//! d1-2B (LFM3) は Candle に実装が無いので、llama.cpp の `llama-server` をサイドカーとして起動し、
//! `POST /v1/systemone` (状態 + 選択肢付きの質問 → 各選択肢の確率) で聞く。
//! 起動は 1〜2 秒なので常駐させず、使うときだけ起動して終わったら止める (メモリ約 1.9GB を握り続けない・孤児を残さない)。

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde_json::{Value, json};

const LLAMA_TAG: &str = "b12774";
const MODEL_FILE: &str = "d1-2B-Q4_K_M.gguf";

/// 置き場所を次の順で探す。
///
/// 1. 環境変数 (`LLAMA_SERVER` / `DECIDER_MODEL`)
/// 2. exe と同じフォルダの `llama.cpp/` / `models/d1-2b/` (配布時の想定)
/// 3. リポジトリの `.host-models/` (`dist/windows/` から実行する開発時。`mise run decider:download` で取得)
fn resolve(var: &str, bundled: &str, dev: &str) -> anyhow::Result<PathBuf> {
    if let Some(path) = std::env::var_os(var) {
        return Ok(path.into());
    }
    let exe = std::env::current_exe().context("実行ファイルの場所が分かりません")?;
    let exe_dir = exe.parent().context("実行ファイルの親フォルダがありません")?;
    let candidates = [exe_dir.join(bundled), exe_dir.join("../../.host-models").join(dev)];
    candidates.iter().find(|p| p.is_file()).cloned().with_context(|| {
        format!(
            "{} が見つかりません (mise run decider:download で取得するか、{var} で指定してください)",
            candidates[0].display()
        )
    })
}

pub struct Decider {
    child: tokio::process::Child,
    client: reqwest::Client,
    port: u16,
}

impl Decider {
    pub async fn start() -> anyhow::Result<Self> {
        let exe = resolve(
            "LLAMA_SERVER",
            "llama.cpp/llama-server.exe",
            &format!("llama.cpp/{LLAMA_TAG}/llama-server.exe"),
        )?;
        let model = resolve(
            "DECIDER_MODEL",
            &format!("models/d1-2b/{MODEL_FILE}"),
            &format!("d1-2b/{MODEL_FILE}"),
        )?;
        let port = free_port()?;
        let started = Instant::now();
        let child = spawn(&exe, &model, port)?;
        let decider = Self {
            child,
            client: reqwest::Client::new(),
            port,
        };
        decider.wait_ready(started).await
    }

    async fn wait_ready(mut self, started: Instant) -> anyhow::Result<Self> {
        loop {
            if let Some(status) = self.child.try_wait()? {
                bail!("llama-server が終了しました ({status})");
            }
            let ok = self
                .client
                .get(format!("http://127.0.0.1:{}/health", self.port))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success());
            if ok {
                return Ok(self);
            }
            if started.elapsed() > Duration::from_secs(60) {
                bail!("llama-server が 60 秒以内に起動しませんでした");
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    /// `questions` は `{名前: {"type": "choice" | "noul" | "score", "instructions": .., "criteria": ..}}`。
    /// 戻り値は `answers` (名前 → 答え)
    pub async fn ask(&self, state: &str, questions: Value) -> anyhow::Result<Value> {
        let response = self
            .client
            .post(format!("http://127.0.0.1:{}/v1/systemone", self.port))
            .json(&json!({ "state": state, "questions": questions }))
            .send()
            .await?;
        let status = response.status();
        let mut body: Value = response.json().await?;
        if !status.is_success() {
            bail!(
                "決定モデルがエラーを返しました ({status}): {}",
                body["error"]["message"]
            );
        }
        Ok(body["answers"].take())
    }

    pub async fn stop(mut self) {
        let _ = self.child.kill().await;
    }
}

fn free_port() -> anyhow::Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

fn spawn(exe: &Path, model: &Path, port: u16) -> anyhow::Result<tokio::process::Child> {
    let mut command = tokio::process::Command::new(exe);
    command
        .arg("-m")
        .arg(model)
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        // d1 は「状態 + 質問 1 つ」を 1 バッチで読む。候補 1 件ずつ聞くので 1024 で足りる (検証 6 で 512 でも動いた)。
        // コンテキストの既定はモデルの 128K で KV キャッシュが膨らむため絞る
        .args(["-c", "4096", "-b", "1024", "-ub", "1024", "-np", "1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // コンソールウィンドウを出さない
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command
        .spawn()
        .with_context(|| format!("{} を起動できません", exe.display()))
}
