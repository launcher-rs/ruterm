//! Linux 占位剪贴板（RuTerm 本地补丁）。
//!
//! 本机副本只实现 Windows 原生剪贴板，Linux 上 RuTerm 不需要原生剪贴板桥接，
//! 一律走 [`crate::StubClipboard`]。但 `ironrdp-client 0.2` 在
//! `cfg(target_os = "linux")` 下无条件使用
//! `ironrdp_cliprdr_native::{LinuxClipboard, StubClipboard}`，且按 `Result` 的
//! `Err` 分支回退到 `StubClipboard`。这里提供与上游同名同签名的占位类型：
//! `new()` 恒定返回错误，从而触发上游已有的 fallback，保持「Linux 无原生剪贴板」
//! 的语义，也让整棵依赖树能在 Linux（CI）下编译通过。

use std::fmt;

use ironrdp_cliprdr::backend::{ClipboardMessageProxy, CliprdrBackendFactory};

/// 对应上游 `LinuxCliprdrError` 的占位错误类型；只需满足 `warn!(%error)` 的 `Display`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinuxCliprdrError;

impl fmt::Display for LinuxCliprdrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("native clipboard is unavailable in the RuTerm vendored build")
    }
}

impl std::error::Error for LinuxCliprdrError {}

/// Linux 占位剪贴板：`new()` 永远失败，让上游回退到 `StubClipboard`。
pub struct LinuxClipboard;

impl LinuxClipboard {
    /// 签名与上游一致：`ironrdp-client` 传入实现了 [`ClipboardMessageProxy`] 的代理。
    /// 本机副本不提供 Linux 原生剪贴板，恒定返回 `Err`。
    pub fn new(_message_proxy: impl ClipboardMessageProxy + 'static) -> Result<Self, LinuxCliprdrError> {
        Err(LinuxCliprdrError)
    }

    /// 占位实现不会被调用（`new()` 恒定失败），仅为满足上游编译期的类型检查；
    /// 真被调用时也退回 stub 后端。
    pub fn backend_factory(&self) -> Box<dyn CliprdrBackendFactory + Send> {
        crate::StubClipboard::new().backend_factory()
    }
}
