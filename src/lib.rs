//! Otosata の Rust 版。
//!
//! Windows に触らない判断の部分(設定・状態機械)はこの lib に置き、`cargo test` で確かめる。
//! Win32・COM・WinRT に触る部分は段階0.5 から足していく(`docs/RUST-PORT-PLAN.md` は Python 版のリポジトリ)。

pub mod audio;
pub mod audio_demo;
pub mod audio_worker;
pub mod bridge;
pub mod cli;
pub mod core_audio;
pub mod gdi_paint;
pub mod geometry;
pub mod pane;
pub mod pane_view;
pub mod quit;
pub mod session_book;
pub mod settings;
pub mod smtc;
pub mod smtc_winrt;
pub mod wheel;
