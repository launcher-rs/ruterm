//! 内置文档查看器：独立窗口 + 左侧竖排 tab + 右侧 Markdown 渲染。
//!
//! 文档源码通过 `include_str!` 编译进二进制，随程序版本走、离线可用。
//! 正文支持拖选文本、Ctrl+C 复制、Ctrl+A 全选、Esc 清空。
//! 参考 launcher-rs/rutarget 的同名实现（同一 rgpui 源 feat/1.9.0）。

use anyhow::Result;
use rgpui::prelude::*;
use rgpui::{
    App, Bounds, Context, Entity, FocusHandle, KeyDownEvent, MouseButton, Render,
    ScrollableElement, Subscription, Window, WindowBounds, WindowOptions, div, hsla, px, size,
};
use rgpui_markdown::{Markdown, MarkdownSelectionState};

/// 一篇内置文档：标题 + 编译期嵌入的 Markdown 源码。
struct DocEntry {
    title: &'static str,
    source: &'static str,
}

/// 所有内置文档，顺序即左侧 tab 顺序、也是「帮助 → 文档」子菜单顺序。
/// 把排障指南放首位：失败卡片的「查看排障文档」按钮默认定位到这里。
const DOCS: &[DocEntry] = &[
    DocEntry {
        title: "远程桌面连不上怎么办",
        source: include_str!("../../docs/rdp-troubleshooting.md"),
    },
    DocEntry {
        title: "Docker + xrdp 复现手册",
        source: include_str!("../../docs/docker-xrdp-repro.md"),
    },
    DocEntry {
        title: "协议手测指南",
        source: include_str!("../../docs/testing-protocols.md"),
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
    /// 最近一次操作提示（如"已复制 N 个字符"）。
    notice: Option<String>,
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
            self.notice = Some("没有选中文本".to_string());
            cx.notify();
            return;
        };
        let chars = text.chars().count();
        let copied = self
            .selection
            .update(cx, |state, cx| state.copy_to_clipboard(cx));
        self.notice = Some(if copied {
            format!("已复制 {chars} 个字符")
        } else {
            "复制失败".to_string()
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

        // tab 选中/未选中的配色，沿用 rutarget 的 hsla 风格，避免依赖不稳定的主题字段。
        let tab_on = hsla(220. / 360., 0.75, 0.5, 1.);
        let tab_off = hsla(0., 0., 0.92, 1.);
        let tab_text_on = hsla(0., 0., 1., 1.);
        let tab_text_off = hsla(0., 0., 0.3, 1.);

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
            (None, Some(text)) => format!("已选中 {} 个字符", text.chars().count()),
            (None, None) => "拖选正文，Ctrl+C 复制，Ctrl+A 全选".to_string(),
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
                    .border_color(hsla(0., 0., 0.88, 1.))
                    .text_sm()
                    .text_color(hsla(0., 0., 0.45, 1.))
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
                            .text_color(hsla(0., 0., 0.45, 1.))
                            .child("文档"),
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

/// 排障指南的索引（失败卡片按钮默认定位到这里）。首位文档即排障指南。
pub(super) const TROUBLESHOOTING_DOC_INDEX: usize = 0;
