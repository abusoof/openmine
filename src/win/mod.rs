//! Every Windows call. Unsafe code stays inside this folder.
pub mod clipboard;
pub mod com;
pub mod crypto;
pub mod elevate;
pub mod focus;
pub mod frame;
pub mod fs;
pub mod pick;
pub mod pipe;
pub mod power;
pub mod http;
pub mod proc;
pub mod process;
pub mod protect;
pub mod service;
pub mod shell;
pub mod time;
pub mod tray;
pub mod websocket;
pub mod wic;

/// UTF-16 with the closing zero that Windows expects.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
