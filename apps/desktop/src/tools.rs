//! エージェントに渡すツール。モデルが自分で計算・推測せず、ホスト側 (Rust) の処理に任せる例。

use rig::tool::ToolExecutionError;

/// Add two integers and return the sum.
#[rig::rig_tool]
pub fn add(x: i64, y: i64) -> Result<i64, ToolExecutionError> {
    x.checked_add(y)
        .ok_or_else(|| ToolExecutionError::invalid_args("overflow"))
}

/// Multiply two integers and return the product.
#[rig::rig_tool]
pub fn multiply(x: i64, y: i64) -> Result<i64, ToolExecutionError> {
    x.checked_mul(y)
        .ok_or_else(|| ToolExecutionError::invalid_args("overflow"))
}

/// Get the current local date, time and weekday of this computer.
#[rig::rig_tool]
pub fn current_datetime() -> Result<String, ToolExecutionError> {
    Ok(chrono::Local::now().format("%Y-%m-%d %H:%M:%S (%A)").to_string())
}

/// 検索結果として渡す件数と要約の長さ。GGUF のコンテキスト上限 (4096 トークン) に収めるため絞る
const SEARCH_RESULTS: usize = 3;
const SNIPPET_CHARS: usize = 200;

/// Search the web with DuckDuckGo and return the top results (title, URL, snippet).
/// Use this for recent events, facts you are unsure about, or anything after your training data.
#[rig::rig_tool(params(query = "Search keywords"))]
pub async fn web_search(query: String) -> Result<String, ToolExecutionError> {
    // 個人検証用: 公式 API ではない HTML 版を取得して解析する。HTML 構造の変更やアクセス制限で壊れうる
    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) RigLocalChat/0.1")
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| ToolExecutionError::invalid_args(e.to_string()))?;
    let html = client
        .get("https://html.duckduckgo.com/html/")
        .query(&[("q", query.as_str())])
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .map_err(|e| ToolExecutionError::invalid_args(format!("search request failed: {e}")))?
        .text()
        .await
        .map_err(|e| ToolExecutionError::invalid_args(format!("search response unreadable: {e}")))?;

    let results = parse_duckduckgo(&html);
    if results.is_empty() {
        return Ok(format!("No results for \"{query}\"."));
    }
    Ok(results
        .iter()
        .enumerate()
        .map(|(i, r)| format!("[{}] {}\n{}\n{}", i + 1, r.title, r.url, r.snippet))
        .collect::<Vec<_>>()
        .join("\n\n"))
}

struct SearchResult {
    title: String,
    url: String,
    snippet: String,
}

fn parse_duckduckgo(html: &str) -> Vec<SearchResult> {
    let document = scraper::Html::parse_document(html);
    let result = scraper::Selector::parse(".result").expect("valid selector");
    let title = scraper::Selector::parse("a.result__a").expect("valid selector");
    let snippet = scraper::Selector::parse(".result__snippet").expect("valid selector");
    let text = |element: scraper::ElementRef| {
        element
            .text()
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };

    document
        .select(&result)
        .filter(|element| !element.value().classes().any(|c| c == "result--ad"))
        .filter_map(|element| {
            let link = element.select(&title).next()?;
            let url = resolve_redirect(link.value().attr("href")?)?;
            let snippet = element.select(&snippet).next().map(text).unwrap_or_default();
            Some(SearchResult {
                title: text(link),
                url,
                snippet: snippet.chars().take(SNIPPET_CHARS).collect(),
            })
        })
        .take(SEARCH_RESULTS)
        .collect()
}

/// `//duckduckgo.com/l/?uddg=<実 URL>&rut=...` から実 URL を取り出す
fn resolve_redirect(href: &str) -> Option<String> {
    let absolute = if href.starts_with("//") {
        format!("https:{href}")
    } else {
        href.to_string()
    };
    let parsed = url::Url::parse(&absolute).ok()?;
    match parsed.query_pairs().find(|(key, _)| key == "uddg") {
        Some((_, target)) => Some(target.into_owned()),
        None => Some(absolute),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_results_and_skips_ads() {
        let html = r#"
            <div class="result result--ad"><a class="result__a" href="//duckduckgo.com/y.js?ad=1">Ad</a></div>
            <div class="result"><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Frig.rs%2F&amp;rut=x">Rig <b>LLM</b></a>
              <a class="result__snippet">Build   modular LLM apps</a></div>
        "#;
        let results = parse_duckduckgo(html);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Rig LLM");
        assert_eq!(results[0].url, "https://rig.rs/");
        assert_eq!(results[0].snippet, "Build modular LLM apps");
    }
}
