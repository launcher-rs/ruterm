//! //! 自绘标题栏：窗口控制按钮、品牌段、多级菜单（会话 / 凭据 / 外观 / 帮助）。

use rgpui::prelude::*;
use rgpui::theme::ThemeRegistry;
use rgpui::title_bar::{TITLE_BAR_HEIGHT, TITLE_BAR_LEFT_PADDING};
use rgpui::{
    AnyElement, Button, ButtonVariants, Context, DropdownMenu, FontWeight, Hsla, Icon, IconName,
    InteractiveElement, IntoElement, MouseButton, ParentElement, PopupMenu, PopupMenuItem,
    SharedString, StatefulInteractiveElement, Styled, Window, WindowControlArea, div, h_flex, px,
    v_flex,
};

use crate::CommandHistory as OpenCommandHistory;
use crate::MacroManager as OpenMacroManager;
use crate::tr;
use crate::{
    BroadcastCommand, CloseSplit, CloseTab, FindInTerminal, LockVault, NewHost, NewLocalTerminal,
    NextTab, OpenForward, OpenSettings, PrevTab, SplitDown, SplitRight, ToggleFilePanel,
    ToggleLocalPanel, ToggleSidebar, ToggleSyncInput,
};

use super::*;

/// Linux 客户端装饰下标题栏拖拽的中间状态：按下先记下，等第一次移动再让
/// 合成器接管窗口移动。否则菜单/按钮上的单击也会被当成拖动。
#[derive(Default)]
struct TitleBarDrag {
    should_move: bool,
}

/// 窗口控制按钮的动作。Windows 交给 `WindowControlArea` 命中区；Linux
/// 后端没有实现命中测试回调，必须自己调用平台窗口方法。
#[derive(Clone, Copy)]
enum WindowControlAction {
    Minimize,
    Maximize,
    Close,
}

impl RuTermApp {
    /// 「帮助 → 关于」浮层：版本、源码仓库（点击用浏览器打开）、许可证与数据存放位置。
    /// 版本与许可证取自 `Cargo.toml`，仓库地址取自其 `repository` 字段，免得几处各写一份。
    /// 本窗口的根视图就是 `RuTermApp`、不套框架 `Root`，所以这里用自家遮罩卡片（同删除确认框），
    /// `window.open_dialog` 在这条路径上不会被渲染。
    pub(super) fn render_about_dialog(&self, cx: &Context<Self>) -> AnyElement {
        let pal = self.palette(cx);
        let name = SharedString::from(format!("RuTerm {}", env!("CARGO_PKG_VERSION")));
        let summary = tr!(
            cx,
            "Rust 编写的桌面远程连接工具：SSH 终端、本地 Shell、SFTP 文件管理、端口转发与远程桌面。"
        );
        let repo = tr!(cx, "源码仓库");
        let url = SharedString::from(env!("CARGO_PKG_REPOSITORY"));
        let license = tr!(cx, "许可证 {license}", license = env!("CARGO_PKG_LICENSE"));
        let data = tr!(
            cx,
            "主机配置、设置与密码存放在本机加密库 ruterm.db，不联网上传。"
        );
        let ok = tr!(cx, "确定");
        let note = |text: SharedString| div().text_xs().text_color(pal.muted).child(text);
        v_flex()
            .id("about-backdrop")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .items_center()
            .justify_center()
            .bg(rgpui::hsla(0.0, 0.0, 0.0, 0.45))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.about_open = false;
                    cx.notify();
                }),
            )
            .child(
                v_flex()
                    .id("about-dialog")
                    .occlude()
                    .w(px(420.0))
                    .gap_3()
                    .p_4()
                    .rounded(px(8.0))
                    .bg(pal.card_bg)
                    .border_1()
                    .border_color(pal.border)
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight(600.0))
                            .child(tr!(cx, "关于 RuTerm")),
                    )
                    .child(div().text_sm().font_weight(FontWeight(700.0)).child(name))
                    .child(note(summary))
                    .child(
                        h_flex()
                            .gap_1()
                            .text_xs()
                            .text_color(pal.muted)
                            .child(SharedString::from(format!("{repo}:")))
                            .child(
                                div()
                                    .id("about-repository-link")
                                    .cursor_pointer()
                                    .text_color(pal.link)
                                    .underline()
                                    .child(url)
                                    .on_click(move |_, _, cx| {
                                        cx.open_url(env!("CARGO_PKG_REPOSITORY"));
                                    }),
                            ),
                    )
                    .child(note(license))
                    .child(note(data))
                    .child(
                        h_flex().gap_2().justify_end().child(
                            Button::new("about-ok")
                                .label(ok)
                                .primary()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.about_open = false;
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .into_any_element()
    }

    /// 标题栏右侧的窗口控制按钮。
    ///
    /// - Windows：登记为 `WindowControlArea`，交给系统 HTMINBUTTON / HTMAXBUTTON /
    ///   HTCLOSE（关闭仍会走 `on_window_should_close`，即隐藏到托盘）。
    /// - Linux：后端没有实现 `on_hit_test_window_control`，标记形同虚设；改为
    ///   和框架 `TitleBar` 一样直接调 `minimize_window` / `zoom_window` /
    ///   `request_window_close`（与托盘关闭路径同源）。
    #[allow(clippy::too_many_arguments)]
    fn window_control(
        id: &'static str,
        icon: IconName,
        action: WindowControlAction,
        fg: Hsla,
        hover_bg: Hsla,
        active_bg: Hsla,
        hover_fg: Hsla,
    ) -> AnyElement {
        let elem = div()
            .id(id)
            .flex()
            .w(TITLE_BAR_HEIGHT)
            .h_full()
            .flex_shrink_0()
            .justify_center()
            .content_center()
            .items_center()
            .text_color(fg)
            .hover(|style| style.bg(hover_bg).text_color(hover_fg))
            .active(|style| style.bg(active_bg).text_color(hover_fg));
        let elem = if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            elem.on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                match action {
                    WindowControlAction::Minimize => window.minimize_window(),
                    WindowControlAction::Maximize => window.zoom_window(),
                    WindowControlAction::Close => crate::request_window_close(window),
                }
            })
        } else {
            let area = match action {
                WindowControlAction::Minimize => WindowControlArea::Min,
                WindowControlAction::Maximize => WindowControlArea::Max,
                WindowControlAction::Close => WindowControlArea::Close,
            };
            elem.window_control_area(area)
        };
        elem.child(Icon::new(icon).small()).into_any_element()
    }

    /// 自定义标题栏：品牌 + 菜单（会话 / 凭据 / 外观 / 帮助）+ 快捷按钮 + 窗口控制。
    ///
    /// 这里不套框架的 `TitleBar`：它把 children 整体放进 `WindowControlArea::Drag`
    /// 命中区，而 Windows 的 WM_NCHITTEST 只取**第一个**命中的控制区，父级 Drag 先入表，
    /// 栏内按钮一律被判定为 caption，点击被系统吃掉（hover 仍在、click 永不触发）。
    /// 改成把拖拽区拆成"品牌段"与"中间空档"两个兄弟节点，交互控件落在 Drag 区之外。
    pub(super) fn render_title_bar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pal = self.palette(cx);
        let bar_bg = cx.theme().tokens.title_bar;
        let bar_border = cx.theme().title_bar_border;
        let fg = cx.theme().foreground;
        let plain_hover_bg = cx.theme().secondary_hover;
        let plain_active_bg = cx.theme().secondary_active;
        let plain_hover_fg = cx.theme().secondary_foreground;
        let close_hover_bg = cx.theme().danger;
        let close_active_bg = cx.theme().danger_active;
        let close_hover_fg = cx.theme().danger_foreground;
        let maximized = window.is_maximized();
        // 只有口令档（已设置主密码）才有"锁定/解锁"概念，keyring 档免密无锁可上。
        // 读内存缓存而非 unlock.txt：这是每帧执行的渲染路径，不做磁盘 IO。
        let passphrase_mode = self.passphrase_backend;
        let locked = passphrase_mode && self.vault.is_none();
        let vault_state = if !passphrase_mode {
            tr!(cx, "免主密码（系统密钥环）")
        } else if locked {
            tr!(cx, "主密码档 · 已锁定")
        } else {
            tr!(cx, "主密码档 · 已解锁")
        };
        let entity = cx.entity();
        // Windows 上拖拽与双击交给 `WindowControlArea` 的 WM_NCHITTEST；其余平台
        // `WindowControlArea` 不生效（rgpui：Linux / macOS 后端不读取），由应用接管：
        // 按下记状态、移动时 `start_window_move`，双击缩放（macOS 走
        // `titlebar_double_click`，与框架 TitleBar 同套路）。状态放在窗口级实体里，
        // 跨帧保留按下的中间态。
        let drag = window.use_state(cx, |_, _| TitleBarDrag::default());
        let is_windows = cfg!(target_os = "windows");
        let is_macos = cfg!(target_os = "macos");
        let app_owns_drag = !is_windows;
        // macOS 红绿灯占左侧 80px（框架常量）；全屏时红绿灯隐藏，恢复常规左边距。
        let left_padding = if is_macos && window.is_fullscreen() {
            px(12.0)
        } else {
            TITLE_BAR_LEFT_PADDING
        };

        // 会话菜单：新建主机、本地终端、标签切换、侧栏折叠、设置入口、托盘与退出。
        // 前六项挂 action（而非 on_click）：rgpui 会按键绑定在项右侧自动显示
        // Ctrl+N / Ctrl+Shift+T / Ctrl+Tab / Ctrl+,。
        let split_open = self.view_split.is_some();
        let sync_on = self.sync_input;
        let completion_on = self.terminal.inline_completion;
        let live_tabs = self.live_tab_count();
        let any_tab = !self.tabs.is_empty();
        let sidebar_open = self.sidebar_visible(cx);
        let hosts_open = sidebar_open && self.sidebar_page == SidebarPage::Hosts;
        let file_panel_open = sidebar_open && self.sidebar_page == SidebarPage::Files;
        let local_panel_open = sidebar_open && self.sidebar_page == SidebarPage::Local;
        let history_panel_open = self.history_panel_open;
        let snippets_panel_open = self.snippets_panel_open;
        // 菜单打开时把最近连接的 id 解析成当前列表里的条目（主机可能已删除或重排）。
        let recent_items: Vec<(i64, SharedString)> = self
            .recent_hosts
            .iter()
            .filter_map(|id| {
                let host = self.hosts.iter().find(|host| host.id == *id)?;
                Some((
                    *id,
                    tr!(
                        cx,
                        "{name}（{addr}）",
                        name = host.name.clone(),
                        addr = host.addr()
                    ),
                ))
            })
            .collect();
        let menu_entity = entity.clone();
        // 「会话」只留主机与窗口收场：面板开关 / 分屏 / 标签进「视图」，
        // 终端里的操作（查找、同步、广播、键宏、转发）进「终端」。
        let session_menu = move |menu: PopupMenu,
                                 window: &mut Window,
                                 cx: &mut Context<PopupMenu>| {
            let importing = menu_entity.clone();
            let importing_json = menu_entity.clone();
            let exporting_json = menu_entity.clone();
            let mut menu = menu
                .item(PopupMenuItem::new(tr!(cx, "新建主机…")).action(Box::new(NewHost)))
                .item(PopupMenuItem::new(tr!(cx, "导入 ~/.ssh/config…")).on_click(
                    move |_, _, cx| {
                        importing.update(cx, |this, cx| this.import_ssh_config(cx));
                    },
                ))
                .item(
                    PopupMenuItem::new(tr!(cx, "导入主机配置 JSON…"))
                        .disabled(locked)
                        .on_click(move |_, _, cx| {
                            importing_json.update(cx, |this, cx| this.import_host_configs(cx));
                        }),
                )
                .item(
                    PopupMenuItem::new(tr!(cx, "导出主机配置 JSON…"))
                        .disabled(locked)
                        .on_click(move |_, _, cx| {
                            exporting_json.update(cx, |this, cx| this.export_host_configs(cx));
                        }),
                );
            // 最近连接收进二级菜单：主菜单不再被历史条目撑长。
            if !recent_items.is_empty() {
                let sub_entity = menu_entity.clone();
                let sub_items = recent_items.clone();
                menu = menu.submenu(tr!(cx, "最近连接"), window, cx, move |menu, _, _| {
                    let entity = sub_entity.clone();
                    // 构建器会被反复调用（菜单重建），所以每次都要拿一份副本。
                    sub_items
                        .clone()
                        .into_iter()
                        .fold(menu, |menu, (id, label)| {
                            let entity = entity.clone();
                            menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.click_host(id, window, cx);
                                });
                            }))
                        })
                });
            }
            let menu = menu
                .item(PopupMenuItem::new(tr!(cx, "本地终端…")).action(Box::new(NewLocalTerminal)))
                .item(PopupMenuItem::new(tr!(cx, "局域网发现…")).on_click({
                    let entity = menu_entity.clone();
                    move |_, _, cx| {
                        entity.update(cx, |this, cx| this.open_discovery(cx));
                    }
                }))
                .separator()
                .item(PopupMenuItem::new(tr!(cx, "设置…")).action(Box::new(OpenSettings)));
            // 托盘关闭时不给「隐藏到托盘」：窗口藏起来就再也点不回来。
            let menu = if crate::tray_enabled() {
                menu.item(PopupMenuItem::new(tr!(cx, "隐藏到托盘")).on_click(
                    move |_, window, _| {
                        window.hide_window();
                    },
                ))
            } else {
                menu
            };
            menu.item(
                PopupMenuItem::new(tr!(cx, "退出 RuTerm"))
                    .danger(true)
                    .on_click(move |_, _, cx| cx.quit()),
            )
        };

        let view_entity = entity.clone();
        let view_menu = move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
            let menu = menu
                .item(
                    PopupMenuItem::new(tr!(cx, "主机列表"))
                        .checked(hosts_open)
                        .on_click({
                            let entity = view_entity.clone();
                            move |_, window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.set_sidebar_page(SidebarPage::Hosts, window, cx);
                                });
                            }
                        }),
                )
                .item(
                    PopupMenuItem::new(tr!(cx, "文件浏览器"))
                        .checked(file_panel_open)
                        .action(Box::new(ToggleFilePanel)),
                )
                .item(
                    PopupMenuItem::new(tr!(cx, "本机文件页"))
                        .checked(local_panel_open)
                        .action(Box::new(ToggleLocalPanel)),
                )
                .item(
                    PopupMenuItem::new(tr!(cx, "命令片段"))
                        .checked(snippets_panel_open)
                        .on_click({
                            let entity = view_entity.clone();
                            move |_, _, cx| {
                                entity.update(cx, |this, cx| {
                                    this.toggle_snippets_panel(cx);
                                });
                            }
                        }),
                )
                .item(
                    PopupMenuItem::new(tr!(cx, "命令历史"))
                        .checked(history_panel_open)
                        .on_click({
                            let entity = view_entity.clone();
                            move |_, _, cx| {
                                entity.update(cx, |this, cx| {
                                    this.toggle_history_panel(cx);
                                });
                            }
                        }),
                )
                // 只折叠面板，最外缘的图标栏始终留着（RustRover 的工具窗口栏）。
                .item(
                    PopupMenuItem::new(tr!(cx, "折叠 / 展开侧栏面板"))
                        .action(Box::new(ToggleSidebar)),
                )
                .separator()
                .item(PopupMenuItem::new(tr!(cx, "左右分屏")).action(Box::new(SplitRight)))
                .item(PopupMenuItem::new(tr!(cx, "上下分屏")).action(Box::new(SplitDown)));
            let menu = if split_open {
                menu.item(PopupMenuItem::new(tr!(cx, "取消分屏")).action(Box::new(CloseSplit)))
            } else {
                menu
            };
            menu.separator()
                .item(PopupMenuItem::new(tr!(cx, "下一个标签")).action(Box::new(NextTab)))
                .item(PopupMenuItem::new(tr!(cx, "上一个标签")).action(Box::new(PrevTab)))
                .item(
                    PopupMenuItem::new(tr!(cx, "关闭标签"))
                        .disabled(!any_tab)
                        .action(Box::new(CloseTab)),
                )
        };

        // 输入提示（补全浮层）：开关放进子菜单，状态用勾显示，两个档位各自可点。
        // 状态栏和右侧导航轨都不放这个开关——那里两侧都被会话读数与面板按钮占满，
        // 会话一多就被挤掉，菜单里的位置是固定的。
        let completion = entity.clone();
        let terminal_menu = move |menu: PopupMenu,
                                  window: &mut Window,
                                  cx: &mut Context<PopupMenu>| {
            // 构建器会被反复调用（菜单重建），每次拿一份实体副本再交给子菜单闭包。
            let sub_completion = completion.clone();
            menu.item(PopupMenuItem::new(tr!(cx, "终端内查找…")).action(Box::new(FindInTerminal)))
                .item(
                    PopupMenuItem::new(tr!(cx, "同步输入"))
                        .checked(sync_on)
                        .disabled(live_tabs < 2)
                        .action(Box::new(ToggleSyncInput)),
                )
                .submenu(tr!(cx, "输入提示"), window, cx, move |menu, _, cx| {
                    let on = sub_completion.clone();
                    let off = sub_completion.clone();
                    menu.item(
                        PopupMenuItem::new(tr!(cx, "输入时弹出候选"))
                            .checked(completion_on)
                            .on_click(move |_, _, cx| {
                                on.update(cx, |this, cx| this.set_inline_completion(true, cx));
                            }),
                    )
                    .item(
                        PopupMenuItem::new(tr!(cx, "关闭输入提示"))
                            .checked(!completion_on)
                            .on_click(move |_, _, cx| {
                                off.update(cx, |this, cx| this.set_inline_completion(false, cx));
                            }),
                    )
                })
                .item(
                    PopupMenuItem::new(tr!(cx, "命令发到所有会话…"))
                        .disabled(live_tabs == 0)
                        .action(Box::new(BroadcastCommand)),
                )
                .item(PopupMenuItem::new(tr!(cx, "键宏…")).action(Box::new(OpenMacroManager)))
                .item(PopupMenuItem::new(tr!(cx, "命令历史…")).action(Box::new(OpenCommandHistory)))
                .item(PopupMenuItem::new(tr!(cx, "端口转发…")).action(Box::new(OpenForward)))
        };

        // 凭据菜单：解锁 / 主密码设置 / 锁定，末尾附当前档位（只读）。
        let unlock = entity.clone();
        let settings = entity.clone();
        let vault_menu = move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
            let unlock = unlock.clone();
            let settings = settings.clone();
            let menu = if locked {
                menu.item(PopupMenuItem::new(tr!(cx, "解锁凭据库…")).on_click(
                    move |_, window, cx| {
                        unlock.update(cx, |this, cx| this.open_unlock_dialog(window, cx));
                    },
                ))
            } else {
                menu.item(PopupMenuItem::new(tr!(cx, "主密码与凭据库设置…")).on_click(
                    move |_, window, cx| {
                        settings.update(cx, |this, cx| {
                            this.open_settings_at(SETTINGS_TAB_VAULT, window, cx);
                        });
                    },
                ))
            };
            let menu = if passphrase_mode && !locked {
                menu.item(PopupMenuItem::new(tr!(cx, "锁定凭据库")).action(Box::new(LockVault)))
            } else {
                menu
            };
            menu.separator()
                .item(PopupMenuItem::new(vault_state.clone()).disabled(true))
        };

        // 外观菜单：主题子菜单（默认明暗 + 全部内置/自定义主题，当前项打勾）
        // + 语言二选一，外加设置面板的外观 / 状态栏 / 终端分页。
        // 语言项显示各语言自署名，不跟着翻译；菜单项过多，主题列表可滚动。
        let appearance = entity.clone();
        let status = entity.clone();
        let terminal = entity.clone();
        let shortcuts = entity.clone();
        let theme_entity = entity.clone();
        let locale = crate::i18n::current_locale(cx);
        let appearance_menu =
            move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
                let appearance = appearance.clone();
                let status = status.clone();
                let terminal = terminal.clone();
                let shortcuts = shortcuts.clone();
                let theme_entity = theme_entity.clone();
                let menu = menu
                    .submenu(tr!(cx, "主题"), window, cx, move |menu, _window, cx| {
                        let entity = theme_entity.clone();
                        let current = appearance::ui_theme_key(cx);
                        let themes: Vec<(SharedString, String)> = ThemeRegistry::global(cx)
                            .sorted_themes()
                            .into_iter()
                            .map(|config| {
                                let key = match config.name.as_ref() {
                                    "Default Light" => "light".to_string(),
                                    "Default Dark" => "dark".to_string(),
                                    other => other.to_string(),
                                };
                                (config.name.clone(), key)
                            })
                            .collect();
                        let mut menu = menu.scrollable(true);
                        for (name, key) in themes {
                            let label: SharedString = match name.as_ref() {
                                "Default Light" => tr!(cx, "默认亮色"),
                                "Default Dark" => tr!(cx, "默认暗色"),
                                _ => name,
                            };
                            let checked = current == key;
                            let entity = entity.clone();
                            menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                                move |_, window, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.set_ui_theme(&key, window, cx);
                                    });
                                },
                            ));
                        }
                        menu
                    })
                    .separator();
                let menu = crate::i18n::LANGUAGES
                    .iter()
                    .fold(menu, |menu, (code, native_name)| {
                        let entity = appearance.clone();
                        menu.item(
                            PopupMenuItem::new(*native_name)
                                .checked(*code == locale)
                                .on_click(move |_, _, cx| {
                                    entity.update(cx, |this, cx| this.apply_language(code, cx));
                                }),
                        )
                    });
                menu.separator()
                    .item(PopupMenuItem::new(tr!(cx, "外观设置…")).on_click(
                        move |_, window, cx| {
                            appearance.update(cx, |this, cx| {
                                this.open_settings_at(SETTINGS_TAB_APPEARANCE, window, cx);
                            });
                        },
                    ))
                    .item(PopupMenuItem::new(tr!(cx, "状态栏显示项…")).on_click(
                        move |_, window, cx| {
                            status.update(cx, |this, cx| {
                                this.open_settings_at(SETTINGS_TAB_STATUS, window, cx);
                            });
                        },
                    ))
                    .item(PopupMenuItem::new(tr!(cx, "终端外观…")).on_click(
                        move |_, window, cx| {
                            terminal.update(cx, |this, cx| {
                                this.open_settings_at(SETTINGS_TAB_TERMINAL, window, cx);
                            });
                        },
                    ))
                    .item(
                        PopupMenuItem::new(tr!(cx, "快捷键…")).on_click(move |_, window, cx| {
                            shortcuts.update(cx, |this, cx| {
                                this.open_settings_at(SETTINGS_TAB_SHORTCUTS, window, cx);
                            });
                        }),
                    )
            };

        // 帮助菜单：检查更新（手动触发，启动时不联网）+ 关于。
        // 快捷键已随各菜单项右侧显示，不再单列一份文字清单。
        let app = cx.entity();
        let help_menu = move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
            let about = tr!(cx, "关于 RuTerm…");
            let check = tr!(cx, "检查更新…");
            let docs = tr!(cx, "文档");
            let app_check = app.clone();
            let app_about = app.clone();
            let menu = menu.item(PopupMenuItem::new(check).on_click(move |_, window, cx| {
                app_check.update(cx, |this, cx| this.check_for_updates(window, cx));
            }));
            // 「文档」子菜单：打开内置文档窗口（左侧竖排 tab + Markdown 渲染），
            // 文档源码编译进二进制，离线可用、与程序版本一致。
            let menu = menu.submenu_with_icon(
                Some(IconName::Info.into()),
                docs,
                window,
                cx,
                move |menu, _, _| {
                    let mut menu = menu;
                    for (i, title) in super::docs_view::doc_titles().enumerate() {
                        menu = menu.item(PopupMenuItem::new(SharedString::from(title)).on_click(
                            move |_, _, cx| {
                                if let Err(err) = super::docs_view::open_docs_window(cx, i) {
                                    eprintln!("打开文档窗口失败: {err}");
                                }
                            },
                        ));
                    }
                    menu
                },
            );
            menu.item(PopupMenuItem::new(about).on_click(move |_, _, cx| {
                app_about.update(cx, |this, cx| {
                    this.about_open = true;
                    cx.notify();
                });
            }))
        };

        let menu_button = |id: &'static str, label: SharedString| {
            Button::new(id)
                .label(label)
                .compact()
                .ghost()
                .text_color(fg)
        };

        h_flex()
            .id("title-bar")
            .flex_shrink_0()
            .w_full()
            .h(TITLE_BAR_HEIGHT)
            .items_center()
            .pl(left_padding)
            .border_b_1()
            .border_color(bar_border)
            .bg(bar_bg)
            .text_color(fg)
            // 可拖动段一：品牌与锁定提示。
            .child(
                h_flex()
                    .id("titlebar-brand")
                    .h_full()
                    .items_center()
                    .gap_2()
                    .pr_3()
                    .flex_shrink_0()
                    .when(is_windows, |this| {
                        this.window_control_area(WindowControlArea::Drag)
                    })
                    // Linux / macOS 的 WindowControlArea 是空实现：按下记状态、
                    // 移动时交给平台；双击标题栏切换最大化（框架 TitleBar 同款）。
                    .when(app_owns_drag, |this| {
                        this.on_mouse_down(
                            MouseButton::Left,
                            window.listener_for(&drag, |state, _, _, _| {
                                state.should_move = true;
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            window.listener_for(&drag, |state, _, _, _| {
                                state.should_move = false;
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            window.listener_for(&drag, |state, _, _, _| {
                                state.should_move = false;
                            }),
                        )
                        .on_mouse_move(window.listener_for(&drag, |state, _, window, _| {
                            if state.should_move {
                                state.should_move = false;
                                window.start_window_move();
                            }
                        }))
                        .on_double_click(|_, window, _| {
                            if cfg!(target_os = "macos") {
                                window.titlebar_double_click();
                            } else {
                                window.zoom_window();
                            }
                        })
                    })
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight(700.0))
                            .child("RuTerm"),
                    )
                    .when(locked, |this| {
                        this.child(
                            div()
                                .text_sm()
                                .text_color(pal.muted)
                                .child(tr!(cx, "已锁定")),
                        )
                    }),
            )
            // 菜单区：交互控件，必须落在 Drag 命中区之外。
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .child(menu_button("menu-session", tr!(cx, "会话")).dropdown_menu(session_menu))
                    .child(menu_button("menu-view", tr!(cx, "视图")).dropdown_menu(view_menu))
                    .child(
                        menu_button("menu-terminal", tr!(cx, "终端")).dropdown_menu(terminal_menu),
                    )
                    .child(menu_button("menu-vault", tr!(cx, "凭据")).dropdown_menu(vault_menu))
                    .child(
                        menu_button("menu-appearance", tr!(cx, "外观"))
                            .dropdown_menu(appearance_menu),
                    )
                    .child(menu_button("menu-help", tr!(cx, "帮助")).dropdown_menu(help_menu)),
            )
            // 可拖动段二：菜单与右侧按钮之间的空档（会话标签在下方标签栏，不占标题栏）。
            .child(
                div()
                    .id("titlebar-gap")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(is_windows, |this| {
                        this.window_control_area(WindowControlArea::Drag)
                    })
                    .when(app_owns_drag, |this| {
                        this.on_mouse_down(
                            MouseButton::Left,
                            window.listener_for(&drag, |state, _, _, _| {
                                state.should_move = true;
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            window.listener_for(&drag, |state, _, _, _| {
                                state.should_move = false;
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            window.listener_for(&drag, |state, _, _, _| {
                                state.should_move = false;
                            }),
                        )
                        .on_mouse_move(window.listener_for(&drag, |state, _, window, _| {
                            if state.should_move {
                                state.should_move = false;
                                window.start_window_move();
                            }
                        }))
                        .on_double_click(|_, window, _| {
                            if cfg!(target_os = "macos") {
                                window.titlebar_double_click();
                            } else {
                                window.zoom_window();
                            }
                        })
                    }),
            )
            // 右侧：锁定入口 + 细分隔线 + 系统窗口按钮。
            // 文件 / 转发的入口在边栏的竖向导航里，标题栏只留全局操作。
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .pr_3()
                    // 已设主密码才出现锁定按钮：锁定后需重新输入口令才能用库。
                    .when(passphrase_mode && !locked, |this| {
                        this.child(
                            Button::new("lock-vault")
                                .label("🔒")
                                .compact()
                                .ghost()
                                .text_color(fg)
                                .tooltip(tr!(cx, "锁定凭据库（需主密码解锁）"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.lock_vault(window, cx);
                                })),
                        )
                    }),
            )
            // 内容按钮与窗口按钮之间的细分隔线，明确"这是两条不同的按钮带"。
            // macOS 用系统红绿灯，自绘的三个窗口按钮与分隔线一并省略。
            .when(!is_macos, |this| {
                this.child(div().w(px(1.0)).h(px(16.0)).flex_shrink_0().bg(bar_border))
                    .child(Self::window_control(
                        "win-minimize",
                        IconName::WindowMinimize,
                        WindowControlAction::Minimize,
                        fg,
                        plain_hover_bg,
                        plain_active_bg,
                        plain_hover_fg,
                    ))
                    .child(Self::window_control(
                        "win-maximize",
                        if maximized {
                            IconName::WindowRestore
                        } else {
                            IconName::WindowMaximize
                        },
                        WindowControlAction::Maximize,
                        fg,
                        plain_hover_bg,
                        plain_active_bg,
                        plain_hover_fg,
                    ))
                    .child(Self::window_control(
                        "win-close",
                        IconName::WindowClose,
                        WindowControlAction::Close,
                        fg,
                        close_hover_bg,
                        close_active_bg,
                        close_hover_fg,
                    ))
            })
            .into_any_element()
    }
}
