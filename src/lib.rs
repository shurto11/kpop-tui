//! kpop-tui のコアライブラリ。
//! TUI版（bin: kpop-tui）とブラウザ版（bin: kpop-web）の双方から利用する。

pub mod backfill;
pub mod credit_text;
pub mod db;
pub mod models;
pub mod plays;
pub mod ranking;
pub mod scraper;
pub mod spotify;
pub mod sync;
pub mod translate;
pub mod tui;

use std::path::PathBuf;

/// データディレクトリ（kpop.db・plays.db・config.toml の置き場所）。
/// 環境変数 KPOP_DATA_DIR があればそこ（サーバー側）、無ければ ~/ssd/tui/kpop-tui
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("KPOP_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    dirs::home_dir()
        .map(|h| h.join("ssd").join("tui").join("kpop-tui"))
        .unwrap_or_else(|| PathBuf::from("."))
}
