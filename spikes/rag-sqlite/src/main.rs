//! 検証 2: ローカル埋め込み (fastembed / multilingual-e5-small) + SQLite (sqlite-vec) で RAG の検索部分を作る。
//!
//! ```text
//! rag-sqlite index          # リポジトリの文書 (README / AGENTS / docs/*.md) を見出し単位に分割して取り込む
//! rag-sqlite ask "質問"     # 近い断片を上位 3 件表示する
//! ```
//! 環境変数: `DOCS_ROOT` (既定: リポジトリ直下)、`RAG_DB` (既定: rag.db)、`FASTEMBED_CACHE_DIR` (モデルの置き場)

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Context;
use rig::Embed;
use rig::embeddings::EmbeddingsBuilder;
use rig::fastembed::{Fastembed, FastembedModel};
use rig::sqlite::{Column, ColumnValue, SqliteDistanceMetric, SqliteVectorStore, SqliteVectorStoreTable};
use rig::vector_store::request::VectorSearchRequest;
use rig::vector_store::{InsertDocuments, VectorStoreIndex};
use rusqlite::ffi::{sqlite3, sqlite3_api_routines, sqlite3_auto_extension};
use serde::{Deserialize, Serialize};
use sqlite_vec::sqlite3_vec_init;
use tokio_rusqlite::Connection;

/// 1 断片 = Markdown の見出し 1 つぶん (長ければ段落の切れ目でさらに分割)
const MAX_CHUNK_CHARS: usize = 800;
const TOP_N: u64 = 3;
/// multilingual-e5-small の次元数
const NDIMS: usize = 384;

#[derive(Embed, Clone, Debug, Deserialize, Serialize)]
struct Chunk {
    id: String,
    source: String,
    heading: String,
    text: String,
    /// e5 系モデルは文書側に `passage: `、質問側に `query: ` を付ける約束
    #[embed]
    embed_text: String,
}

impl SqliteVectorStoreTable for Chunk {
    fn name() -> &'static str {
        "chunks"
    }

    fn schema() -> Vec<Column> {
        vec![
            Column::new("id", "TEXT PRIMARY KEY"),
            Column::new("source", "TEXT"),
            Column::new("heading", "TEXT"),
            Column::new("text", "TEXT"),
            Column::new("embed_text", "TEXT"),
        ]
    }

    fn id(&self) -> String {
        self.id.clone()
    }

    fn column_values(&self) -> Vec<(&'static str, Box<dyn ColumnValue>)> {
        vec![
            ("id", Box::new(self.id.clone())),
            ("source", Box::new(self.source.clone())),
            ("heading", Box::new(self.heading.clone())),
            ("text", Box::new(self.text.clone())),
            ("embed_text", Box::new(self.embed_text.clone())),
        ]
    }
}

type SqliteExtensionFn =
    unsafe extern "C" fn(*mut sqlite3, *mut *mut std::os::raw::c_char, *const sqlite3_api_routines) -> i32;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let docs_root = std::env::var_os("DOCS_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let db_path = std::env::var("RAG_DB").unwrap_or_else(|_| "rag.db".to_string());

    // sqlite-vec を以降に開く全接続へ登録する (https://alexgarcia.xyz/sqlite-vec/rust.html)
    unsafe {
        sqlite3_auto_extension(Some(std::mem::transmute::<*const (), SqliteExtensionFn>(
            sqlite3_vec_init as *const (),
        )));
    }

    let started = Instant::now();
    // 初回はモデル (ONNX) を Hugging Face から取得する。以降は FASTEMBED_CACHE_DIR から読む
    let fastembed = tokio::task::spawn_blocking(|| Fastembed::load(&FastembedModel::MultilingualE5Small)).await??;
    let model = fastembed.embedding(&FastembedModel::MultilingualE5Small, None)?;
    eprintln!("embedding model loaded in {:.2?}", started.elapsed());

    let open_store = || async {
        let connection = Connection::open(&db_path).await?;
        anyhow::Ok(
            SqliteVectorStore::<Chunk>::with_distance_metric(connection, NDIMS, SqliteDistanceMetric::Cosine).await?,
        )
    };

    match args.first().map(String::as_str) {
        Some("index") => {
            let chunks = collect_chunks(&docs_root)?;
            eprintln!("{} chunks from {}", chunks.len(), docs_root.display());
            let _ = std::fs::remove_file(&db_path);
            let started = Instant::now();
            let embeddings = EmbeddingsBuilder::new(model.clone()).documents(chunks)?.build().await?;
            eprintln!("embedded in {:.2?}", started.elapsed());
            open_store().await?.insert_documents(embeddings).await?;
            eprintln!("saved to {db_path}");
        }
        Some("ask") if args.len() > 1 => {
            let question = args[1..].join(" ");
            let index = open_store().await?.index(model);
            let started = Instant::now();
            let request = VectorSearchRequest::builder()
                .query(format!("query: {question}"))
                .samples(TOP_N)
                .build();
            let results = index.top_n::<Chunk>(request).await?;
            eprintln!("searched in {:.2?}", started.elapsed());
            for result in results {
                let chunk = result.document;
                println!("--- {:.3}  {} / {}", result.score, chunk.source, chunk.heading);
                println!("{}", chunk.text.chars().take(300).collect::<String>());
            }
        }
        _ => anyhow::bail!("usage: rag-sqlite index | rag-sqlite ask <question>"),
    }
    Ok(())
}

/// README.md / AGENTS.md / docs/*.md を見出し単位に分割する
fn collect_chunks(root: &Path) -> anyhow::Result<Vec<Chunk>> {
    let mut files = vec![root.join("README.md"), root.join("AGENTS.md")];
    if let Ok(entries) = std::fs::read_dir(root.join("docs")) {
        files.extend(
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "md")),
        );
    }
    let mut chunks = Vec::new();
    for path in files {
        let source = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let content = std::fs::read_to_string(&path).with_context(|| format!("{} が読めません", path.display()))?;
        for (heading, body) in split_markdown(&content) {
            for piece in split_long(&body, MAX_CHUNK_CHARS) {
                chunks.push(Chunk {
                    id: format!("{source}#{}", chunks.len()),
                    source: source.clone(),
                    heading: heading.clone(),
                    embed_text: format!("passage: {heading}\n{piece}"),
                    text: piece,
                });
            }
        }
    }
    Ok(chunks)
}

/// `#` 見出しごとに (見出し, 本文) へ分ける。コードブロック内の `#` は見出しとみなさない
fn split_markdown(content: &str) -> Vec<(String, String)> {
    let mut sections = Vec::new();
    let mut heading = String::from("(冒頭)");
    let mut body = String::new();
    let mut in_code = false;
    for line in content.lines() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
        }
        if !in_code && line.starts_with('#') {
            if !body.trim().is_empty() {
                sections.push((heading.clone(), body.trim().to_string()));
            }
            heading = line.trim_start_matches('#').trim().to_string();
            body.clear();
        } else {
            body.push_str(line);
            body.push('\n');
        }
    }
    if !body.trim().is_empty() {
        sections.push((heading, body.trim().to_string()));
    }
    sections
}

/// 段落 (空行) の切れ目で `max` 文字以内にまとめる
fn split_long(text: &str, max: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    for paragraph in text.split("\n\n") {
        if !current.is_empty() && current.chars().count() + paragraph.chars().count() > max {
            pieces.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push_str("\n\n");
        }
        current.push_str(paragraph);
    }
    if !current.trim().is_empty() {
        pieces.push(current);
    }
    pieces
}
