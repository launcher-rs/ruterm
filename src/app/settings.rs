//! //! 设置弹窗：分页导航与各分页（外观 / 状态栏 / 终端 / 会话）渲染，会话偏好持久化。

use rgpui::components::Select;
use rgpui::components::hotkey_list_input::HotkeyListInputState;
use rgpui::input_ui::{Input, InputContentType, InputEvent, InputState};
use rgpui::prelude::*;
use rgpui::{
    AnyElement, Button, ButtonVariants, Checkbox, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Point, ScrollHandle, ScrollableElement, SharedString,
    Slider, StatefulInteractiveElement, Styled, Window, div, h_flex, px, v_flex,
};

use crate::OpenSettings;
use crate::remote::Metric;
use crate::sessions::{ProxyChoice, ProxyConfig, ProxyKind, ProxyProfile};
use crate::tr;

use super::*;

/// 设置弹窗状态：主密码表单（含当前口令校验）与应用偏好。
pub(super) struct SettingsState {
    /// 当前分页（见 `SETTINGS_TAB_*`）。
    pub(super) tab: usize,
    /// 已是口令档时要求的"当前主密码"——应用可能在托盘里挂很久，
    /// 不验证就能换密钥等于没有锁。库未解锁时不显示。
    pub(super) current: Option<Entity<InputState>>,
    /// 新口令两栏：提交成功后连同输入一并丢弃，明文不留存界面里；
    /// 需要再改一次时点"更改主密码"重建输入框。
    pub(super) password: Option<Entity<InputState>>,
    pub(super) confirm: Option<Entity<InputState>>,
    pub(super) error: Option<SharedString>,
    pub(super) info: Option<SharedString>,
    /// 搬迁进行中：输入框与保存按钮禁用，避免重复触发。
    pub(super) busy: bool,
    /// 代理编辑态：None＝未在编辑，Some(0)＝新增代理，Some(id)＝编辑该代理档案。
    pub(super) proxy_editing: Option<i64>,
    /// 代理编辑表单当前选择的代理类型。
    pub(super) proxy_kind: ProxyKind,
    /// 待确认删除的代理档案 id：行内二次确认，避免一点就静默改掉主机路由。
    pub(super) proxy_confirm_delete: Option<i64>,
    /// 「快捷键」分页的录入控件，与 `crate::shortcuts::ShortcutAction::ALL` 按下标一一对应。
    pub(super) shortcut_inputs: Vec<Entity<HotkeyListInputState>>,
    /// 快捷键录入 / 冲突提示（已翻译文本）。
    pub(super) shortcut_error: Option<SharedString>,
    /// 内容区滚动句柄：切到代理整页编辑 / 返回列表时回到顶部，不保留旧滚动位置。
    pub(super) scroll: ScrollHandle,
}

/// 「设置 → 网络」代理管理器的编辑表单输入框（集中持有，跟随 app 生命周期）。
pub(super) struct NetworkInputs {
    pub(super) name: Entity<InputState>,
    pub(super) host: Entity<InputState>,
    pub(super) port: Entity<InputState>,
    pub(super) user: Entity<InputState>,
    pub(super) password: Entity<InputState>,
}

/// 主密码操作：设置 / 更换为口令派生密钥，或取消并换回系统凭据管理器密钥。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MasterPasswordAction {
    Set,
    Cancel,
}

/// 设置弹窗分页：凭据库与主密码。
pub(super) const SETTINGS_TAB_VAULT: usize = 0;
/// 设置弹窗分页：外观。
pub(super) const SETTINGS_TAB_APPEARANCE: usize = 1;
/// 设置弹窗分页：状态栏显示项。
pub(super) const SETTINGS_TAB_STATUS: usize = 2;
/// 设置弹窗分页：终端外观（字号 / 行高 / 配色方案）。
pub(super) const SETTINGS_TAB_TERMINAL: usize = 3;
/// 设置弹窗分页：会话行为（自动重连 / 连接超时）。
pub(super) const SETTINGS_TAB_SESSION: usize = 4;
/// 设置弹窗分页：检查更新（镜像开关与自定义前缀）。
pub(super) const SETTINGS_TAB_UPDATE: usize = 5;
/// 设置弹窗分页：网络（出站代理）。
pub(super) const SETTINGS_TAB_NETWORK: usize = 6;
/// 设置弹窗分页：快捷键。
pub(super) const SETTINGS_TAB_SHORTCUTS: usize = 7;

/// 设置弹窗固定宽高：切分页不重排，弹窗不随内容忽大忽小。
pub(super) const SETTINGS_DIALOG_W: f32 = 640.0;
pub(super) const SETTINGS_DIALOG_H: f32 = 470.0;
/// 内容区高度：弹窗高 − 上下内边距（20×2）− 标题行 − 两条间距 − 底部按钮行。
/// 超出部分由内容区自身滚动，不再把弹窗撑高。
pub(super) const SETTINGS_CONTENT_H: f32 = 352.0;
/// 左侧分页导航宽度。
pub(super) const SETTINGS_NAV_W: f32 = 148.0;

impl RuTermApp {
    /// 打开设置弹窗：主密码管理与主题偏好（主密码相关操作集中在设置里，
    /// 侧边栏只留入口）。
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_at(SETTINGS_TAB_VAULT, window, cx);
    }

    /// 打开设置弹窗并直接停在指定分页（标题栏菜单按入口意图分页）。
    pub(super) fn open_settings_at(
        &mut self,
        tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 库内偏好可能在上次打开之后才到达，先把自定义色、透明度滑块与镜像前缀回填。
        self.sync_custom_color_inputs(window, cx);
        self.sync_completion_opacity_slider(window, cx);
        self.sync_update_mirror_input(window, cx);
        self.sync_network_inputs(window, cx);
        if let Some(state) = self.settings.as_mut() {
            // 已开着：只换分页（搬迁途中锁住分页，避免切走看不到结果）。
            if !state.busy {
                state.tab = tab;
                cx.notify();
            }
            return;
        }
        let passphrase_mode = self.passphrase_backend;
        // 已是口令档且处于解锁状态：换密钥必须先证明知道当前主密码。
        let needs_current = passphrase_mode && self.vault.is_some();
        let current = needs_current
            .then(|| cx.new(|cx| InputState::new(window, cx).placeholder(tr!(cx, "当前主密码"))));
        let password = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::i18n::translate(
                cx,
                password_placeholder(passphrase_mode),
                &[],
            ))
        });
        let confirm = cx.new(|cx| InputState::new(window, cx).placeholder(tr!(cx, "再次输入确认")));
        // 任一输入框回车即保存，不必再点按钮。
        for input in [&password, &confirm].into_iter().chain(current.iter()) {
            cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                    this.apply_rekey(cx);
                }
            })
            .detach();
        }
        current
            .as_ref()
            .unwrap_or(&password)
            .update(cx, |state, cx| state.focus(window, cx));
        // 快捷键录入控件与动作目录一一对应；每次打开弹窗按当前生效键位重建。
        let shortcut_inputs = Self::make_shortcut_inputs(&self.shortcuts, cx);
        self.settings = Some(SettingsState {
            tab,
            current,
            password: Some(password),
            confirm: Some(confirm),
            error: None,
            info: None,
            busy: false,
            proxy_editing: None,
            proxy_kind: ProxyKind::Socks5,
            proxy_confirm_delete: None,
            shortcut_inputs,
            shortcut_error: None,
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    /// 切换设置弹窗分页；主密码搬迁途中锁住分页，免得用户切走看不到结果。
    pub(super) fn select_settings_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(state) = self.settings.as_mut() else {
            return;
        };
        if state.busy || state.tab == ix {
            return;
        }
        state.tab = ix;
        state.scroll.set_offset(Point::default());
        cx.notify();
    }

    /// 重建口令表单（成功回显后输入框已销毁，"更改主密码"再次开启）。
    pub(super) fn reopen_password_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .settings
            .as_ref()
            .is_some_and(|state| state.password.is_some())
        {
            return;
        }
        let passphrase_mode = self.passphrase_backend;
        let current = passphrase_mode
            .then(|| cx.new(|cx| InputState::new(window, cx).placeholder(tr!(cx, "当前主密码"))));
        let password = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::i18n::translate(
                cx,
                password_placeholder(passphrase_mode),
                &[],
            ))
        });
        let confirm = cx.new(|cx| InputState::new(window, cx).placeholder(tr!(cx, "再次输入确认")));
        for input in [&password, &confirm].into_iter().chain(current.iter()) {
            cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                    this.apply_rekey(cx);
                }
            })
            .detach();
        }
        let focus = current.as_ref().unwrap_or(&password).clone();
        if let Some(state) = self.settings.as_mut() {
            state.error = None;
            state.info = None;
            state.current = current;
            state.password = Some(password);
            state.confirm = Some(confirm);
        }
        focus.update(cx, |field, cx| field.focus(window, cx));
        cx.notify();
    }

    /// 关闭设置弹窗（搬迁进行中不许关闭，避免半途中止留下半套文件）。
    pub(super) fn close_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings.as_ref().is_some_and(|state| state.busy) {
            return;
        }
        self.settings = None;
        cx.notify();
    }

    /// Esc（SettingsDialog 上下文）：代理编辑页先退回网络列表，其余情况关闭设置弹窗。
    pub(super) fn close_settings_action(
        &mut self,
        _: &crate::CloseSettings,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .settings
            .as_ref()
            .is_some_and(|state| state.proxy_editing.is_some())
        {
            self.cancel_proxy_edit(cx);
        } else {
            self.close_settings(cx);
        }
    }

    /// Ctrl+, / 菜单项与 ⚙：打开设置弹窗。
    pub(super) fn open_settings_action(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings(window, cx);
    }

    /// 设置居中弹窗：左侧竖排分页导航（凭据库与主密码 / 外观 / 状态栏 / 终端 / 会话），右侧为当前分页内容。
    pub(super) fn render_settings_dialog(&self, cx: &Context<Self>) -> AnyElement {
        let pal = self.palette(cx);
        let Some(state) = self.settings.as_ref() else {
            return div().into_any_element();
        };
        let passphrase_mode = self.passphrase_backend;
        let unlocked = self.vault.is_some();
        let dark = cx.theme().is_dark();
        let body = match state.tab {
            SETTINGS_TAB_APPEARANCE => self.render_appearance_tab(&pal, dark, cx),
            SETTINGS_TAB_STATUS => self.render_status_tab(&pal, cx),
            SETTINGS_TAB_TERMINAL => self.render_terminal_tab(&pal, cx),
            SETTINGS_TAB_SESSION => self.render_session_tab(&pal, cx),
            SETTINGS_TAB_UPDATE => self.render_update_prefs_tab(&pal, cx),
            SETTINGS_TAB_NETWORK => self.render_network_prefs_tab(&pal, cx),
            SETTINGS_TAB_SHORTCUTS => self.render_shortcuts_tab(&pal, cx),
            _ => self.render_vault_tab(&pal, state, passphrase_mode, unlocked, cx),
        };
        let entity = cx.entity();
        let settings_scroll = state.scroll.clone();
        // 竖排分页条目：不套底色不描边，选中项靠左侧强调色竖条 + 粗体区分，
        // 未选中项只弱化文字色（竖条留空占位，文字位置不跳）。
        let tab_item =
            |id: &'static str, label: SharedString, ix: usize, entity: Entity<RuTermApp>| {
                let selected = state.tab == ix;
                h_flex()
                    .id(id)
                    .h(px(30.0))
                    .items_center()
                    .gap_2()
                    .pr_3()
                    .rounded(px(6.0))
                    .text_sm()
                    .text_color(if selected { pal.text } else { pal.muted })
                    .when(selected, |item| item.font_weight(FontWeight(600.0)))
                    .hover(|style| style.bg(pal.card_hover).text_color(pal.text))
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |this, cx| this.select_settings_tab(ix, cx));
                    })
                    .child(
                        div()
                            .w(px(2.0))
                            .h(px(16.0))
                            .flex_shrink_0()
                            .rounded(px(1.0))
                            .bg(if selected { pal.accent } else { pal.card_bg }),
                    )
                    .child(label)
            };
        v_flex()
            .id("settings-backdrop")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .items_center()
            .justify_center()
            .bg(rgpui::hsla(0.0, 0.0, 0.0, 0.45))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(
                v_flex()
                    .id("settings-dialog")
                    .key_context("SettingsDialog")
                    // 尺寸固定：切分页不再让弹窗忽大忽小，超出部分交给内容区滚动。
                    .w(px(SETTINGS_DIALOG_W))
                    .h(px(SETTINGS_DIALOG_H))
                    .flex_shrink_0()
                    .gap_3()
                    .p_5()
                    .overflow_hidden()
                    .rounded(px(8.0))
                    .bg(pal.card_bg)
                    .border_1()
                    .border_color(pal.border)
                    .shadow_md()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight(600.0))
                            .flex_shrink_0()
                            .child(tr!(cx, "设置")),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_stretch()
                            .gap_4()
                            .child(
                                v_flex()
                                    .w(px(SETTINGS_NAV_W))
                                    .flex_shrink_0()
                                    .gap_1()
                                    .child(tab_item(
                                        "settings-tab-vault",
                                        tr!(cx, "凭据库与主密码"),
                                        SETTINGS_TAB_VAULT,
                                        entity.clone(),
                                    ))
                                    .child(tab_item(
                                        "settings-tab-appearance",
                                        tr!(cx, "外观"),
                                        SETTINGS_TAB_APPEARANCE,
                                        entity.clone(),
                                    ))
                                    .child(tab_item(
                                        "settings-tab-status",
                                        tr!(cx, "状态栏"),
                                        SETTINGS_TAB_STATUS,
                                        entity.clone(),
                                    ))
                                    .child(tab_item(
                                        "settings-tab-terminal",
                                        tr!(cx, "终端"),
                                        SETTINGS_TAB_TERMINAL,
                                        entity.clone(),
                                    ))
                                    .child(tab_item(
                                        "settings-tab-session",
                                        tr!(cx, "会话"),
                                        SETTINGS_TAB_SESSION,
                                        entity.clone(),
                                    ))
                                    .child(tab_item(
                                        "settings-tab-update",
                                        tr!(cx, "更新"),
                                        SETTINGS_TAB_UPDATE,
                                        entity.clone(),
                                    ))
                                    .child(tab_item(
                                        "settings-tab-network",
                                        tr!(cx, "网络"),
                                        SETTINGS_TAB_NETWORK,
                                        entity.clone(),
                                    ))
                                    .child(tab_item(
                                        "settings-tab-shortcuts",
                                        tr!(cx, "快捷键"),
                                        SETTINGS_TAB_SHORTCUTS,
                                        entity,
                                    )),
                            )
                            // 导航与内容之间只留一条分隔线，不再各套一个框。
                            .child(div().w(px(1.0)).flex_shrink_0().bg(pal.border))
                            .child(
                                v_flex()
                                    .id("settings-content")
                                    .flex_1()
                                    .min_w_0()
                                    // 显式定高：滚动容器要有确定边界，否则内容只会溢出被裁。
                                    .h(px(SETTINGS_CONTENT_H))
                                    .pl_5()
                                    .track_scroll(&settings_scroll)
                                    .overflow_y_scrollbar()
                                    .child(body),
                            ),
                    )
                    .child(
                        h_flex().flex_shrink_0().gap_2().justify_end().child(
                            Button::new("settings-close")
                                .label(tr!(cx, "关闭"))
                                .secondary()
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_settings(cx);
                                })),
                        ),
                    ),
            )
            .into_any_element()
    }

    /// 「外观」分页：界面配色（预设色卡 + 明暗快捷开关）与界面语言。
    pub(super) fn render_appearance_tab(
        &self,
        pal: &Palette,
        dark: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let locale = crate::i18n::current_locale(cx);
        let current_key = appearance::ui_theme_key(cx);
        let current_label = match current_key.as_str() {
            "light" => tr!(cx, "亮色"),
            "dark" => tr!(cx, "暗色"),
            _ => SharedString::from(cx.theme().theme_name().to_string()),
        };
        let mut rows = Vec::new();
        for pair in appearance::UI_THEME_PRESETS.chunks(2) {
            let mut row = h_flex().w_full().gap_2();
            for key in pair {
                let active = current_key == *key;
                let (bg, accent, fg) = appearance::ui_theme_swatches(cx, key);
                let text: SharedString = match *key {
                    "dark" => tr!(cx, "默认暗色"),
                    "light" => tr!(cx, "默认亮色"),
                    other => SharedString::from(other.to_string()),
                };
                let dot = |color: Hsla| {
                    div()
                        .size(px(10.0))
                        .rounded_full()
                        .bg(color)
                        .border_1()
                        .border_color(pal.border)
                };
                let mut item = h_flex()
                    .id(SharedString::from(format!("settings-ui-theme-{key}")))
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .px_2()
                    .py_1()
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(if active { pal.accent } else { pal.border })
                    .bg(if active { pal.segment_bg } else { pal.card_bg })
                    .cursor_pointer()
                    .hover(|style| style.bg(pal.card_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_ui_theme(key, window, cx);
                    }));
                item = item
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap_1()
                            .child(dot(bg))
                            .child(dot(accent))
                            .child(dot(fg)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_ellipsis()
                            .child(text),
                    );
                row = row.child(item);
            }
            if pair.len() == 1 {
                row = row.child(div().flex_1());
            }
            rows.push(row);
        }
        v_flex()
            .id("settings-tab-appearance")
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(pal.muted)
                    .child(tr!(cx, "点击配色立即整套换色并写入凭据库，下次启动沿用。")),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().text_sm().text_color(pal.muted).child(tr!(
                        cx,
                        "当前主题：{theme}",
                        theme = current_label
                    )))
                    .child(
                        Button::new("settings-toggle-theme")
                            .label(if dark {
                                tr!(cx, "切换到亮色")
                            } else {
                                tr!(cx, "切换到暗色")
                            })
                            .secondary()
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_theme(window, cx);
                            })),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(pal.muted)
                            .child(tr!(cx, "界面配色")),
                    )
                    .children(rows),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .text_color(pal.muted)
                            .child(tr!(cx, "界面语言")),
                    )
                    // 语言名恒用该语言本身书写，切过去之后才认得出这是刚才点的语言。
                    .children(crate::i18n::LANGUAGES.iter().map(|(code, native_name)| {
                        let on = *code == locale;
                        let button =
                            Button::new(format!("settings-locale-{code}")).label(*native_name);
                        let button = if on {
                            button.primary()
                        } else {
                            button.secondary().outline()
                        };
                        button.on_click(cx.listener(move |this, _, _, cx| {
                            this.apply_language(code, cx);
                        }))
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(pal.muted)
                            .child(tr!(cx, "立即生效；菜单与面板即刻改用该语言")),
                    ),
            )
            .into_any_element()
    }

    /// 「状态栏」分页：勾选底部状态栏要显示哪些条目，改动即时生效并写入凭据库。
    pub(super) fn render_status_tab(&self, pal: &Palette, cx: &Context<Self>) -> AnyElement {
        let entity = cx.entity();
        let row =
            |id: String, label: String, on: bool, pref: StatusPref, entity: Entity<RuTermApp>| {
                Checkbox::new(id)
                    .label(label)
                    .checked(on)
                    .on_change(move |value, _window, cx| {
                        entity.update(cx, |this, cx| this.set_status_pref(pref, value, cx));
                    })
            };
        let mut metrics = Vec::new();
        for metric in Metric::ALL {
            metrics.push(row(
                format!("status-{}", metric.id()),
                crate::i18n::translate(cx, metric.label(), &[]).to_string(),
                self.status_bar.metric_on(metric),
                StatusPref::Metric(metric),
                entity.clone(),
            ));
        }
        let mut readouts = Vec::new();
        for key in ReadoutKey::ALL {
            readouts.push(row(
                format!("status-readout-{}", key.id()),
                crate::i18n::translate(cx, key.label(), &[]).to_string(),
                self.status_bar.readout.on(key),
                StatusPref::Readout(key),
                entity.clone(),
            ));
        }
        v_flex()
            .id("settings-tab-status")
            .gap_3()
            .child(div().text_sm().text_color(pal.muted).child(tr!(
                cx,
                "勾选底部状态栏要显示的条目，取消勾选即隐藏；改动立即生效并写入凭据库。"
            )))
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(pal.muted)
                            .child(tr!(cx, "会话信息")),
                    )
                    .child(row(
                        "status-addr".into(),
                        tr!(cx, "连接地址（user@host:port）").to_string(),
                        self.status_bar.addr,
                        StatusPref::Addr,
                        entity.clone(),
                    ))
                    .child(row(
                        "status-auth".into(),
                        tr!(cx, "认证方式").to_string(),
                        self.status_bar.auth,
                        StatusPref::Auth,
                        entity.clone(),
                    )),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().text_color(pal.muted).child(tr!(
                        cx,
                        "远程主机信息（连接后经 exec 探测取得，远端没探到的项自动不显示）"
                    )))
                    .children(metrics),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().text_color(pal.muted).child(tr!(
                        cx,
                        "终端状态（读自活动终端，本地终端与远程会话都适用）"
                    )))
                    .children(readouts),
            )
            .into_any_element()
    }

    /// 「终端」分页：字号、行高与配色方案，改动即刻刷到所有已开终端并写入凭据库。
    pub(super) fn render_terminal_tab(&self, pal: &Palette, cx: &Context<Self>) -> AnyElement {
        let entity = cx.entity();
        let themes = Self::terminal_themes(cx);
        let theme_index = themes
            .iter()
            .position(|name| *name == self.terminal.theme)
            .unwrap_or(0);
        // 步进按钮：− / + 各一档，值显示在中间，比数字框少一层提交路径。
        let row = |label: SharedString, value: String, minus, plus| {
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .w(px(72.0))
                        .text_sm()
                        .text_color(pal.muted)
                        .child(label),
                )
                .child(minus)
                .child(
                    div()
                        .w(px(64.0))
                        .text_center()
                        .text_sm()
                        .flex_shrink_0()
                        .child(value),
                )
                .child(plus)
        };
        v_flex()
            .id("settings-tab-terminal")
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(pal.muted)
                    .child(tr!(cx, "终端外观只影响会话终端（界面主题在「外观」分页里），改动立即生效并写入凭据库。")),
            )
            .child(row(
                tr!(cx, "字号"),
                format!("{} px", self.terminal.font_size as i32),
                stepper(
                    "terminal-font-minus",
                    "−",
                    cx.listener(|this, _, _, cx| this.nudge_font_size(-1, cx)),
                ),
                stepper(
                    "terminal-font-plus",
                    "+",
                    cx.listener(|this, _, _, cx| this.nudge_font_size(1, cx)),
                ),
            ))
            .child(row(
                tr!(cx, "行高"),
                format!("{:.1}", self.terminal.line_height),
                stepper(
                    "terminal-line-minus",
                    "−",
                    cx.listener(|this, _, _, cx| this.nudge_line_height(-1, cx)),
                ),
                stepper(
                    "terminal-line-plus",
                    "+",
                    cx.listener(|this, _, _, cx| this.nudge_line_height(1, cx)),
                ),
            ))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(px(72.0))
                            .text_sm()
                            .text_color(pal.muted)
                            .child(tr!(cx, "配色方案")),
                    )
                    .child({
                        let options = themes.clone();
                        Select::new(themes)
                            .id("terminal-theme")
                            .selected(Some(theme_index))
                            .w(px(200.0))
                            .on_change(move |index, _name, _window, cx| {
                                let Some(name) = options.get(index).cloned() else {
                                    return;
                                };
                                let entity = entity.clone();
                                entity.update(cx, |this, cx| {
                                    this.set_terminal_theme(&name, cx);
                                });
                            })
                    }),
            )
            .when(self.terminal.theme == TERMINAL_THEME_CUSTOM, |this| {
                this.child(self.render_custom_colors(pal, cx))
            })
            .child(div().mt_2().h(px(1.0)).w_full().bg(pal.border))
            .child({
                let entity = cx.entity();
                Checkbox::new("terminal-inline-completion")
                    .label(tr!(cx, "终端内自动补全"))
                    .checked(self.terminal.inline_completion)
                    .on_change(move |value, _window, cx| {
                        entity.update(cx, |this, cx| this.set_inline_completion(value, cx));
                    })
            })
            .child(
                div()
                    .text_xs()
                    .text_color(pal.muted)
                    .child(tr!(cx, "输入命令时自动弹出片段候选：↑↓ 选择、Tab 补全；未选候选时回车执行输入内容，选中候选后回车确认；补全只替换正在输入的那个词。关闭后按键完全交给 shell。")),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(px(104.0))
                            .flex_shrink_0()
                            .text_sm()
                            .text_color(pal.muted)
                            .child(tr!(cx, "补全浮层透明度")),
                    )
                    .child(
                        Slider::new(&self.completion_opacity_slider)
                            .horizontal()
                            .w(px(180.0))
                            .h(px(20.0))
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .w(px(40.0))
                            .flex_shrink_0()
                            .text_sm()
                            .text_color(pal.accent)
                            .child(format!(
                                "{}%",
                                (self.terminal.completion_opacity * 100.0).round() as i32
                            )),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(pal.muted)
                    .child(tr!(cx, "数值越小越透明，可透出终端内容；选中候选用主题强调色高亮。")),
            )
            .child({
                let entity = cx.entity();
                Checkbox::new("terminal-shell-integration")
                    .label(tr!(cx, "让远端 shell 上报当前目录"))
                    .checked(self.terminal.shell_integration)
                    .on_change(move |value, _window, cx| {
                        entity.update(cx, |this, cx| this.set_shell_integration(value, cx));
                    })
            })
            .child(
                div()
                    .text_xs()
                    .text_color(pal.muted)
                    .child(tr!(cx, "默认关闭。启用后，连接 bash / zsh 时会向远端 shell 输入一条提示符钩子命令，用 OSC 7 上报 $PWD；文件面板的「定位 / 跟随」据此跳到终端所在目录。关掉或换成别的 shell 时，仍按命令行里的 cd 猜测目录。改动只对之后建立的会话生效。")),
            )
            .child(self.render_local_shell_row(pal, cx))
            .child(
                div()
                    .text_xs()
                    .text_color(pal.muted)
                    .child(tr!(
                        cx,
                        "「一键扫描」会实际调用 wsl.exe 列出 WSL 发行版，故放在按钮后面而不是启动时；扫描结果列在{side}「本地终端」分组里，点一下即开对应终端。",
                        side = tr!(cx, "左侧")
                    )),
            )
            .into_any_element()
    }

    /// 自定义 16 色编辑器：前景 / 背景两行，下面 8 行「普通 | 明亮」同色成对。
    /// 输入框只认 `#RGB` / `#RRGGBB`，非法内容不提交，色块保持上一个有效颜色。
    pub(super) fn render_custom_colors(&self, pal: &Palette, cx: &Context<Self>) -> AnyElement {
        let colors = &self.terminal.custom;
        // 单个色块 + 输入框；下标按 `TerminalColors` 字段序列取。
        let cell = |index: usize| {
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .size(px(14.0))
                        .flex_shrink_0()
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(pal.border)
                        .bg(hex_to_hsla(colors.hex_field(index)).unwrap_or(pal.border)),
                )
                .child(styled_input(Input::new(&self.custom_color_inputs[index]), pal).w(px(90.0)))
        };
        let labeled = |label: SharedString, index: usize| {
            h_flex()
                .w(px(150.0))
                .gap_1()
                .items_center()
                .child(
                    div()
                        .w(px(32.0))
                        .text_sm()
                        .text_color(pal.muted)
                        .child(label),
                )
                .child(cell(index))
        };
        let mut grid = v_flex().gap_1().child(
            h_flex()
                .gap_3()
                .child(labeled(tr!(cx, "前景"), 0))
                .child(labeled(tr!(cx, "背景"), 1)),
        );
        for (i, name) in ANSI_COLOR_NAMES.iter().enumerate().take(8) {
            grid = grid.child(
                h_flex()
                    .gap_3()
                    .child(labeled(SharedString::from(*name), CUSTOM_ANSI_BASE + i))
                    .child(labeled(SharedString::from(*name), CUSTOM_BRIGHT_BASE + i)),
            );
        }
        v_flex()
            .gap_2()
            .rounded(px(6.0))
            .border_1()
            .border_color(pal.border)
            .p_3()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(pal.text)
                            .child(tr!(cx, "自定义 16 色（左列普通 · 右列明亮）")),
                    )
                    .child(
                        Button::new("terminal-custom-reset")
                            .label(tr!(cx, "恢复 One Dark"))
                            .secondary()
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reset_custom_colors(window, cx);
                            })),
                    ),
            )
            .child(grid)
            .child(div().text_xs().text_color(pal.muted).child(tr!(
                cx,
                "输入 #RGB 或 #RRGGBB，回车前即生效；格式不合法时保持上一个有效颜色。"
            )))
            .into_any_element()
    }

    /// 「会话」分页：断线自动重连与连接超时，改动即时生效并写入凭据库。
    pub(super) fn render_session_tab(&self, pal: &Palette, cx: &Context<Self>) -> AnyElement {
        let auto = cx.entity();
        let tray = cx.entity();
        v_flex()
            .id("settings-tab-session")
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(pal.muted)
                    .child(tr!(cx, "连接意外中断（断网、服务端掉线）后自动重建 SSH 会话；远端主动 exit 不触发自动重连。")),
            )
            .child(
                Checkbox::new("session-auto-reconnect")
                    .label(tr!(cx, "断线后自动重连"))
                    .checked(self.session_prefs.auto_reconnect)
                    .on_change(move |value, _window, cx| {
                        auto.update(cx, |this, cx| this.set_auto_reconnect(value, cx));
                    }),
            )
            .child(div().text_xs().text_color(pal.muted).child(tr!(
                cx,
                "首次连接就失败（地址写错、端口不通）不自动重试；断线后最多连续重试 {max} 次，退避 1 / 2 / 5 / 10 / 20 秒，会话稳定运行 30 秒后重新计数。等待期间可在横幅里取消或按回车立即重连。",
                max = AUTO_RECONNECT_MAX
            )))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(px(72.0))
                            .text_sm()
                            .text_color(pal.muted)
                            .child(tr!(cx, "连接超时")),
                    )
                    .child(stepper(
                        "session-timeout-minus",
                        "−",
                        cx.listener(|this, _, _, cx| this.nudge_connect_timeout(-1, cx)),
                    ))
                    .child(
                        div()
                            .w(px(64.0))
                            .text_center()
                            .text_sm()
                            .flex_shrink_0()
                            .child(tr!(
                                cx,
                                "{seconds} 秒",
                                seconds = self.session_prefs.connect_timeout
                            )),
                    )
                    .child(stepper(
                        "session-timeout-plus",
                        "+",
                        cx.listener(|this, _, _, cx| this.nudge_connect_timeout(1, cx)),
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(pal.muted)
                    .child(tr!(cx, "超时覆盖 DNS、TCP、握手、认证与开启 shell 的全过程；超时即结束本次尝试并报「连接超时」。")),
            )
            .child(div().mt_2().h(px(1.0)).w_full().bg(pal.border))
            .child({
                let logging = cx.entity();
                Checkbox::new("session-log")
                    .label(tr!(cx, "会话日志"))
                    .checked(self.session_prefs.session_log)
                    .on_change(move |value, _window, cx| {
                        logging.update(cx, |this, cx| {
                            let mut prefs = this.session_prefs.clone();
                            prefs.session_log = value;
                            this.set_session_prefs(prefs, cx);
                        });
                    })
            })
            .child(
                div()
                    .text_xs()
                    .text_color(pal.muted)
                    .child(tr!(cx, "把远程会话里远端返回的字节原样记到数据目录 logs/ 下（一个会话一个文件，文件名时间为 UTC）。只记下行输出，上行按键（含密码输入）绝不落盘。改动只对之后建立的会话生效。")),
            )
            .child({
                let opening = cx.entity();
                Button::new("session-log-open-dir")
                    .label(tr!(cx, "打开日志文件夹"))
                    .on_click(move |_, _window, cx| {
                        opening.update(cx, |this, cx| this.open_session_logs_dir(cx));
                    })
            })
            .child(div().mt_2().h(px(1.0)).w_full().bg(pal.border))
            .child(
                Checkbox::new("session-tray")
                    .label(tr!(cx, "启用系统托盘"))
                    .checked(crate::tray_enabled())
                    .on_change(move |value, _window, cx| {
                        tray.update(cx, |this, cx| this.set_tray_enabled(value, cx));
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(pal.muted)
                    .child(tr!(cx, "开启后关闭窗口会隐藏到托盘，会话在后台保活；关闭（默认）则关窗直接退出。运行中关闭图标要等下次启动才完全移除。")),
            )
            .into_any_element()
    }

    /// 会话行为改动：记账 → 持久化（库内优先，降级时写 settings.json）。
    pub(super) fn set_session_prefs(&mut self, mut prefs: SessionPrefs, cx: &mut Context<Self>) {
        prefs.clamp();
        if prefs == self.session_prefs {
            return;
        }
        self.session_prefs = prefs;
        cx.notify();
        self.persist_session(cx);
    }

    /// 开关断线自动重连。
    pub(super) fn set_auto_reconnect(&mut self, auto_reconnect: bool, cx: &mut Context<Self>) {
        let mut prefs = self.session_prefs.clone();
        prefs.auto_reconnect = auto_reconnect;
        self.set_session_prefs(prefs, cx);
    }

    /// 连接超时增减一档。
    pub(super) fn nudge_connect_timeout(&mut self, steps: i32, cx: &mut Context<Self>) {
        let mut prefs = self.session_prefs.clone();
        prefs.nudge_connect_timeout(steps);
        self.set_session_prefs(prefs, cx);
    }

    /// 打开会话日志目录（设置「会话」分页按钮）。目录不存在时先建出来，
    /// 免得系统打开器报路径无效；日志关闭时目录可能尚未存在。
    pub(super) fn open_session_logs_dir(&self, cx: &mut Context<Self>) {
        let dir = crate::session::session_log::logs_dir(&self.mode);
        if let Err(error) = std::fs::create_dir_all(&dir) {
            log::warn!("创建会话日志目录失败: {error}");
        }
        super::files::open_path_with_default(&dir);
        cx.notify();
    }

    /// 开关系统托盘：立即创建 / 置空图标并写启动设置。
    ///
    /// 托盘必须在建窗前决定，所以进 settings.json 而不是库内 `settings` 表；
    /// win32 后端没有删除图标的接口，运行中关闭只是把图标置空，完整移除靠下次启动。
    pub(super) fn set_tray_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if crate::tray_enabled() == enabled {
            return;
        }
        crate::TRAY_ENABLED.store(enabled, std::sync::atomic::Ordering::Relaxed);
        self.store.save_tray(enabled);
        if let Some(vault) = self.vault.clone() {
            let value = if enabled { "1" } else { "0" };
            cx.spawn(async move |_, _| {
                if let Err(error) = vault.set_setting("tray", value).await {
                    log::warn!("写入库内托盘偏好失败: {error}");
                }
            })
            .detach();
        }
        if enabled {
            cx.set_tray_icon(Some(crate::TRAY_ICON));
            self.sync_tray(cx);
            self.status = tr!(cx, "已启用系统托盘：关闭窗口将隐藏到托盘");
        } else {
            cx.set_tray_icon(None);
            self.status = tr!(
                cx,
                "已关闭系统托盘：之后关窗直接退出，图标在下次启动时完全移除"
            );
        }
        cx.notify();
    }

    /// 会话行为偏好落库；加密库不可用时退回旧 settings.json。
    pub(super) fn persist_session(&self, cx: &mut Context<Self>) {
        let json = self.session_prefs.to_json();
        let Some(vault) = self.vault.clone() else {
            self.store.save_session(&json);
            return;
        };
        cx.spawn(async move |_, _| {
            if let Err(error) = vault.set_setting("session", &json).await {
                log::warn!("写入库内会话偏好失败: {error}");
            }
        })
        .detach();
    }

    /// 确保代理编辑表单输入框存在；未在编辑时回填当前默认代理（没有则清空）。
    pub(super) fn sync_network_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.network_inputs.is_none() {
            let inputs = NetworkInputs {
                name: cx.new(|cx| {
                    InputState::new(window, cx).placeholder(tr!(cx, "代理名称（如：公司代理）"))
                }),
                host: cx.new(|cx| InputState::new(window, cx).placeholder(tr!(cx, "代理主机"))),
                port: cx.new(|cx| InputState::new(window, cx).placeholder("1080")),
                user: cx.new(|cx| InputState::new(window, cx).placeholder(tr!(cx, "可选"))),
                password: cx.new(|cx| InputState::new(window, cx).placeholder(tr!(cx, "可选"))),
            };
            self.network_inputs = Some(inputs);
        }
        // 正在编辑某个代理档案时不覆盖用户输入；否则按当前默认代理回填。
        if self
            .settings
            .as_ref()
            .is_some_and(|state| state.proxy_editing.is_some())
        {
            return;
        }
        let profile = self.network_prefs.default_profile().cloned();
        self.fill_proxy_inputs(profile.as_ref(), window, cx);
    }

    /// 把一条代理档案（None 表示空白新建）填进编辑表单。
    fn fill_proxy_inputs(
        &mut self,
        profile: Option<&ProxyProfile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = profile
            .map(|profile| profile.name.clone())
            .unwrap_or_default();
        let host = profile
            .map(|profile| profile.host.clone())
            .unwrap_or_default();
        let port = profile
            .map(|profile| {
                if profile.port == 0 {
                    String::new()
                } else {
                    profile.port.to_string()
                }
            })
            .unwrap_or_default();
        let user = profile
            .map(|profile| profile.username.clone())
            .unwrap_or_default();
        let password = profile
            .map(|profile| profile.password.clone())
            .unwrap_or_default();
        if let Some(inputs) = &self.network_inputs {
            let fields = [
                (&inputs.name, name),
                (&inputs.host, host),
                (&inputs.port, port),
                (&inputs.user, user),
                (&inputs.password, password),
            ];
            for (input, value) in fields {
                input.update(cx, |state, cx| {
                    if state.value().as_ref() != value.as_str() {
                        state.set_value(value, window, cx);
                    }
                });
            }
        }
    }

    /// 开始新增代理档案：清空编辑表单并默认 SOCKS5。
    pub(super) fn start_proxy_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.settings.as_mut() {
            state.proxy_editing = Some(0);
            state.proxy_kind = ProxyKind::Socks5;
            state.error = None;
            state.info = None;
            state.scroll.set_offset(Point::default());
        }
        self.fill_proxy_inputs(None, window, cx);
        if let Some(inputs) = &self.network_inputs {
            inputs.name.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    /// 开始编辑已有代理档案。
    pub(super) fn start_proxy_edit(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self.network_prefs.profile(id).cloned() else {
            return;
        };
        if let Some(state) = self.settings.as_mut() {
            state.proxy_editing = Some(id);
            state.proxy_kind = profile.kind;
            state.error = None;
            state.info = None;
            state.scroll.set_offset(Point::default());
        }
        self.fill_proxy_inputs(Some(&profile), window, cx);
        if let Some(inputs) = &self.network_inputs {
            inputs.name.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    /// 退出代理编辑态（取消）。
    pub(super) fn cancel_proxy_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.settings.as_mut() {
            state.proxy_editing = None;
            state.error = None;
            state.info = None;
            state.scroll.set_offset(Point::default());
        }
        cx.notify();
    }

    /// 代理编辑表单里切换类型：端口框为空时预填该类型的默认端口。
    pub(super) fn set_proxy_edit_kind(
        &mut self,
        kind: ProxyKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.settings.as_mut() else {
            return;
        };
        if state.proxy_kind == kind {
            return;
        }
        state.proxy_kind = kind;
        let default_port = kind.default_port().to_string();
        if let Some(inputs) = &self.network_inputs {
            inputs.port.update(cx, |input, cx| {
                if input.value().is_empty() {
                    input.set_value(default_port, window, cx);
                }
            });
        }
        cx.notify();
    }

    /// 保存代理档案：新增或原位更新，写回网络偏好。
    pub(super) fn save_proxy_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inputs) = self.network_inputs.as_ref() else {
            return;
        };
        let kind = self
            .settings
            .as_ref()
            .map(|state| state.proxy_kind)
            .unwrap_or_default();
        let editing = self.settings.as_ref().and_then(|state| state.proxy_editing);
        let host = inputs.host.read(cx).value().trim().to_string();
        let port_text = inputs.port.read(cx).value().trim().to_string();
        let port = if port_text.is_empty() {
            kind.default_port()
        } else {
            match port_text.parse::<u16>() {
                Ok(port) if port != 0 => port,
                _ => {
                    if let Some(state) = self.settings.as_mut() {
                        state.error = Some(tr!(
                            cx,
                            "端口「{port}」无效（应为 1-65535 的数字）",
                            port = port_text
                        ));
                    }
                    cx.notify();
                    return;
                }
            }
        };
        if host.is_empty() {
            if let Some(state) = self.settings.as_mut() {
                state.error = Some(tr!(cx, "请填写代理主机"));
            }
            cx.notify();
            return;
        }
        let mut name = inputs.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            name = format!("{} {host}:{port}", kind.label());
        }
        let username = inputs.user.read(cx).value().trim().to_string();
        let password = inputs.password.read(cx).value().to_string();
        let mut prefs = self.network_prefs.clone();
        match editing {
            Some(id) if id != 0 => {
                if let Some(profile) = prefs.proxies.iter_mut().find(|p| p.id == id) {
                    profile.name = name;
                    profile.kind = kind;
                    profile.host = host;
                    profile.port = port;
                    profile.username = username;
                    profile.password = password;
                }
            }
            _ => {
                let id = prefs.next_id();
                prefs.proxies.push(ProxyProfile {
                    id,
                    name,
                    kind,
                    host,
                    port,
                    username,
                    password,
                });
            }
        }
        self.network_prefs = prefs;
        if let Some(state) = self.settings.as_mut() {
            state.proxy_editing = None;
            state.error = None;
            state.info = None;
            state.scroll.set_offset(Point::default());
        }
        // 规范化端口显示（空端口按默认端口补全）。
        let normalized = port.to_string();
        inputs.port.update(cx, |input, cx| {
            if input.value().as_ref() != normalized.as_str() {
                input.set_value(normalized, window, cx);
            }
        });
        cx.notify();
        self.persist_network_prefs(cx);
    }

    /// 请求删除代理档案：先进二次确认态，明说会影响哪些主机的路由。
    pub(super) fn ask_delete_proxy(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.network_prefs.profile(id).is_none() {
            return;
        }
        if let Some(state) = self.settings.as_mut() {
            state.proxy_confirm_delete = Some(id);
            state.error = None;
        }
        cx.notify();
    }

    /// 取消删除代理档案。
    pub(super) fn cancel_delete_proxy(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.settings.as_mut() {
            state.proxy_confirm_delete = None;
        }
        cx.notify();
    }

    /// 确认删除代理档案（行内二次确认后调用）。
    pub(super) fn confirm_delete_proxy(&mut self, id: i64, cx: &mut Context<Self>) {
        if let Some(state) = self.settings.as_mut()
            && state.proxy_confirm_delete == Some(id)
        {
            state.proxy_confirm_delete = None;
        }
        self.delete_proxy_profile(id, cx);
    }

    /// 删除代理档案：清掉默认选择，把指向它的主机重置为「跟随默认」，
    /// 并同步清掉表单里尚未保存的引用，避免界面显示与实际保存不一致。
    pub(super) fn delete_proxy_profile(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(removed) = self.network_prefs.remove_profile(id) else {
            return;
        };
        let removed_name = removed.display_name();
        let affected: Vec<HostConfig> = self
            .hosts
            .iter()
            .filter(|host| {
                matches!(host.extras.proxy, Some(ProxyChoice::Profile(profile)) if profile == id)
            })
            .cloned()
            .collect();
        let affected_count = affected.len();
        for mut host in affected {
            if let Some(current) = self.hosts.iter_mut().find(|item| item.id == host.id) {
                current.extras.proxy = None;
                host = current.clone();
            }
            self.persist_host(&host, cx);
            self.note_host_extras(&host, cx);
        }
        // 正开着的编辑表单若选的就是这个档案：回退为跟随默认，预览与保存保持一致。
        if let Some(form) = self.new_host.as_mut()
            && matches!(form.proxy_choice, ProxyChoice::Profile(profile) if profile == id)
        {
            form.proxy_choice = ProxyChoice::Inherit;
        }
        if let Some(state) = self.settings.as_mut() {
            if state.proxy_editing == Some(id) {
                state.proxy_editing = None;
            }
            if state.proxy_confirm_delete == Some(id) {
                state.proxy_confirm_delete = None;
            }
        }
        self.status = if affected_count > 0 {
            tr!(
                cx,
                "已删除代理「{name}」，{count} 台主机改为跟随默认代理",
                name = removed_name,
                count = affected_count
            )
        } else {
            tr!(cx, "已删除代理「{name}」", name = removed_name)
        };
        cx.notify();
        self.persist_network_prefs(cx);
    }

    /// 设置 / 取消默认代理（None＝默认直连）。
    pub(super) fn set_default_proxy(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        let id = id.filter(|id| self.network_prefs.profile(*id).is_some());
        if self.network_prefs.default_proxy == id {
            return;
        }
        self.network_prefs.default_proxy = id;
        cx.notify();
        self.persist_network_prefs(cx);
    }

    /// 把旧版主机内联代理配置并入代理管理器（已存在相同配置则复用），返回档案 id。
    pub(super) fn ensure_proxy_profile(
        &mut self,
        name_hint: &str,
        config: &ProxyConfig,
        cx: &mut Context<Self>,
    ) -> i64 {
        if let Some(existing) = self
            .network_prefs
            .proxies
            .iter()
            .find(|profile| profile.config() == *config)
        {
            return existing.id;
        }
        let id = self.network_prefs.next_id();
        let name = if name_hint.trim().is_empty() {
            tr!(cx, "自定义代理").to_string()
        } else {
            tr!(cx, "{name} 的代理", name = name_hint).to_string()
        };
        self.network_prefs
            .proxies
            .push(ProxyProfile::from_config(id, name, config));
        self.persist_network_prefs(cx);
        id
    }

    /// 全局网络偏好落库：脱敏 JSON 走 `settings.network`，代理密码单独字段加密
    /// 写入 `settings.proxy_secrets`；加密库不可用时退回旧 settings.json（仅脱敏 JSON，
    /// 密码只留内存，绝不落明文）。
    fn persist_network_prefs(&self, cx: &mut Context<Self>) {
        let json = self.network_prefs.to_json();
        let secrets = self.network_prefs.password_map();
        let Some(vault) = self.vault.clone() else {
            self.store.save_network(&json);
            return;
        };
        cx.spawn(async move |_, _| {
            if let Err(error) = vault.save_network_prefs(&json, &secrets).await {
                log::warn!("写入库内网络偏好失败: {error}");
            }
        })
        .detach();
    }

    /// 「设置 → 网络」：默认代理选择 + 代理管理器（列表 / 新增 / 编辑 / 删除）。
    pub(super) fn render_network_prefs_tab(&self, pal: &Palette, cx: &Context<Self>) -> AnyElement {
        let entity = cx.entity();
        let prefs = self.network_prefs.clone();
        let editing = self.settings.as_ref().and_then(|state| state.proxy_editing);
        // 新增 / 编辑代理时整页切成编辑视图：表单不再压在列表底部被滚动区裁掉，
        // 也不需要在窄内容区里滚着填。
        if let Some(editing_id) = editing
            && let Some(inputs) = self.network_inputs.as_ref()
        {
            let kind = self
                .settings
                .as_ref()
                .map(|state| state.proxy_kind)
                .unwrap_or_default();
            return self.render_proxy_editor(editing_id, kind, inputs, pal, cx);
        }

        // 默认代理下拉：0 = 直连，其余为各代理档案。
        let mut default_options: Vec<SharedString> = vec![tr!(cx, "不使用代理（直连）")];
        let mut default_ids: Vec<Option<i64>> = vec![None];
        for profile in &prefs.proxies {
            default_options.push(tr!(
                cx,
                "{name}（{kind} {addr}）",
                name = profile.display_name(),
                kind = profile.kind.label(),
                addr = profile.addr()
            ));
            default_ids.push(Some(profile.id));
        }
        let default_selected = default_ids
            .iter()
            .position(|id| *id == prefs.default_proxy)
            .unwrap_or(0);
        let default_entity = entity.clone();

        let mut body = v_flex()
            .id("settings-tab-network")
            .gap_3()
            .child(div().text_sm().text_color(pal.muted).child(tr!(
                cx,
                "集中管理出站代理（SOCKS5 / HTTP CONNECT）：每台主机可指定某个代理，或跟随这里的默认代理。"
            )))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(tr!(cx, "默认代理")))
                    .child(
                        Select::new(default_options)
                            .id("network-default-proxy")
                            .selected(Some(default_selected))
                            .w_full()
                            .on_change(move |index, _name, _window, cx| {
                                let id = default_ids.get(index).copied().flatten();
                                default_entity
                                    .update(cx, |this, cx| this.set_default_proxy(id, cx));
                            }),
                    )
                    .child(div().text_xs().text_color(pal.muted).child(tr!(
                        cx,
                        "主机代理方式选「跟随默认」时使用这个代理；没有默认代理则直连。"
                    ))),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight(600.0))
                            .child(tr!(cx, "代理列表")),
                    )
                    .child({
                        let ent = entity.clone();
                        Button::new("network-proxy-add")
                            .label(tr!(cx, "新增代理"))
                            .secondary()
                            .outline()
                            .compact()
                            .on_click(move |_, window, cx| {
                                ent.update(cx, |this, cx| this.start_proxy_new(window, cx));
                            })
                    }),
            );

        if prefs.proxies.is_empty() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(pal.muted)
                    .child(tr!(cx, "还没有代理，点击「新增代理」添加一个。")),
            );
        }

        for profile in &prefs.proxies {
            let id = profile.id;
            let is_default = prefs.default_proxy == Some(id);
            let confirming = self
                .settings
                .as_ref()
                .and_then(|state| state.proxy_confirm_delete)
                == Some(id);
            let used = self
                .hosts
                .iter()
                .filter(|host| {
                    matches!(
                        host.extras.proxy,
                        Some(ProxyChoice::Profile(profile_id)) if profile_id == id
                    )
                })
                .count();
            let used_note = if used > 0 {
                tr!(cx, " · {n} 台主机使用", n = used).to_string()
            } else {
                String::new()
            };
            let ent_star = entity.clone();
            let ent_edit = entity.clone();
            let ent_del = entity.clone();
            let ent_cancel = entity.clone();
            let ent_confirm = entity.clone();
            body = body.child(
                h_flex()
                    .id(SharedString::from(format!("network-proxy-{id}")))
                    .w_full()
                    .gap_2()
                    .items_center()
                    .px_2()
                    .py_1p5()
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(if confirming {
                        pal.danger
                    } else if is_default {
                        pal.accent
                    } else {
                        pal.border
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .gap_1p5()
                                    .items_center()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .font_weight(FontWeight(500.0))
                                            .child(profile.display_name()),
                                    )
                                    .when(is_default, |this| {
                                        this.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_xs()
                                                .px_1()
                                                .rounded(px(3.0))
                                                .bg(pal.accent)
                                                .text_color(cx.theme().primary_foreground)
                                                .child(tr!(cx, "默认")),
                                        )
                                    }),
                            )
                            .child(if confirming {
                                let note = if is_default && used > 0 {
                                    tr!(
                                        cx,
                                        "删除后默认代理改为直连，使用它的 {n} 台主机将回退为跟随默认。",
                                        n = used
                                    )
                                } else if is_default {
                                    tr!(cx, "它是当前默认代理，删除后默认代理改为直连。")
                                } else if used > 0 {
                                    tr!(
                                        cx,
                                        "正在使用的 {n} 台主机将回退为跟随默认代理。",
                                        n = used
                                    )
                                } else {
                                    tr!(cx, "删除后不可恢复。")
                                };
                                div()
                                    .text_xs()
                                    .text_color(pal.danger)
                                    .child(note)
                                    .into_any_element()
                            } else {
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(pal.muted)
                                    .child(tr!(
                                        cx,
                                        "{kind} · {addr}{used}",
                                        kind = profile.kind.label(),
                                        addr = profile.addr(),
                                        used = used_note
                                    ))
                                    .into_any_element()
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap_1()
                            .when(confirming, |this| {
                                this.child(
                                    Button::new(SharedString::from(format!(
                                        "network-proxy-delete-cancel-{id}"
                                    )))
                                    .label(tr!(cx, "取消"))
                                    .ghost()
                                    .compact()
                                    .on_click(move |_, _, cx| {
                                        ent_cancel
                                            .update(cx, |this, cx| this.cancel_delete_proxy(cx));
                                    }),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "network-proxy-delete-confirm-{id}"
                                    )))
                                    .label(tr!(cx, "确认删除"))
                                    .danger()
                                    .compact()
                                    .on_click(move |_, _, cx| {
                                        ent_confirm.update(cx, |this, cx| {
                                            this.confirm_delete_proxy(id, cx)
                                        });
                                    }),
                                )
                            })
                            .when(!confirming, |this| {
                                this.when(!is_default, |this| {
                                    this.child(
                                        Button::new(SharedString::from(format!(
                                            "network-proxy-default-{id}"
                                        )))
                                        .label(tr!(cx, "设为默认"))
                                        .ghost()
                                        .compact()
                                        .on_click(move |_, _, cx| {
                                            ent_star.update(cx, |this, cx| {
                                                this.set_default_proxy(Some(id), cx)
                                            });
                                        }),
                                    )
                                })
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "network-proxy-edit-{id}"
                                    )))
                                    .label(tr!(cx, "编辑"))
                                    .ghost()
                                    .compact()
                                    .on_click(move |_, window, cx| {
                                        ent_edit.update(cx, |this, cx| {
                                            this.start_proxy_edit(id, window, cx)
                                        });
                                    }),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "network-proxy-delete-{id}"
                                    )))
                                    .label(tr!(cx, "删除"))
                                    .danger()
                                    .outline()
                                    .compact()
                                    .on_click(move |_, _, cx| {
                                        ent_del.update(cx, |this, cx| {
                                            this.ask_delete_proxy(id, cx)
                                        });
                                    }),
                                )
                            }),
                    ),
            );
        }

        body.child(
            div().text_xs().text_color(pal.muted).child(tr!(
                cx,
                "SOCKS5 支持用户名密码认证；HTTP 代理使用 Basic 认证。主机可在编辑表单的「代理」分栏选择具体代理或强制直连。"
            )),
        )
        .into_any_element()
    }

    /// 代理新增 / 编辑视图：整页替换网络分页（默认代理与列表暂时隐藏），
    /// 字段一屏放下，不用在设定高度的滚动区里滚着填。
    fn render_proxy_editor(
        &self,
        editing_id: i64,
        kind: ProxyKind,
        inputs: &NetworkInputs,
        pal: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        let field = |label: SharedString, input: &Entity<InputState>| {
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .w(px(72.0))
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(pal.muted)
                        .child(label),
                )
                .child(styled_input(Input::new(input), pal).flex_1())
        };
        let secret_field = |label: SharedString, input: &Entity<InputState>| {
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .w(px(72.0))
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(pal.muted)
                        .child(label),
                )
                .child(
                    styled_input(
                        Input::new(input)
                            .content_type(InputContentType::Password)
                            .mask_toggle(),
                        pal,
                    )
                    .flex_1(),
                )
        };
        let kind_options: Vec<SharedString> = vec![tr!(cx, "SOCKS5"), tr!(cx, "HTTP CONNECT")];
        let kind_selected = if kind == ProxyKind::Socks5 { 0 } else { 1 };
        let kind_entity = entity.clone();
        let save_entity = entity.clone();
        let cancel_entity = entity.clone();
        let error = self.settings.as_ref().and_then(|state| state.error.clone());

        v_flex()
            .id("settings-tab-network")
            .gap_3()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_base().font_weight(FontWeight(600.0)).child(
                        if editing_id == 0 {
                            tr!(cx, "新增代理")
                        } else {
                            tr!(cx, "编辑代理")
                        },
                    ))
                    .child(div().text_xs().text_color(pal.muted).child(tr!(
                        cx,
                        "保存后可在主机表单的「代理」分栏选用，或设为默认代理"
                    ))),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(field(tr!(cx, "名称"), &inputs.name))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .w(px(72.0))
                                    .flex_shrink_0()
                                    .text_sm()
                                    .text_color(pal.muted)
                                    .child(tr!(cx, "类型")),
                            )
                            .child(
                                Select::new(kind_options)
                                    .id("network-proxy-kind")
                                    .selected(Some(kind_selected))
                                    .w(px(200.0))
                                    .on_change(move |index, _name, window, cx| {
                                        let kind = if index == 0 {
                                            ProxyKind::Socks5
                                        } else {
                                            ProxyKind::Http
                                        };
                                        kind_entity.update(cx, |this, cx| {
                                            this.set_proxy_edit_kind(kind, window, cx)
                                        });
                                    }),
                            ),
                    )
                    .child(field(tr!(cx, "主机"), &inputs.host))
                    .child(field(tr!(cx, "端口"), &inputs.port))
                    .child(field(tr!(cx, "用户名"), &inputs.user))
                    .child(secret_field(tr!(cx, "密码"), &inputs.password))
                    .child(
                        div()
                            .text_xs()
                            .text_color(pal.muted)
                            .child(if self.vault.is_some() {
                                tr!(cx, "密码加密保存在本地凭据库，不回显到明文配置。")
                            } else {
                                tr!(cx, "未启用凭据库：密码仅本次运行有效，不会明文写入磁盘。")
                            }),
                    ),
            )
            .when(error.is_some(), |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(pal.danger)
                        .child(error.unwrap_or_default()),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("network-proxy-cancel")
                            .label(tr!(cx, "取消"))
                            .secondary()
                            .outline()
                            .compact()
                            .on_click(move |_, _, cx| {
                                cancel_entity.update(cx, |this, cx| this.cancel_proxy_edit(cx));
                            }),
                    )
                    .child(
                        Button::new("network-proxy-save")
                            .label(tr!(cx, "保存代理"))
                            .compact()
                            .on_click(move |_, window, cx| {
                                save_entity
                                    .update(cx, |this, cx| this.save_proxy_profile(window, cx));
                            }),
                    ),
            )
            .into_any_element()
    }
}
