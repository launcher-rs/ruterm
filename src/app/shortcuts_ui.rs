//! 设置页「快捷键」分页与改键逻辑：动作目录 → 录制控件 → 校验 → 重绑 + 持久化。
//!
//! 录制走 `intercept_keystrokes`（早于动作分发）：否则想把一个已被占用的组合
//! （如 `Ctrl+B`）录给别的动作时，会先触发旧动作而不是被录下。
//! 数据与绑定生成在 `crate::shortcuts`，这里只做界面状态、冲突提示与持久化。

use rgpui::components::hotkey_input::HotkeyValue;
use rgpui::components::hotkey_list_input::{HotkeyListInput, HotkeyListInputState};
use rgpui::prelude::*;
use rgpui::{
    AnyElement, Button, ButtonVariants, Context, Entity, IntoElement, Keystroke, ParentElement,
    SharedString, Styled, Window, div, h_flex, px, v_flex,
};

use crate::shortcuts::{self, ShortcutAction, ShortcutPrefs};
use crate::tr;

use super::*;

/// 存储串（ctrl-alt-b）→ 录制控件的值。
fn hotkey_of_key(key: &str) -> Option<HotkeyValue> {
    let keystroke = Keystroke::parse(key).ok()?;
    Some(HotkeyValue::new(keystroke.key, keystroke.modifiers))
}

/// 录制控件的值 → 存储串（与 `shortcuts::canonical_keystroke` 同一条规则）。
fn key_of_hotkey(hotkey: &HotkeyValue) -> String {
    let keystroke = Keystroke {
        modifiers: hotkey.modifiers,
        key: hotkey.key.clone(),
        key_char: None,
    };
    shortcuts::canonical_keystroke(&keystroke)
}

impl RuTermApp {
    /// 为动作目录里每个动作建一个录入控件（打开设置弹窗时调用，按当前生效键位预填）。
    pub(super) fn make_shortcut_inputs(
        prefs: &ShortcutPrefs,
        cx: &mut Context<Self>,
    ) -> Vec<Entity<HotkeyListInputState>> {
        ShortcutAction::ALL
            .iter()
            .map(|action| {
                let hotkeys: Vec<HotkeyValue> = prefs
                    .keys_for(*action)
                    .iter()
                    .filter_map(|key| hotkey_of_key(key))
                    .collect();
                cx.new(|cx| HotkeyListInputState::with_hotkeys(cx, hotkeys))
            })
            .collect()
    }

    /// 录制中按下组合键：校验格式 / 冲突 → 追加到控件 → 写回配置并立即重绑。
    pub(super) fn intercept_shortcut_capture(
        &mut self,
        event: &rgpui::KeystrokeEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((ix, input)) = self.settings.as_ref().and_then(|state| {
            state
                .shortcut_inputs
                .iter()
                .enumerate()
                .find(|(_, input)| input.read(cx).is_recording())
                .map(|(ix, input)| (ix, input.clone()))
        }) else {
            return;
        };
        let Some(action) = ShortcutAction::ALL.get(ix).copied() else {
            return;
        };
        let keystroke = event.keystroke.clone();
        // Esc 只结束录制，键位保持不变。
        if keystroke.key.eq_ignore_ascii_case("escape") {
            input.update(cx, |state, cx| {
                state.capture_keystroke(&keystroke, cx);
            });
            cx.stop_propagation();
            cx.notify();
            return;
        }
        // 纯修饰键：吞掉，继续等真正的组合键。
        if HotkeyValue::from_keystroke(&keystroke).is_none() {
            cx.stop_propagation();
            return;
        }
        let assignment: Result<(), SharedString> = match shortcuts::validate_keystroke(&keystroke) {
            Err(message) => Err(crate::i18n::translate(cx, &message, &[])),
            Ok(key) => {
                if let Some(owner) = self
                    .shortcuts
                    .owner_of(&key)
                    .filter(|owner| *owner != action)
                {
                    let label = crate::i18n::translate(cx, owner.label(), &[]);
                    Err(crate::i18n::translate(
                        cx,
                        "与「{label}」冲突",
                        &[("label", label.as_ref())],
                    ))
                } else if let Some(mac) = self
                    .macros
                    .iter()
                    .find(|mac| mac.trigger.as_deref() == Some(key.as_str()))
                {
                    let name = if mac.name.trim().is_empty() {
                        crate::i18n::translate(cx, "未命名宏", &[]).to_string()
                    } else {
                        mac.name.clone()
                    };
                    Err(crate::i18n::translate(
                        cx,
                        "与键宏「{name}」冲突",
                        &[("name", name.as_str())],
                    ))
                } else {
                    Ok(())
                }
            }
        };
        match assignment {
            Ok(()) => {
                // 交给控件完成追加（去重规则由控件统一处理），再把整表写回配置。
                input.update(cx, |state, cx| {
                    state.capture_keystroke(&keystroke, cx);
                });
                let keys: Vec<String> =
                    input.read(cx).hotkeys().iter().map(key_of_hotkey).collect();
                self.shortcuts.set_keys(action, keys);
                self.shortcuts_changed(cx);
            }
            Err(message) => {
                input.update(cx, |state, cx| state.stop_recording(cx));
                if let Some(state) = self.settings.as_mut() {
                    state.shortcut_error = Some(message);
                }
                cx.notify();
            }
        }
        cx.stop_propagation();
    }

    /// 控件里删掉某个键（点 ×）后的回调：整表同步回配置并立即生效。
    pub(super) fn on_shortcut_list_change(
        &mut self,
        action: ShortcutAction,
        hotkeys: Vec<HotkeyValue>,
        cx: &mut Context<Self>,
    ) {
        let keys = hotkeys.iter().map(key_of_hotkey).collect();
        self.shortcuts.set_keys(action, keys);
        self.shortcuts_changed(cx);
    }

    /// 单个动作恢复默认键位（并刷新分页里的录入控件）。
    pub(super) fn reset_shortcut(&mut self, action: ShortcutAction, cx: &mut Context<Self>) {
        self.shortcuts.reset(action);
        if let Some(ix) = ShortcutAction::ALL.iter().position(|item| *item == action)
            && let Some(input) = self
                .settings
                .as_ref()
                .and_then(|state| state.shortcut_inputs.get(ix))
                .cloned()
        {
            let hotkeys: Vec<HotkeyValue> = self
                .shortcuts
                .keys_for(action)
                .iter()
                .filter_map(|key| hotkey_of_key(key))
                .collect();
            input.update(cx, |state, cx| state.set_hotkeys(hotkeys, cx));
        }
        self.shortcuts_changed(cx);
    }

    /// 按当前生效键位刷新设置页里的录入控件（重置 / 库内值覆盖后用）。
    pub(super) fn refresh_shortcut_inputs(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.settings.as_ref() else {
            return;
        };
        for (ix, action) in ShortcutAction::ALL.iter().enumerate() {
            let Some(input) = state.shortcut_inputs.get(ix).cloned() else {
                continue;
            };
            let hotkeys: Vec<HotkeyValue> = self
                .shortcuts
                .keys_for(*action)
                .iter()
                .filter_map(|key| hotkey_of_key(key))
                .collect();
            input.update(cx, |state, cx| state.set_hotkeys(hotkeys, cx));
        }
    }

    /// 全部恢复默认。
    pub(super) fn reset_all_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.shortcuts.reset_all();
        self.refresh_shortcut_inputs(cx);
        self.shortcuts_changed(cx);
    }

    /// 配置改动后的统一收尾：清错误提示 → 重建 keymap → 落盘 → 重绘。
    fn shortcuts_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.settings.as_mut() {
            state.shortcut_error = None;
        }
        shortcuts::apply(cx, &self.shortcuts);
        crate::app::install_native_menus(cx);
        self.persist_shortcuts(cx);
        cx.notify();
    }

    /// 快捷键覆盖持久化：先写明文镜像（下次启动早期就能读到），有加密库时同步写库。
    pub(super) fn persist_shortcuts(&self, cx: &mut Context<Self>) {
        self.store.save_shortcuts_mirror(&self.shortcuts);
        let json = self.shortcuts.to_json();
        let Some(vault) = self.vault.clone() else {
            return;
        };
        cx.spawn(async move |_, _| {
            if let Err(error) = vault.set_setting("shortcuts", &json).await {
                log::warn!("写入库内快捷键偏好失败: {error}");
            }
        })
        .detach();
    }

    /// 「快捷键」分页：每个动作一行（名称 + 录制控件 + 恢复默认），改动立即生效。
    pub(super) fn render_shortcuts_tab(&self, pal: &Palette, cx: &Context<Self>) -> AnyElement {
        let Some(state) = self.settings.as_ref() else {
            return div().into_any_element();
        };
        let entity = cx.entity();
        let mut rows = Vec::new();
        for (ix, action) in ShortcutAction::ALL.iter().enumerate() {
            let action = *action;
            let Some(input) = state.shortcut_inputs.get(ix).cloned() else {
                continue;
            };
            let entity_change = entity.clone();
            let list_input = HotkeyListInput::new(input)
                .w_full()
                .placeholder(tr!(cx, "未绑定"))
                .recording_text(tr!(cx, "请按下组合键…"))
                .on_change(move |hotkeys, _window, cx| {
                    entity_change.update(cx, |this, cx| {
                        this.on_shortcut_list_change(action, hotkeys, cx)
                    });
                });
            let mut row = h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(140.0))
                        .flex_shrink_0()
                        .text_sm()
                        .child(crate::i18n::translate(cx, action.label(), &[])),
                )
                .child(div().flex_1().min_w_0().child(list_input));
            if !self.shortcuts.is_default(action) {
                row = row.child(
                    Button::new(format!("shortcut-reset-{}", action.id()))
                        .label(tr!(cx, "恢复默认"))
                        .ghost()
                        .compact()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reset_shortcut(action, cx);
                        })),
                );
            }
            rows.push(row);
        }
        let mut tab = v_flex()
            .id("settings-tab-shortcuts")
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(pal.muted)
                    .child(tr!(
                        cx,
                        "点击快捷键框后按下组合键即可录制；× 清空＝不绑键。纯 Ctrl+字母在终端聚焦时让位给 shell / tmux。"
                    )),
            )
            .children(rows);
        if let Some(error) = state.shortcut_error.clone() {
            tab = tab.child(div().text_xs().text_color(pal.danger).child(error));
        }
        tab.child(
            h_flex().w_full().justify_end().child(
                Button::new("shortcut-reset-all")
                    .label(tr!(cx, "全部恢复默认"))
                    .secondary()
                    .outline()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reset_all_shortcuts(cx);
                    })),
            ),
        )
        .into_any_element()
    }
}
