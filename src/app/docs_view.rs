//! 内置文档查看器：独立窗口 + 左侧竖排 tab + 右侧 Markdown 渲染。
//!
//! 文档源码通过 `include_str!` 编译进二进制，随程序版本走、离线可用。
//! 正文支持拖选文本、Ctrl+C 复制、Ctrl+A 全选、Esc 清空。
//! 参考 launcher-rs/rutarget 的同名实现（同一 rgpui 源 feat/1.9.0）。

use anyhow::Result;
use rgpui::prelude::*;
use rgpui::{
    App, Bounds, Context, Entity, FocusHandle, KeyDownEvent, MouseButton, Render,
    ScrollableElement, SharedString, Subscription, Window, WindowBounds, WindowOptions, div, px,
    size,
};
use rgpui_markdown::{Markdown, MarkdownSelectionState};

use crate::tr;

use super::Palette;

/// 一篇内置文档：标题 + 编译期嵌入的 Markdown 源码。
struct DocEntry {
    title: &'static str,
    source: &'static str,
}

/// 所有内置文档，顺序即左侧 tab 顺序、也是「帮助 → 文档」子菜单顺序。
/// 《远程协议与服务端配置》放首位作为入门；两篇排障指南紧随其后，失败卡片的
/// 「查看排障文档」按钮按协议定位到对应一篇（见 `troubleshooting_index`）。
const DOCS: &[DocEntry] = &[
    DocEntry {
        title: "远程协议与服务端配置",
        source: include_str!("../../docs/remote-protocols.md"),
    },
    DocEntry {
        title: "RDP 连不上怎么办",
        source: include_str!("../../docs/rdp-troubleshooting.md"),
    },
    DocEntry {
        title: "VNC 连不上怎么办",
        source: include_str!("../../docs/vnc-troubleshooting.md"),
    },
    DocEntry {
        title: "Docker + xrdp 复现手册",
        source: include_str!("../../docs/docker-xrdp-repro.md"),
    },
    DocEntry {
        title: "Docker 全协议测试环境",
        source: include_str!("../../docs/docker-protocol-lab.md"),
    },
    DocEntry {
        title: "协议手测指南",
        source: include_str!("../../docs/testing-protocols.md"),
    },
    DocEntry {
        title: "SSH X11 转发指南",
        source: include_str!("../../docs/ssh-x11-forwarding.md"),
    },
    DocEntry {
        title: "出站代理与服务器配置",
        source: include_str!("../../docs/outbound-proxy.md"),
    },
    DocEntry {
        title: "旧版本升级与数据迁移指南",
        source: include_str!("../../docs/upgrade-0.3.0.md"),
    },
];

/// 文档窗口根视图。
pub(super) struct DocsWindow {
    selected: usize,
    /// 文档级选区状态（拖选 / 复制由它驱动）。
    selection: Entity<MarkdownSelectionState>,
    /// 键盘焦点：让 Ctrl+C / Ctrl+A / Esc 生效。
    focus: FocusHandle,
    /// 观察选区实体变化，驱动重绘。
    _selection_subscription: Subscription,
    /// 最近一次操作提示（如"已复制 N 个字符"）。用 SharedString 以适配国际化。
    notice: Option<SharedString>,
}

impl DocsWindow {
    fn new(initial: usize, cx: &mut Context<Self>) -> Self {
        let selection = cx.new(|_| MarkdownSelectionState::new());
        let subscription = cx.observe(&selection, |_, _, cx| cx.notify());
        Self {
            selected: initial.min(DOCS.len().saturating_sub(1)),
            selection,
            focus: cx.focus_handle(),
            _selection_subscription: subscription,
            notice: None,
        }
    }

    /// 复制当前选区到系统剪贴板。
    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.selection.read(cx).selected_text() else {
            self.notice = Some(tr!(cx, "没有选中文本"));
            cx.notify();
            return;
        };
        let chars = text.chars().count();
        let copied = self
            .selection
            .update(cx, |state, cx| state.copy_to_clipboard(cx));
        self.notice = Some(if copied {
            tr!(cx, "已复制 {n} 个字符", n = chars)
        } else {
            tr!(cx, "复制失败")
        });
        cx.notify();
    }

    /// 切换文档 tab 时清空选区与提示。
    fn select_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        self.selected = i;
        self.selection.update(cx, |state, cx| state.clear(cx));
        self.notice = None;
        cx.notify();
    }
}

impl Render for DocsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.selected;
        let doc = &DOCS[active];
        let pal = Palette::from_theme(cx);

        // tab 配色跟随明暗主题：选中用强调色背景 + 配套前景色，未选中用卡片底色。
        // 前景色必须用 primary_foreground（与 host_form 的选中态一致）：accent 在亮色
        // 主题下是深色，若拿普通 foreground 当文字色会变成黑底黑字。
        let tab_on = pal.accent;
        let tab_off = pal.card_bg;
        let tab_text_on = cx.theme().primary_foreground;
        let tab_text_off = pal.muted;

        // 左侧竖排 tab：每项是一整行按钮，选中项高亮。
        let mut tabs = div().w_full().flex().flex_col().gap(px(4.));
        for (i, entry) in DOCS.iter().enumerate() {
            let selected = i == active;
            let tab = div()
                .id(("docs-tab", i))
                .w_full()
                .rounded(px(6.))
                .px(px(12.))
                .py(px(8.))
                .cursor_pointer()
                .bg(if selected { tab_on } else { tab_off })
                .text_color(if selected { tab_text_on } else { tab_text_off })
                .on_click(cx.listener(move |this, _, _, cx| this.select_tab(i, cx)))
                .child(entry.title);
            tabs = tabs.child(tab);
        }

        // 底部提示：已选中字符数 / 操作提示 / 快捷键说明。
        let status = match (&self.notice, self.selection.read(cx).selected_text()) {
            (Some(notice), _) => notice.clone(),
            (None, Some(text)) => tr!(cx, "已选中 {n} 个字符", n = text.chars().count()),
            (None, None) => tr!(cx, "拖选正文，Ctrl+C 复制，Ctrl+A 全选"),
        };

        let content = div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .overflow_y_scrollbar()
                    .p(px(24.))
                    .child(
                        Markdown::new(doc.source)
                            .selection(self.selection.clone())
                            .w_full(),
                    ),
            )
            .child(
                div()
                    .px(px(24.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(pal.border)
                    .text_sm()
                    .text_color(pal.muted)
                    .child(status),
            );

        div()
            .flex()
            .size_full()
            .bg(cx.theme().background)
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus, cx);
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                if event.keystroke.modifiers.secondary() {
                    match event.keystroke.key.to_ascii_lowercase().as_str() {
                        "c" => this.copy(cx),
                        "a" => {
                            this.selection.update(cx, |state, cx| state.select_all(cx));
                            cx.notify();
                        }
                        _ => {}
                    }
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                if event.keystroke.key == "escape" {
                    this.selection.update(cx, |state, cx| state.clear(cx));
                    this.notice = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .h_full()
                    .w(px(180.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(12.))
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .px(px(12.))
                            .py(px(6.))
                            .text_sm()
                            .text_color(pal.muted)
                            .child(tr!(cx, "文档")),
                    )
                    .child(tabs),
            )
            .child(content)
    }
}

/// 打开内置文档窗口，并定位到指定文档索引。
pub(super) fn open_docs_window(cx: &mut App, initial: usize) -> Result<()> {
    let bounds = Bounds::centered(None, size(px(960.0), px(720.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(640.0), px(480.0))),
        focus: true,
        show: true,
        ..Default::default()
    };
    cx.open_window(options, |_window, cx| {
        cx.new(|cx| DocsWindow::new(initial, cx))
    })?;
    Ok(())
}

/// 文档标题列表（供菜单生成"定位到某文档"项）。
pub(super) fn doc_titles() -> impl Iterator<Item = &'static str> {
    DOCS.iter().map(|entry| entry.title)
}

/// 按标题查文档索引，找不到时回退到首篇（入门文档）。
/// 用标题而非写死下标，插入 / 重排文档时不会让菜单或失败卡片定位错位。
fn doc_index(title: &str) -> usize {
    DOCS.iter()
        .position(|entry| entry.title == title)
        .unwrap_or(0)
}

/// 按连接协议选排障文档。
pub(super) fn troubleshooting_index(protocol: crate::desktop::Protocol) -> usize {
    match protocol {
        crate::desktop::Protocol::Rdp => doc_index("RDP 连不上怎么办"),
        crate::desktop::Protocol::Vnc => doc_index("VNC 连不上怎么办"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn troubleshooting_index_matches_protocol() {
        let rdp = troubleshooting_index(crate::desktop::Protocol::Rdp);
        let vnc = troubleshooting_index(crate::desktop::Protocol::Vnc);
        // 定位到的必须正是对应标题，且在列表范围内。
        assert_eq!(DOCS[rdp].title, "RDP 连不上怎么办");
        assert_eq!(DOCS[vnc].title, "VNC 连不上怎么办");
    }

    #[test]
    fn intro_doc_is_first() {
        assert_eq!(DOCS.first().unwrap().title, "远程协议与服务端配置");
    }

    #[test]
    fn all_doc_titles_are_unique() {
        let mut titles: Vec<_> = DOCS.iter().map(|entry| entry.title).collect();
        titles.sort_unstable();
        assert!(titles.windows(2).all(|w| w[0] != w[1]));
    }
}
