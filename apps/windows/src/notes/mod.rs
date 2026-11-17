//! Notes, after apps/mac/Sources/FnSpeak/Notes. The text rules and the
//! Markdown export are plain Rust, tested on every platform; the store is
//! Windows-only like the rest of the app.

pub mod export;
#[cfg(windows)]
pub mod store;
pub mod text;
