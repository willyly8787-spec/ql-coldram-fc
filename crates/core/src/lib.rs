//! QL-ColdRAM FC Research 核心：資料模型、統計、資料品質、報告與比較。
//!
//! 這個 crate 不呼叫任何作業系統 API，也不允許 unsafe，
//! 因此所有分析邏輯都能在任何平台上測試。
#![forbid(unsafe_code)]

pub mod compare;
pub mod config;
pub mod csv;
pub mod gpu;
pub mod html;
pub mod metrics;
pub mod model;
pub mod quality;
pub mod rate;
pub mod report;
pub mod run;
pub mod segments;
pub mod stats;
pub mod store;
pub mod timefmt;

pub const SCHEMA_VERSION: u32 = 1;
pub const TOOL_VERSION: &str = env!("CARGO_PKG_VERSION");
