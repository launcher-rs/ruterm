//! 终端内命令补全：边输入边在光标下方浮出候选，Tab 补全、Enter 执行当前输入。
//!
//! 按键在 `App::intercept_keystrokes` 阶段处理（早于动作分发），所以有候选时
//! Tab / Enter / Esc / ↑↓ 不会被终端先吃掉；候选为空时全部原样放行。
//! 候选按词在命令行里的位置来给：命令位搜整库（敲「磁盘」能找到 `df -h`），
//! 参数位只接得上前文的写法（`git re` → `git remote …`、`git -` → 该命令的选项），
//! 接不上就不弹，把 Tab 交回 shell 自己的路径补全。
//! 补全只替换正在输入的那个词，替换前用终端网格核对，对不上就放弃。

use rgpui::prelude::*;
use rgpui::{
    AnyElement, Context, FontWeight, MouseButton, SharedString, Window, div, h_flex, px, v_flex,
};
use rgpui_term::TerminalContent;

use crate::completion::{
    CompletionItem, CompletionKind, MAX_MATCHES, complete, default_completion_slot, echo_lagging,
    filter_history_paths, is_path_argument, last_token, merged_command, path_items,
};
use crate::snippet_presets::presets_for;
use crate::tr;

use super::*;

/// 浮层状态：只对正在输入的那个标签生效。
pub(super) struct CompletionState {
    pub(super) tab_id: usize,
    /// 正在输入的词，接受补全时按它算要退掉几个字符。
    pub(super) token: String,
    /// 当前候选（已经按匹配度排好）。
    pub(super) items: Vec<CompletionItem>,
    pub(super) selected: Option<usize>,
}

/// 补全用的远端目录快照（按标签保存）：只记当前 cwd 的条目名与类型，
/// 用来判断历史命令里的文件名是否还存在，并列出真实文件候选。
pub(super) struct CompletionDirSnapshot {
    pub(super) tab_id: usize,
    /// 请求时的 cwd（作为缓存键）。
    pub(super) cwd: String,
    /// 目录条目（名称, 是否目录）；加载成功才填充。
    pub(super) entries: Vec<(String, bool)>,
    /// 请求序号，防止旧回包覆盖新目录。
    pub(super) seq: u64,
    /// 是否已有有效结果；false 且同 cwd 已发请求表示正在等待。
    pub(super) loaded: bool,
}

/// 浮层宽度与单行高度（像素）：命令通常比名称长，给宽一点。
const POPUP_WIDTH: f32 = 440.0;
const ROW_HEIGHT: f32 = 26.0;
const FOOTER_HEIGHT: f32 = 26.0;

/// 补全候选列表的缓存键：语言、会话平台或片段内容任一变化即失效。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct CompletionCacheKey {
    locale: &'static str,
    platform: Option<Platform>,
    /// 用户片段的内容指纹（哈希）：片段增删改都会变。
    snippets: u64,
    /// 命令历史的内容指纹：每回车一条命令都会变，候选里的历史条目要跟着换。
    history: u64,
}

/// 片段列表的内容指纹：只哈希字段字节，不分配。
fn snippet_fingerprint(snippets: &[CommandSnippet]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    snippets.iter().for_each(|snippet| {
        (
            snippet.name.as_str(),
            snippet.command.as_str(),
            snippet.note.as_str(),
        )
            .hash(&mut hasher)
    });
    hasher.finish()
}

impl RuTermApp {
    /// 安装按键拦截器；实体销毁后自动失效。
    pub(super) fn install_completion_interceptor(cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        cx.intercept_keystrokes(move |event, window, cx| {
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |this, cx| {
                    this.intercept_completion_key(event, window, cx)
                });
            }
        })
        .detach();
    }

    fn intercept_completion_key(
        &mut self,
        event: &rgpui::KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 设置里关掉自动补全后，按键完全交还给终端。
        if !self.terminal.inline_completion {
            self.close_completion(cx);
            return;
        }
        // 焦点不在终端（弹窗输入框、侧边栏）时补全一律让路。
        let in_terminal = event
            .context_stack
            .iter()
            .any(|context| context.contains("Terminal"));
        if !in_terminal || self.overlay_open() {
            self.close_completion(cx);
            return;
        }
        let Some(view) = self.active_terminal_view() else {
            self.close_completion(cx);
            return;
        };
        if !view.read(cx).focus_handle(cx).is_focused(window) {
            self.close_completion(cx);
            return;
        }
        let terminal = view.read(cx).terminal().clone();

        let stroke = &event.keystroke;
        let key = stroke.key.as_str();
        if self.completion.is_some() {
            match key {
                "up" | "down" => {
                    self.move_completion(key == "down", cx);
                    cx.stop_propagation();
                    return;
                }
                "tab" => {
                    // Tab 是明确的补全动作；没手动选中时只取第一个安全候选，
                    // 全是历史整行就把 Tab 交回 shell，绝不补出旧参数。
                    if self.accept_completion(true, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                "enter" => {
                    if self
                        .completion
                        .as_ref()
                        .is_some_and(|state| state.selected.is_some())
                    {
                        // 只有用户用方向键明确选了候选，Enter 才确认候选。
                        self.accept_completion(false, cx);
                        cx.stop_propagation();
                        return;
                    }
                    // 没有明确选择时，关闭提示并让 Enter 执行原样输入的命令。
                    self.close_completion(cx);
                }
                "escape" => {
                    self.close_completion(cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        // 输入法组合期间按键归输入法，上屏文本不走 keystroke，不跟踪。
        if terminal.read(cx).ime_composition().is_some() {
            return;
        }

        let secondary = stroke.modifiers.control
            || stroke.modifiers.alt
            || stroke.modifiers.platform
            || stroke.modifiers.function;
        match key {
            "enter" => {
                // 命令执行后远端目录内容可能已变，下一条命令的补全要重列目录。
                self.invalidate_completion_dirs(self.active_tab);
                self.typed_line = Some(String::new());
            }
            // Ctrl+C / Ctrl+U 都意味着新的一行，从行首重新累计。
            "c" | "u" if stroke.modifiers.control => {
                self.invalidate_completion_dirs(self.active_tab);
                self.typed_line = Some(String::new());
            }
            "backspace" => {
                if let Some(line) = self.typed_line.as_mut() {
                    line.pop();
                }
            }
            // 行内移动光标后，记录的行尾未必还贴着光标，等回车开新行再恢复。
            "left" | "right" | "home" | "end" | "delete" | "pageup" | "pagedown" => {
                self.typed_line = None;
            }
            _ => {
                if secondary {
                    self.typed_line = None;
                } else if let Some(text) = stroke.key_char.as_deref() {
                    if let Some(line) = self.typed_line.as_mut() {
                        line.push_str(text);
                    }
                } else {
                    self.typed_line = None;
                }
            }
        }
        self.refresh_completion(cx);
    }

    /// 候选：最近用过的历史命令在前，自己的片段其次，内置命令最后；名称与说明按当前界面语言翻译。
    /// 内置命令只取当前会话平台的：Linux 上不提示注册表命令，Windows 上不提示 apt。
    ///
    /// 列表按（语言、会话平台、片段内容指纹、历史内容指纹）缓存：补全在每次按键时重建，
    /// 200+ 内置命令逐条翻译加三条小写拷贝是热路径上纯浪费的分配。
    fn completion_items(&mut self, cx: &Context<Self>) -> Vec<CompletionItem> {
        let key = CompletionCacheKey {
            locale: crate::i18n::current_locale(cx),
            platform: self.active_session_platform(),
            snippets: snippet_fingerprint(&self.snippets),
            history: crate::completion::history_fingerprint(self.history.entries()),
        };
        if let Some((cached, items)) = &self.completion_cache
            && *cached == key
        {
            return items.clone();
        }
        let mine = self.snippets.iter().map(|snippet| {
            CompletionItem::new(
                snippet.name.clone(),
                snippet.command.clone(),
                snippet.note.clone(),
                CompletionKind::Snippet,
            )
        });
        let builtin = presets_for(self.active_session_platform()).map(|(_, preset)| {
            CompletionItem::new(
                crate::i18n::translate(cx, preset.name, &[]).to_string(),
                preset.command.to_string(),
                crate::i18n::translate(cx, preset.note, &[]).to_string(),
                CompletionKind::Command,
            )
        });
        let presets: Vec<CompletionItem> = mine.chain(builtin).collect();
        // 历史放池子最前：参数位的续写按池子顺序取前若干条，最近用过的写法要排在片段前面。
        let mut items = crate::completion::history_items(self.history.entries(), &presets);
        items.extend(presets);
        self.completion_cache = Some((key, items.clone()));
        items
    }

    /// 命令执行 / 换目录后目录内容可能已变，作废补全用的目录快照；
    /// `tab_id` 为 None 时清空全部标签（历史是全局的，任一标签的命令都可能改目录）。
    pub(super) fn invalidate_completion_dirs(&mut self, tab_id: Option<usize>) {
        match tab_id {
            Some(id) => self.completion_dirs.retain(|snap| snap.tab_id != id),
            None => self.completion_dirs.clear(),
        }
    }

    /// 取当前标签 cwd 的目录快照；没有或 cwd 变了就发一次 FsList，
    /// 回包后按真实文件重算候选。SFTP 不可用时返回 None，让 Tab 交回 shell。
    fn ensure_completion_dir(
        &mut self,
        tab_id: usize,
        cx: &mut Context<Self>,
    ) -> Option<Vec<(String, bool)>> {
        let (cwd, sender) = {
            let tab = self.tabs.iter().find(|tab| tab.id == tab_id)?;
            if tab.ended {
                return None;
            }
            (tab.terminal_cwd.clone()?, tab.commands.clone()?)
        };
        if let Some(snap) = self
            .completion_dirs
            .iter()
            .find(|snap| snap.tab_id == tab_id && snap.cwd == cwd)
        {
            return snap.loaded.then(|| snap.entries.clone());
        }
        let seq = self
            .completion_dirs
            .iter()
            .find(|snap| snap.tab_id == tab_id)
            .map(|snap| snap.seq.wrapping_add(1))
            .unwrap_or(1);
        if let Some(snap) = self
            .completion_dirs
            .iter_mut()
            .find(|snap| snap.tab_id == tab_id)
        {
            snap.cwd = cwd.clone();
            snap.entries.clear();
            snap.loaded = false;
            snap.seq = seq;
        } else {
            self.completion_dirs.push(CompletionDirSnapshot {
                tab_id,
                cwd: cwd.clone(),
                entries: Vec::new(),
                seq,
                loaded: false,
            });
        }
        let (reply, rx) = tokio::sync::oneshot::channel();
        if sender
            .send(crate::session::SessionCommand::FsList {
                path: Some(cwd.clone()),
                reply,
            })
            .is_err()
        {
            self.completion_dirs.retain(|snap| snap.tab_id != tab_id);
            return None;
        }
        cx.spawn(async move |this, cx| {
            let outcome = match rx.await {
                Ok(result) => result,
                Err(_) => return,
            };
            let _ = this.update(cx, |this, cx| {
                let Some(snap) = this
                    .completion_dirs
                    .iter_mut()
                    .find(|snap| snap.tab_id == tab_id && snap.seq == seq)
                else {
                    return;
                };
                match outcome {
                    Ok(listing) => {
                        snap.entries = listing
                            .entries
                            .into_iter()
                            .map(|entry| (entry.name, entry.is_dir))
                            .collect();
                        snap.loaded = true;
                    }
                    Err(error) => {
                        log::debug!("补全目录列表失败: {error}");
                        this.completion_dirs.retain(|snap| snap.tab_id != tab_id);
                    }
                }
                // 目录快照刚到，若此刻还在同一标签敲这一行就重算候选。
                if this.active_tab == Some(tab_id) {
                    this.refresh_completion(cx);
                }
            });
        })
        .detach();
        None
    }

    /// 重新算候选；命令位词太短、参数位接不上前文、命令还在跑时都会收起浮层。
    fn refresh_completion(&mut self, cx: &mut Context<Self>) {
        let Some(line) = self.typed_line.clone() else {
            self.close_completion(cx);
            return;
        };
        // 替换目标是行尾正在敲的那个词，它前面的文本决定这个词是命令还是参数。
        let token = last_token(&line).to_string();
        let before = line[..line.len().saturating_sub(token.len())].to_string();
        let Some(tab_id) = self.active_tab else {
            self.close_completion(cx);
            return;
        };
        let Some(view) = self.active_terminal_view() else {
            self.close_completion(cx);
            return;
        };
        let terminal = view.read(cx).terminal().clone();
        // 命令还在跑（vim / ssh / 本地程序）时输入的不是 shell 命令行，不弹。
        if terminal.read(cx).block_running() {
            self.close_completion(cx);
            return;
        }
        let items = self.completion_items(cx);
        // 参数位的文件名按远端当前目录核实：真实文件排最前，历史里指向已删除
        // 文件的续写直接剔除；没有目录快照时也不拿旧历史抢 shell 的路径补全。
        let dir_entries = if is_path_argument(&before, &token) {
            self.ensure_completion_dir(tab_id, cx)
        } else {
            None
        };
        let names = dir_entries.as_ref().map(|entries| {
            entries
                .iter()
                .map(|(name, _)| name.clone())
                .collect::<std::collections::HashSet<String>>()
        });
        let hits = complete(&items, &token, &before);
        let mut hits = filter_history_paths(hits, &before, names.as_ref());
        if let Some(entries) = dir_entries.as_ref() {
            let mut files = path_items(entries, &token);
            files.append(&mut hits);
            hits = files;
            hits.truncate(MAX_MATCHES);
        }
        if hits.is_empty() {
            self.close_completion(cx);
            return;
        }
        let previous = self
            .completion
            .as_ref()
            .and_then(|state| state.selected)
            .filter(|index| *index < hits.len());
        self.completion = Some(CompletionState {
            tab_id,
            token,
            items: hits,
            selected: previous,
        });
        cx.notify();
    }

    fn move_completion(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(state) = self.completion.as_mut() else {
            return;
        };
        let len = state.items.len();
        if len == 0 {
            return;
        }
        state.selected = Some(match state.selected {
            Some(selected) if down => (selected + 1) % len,
            Some(selected) => (selected + len - 1) % len,
            None if down => 0,
            None => len - 1,
        });
        cx.notify();
    }

    /// 收起浮层（焦点离开终端、切标签、词变短时都会走到这里）。
    pub(super) fn close_completion(&mut self, cx: &mut Context<Self>) {
        if self.completion.take().is_some() {
            cx.notify();
        }
    }

    /// 接受选中项：退掉正在输入的词，换成完整命令，不追加回车。
    /// 返回是否真的采用了候选；false 时调用方应把 Tab 交回 shell。
    fn accept_completion(&mut self, use_first_if_unselected: bool, cx: &mut Context<Self>) -> bool {
        let Some(state) = self.completion.take() else {
            return false;
        };
        // 历史整行候选带着「执行当时的参数」，换目录后往往已不适用；
        // 没用方向键明确选中时，Tab 只采用真实文件 / 片段 / 内置 / 选项，
        // 全是历史就交回 shell 自己的补全，绝不把旧参数塞进命令行。
        let selected = if use_first_if_unselected {
            default_completion_slot(&state.items, state.selected)
        } else {
            state.selected.filter(|slot| *slot < state.items.len())
        };
        let Some(item) = selected.and_then(|slot| state.items.get(slot)).cloned() else {
            cx.notify();
            return false;
        };
        let Some(view) = self.active_terminal_view() else {
            cx.notify();
            return false;
        };
        let terminal = view.read(cx).terminal().clone();
        // 只信终端网格：光标前的字符确实等于记录的词时才替换，避免光标
        // 被别的程序挪过位置还盲删字符。滚出底部 / 对不上就放弃；但如果只是
        // 远程回显还没追上按键，网格行尾会是记录整行的前缀，按队列顺序替换仍安全。
        let token: Vec<char> = state.token.chars().collect();
        let tracked: Vec<char> = self
            .typed_line
            .clone()
            .unwrap_or_default()
            .chars()
            .collect();
        let prefix = {
            let term = terminal.read(cx);
            let content = term.last_content();
            if content.display_offset != 0 {
                None
            } else {
                let line = content.cursor.point.line.0;
                let column = content.cursor.point.column.0;
                let before = line_chars_before(content, line, column);
                // 词为空（刚敲完空格）时「退掉几个字符」是 0，网格对上与否失去锚点，
                // 只能再核对整行的记录；否则一旦网格与记录无关就会把整条命令插进去。
                let anchored = !token.is_empty() || before.ends_with(&tracked);
                if anchored
                    && before.len() >= token.len()
                    && before[before.len() - token.len()..] == token[..]
                {
                    Some(
                        before[..before.len() - token.len()]
                            .iter()
                            .collect::<String>(),
                    )
                } else if tracked.ends_with(&token[..])
                    && echo_lagging(&before, &tracked, token.len())
                {
                    Some(
                        tracked[..tracked.len() - token.len()]
                            .iter()
                            .collect::<String>(),
                    )
                } else {
                    None
                }
            }
        };
        let Some(prefix) = prefix else {
            cx.notify();
            return false;
        };
        let merged = merged_command(&prefix, &item.command);
        // 补全结果和当前词一模一样（如 `dir` 命中 command 就是 `dir` 的片段）：
        // 不吞掉 Tab，交回 shell 按自己的规则补，免得按了 Tab 像没反应。
        if merged.chars().eq(token.iter().copied()) {
            cx.notify();
            return false;
        }
        let mut bytes = vec![0x7f; token.len()];
        bytes.extend_from_slice(merged.as_bytes());
        terminal.update(cx, |terminal, _| terminal.input(bytes));
        // 记录行同步成本地拼好的整行，后续继续输入时还能接着匹配。
        let mut tracked = tracked;
        tracked.truncate(tracked.len().saturating_sub(token.len()));
        self.typed_line = Some(format!(
            "{}{}",
            tracked.into_iter().collect::<String>(),
            merged
        ));
        self.status = crate::i18n::translate(cx, "已补全：{name}", &[("name", &item.name)]);
        cx.notify();
        true
    }

    fn pick_completion(&mut self, slot: usize, cx: &mut Context<Self>) {
        if let Some(state) = self.completion.as_mut() {
            if slot >= state.items.len() {
                return;
            }
            state.selected = Some(slot);
        }
        self.accept_completion(false, cx);
    }

    /// 浮层：隔一个空行贴在光标下方；下方放不下就同样隔一行翻到光标上方。
    /// 直接贴行会让浮层压着光标下一行的视线，边看候选边输入很挡眼。
    pub(super) fn render_completion_popup(
        &self,
        tab_id: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(state) = self
            .completion
            .as_ref()
            .filter(|state| state.tab_id == tab_id)
        else {
            return div().into_any_element();
        };
        let Some(view) = self.active_terminal_view() else {
            return div().into_any_element();
        };
        let pal = self.palette(cx);
        let terminal = view.read(cx).terminal().clone();
        let (left, top) = {
            let term = terminal.read(cx);
            let content = term.last_content();
            let bounds = content.terminal_bounds;
            let cell_w = bounds.cell_width.as_f32();
            let line_h = bounds.line_height.as_f32();
            let pane_w = bounds.bounds.size.width.as_f32();
            let pane_h = bounds.bounds.size.height.as_f32();
            let cursor = content.cursor.point;
            let content_h = state.items.len() as f32 * ROW_HEIGHT + FOOTER_HEIGHT + 12.0;
            let x = cursor.column.0 as f32 * cell_w;
            let left = x.min((pane_w - POPUP_WIDTH - 8.0).max(0.0));
            // 光标行的下缘在 (line+1) 行处，浮层顶边放到 (line+2) 行：
            // 中间空一整行，候选浮层不再压住光标正下方那行的视线。
            let below = (cursor.line.0 + 2) as f32 * line_h;
            let top = if below + content_h <= pane_h {
                below
            } else {
                (cursor.line.0 as f32 * line_h - content_h - line_h).max(0.0)
            };
            (px(left), px(top))
        };

        let mut rows = v_flex().gap(px(1.0)).py(px(2.0));
        for (slot, item) in state.items.iter().enumerate() {
            let selected = state.selected == Some(slot);
            // 选项候选补的就是它自己，第二列改放它来自哪条命令，免得两列重复；
            // 历史候选的名称就是整条命令，第二列再放一遍只是占地方。
            let detail = match item.kind {
                CompletionKind::Flag | CompletionKind::Path => item.note.as_str(),
                CompletionKind::History => "",
                _ => item.command.as_str(),
            };
            let badge = match item.kind {
                CompletionKind::Snippet | CompletionKind::Path => "",
                CompletionKind::Command => "内置",
                CompletionKind::Flag => "选项",
                CompletionKind::History => "历史",
            };
            rows = rows.child(
                h_flex()
                    .id(("completion-row", slot))
                    .w_full()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    // 选中行用主题强调色浅底 + 左侧强调条，在半透明浮层上依然醒目；
                    // 左边距相应减 2px，选中时文字不会左右跳动。
                    .when(selected, |this| {
                        this.bg(pal.accent.opacity(0.20))
                            .pl(px(6.0))
                            .border_l_2()
                            .border_color(pal.accent)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| this.pick_completion(slot, cx)),
                    )
                    .child({
                        // 历史候选的名称是整条命令行，可能长过浮层宽度：让它参与
                        // 收缩并省略，别的候选保持按名称宽度占位。
                        let name = div()
                            .text_sm()
                            .font_weight(FontWeight(600.0))
                            .text_color(pal.text)
                            .child(SharedString::from(item.name.clone()));
                        if item.kind == CompletionKind::History {
                            name.flex_1().min_w_0().text_ellipsis()
                        } else {
                            name.flex_shrink_0()
                        }
                    })
                    .when(!detail.is_empty(), |this| {
                        this.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(pal.muted)
                                .text_ellipsis()
                                .child(SharedString::from(detail.to_string())),
                        )
                    })
                    .when(!badge.is_empty(), |this| {
                        this.child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(pal.muted)
                                .child(crate::i18n::translate(cx, badge, &[])),
                        )
                    }),
            );
        }

        v_flex()
            .id("completion-popup")
            .absolute()
            .left(left)
            .top(top)
            .w(px(POPUP_WIDTH))
            .p_1()
            .rounded(px(6.0))
            .bg(pal.card_bg.opacity(self.terminal.completion_opacity))
            .shadow_md()
            .border_1()
            .border_color(pal.border)
            .child(rows)
            .child(
                div()
                    .px_2()
                    .py(px(2.0))
                    .text_xs()
                    .text_color(pal.muted)
                    .child(tr!(
                        cx,
                        "↑↓ 选择 · Tab 补全 · 回车执行输入或确认所选 · Esc 关闭"
                    )),
            )
            .into_any_element()
    }
}

/// 光标所在行、光标之前的字符（按列排序）。宽字符占两列，这里只取字符本身。
fn line_chars_before(content: &TerminalContent, line: i32, column: usize) -> Vec<char> {
    let mut cells: Vec<(usize, char)> = content
        .cells
        .iter()
        .filter(|indexed| indexed.point.line.0 == line && indexed.point.column.0 < column)
        .map(|indexed| (indexed.point.column.0, indexed.cell.c))
        .collect();
    cells.sort_by_key(|(column, _)| *column);
    cells.into_iter().map(|(_, ch)| ch).collect()
}
