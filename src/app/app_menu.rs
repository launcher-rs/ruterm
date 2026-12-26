//! 原生菜单栏：把标题栏里的应用菜单同步到 macOS 系统菜单栏。
//!
//! rgpui 的 `set_menus` 只在 macOS 显示为系统菜单栏（Windows / Linux 仅保存数据），
//! 菜单项统一挂应用动作，由根视图上的 `on_action` 监听器处理；按键提示由 keymap
//! 自动补到菜单项右侧（`shortcuts::apply` 之后安装）。

use rgpui::{App, Menu, MenuItem};

use crate::tr;
use crate::{
    BroadcastCommand, CloseSplit, CloseTab, CommandHistory, FindInTerminal, LockVault,
    MacroManager, NewHost, NewLocalTerminal, NewRemoteDesktop, NextTab, OpenForward, OpenSettings,
    PrevTab, QuitRuTerm, ShowAbout, SplitDown, SplitRight, ToggleFilePanel, ToggleHistoryPanel,
    ToggleLocalPanel, ToggleSidebar, ToggleSnippetPanel, ToggleSyncInput, ToggleTheme,
};

use super::*;

impl RuTermApp {
    /// 原生菜单「关于 RuTerm…」：与标题栏「帮助 → 关于」同一入口。
    pub(super) fn show_about_action(
        &mut self,
        _: &ShowAbout,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.about_open = true;
        cx.notify();
    }

    /// 原生菜单「退出 RuTerm」（macOS 上显示为 Cmd+Q）。
    pub(super) fn quit_ru_term_action(
        &mut self,
        _: &QuitRuTerm,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.quit();
    }
}

/// 构建并安装原生菜单；语言切换与改键后都要重新调用，刷新文案与按键提示。
pub(crate) fn install_native_menus(cx: &mut App) {
    // macOS 第一个菜单由系统当作应用菜单显示，惯例放关于 / 设置 / 退出。
    let app = Menu::new("RuTerm").items([
        MenuItem::action(tr!(cx, "关于 RuTerm…"), ShowAbout),
        MenuItem::separator(),
        MenuItem::action(tr!(cx, "设置…"), OpenSettings),
        MenuItem::separator(),
        MenuItem::action(tr!(cx, "退出 RuTerm"), QuitRuTerm),
    ]);
    let session = Menu::new(tr!(cx, "会话")).items([
        MenuItem::action(tr!(cx, "新建主机…"), NewHost),
        MenuItem::action(tr!(cx, "本地终端…"), NewLocalTerminal),
        MenuItem::action(tr!(cx, "远程桌面…"), NewRemoteDesktop),
        MenuItem::separator(),
        MenuItem::action(tr!(cx, "端口转发…"), OpenForward),
    ]);
    let view = Menu::new(tr!(cx, "视图")).items([
        MenuItem::action(tr!(cx, "折叠 / 展开侧栏面板"), ToggleSidebar),
        MenuItem::action(tr!(cx, "文件浏览器"), ToggleFilePanel),
        MenuItem::action(tr!(cx, "本机文件页"), ToggleLocalPanel),
        MenuItem::action(tr!(cx, "命令片段"), ToggleSnippetPanel),
        MenuItem::action(tr!(cx, "命令历史"), ToggleHistoryPanel),
        MenuItem::separator(),
        MenuItem::action(tr!(cx, "左右分屏"), SplitRight),
        MenuItem::action(tr!(cx, "上下分屏"), SplitDown),
        MenuItem::action(tr!(cx, "取消分屏"), CloseSplit),
        MenuItem::separator(),
        MenuItem::action(tr!(cx, "下一个标签"), NextTab),
        MenuItem::action(tr!(cx, "上一个标签"), PrevTab),
        MenuItem::action(tr!(cx, "关闭标签"), CloseTab),
    ]);
    let terminal = Menu::new(tr!(cx, "终端")).items([
        MenuItem::action(tr!(cx, "终端内查找…"), FindInTerminal),
        MenuItem::action(tr!(cx, "同步输入"), ToggleSyncInput),
        MenuItem::action(tr!(cx, "命令发到所有会话…"), BroadcastCommand),
        MenuItem::separator(),
        MenuItem::action(tr!(cx, "键宏…"), MacroManager),
        MenuItem::action(tr!(cx, "命令历史…"), CommandHistory),
        MenuItem::action(tr!(cx, "端口转发…"), OpenForward),
    ]);
    let vault =
        Menu::new(tr!(cx, "凭据")).items([MenuItem::action(tr!(cx, "锁定凭据库"), LockVault)]);
    let appearance =
        Menu::new(tr!(cx, "外观")).items([MenuItem::action(tr!(cx, "切换明暗主题"), ToggleTheme)]);
    let help =
        Menu::new(tr!(cx, "帮助")).items([MenuItem::action(tr!(cx, "关于 RuTerm…"), ShowAbout)]);
    cx.set_menus([app, session, view, terminal, vault, appearance, help]);
}
