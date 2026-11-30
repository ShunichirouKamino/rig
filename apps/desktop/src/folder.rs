//! デモ ②: フォルダ構成を走査して不要そうなファイルの候補を挙げ、ローカル LLM に仕分けさせる。
//!
//! 削除はしない。候補の場所をエクスプローラーで開くところまで。
//! ファイル名やフォルダ構成は私的な情報なので、外部に送らずローカル推論で判断する価値がある。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Serialize;
use serde_json::json;
use tauri::State;
use tauri::ipc::Channel;
use walkdir::WalkDir;

use crate::decider::Decider;
use crate::llm::{INPUT_BUDGET_CHARS, stream_oneshot};
use crate::{AppState, ChatEvent};

/// 走査を打ち切るエントリ数 (巨大なドライブを選んでも固まらないように)
const MAX_ENTRIES: usize = 300_000;
const MAX_CANDIDATES: usize = 300;
/// LLM に渡す候補の数
const LLM_CANDIDATES: usize = 30;
const MB: u64 = 1024 * 1024;

/// (小文字のファイル名, サイズ) → 見つかった (パス, 経過日数)
type NameSizeIndex = HashMap<(String, u64), Vec<(PathBuf, Option<u64>)>>;

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    /// 依存・ビルド成果物 (再生成できる)
    Regenerable,
    /// 一時ファイル・残骸
    Temporary,
    /// インストーラ・アーカイブ
    Archive,
    /// 重複の可能性
    Duplicate,
    /// 大きい / 長く触っていない
    LargeOld,
    /// 空フォルダ
    EmptyDir,
}

impl Category {
    fn label(self) -> &'static str {
        match self {
            Self::Regenerable => "依存・ビルド成果物",
            Self::Temporary => "一時ファイル",
            Self::Archive => "インストーラ・アーカイブ",
            Self::Duplicate => "重複の可能性",
            Self::LargeOld => "大きい・古い",
            Self::EmptyDir => "空フォルダ",
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    id: usize,
    path: String,
    relative: String,
    is_dir: bool,
    category: Category,
    category_label: &'static str,
    size: u64,
    age_days: Option<u64>,
    reason: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    root: String,
    total_files: usize,
    total_bytes: u64,
    truncated: bool,
    elapsed_secs: f64,
    top_dirs: Vec<(String, u64)>,
    candidates: Vec<Candidate>,
}

/// よく使うフォルダ (ダウンロード / デスクトップ / ドキュメント) の場所
#[tauri::command]
pub fn known_folders() -> Vec<(String, String)> {
    let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) else {
        return Vec::new();
    };
    let home = PathBuf::from(home);
    [
        ("ダウンロード", "Downloads"),
        ("デスクトップ", "Desktop"),
        ("ドキュメント", "Documents"),
    ]
    .into_iter()
    .map(|(label, dir)| (label.to_string(), home.join(dir)))
    .filter(|(_, path)| path.is_dir())
    .map(|(label, path)| (label, path.to_string_lossy().into_owned()))
    .collect()
}

#[tauri::command]
pub async fn scan_folder(path: String, state: State<'_, AppState>) -> Result<ScanReport, String> {
    let root = PathBuf::from(&path);
    if !root.is_dir() {
        return Err(format!("フォルダではありません: {path}"));
    }
    let report = tokio::task::spawn_blocking(move || scan(&root))
        .await
        .map_err(|e| e.to_string())?;
    *state.last_scan.lock().await = Some(report.clone());
    Ok(report)
}

/// 直近の走査結果を LLM に仕分けさせる
#[tauri::command]
pub async fn analyze_folder(on_event: Channel<ChatEvent>, state: State<'_, AppState>) -> Result<(), String> {
    let model = state.current_model().await?;
    let report = state
        .last_scan
        .lock()
        .await
        .clone()
        .ok_or("先にフォルダを走査してください")?;
    if report.candidates.is_empty() {
        return Err("候補がありません".into());
    }
    let preamble = "あなたは慎重なファイル整理アシスタントです。ユーザーの PC のフォルダ走査結果を読み、\
         不要そうなファイルを日本語で判定します。削除は人が手で行います。";
    // 4B モデルは自由記述だと見出しを落としたり機械的な理由を写したりするので、1 行 1 判定の固定形式で答えさせ、
    // 仕分け (グループ化・各行へのバッジ表示) は画面側で行う
    let prompt = format!(
        "# 走査結果\n{}\n\n# 依頼\n\
         各候補を 1 行ずつ、次の形式だけで判定してください。見出しや前置きは書かないでください。\n\
         [番号] 判定 理由\n\
         判定は「消す」「確認」「残す」のどれか 1 語。理由は上の判定理由を写さず、あなたの判断を 30 字以内で書きます。\n\
         判断の目安:\n\
         - 依存・ビルド成果物は再生成できるので、しばらく触っていなければ「消す」\n\
         - 展開済みのアーカイブ、インストール済みらしきインストーラ、途中で止まったダウンロード、ロックファイルの残骸は「消す」\n\
         - 重複は「確認」(どちらが原本か人が見る)\n\
         - 写真・書類・録画など個人が作ったらしきものは「確認」か「残す」\n\
         最後に 1 行だけ「優先: [番号] [番号] [番号]」と、空き容量を増やすために先に片付けるべき順に書いてください。",
        llm_digest(&report, INPUT_BUDGET_CHARS),
    );
    stream_oneshot(model, preamble, prompt, &on_event).await
}

/// 決定モデルの答えのうち、最も高い確率がこれ未満なら「迷っている」とみなして「確認」に回す。
/// 確率は較正済みという触れ込みだが、閾値は自分のデータで決めるよう model card にある (検証 6 のデモフォルダで決めた値)
const DECIDER_MIN_CONFIDENCE: f64 = 0.5;

/// 直近の走査結果を決定モデル (d1-2B) に仕分けさせる。Qwen3-4B の読み込みは要らない。
///
/// 候補ごとに「概要 + その候補 1 行」を状態にして `choice` で聞き、答えを `analyze_folder` と同じ
/// 「[番号] 判定 理由」の行にして流す (画面の仕分け表示をそのまま使う)
#[tauri::command]
pub async fn decide_folder(on_event: Channel<ChatEvent>, state: State<'_, AppState>) -> Result<(), String> {
    let report = state
        .last_scan
        .lock()
        .await
        .clone()
        .ok_or("先にフォルダを走査してください")?;
    if report.candidates.is_empty() {
        return Err("候補がありません".into());
    }
    let started = std::time::Instant::now();
    let decider = Decider::start()
        .await
        .map_err(|e| format!("決定モデルを起動できません: {e:#}"))?;
    let result = decide_all(&decider, &report, &on_event).await;
    decider.stop().await;
    result?;
    on_event
        .send(ChatEvent::Done {
            elapsed_secs: started.elapsed().as_secs_f64(),
        })
        .map_err(|e| e.to_string())
}

async fn decide_all(decider: &Decider, report: &ScanReport, on_event: &Channel<ChatEvent>) -> Result<(), String> {
    let overview = format!(
        "ユーザーの PC のフォルダ走査結果。削除は人が手で行う。\n対象: {}\nファイル {} 個 / 合計 {}\n\
         候補 (番号 | 種類 | 場所 | サイズ | 最終更新 | 機械的な判定理由):\n",
        report.root,
        report.total_files,
        human(report.total_bytes),
    );
    let criteria = json!({
        "delete": "消してよい。再生成できる依存・ビルド成果物、展開済みのアーカイブ、インストール済みのインストーラ、\
                   途中で止まったダウンロード、ロックファイルなどの残骸",
        "check": "人が確認してから決める。重複 (どちらが原本か分からない)、個人が作ったかもしれないデータ",
        "keep": "残す。写真・書類・録画など、個人が作った大事なデータ",
    });
    let mut deletes = Vec::new();
    for c in report.candidates.iter().take(LLM_CANDIDATES) {
        let question = json!({ "verdict": {
            "type": "choice",
            "instructions": format!("候補 [{}] 「{}」をどうすべきか", c.id, c.relative),
            "criteria": criteria,
        }});
        let answers = decider
            .ask(&format!("{overview}{}", candidate_line(c)), question)
            .await
            .map_err(|e| format!("{e:#}"))?;
        let p = |key: &str| answers["verdict"]["probabilities"][key].as_f64().unwrap_or_default();
        let (delete, check, keep) = (p("delete"), p("check"), p("keep"));
        let top = delete.max(check).max(keep);
        let (verdict, note) = if top < DECIDER_MIN_CONFIDENCE {
            ("確認", " (迷いが大きいので確認に回した)")
        } else if top == delete {
            ("消す", "")
        } else if top == check {
            ("確認", "")
        } else {
            ("残す", "")
        };
        if verdict == "消す" {
            deletes.push((c.size, c.id));
        }
        send(
            on_event,
            format!(
                "[{}] {verdict} 確率 消す {delete:.2} / 確認 {check:.2} / 残す {keep:.2}{note}\n",
                c.id
            ),
        )?;
    }
    deletes.sort_by_key(|&(size, _)| std::cmp::Reverse(size));
    let priority: Vec<String> = deletes.iter().take(3).map(|(_, id)| format!("[{id}]")).collect();
    if !priority.is_empty() {
        send(on_event, format!("優先: {}\n", priority.join(" ")))?;
    }
    Ok(())
}

fn send(on_event: &Channel<ChatEvent>, text: String) -> Result<(), String> {
    on_event.send(ChatEvent::Text { text }).map_err(|e| e.to_string())
}

/// 候補の場所をエクスプローラーで開く (Windows はその項目を選択した状態で開く)。直近の走査結果の候補だけを受け付ける
#[tauri::command]
pub async fn open_in_explorer(path: String, state: State<'_, AppState>) -> Result<(), String> {
    let known = state
        .last_scan
        .lock()
        .await
        .as_ref()
        .is_some_and(|report| report.root == path || report.candidates.iter().any(|c| c.path == path));
    if !known {
        return Err("走査結果に無い場所は開けません".into());
    }
    #[cfg(windows)]
    let result = std::process::Command::new("explorer")
        .arg(format!("/select,{path}"))
        .spawn();
    #[cfg(not(windows))]
    let result = std::process::Command::new("xdg-open")
        .arg(Path::new(&path).parent().unwrap_or(Path::new(&path)))
        .spawn();
    result.map(|_| ()).map_err(|e| format!("開けませんでした: {e}"))
}

fn scan(root: &Path) -> ScanReport {
    let started = std::time::Instant::now();
    let now = SystemTime::now();
    let mut total_files = 0usize;
    let mut total_bytes = 0u64;
    let mut entries = 0usize;
    let mut truncated = false;
    let mut top_dirs: HashMap<String, u64> = HashMap::new();
    let mut candidates: Vec<Candidate> = Vec::new();
    // (小文字のファイル名, サイズ) → 見つかったパス。重複の検出に使う
    let mut by_name_size: NameSizeIndex = HashMap::new();
    // 子を 1 つも持たなかったディレクトリ
    let mut dir_children: HashMap<PathBuf, usize> = HashMap::new();

    let mut walker = WalkDir::new(root).follow_links(false).into_iter();
    while let Some(entry) = walker.next() {
        let Ok(entry) = entry else { continue };
        entries += 1;
        if entries > MAX_ENTRIES {
            truncated = true;
            break;
        }
        let path = entry.path();
        if path == root {
            continue;
        }
        if let Some(parent) = path.parent() {
            *dir_children.entry(parent.to_path_buf()).or_default() += 1;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let top = path
            .strip_prefix(root)
            .ok()
            .and_then(|rel| rel.components().next())
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .unwrap_or_default();

        if entry.file_type().is_dir() {
            if name == ".git" {
                walker.skip_current_dir();
                continue;
            }
            if let Some(reason) = regenerable_dir(path, &name) {
                // 中身は 1 件ずつ見ず、まとめてサイズだけ測る
                let (files, bytes) = dir_size(path);
                walker.skip_current_dir();
                total_files += files;
                total_bytes += bytes;
                *top_dirs.entry(top).or_default() += bytes;
                candidates.push(candidate(
                    root,
                    path,
                    true,
                    Category::Regenerable,
                    bytes,
                    age_days(&entry, now),
                    reason,
                ));
                continue;
            }
            // 中まで見るディレクトリだけ「空かどうか」の判定対象にする (スキップしたものは空扱いしない)
            dir_children.entry(path.to_path_buf()).or_default();
            continue;
        }

        let size = entry.metadata().map(|m| m.len()).unwrap_or_default();
        let age = age_days(&entry, now);
        total_files += 1;
        total_bytes += size;
        *top_dirs.entry(top).or_default() += size;

        let lower = name.to_lowercase();
        let ext = Path::new(&lower)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_string();
        if let Some(reason) = temporary_file(&lower, &ext) {
            candidates.push(candidate(root, path, false, Category::Temporary, size, age, reason));
        } else if let Some(reason) = archive_file(path, &ext) {
            candidates.push(candidate(root, path, false, Category::Archive, size, age, reason));
        } else if size >= 200 * MB || (size >= 50 * MB && age.is_some_and(|d| d >= 365)) {
            let reason = match age {
                Some(days) if days >= 365 => format!("{} MB、{} 日間更新なし", size / MB, days),
                _ => format!("{} MB の大きなファイル", size / MB),
            };
            candidates.push(candidate(root, path, false, Category::LargeOld, size, age, reason));
        }
        if size >= MB {
            by_name_size
                .entry((lower, size))
                .or_default()
                .push((path.to_path_buf(), age));
        }
    }

    // 同じ名前・同じサイズのファイルが複数あれば、最も新しいもの以外を重複候補にする
    for ((_, size), mut paths) in by_name_size.into_iter().filter(|(_, paths)| paths.len() > 1) {
        paths.sort_by_key(|(_, age)| age.unwrap_or(u64::MAX));
        let keep = paths[0].0.clone();
        for (path, age) in paths.into_iter().skip(1) {
            let keep_rel = keep.strip_prefix(root).unwrap_or(&keep).display().to_string();
            let reason = format!("同名・同サイズのファイルが {keep_rel} にもある");
            candidates.push(candidate(root, &path, false, Category::Duplicate, size, age, reason));
        }
    }
    for (dir, children) in dir_children {
        if children == 0 && dir != root {
            candidates.push(candidate(
                root,
                &dir,
                true,
                Category::EmptyDir,
                0,
                None,
                "中身が空".into(),
            ));
        }
    }

    candidates.sort_by(|a, b| b.size.cmp(&a.size).then(a.relative.cmp(&b.relative)));
    candidates.truncate(MAX_CANDIDATES);
    for (i, candidate) in candidates.iter_mut().enumerate() {
        candidate.id = i + 1;
    }
    let mut top_dirs: Vec<(String, u64)> = top_dirs.into_iter().collect();
    top_dirs.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    top_dirs.truncate(12);

    ScanReport {
        root: root.to_string_lossy().into_owned(),
        total_files,
        total_bytes,
        truncated,
        elapsed_secs: started.elapsed().as_secs_f64(),
        top_dirs,
        candidates,
    }
}

fn candidate(
    root: &Path,
    path: &Path,
    is_dir: bool,
    category: Category,
    size: u64,
    age_days: Option<u64>,
    reason: String,
) -> Candidate {
    Candidate {
        id: 0,
        path: path.to_string_lossy().into_owned(),
        relative: path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned(),
        is_dir,
        category,
        category_label: category.label(),
        size,
        age_days,
        reason,
    }
}

fn age_days(entry: &walkdir::DirEntry, now: SystemTime) -> Option<u64> {
    let modified = entry.metadata().ok()?.modified().ok()?;
    Some(now.duration_since(modified).ok()?.as_secs() / 86_400)
}

/// 再生成できる依存・ビルド成果物のフォルダか。隣のファイルで判断できるものは確かめる
fn regenerable_dir(path: &Path, name: &str) -> Option<String> {
    let parent = path.parent()?;
    let sibling = |file: &str| parent.join(file).exists();
    match name {
        "node_modules" => Some("npm / pnpm の依存。package.json から再インストールできる".into()),
        "target" if sibling("Cargo.toml") => Some("Rust のビルド成果物。cargo build で再生成できる".into()),
        "target" if sibling("pom.xml") => Some("Maven のビルド成果物".into()),
        ".venv" | "venv" if path.join("pyvenv.cfg").exists() => {
            Some("Python の仮想環境。requirements から再作成できる".into())
        }
        "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" => Some("Python のキャッシュ".into()),
        ".next" | ".nuxt" | ".turbo" | ".parcel-cache" => Some("フロントエンドのビルドキャッシュ".into()),
        "dist" | "build" if sibling("package.json") => Some("フロントエンドのビルド出力".into()),
        "build" if sibling("build.gradle") || sibling("build.gradle.kts") => Some("Gradle のビルド出力".into()),
        ".gradle" => Some("Gradle のキャッシュ".into()),
        _ => None,
    }
}

fn temporary_file(lower: &str, ext: &str) -> Option<String> {
    if lower.starts_with("~$") {
        return Some("Office が編集中に作るロックファイルの残骸".into());
    }
    match (lower, ext) {
        ("thumbs.db", _) | (".ds_store", _) => Some("OS が作るサムネイル / メタデータ".into()),
        (_, "tmp" | "temp") => Some("一時ファイル".into()),
        (_, "crdownload" | "part" | "partial") => Some("途中で止まったダウンロード".into()),
        (_, "bak" | "old" | "orig") => Some("バックアップ / 旧版らしき拡張子".into()),
        (_, "dmp") => Some("クラッシュダンプ".into()),
        _ => None,
    }
}

fn archive_file(path: &Path, ext: &str) -> Option<String> {
    let stem = path.file_stem()?.to_string_lossy().to_string();
    let extracted = path.with_file_name(&stem).is_dir();
    match ext {
        "zip" | "7z" | "rar" | "gz" | "tgz" if extracted => Some(format!("展開済みのフォルダ「{stem}」が隣にある")),
        "zip" | "7z" | "rar" | "gz" | "tgz" => Some("アーカイブ".into()),
        "msi" | "msix" | "iso" | "dmg" => {
            Some("インストーラ / ディスクイメージ。インストール後は不要なことが多い".into())
        }
        "exe"
            if path
                .components()
                .any(|c| c.as_os_str().eq_ignore_ascii_case("Downloads")) =>
        {
            Some("ダウンロードしたインストーラらしき exe".into())
        }
        _ => None,
    }
}

/// フォルダ以下のファイル数と合計サイズ (重すぎるときは途中で打ち切る)
fn dir_size(path: &Path) -> (usize, u64) {
    WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .take(MAX_ENTRIES)
        .fold((0, 0), |(n, bytes), e| {
            (n + 1, bytes + e.metadata().map(|m| m.len()).unwrap_or_default())
        })
}

fn human(bytes: u64) -> String {
    match bytes {
        b if b >= 1024 * MB => format!("{:.1}GB", b as f64 / (1024 * MB) as f64),
        b if b >= MB => format!("{}MB", b / MB),
        b => format!("{}KB", b / 1024),
    }
}

/// 候補 1 件の説明 (番号 | 種類 | 場所 | サイズ | 最終更新 | 機械的な判定理由)
fn candidate_line(c: &Candidate) -> String {
    format!(
        "[{}] {} | {}{} | {} | {} | {}\n",
        c.id,
        c.category_label,
        c.relative,
        if c.is_dir { "\\" } else { "" },
        human(c.size),
        c.age_days.map(|d| format!("{d}日前")).unwrap_or_else(|| "-".into()),
        c.reason,
    )
}

/// LLM に渡す材料: 概要 + 大きい順の候補
fn llm_digest(report: &ScanReport, budget: usize) -> String {
    let mut text = format!(
        "対象: {}\nファイル {} 個 / 合計 {}\n大きいサブフォルダ: {}\n\n候補 (番号 | 種類 | 場所 | サイズ | 最終更新 | 機械的な判定理由):\n",
        report.root,
        report.total_files,
        human(report.total_bytes),
        report
            .top_dirs
            .iter()
            .take(6)
            .map(|(d, b)| format!("{d} {}", human(*b)))
            .collect::<Vec<_>>()
            .join(", "),
    );
    for c in report.candidates.iter().take(LLM_CANDIDATES) {
        let line = candidate_line(c);
        if text.chars().count() + line.chars().count() > budget {
            break;
        }
        text.push_str(&line);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_regenerable_temporary_and_archives() {
        let dir = std::env::temp_dir().join(format!("rig-folder-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app/node_modules/pkg")).unwrap();
        std::fs::write(dir.join("app/package.json"), "{}").unwrap();
        std::fs::write(dir.join("app/node_modules/pkg/index.js"), "x".repeat(10)).unwrap();
        std::fs::write(dir.join("~$report.docx"), "lock").unwrap();
        std::fs::create_dir_all(dir.join("photos")).unwrap();
        std::fs::write(dir.join("photos.zip"), "zip").unwrap();
        std::fs::create_dir_all(dir.join("empty")).unwrap();

        let report = scan(&dir);
        let find = |rel: &str| {
            report
                .candidates
                .iter()
                .find(|c| c.relative.replace('\\', "/") == rel)
                .map(|c| c.category)
        };
        assert!(find("app/node_modules") == Some(Category::Regenerable));
        assert!(find("~$report.docx") == Some(Category::Temporary));
        assert!(find("photos.zip") == Some(Category::Archive));
        assert!(find("empty") == Some(Category::EmptyDir));
        // node_modules の中身は個別に数えない
        assert!(report.candidates.iter().all(|c| !c.relative.contains("index.js")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
