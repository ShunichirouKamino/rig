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
