//! RuTerm：基于 rgpui + rgpui-term 外接 IO 后端的 SSH 客户端。
//!
//! 形态为 GUI 会话管理器：无参数启动即进入主界面，左侧是持久化的主机账号列表，
//! 点击账号即连接；密码认证的账号在连接时临时输入密码（绝不落盘），私钥/Agent
//! 认证直接连接。仍兼容一次性命令行快速连接（带目标参数时首启动即连上该主机）。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod desktop;
mod files;
mod hosts;
mod protocols;
mod session;
mod support;
mod terminal;
mod vault;

// 按职责分目录后，用 re-export 保持原来的 crate::xxx 路径不变，
// 避免几十处引用跟着改（也留出后续逐个收敛到新路径的余地）。
pub(crate) use files::{remote_fs, transfer, zmodem};
pub(crate) use hosts::{config, discovery, remote, sessions, ssh_config};
pub(crate) use support::{i18n, instance, paths, platform, update};
pub(crate) use terminal::{completion, history, local_shell, macros, snippet_presets, snippets};

use rgpui::prelude::*;
use rgpui::{
    App, Bounds, Icon, IconNamed, IntoElement, KeyBinding, NoAction, SharedString, TrayIconEvent,
    Window, WindowBounds, WindowDecorations, WindowOptions, actions, icon_named, px, size,
};

use crate::app::RuTermApp;
use crate::config::SshTarget;
use crate::paths::StorageMode;
use crate::sessions::SessionStore;

/// 系统托盘开关：启动前按 settings.json 设定，设置里改动即时生效。
/// 关闭时连图标都不创建，关窗即退出；win32 没有可靠的「删除图标」接口，
/// 运行中关闭只是把图标置空，完整移除要等下次启动。
pub(crate) static TRAY_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 托盘图标（32px PNG，内嵌避免依赖运行时路径）。
pub(crate) const TRAY_ICON: &[u8] = include_bytes!("../assets/icons/tray-32.png");

/// 当前是否启用托盘（窗口关闭回调与托盘同步都读这里）。
pub(crate) fn tray_enabled() -> bool {
    TRAY_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// 统一的「关闭窗口」处理：启用托盘时只隐藏、会话后台保活；否则移除窗口。
///
/// 自绘标题栏上的关闭按钮（Linux 客户端装饰下系统不接管该按钮）与
/// 平台发来的关闭事件（`on_window_should_close`）必须走同一条路径，
/// 否则两者行为会在启用 / 未启用托盘之间出现分歧。
pub(crate) fn request_window_close(window: &mut Window) {
    if tray_enabled() {
        window.hide_window();
    } else {
        window.remove_window();
    }
}

// 应用自定义图标（来自 lucide，ISC 许可）：rgpui 内置集合里没有合适的
// 「定位」「跟随」「历史」语义。`icon_named!` 会把 assets/lucide 下的 SVG 编译进二进制。
icon_named!(FileIcon, "assets/lucide");

impl RenderOnce for FileIcon {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        Icon::new(self)
    }
}

// 应用级动作：既绑到全局快捷键，也挂在标题栏菜单项上。rgpui 会按键绑定
// 在菜单项右侧自动渲染按键（`PopupMenu::render_key_binding`），因此不再需要在
// 「帮助」菜单里用纯文字罗列快捷键。
actions!(
    ruterm,
    [
        ToggleSidebar,
        ToggleFilePanel,
        ToggleLocalPanel,
        ToggleTheme,
        LockVault,
        NewHost,
        NewLocalTerminal,
        NewRemoteDesktop,
        NextTab,
        PrevTab,
        CloseTab,
        CancelRename,
        OpenSettings,
        CloseSettings,
        CloseHostForm,
        OpenForward,
        SplitRight,
        SplitDown,
        CloseSplit,
        FindInTerminal,
        CloseFind,
        ToggleSyncInput,
        BroadcastCommand,
        CancelBroadcast,
        CancelPlaceholder,
        MacroManager,
        CloseMacroManager,
        ToggleSnippetPanel,
        CloseSnippetEditor,
        CommandHistory,
        CloseCommandHistory,
        ToggleHistoryPanel,
        // 终端剪贴板：Ctrl+C 有选区就复制、没选区把 ^C 送给 shell；
        // Ctrl+Shift+C 只复制（不误发中断），Ctrl+V 粘贴。
        TerminalCopy,
        TerminalCopyText,
        TerminalPaste
    ]
);

fn main() {
    // 快速连接密码的唯一入口：在建立任何线程之前读出并立刻从进程环境中
    // 移除。无论后面走快速连接、--help/--version 还是纯 GUI，密码都不会
    // 留在环境里被随后派生的子进程（本地 shell、编辑器、探测任务）继承。
    let quick_password = SshTarget::take_password_from_env();

    rgpui::init_logging();

    // 带目标参数 → 一次性快速连接兜底；无参数 → 纯 GUI 会话管理器。
    // --help / --version 由 from_args 打印后返回 Ok(None)，这里正常退出（退出码 0）。
    let quick = if std::env::args().nth(1).is_some() {
        match SshTarget::from_args(quick_password) {
            Ok(target) => target,
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(2);
            }
        }
    } else {
        None
    };

    // 单实例：关窗口只是隐藏到托盘，再双击 exe 会又起一个进程读写同一个加密库。
    // 守卫按「用户 + 数据目录」划界：便携模式不同文件夹各用各的数据、各起各的；
    // 同一数据目录的重复启动（含藏进托盘后再双击）由抢不到锁的这次启动把主实例
    // 的窗口带回前台，然后自己退出。
    let mode = StorageMode::detect();
    let claim = instance::claim(mode.dir());
    if let instance::Claim::Activated = claim {
        println!("RuTerm 已在运行（可能藏在系统托盘里），已把它的窗口带到前台。");
        return;
    }
    // 守卫没建起来（候选端口都被无关程序占着）：照常启动，
    // 但要在地面应用的状态栏里说清楚这次不保证单实例。
    let unprotected = matches!(claim, instance::Claim::Unprotected);
    // 主实例侧的等敲门监听线程：抢完锁就起（建窗之前），快速连着的第二次
    // 启动才不会敲不到人；线程只把事件投进通道，激活窗口回到应用主线程做。
    let knock_rx = if let instance::Claim::Primary(listener) = claim {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        instance::spawn_knock_listener(listener, mode.dir(), move || {
            let _ = tx.send(());
        });
        Some(rx)
    } else {
        None
    };

    let app = rgpui_platform::application();
    app.run(move |cx| {
        rgpui::tokio::init(cx);
        // 主题 + 输入子系统必须初始化：否则输入框无配色且
        // 退格/删除等键位动作未注册（无法编辑已输入内容）。
        rgpui::theme::init(cx);
        // theme::init 默认切到亮色；库内主题要等解锁后才能读到，这里先按
        // 非敏感 theme.txt 镜像起窗，避免解锁前后切换主题。
        let store = SessionStore::new(&mode);
        let settings = store.load_settings();
        let ui_theme = store.load_theme_name();
        // 托盘必须在建窗前决定：关闭时窗口直接退出，不留下后台进程。
        TRAY_ENABLED.store(settings.tray, std::sync::atomic::Ordering::Relaxed);
        // 语言管理器同样必须在开窗前装好：首帧的标题栏菜单、侧栏与状态栏就要取词。
        // 读的是 locale.txt 镜像（不是 settings.json，见 SessionStore::locale_path）。
        i18n::install(&store.load_language(), cx);
        app::apply_ui_theme_name(&ui_theme, None, cx);
        rgpui::input_ui::init(cx);
        // 弹窗菜单的键位（Esc 关闭、方向键选择、回车确认）：不初始化时右键菜单
        // 只能用鼠标点，键盘完全关不掉。
        rgpui::menu::init(cx);
        // 全局快捷键：与菜单项上的 action 同名，菜单里会自动显示这组按键。
        cx.bind_keys([
            KeyBinding::new("ctrl-b", ToggleSidebar, None),
            // 文件面板：与「会话」菜单里的“远端文件面板”同一条路径。
            KeyBinding::new("ctrl-shift-b", ToggleFilePanel, None),
            // 本机文件页：远端面板是 ctrl-shift-b，本机加一个 L（local）。
            KeyBinding::new("ctrl-shift-l", ToggleLocalPanel, None),
            KeyBinding::new("ctrl-t", ToggleTheme, None),
            KeyBinding::new("ctrl-shift-k", LockVault, None),
            KeyBinding::new("ctrl-n", NewHost, None),
            KeyBinding::new("ctrl-shift-t", NewLocalTerminal, None),
            // 远程桌面（VNC）：R 取 remote，与本地终端的 T 相邻。
            KeyBinding::new("ctrl-shift-r", NewRemoteDesktop, None),
            // 标签多到溢出后光靠鼠标滚动不够快，配上循环切换。
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PrevTab, None),
            KeyBinding::new("ctrl-pagedown", NextTab, None),
            KeyBinding::new("ctrl-pageup", PrevTab, None),
            // 关标签：终端里的 Ctrl+W 要留给 shell（删词），所以在 Terminal 上下文用 NoAction
            // 抢占、让它原样落到 PTY；焦点在边栏 / 标签栏 / 设置里时 Ctrl+W 才关标签。
            // 想在手敲终端时关标签，用不跟 shell 冲突的 Ctrl+Shift+W。
            KeyBinding::new("ctrl-w", CloseTab, None),
            KeyBinding::new("ctrl-w", NoAction {}, Some("Terminal")),
            KeyBinding::new("ctrl-shift-w", CloseTab, None),
            // 就地改标签名时 Esc 取消（与查找条同一套路，不影响终端里的 Esc）。
            KeyBinding::new("escape", CancelRename, Some("TabRename")),
            KeyBinding::new("ctrl-,", OpenSettings, None),
            // 设置弹窗 / 主机表单：Esc 关闭（输入框持有焦点时也生效）。
            KeyBinding::new("escape", CloseSettings, Some("SettingsDialog")),
            KeyBinding::new("escape", CloseHostForm, Some("HostForm")),
            // 终端内查找：Esc 只在查找条里关闭（终端里的 Esc 仍原样送给 shell）。
            KeyBinding::new("ctrl-f", FindInTerminal, None),
            KeyBinding::new("escape", CloseFind, Some("FindBar")),
            KeyBinding::new("escape", CancelBroadcast, Some("BroadcastDialog")),
            // 命令占位符填写弹窗：Esc 只在弹窗内取消，不影响终端里的 Esc。
            KeyBinding::new("escape", CancelPlaceholder, Some("PlaceholderDialog")),
            // 文件传输：给当前活动会话开 SFTP 上传 / 下载弹窗。
            // 端口转发：给当前活动会话配置本地监听 → 远端目标。
            KeyBinding::new("ctrl-shift-f", OpenForward, None),
            // 分屏：左右 / 上下；同方向再按一次收起，换方向原地换排布。
            KeyBinding::new("ctrl-shift-d", SplitRight, None),
            KeyBinding::new("ctrl-shift-e", SplitDown, None),
            // 键宏管理器：与「会话」菜单里的「键宏…」同一条路径；Esc 只在该弹窗内关闭。
            KeyBinding::new("ctrl-shift-m", MacroManager, None),
            KeyBinding::new("escape", CloseMacroManager, Some("MacroManager")),
            // 命令片段面板：与「视图」菜单里的「命令片段」同一条路径；Esc 只在
            // 内联编辑表单里取消，不影响终端里的 Esc。
            KeyBinding::new("ctrl-shift-s", ToggleSnippetPanel, None),
            KeyBinding::new("escape", CloseSnippetEditor, Some("SnippetEditor")),
            // 命令历史：Ctrl+Shift+H 开关右侧历史面板；弹窗内的 Esc 只关弹窗。
            KeyBinding::new("ctrl-shift-h", ToggleHistoryPanel, None),
            KeyBinding::new("escape", CloseCommandHistory, Some("CommandHistory")),
            // Tab 在 rgpui 的 Root 上下文里被绑成焦点切换，而按键绑定分发早于 on_key_down，
            // 终端元素因此永远收不到 \x09（shell 补全失效）。在 Terminal 上下文用 NoAction
            // 抢占：它比 Root 更深，分发解析到它就停止，按键原样落到 on_key_down 转发给 PTY。
            KeyBinding::new("tab", NoAction {}, Some("Terminal")),
            KeyBinding::new("shift-tab", NoAction {}, Some("Terminal")),
            // 终端复制粘贴：只在终端持有焦点时生效。Ctrl+C 走「有选区复制、无选区
            // 中断」的经典终端语义；Ctrl+Shift+C 永远只复制，避免误发 ^C。
            // Ctrl+V 被抢占后不会再作为 ^V 送给 shell，与 Windows Terminal 一致。
            KeyBinding::new("ctrl-c", TerminalCopy, Some("Terminal")),
            KeyBinding::new("ctrl-shift-c", TerminalCopyText, Some("Terminal")),
            KeyBinding::new("ctrl-v", TerminalPaste, Some("Terminal")),
            KeyBinding::new("ctrl-shift-v", TerminalPaste, Some("Terminal")),
            KeyBinding::new("shift-insert", TerminalPaste, Some("Terminal")),
        ]);
        let mut options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1100.0), px(720.0)),
                cx,
            ))),
            titlebar: Some(rgpui::TitlebarOptions {
                title: Some("RuTerm".into()),
                // 隐藏系统标题栏，改由应用自绘（品牌 + 菜单 + 窗口控制按钮）。
                appears_transparent: true,
                ..Default::default()
            }),
            // Windows 下让标题栏自行处理拖拽与双击（自绘栏注册 WM_NCHITTEST 命中区）；
            // Linux 下则在自绘标题栏里显式接管 start_window_move（见 title_bar.rs）。
            app_owns_titlebar_drag: true,
            // Wayland 下用 app_id 标识窗口：合成器据此分组任务栏图标、匹配
            // 窗口规则，xdg-activation 请求也会带上它（托盘恢复窗口时提示
            // 「有应用想抢焦点」）。反向域名避免与其他应用的标识冲突。
            app_id: Some("com.launcher-rs.ruterm".into()),
            ..Default::default()
        };
        if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            // 自绘标题栏在 Linux 上是客户端装饰：必须明确告诉合成器别再画一套
            // 原生边框，否则请求服务端装饰会静默回退成客户端装饰、窗口既没有
            // 系统拖拽边框也没有我们自己的处理（拖动/缩放/三个按钮全都点不动）。
            // 与框架 TitleBar::window_options() 一致，拖拽与按钮由标题栏接管。
            options.window_decorations = Some(WindowDecorations::Client);
        }
        let opened = cx.open_window(options, |window, cx| {
            let quick = quick.clone();
            let app = cx.new(|cx| RuTermApp::new(quick, window, cx));
            if unprotected {
                app.update(cx, |app, cx| app.warn_unprotected(cx));
            }
            // 启用托盘时关闭按钮改为隐藏：窗口不销毁，会话后台保活；
            // 返回 false 中断关闭，真正退出走托盘"退出"（cx.quit 直接投 WM_QUIT，不经此回调）。
            // 未启用托盘则按普通窗口关闭，直接退出进程。
            window.on_window_should_close(cx, |window, _cx| {
                if tray_enabled() {
                    request_window_close(window);
                    false
                } else {
                    true
                }
            });
            app
        });
        let window_handle = match opened {
            Ok(handle) => handle,
            Err(_) => {
                cx.quit();
                return;
            }
        };
        cx.activate(true);

        // 单实例锁的持有侧：后来的进程敲门核对成功 → 把主窗口带回前台。
        // 监听线程早在抢锁后就起来了，这里只负责把通道事件落到窗口上。
        if let Some(mut rx) = knock_rx {
            let handle = window_handle;
            cx.spawn(async move |cx| {
                while rx.recv().await.is_some() {
                    handle
                        .update(cx, |_, window, _| window.activate_window())
                        .ok();
                }
            })
            .detach();
        }

        // 系统托盘：品牌图标 + 悬停提示 + 右键菜单（活动会话 / 显示主界面 / 退出），
        // 左键单击图标直接恢复主窗口（Windows 后端左键不弹菜单，菜单仅右键弹出）。
        // 默认关闭：只有设置里启用过才创建图标，否则连回调都收不到事件。
        if tray_enabled() {
            cx.set_tray_icon(Some(TRAY_ICON));
            // 菜单与提示由应用按会话列表同步（隐藏到托盘后也能直接跳回某个标签）。
            let _ = window_handle.update(cx, |app, _, cx| app.sync_tray(cx));
        }
        // 回调始终登记：运行中在设置里启用托盘时，图标与菜单立刻可用。
        cx.on_tray_icon_event(move |event, cx| {
            if matches!(event, TrayIconEvent::LeftClick) {
                window_handle
                    .update(cx, |_, window, _| window.activate_window())
                    .ok();
            }
        });
        cx.on_tray_menu_action(move |id: SharedString, cx: &mut App| {
            if let Some(rest) = id.strip_prefix("tab:") {
                if let Ok(tab_id) = rest.parse::<usize>() {
                    let _ = window_handle.update(cx, |app, window, cx| {
                        window.activate_window();
                        app.activate_tab(tab_id, window, cx);
                    });
                }
                return;
            }
            match id.as_ref() {
                "quit" => cx.quit(),
                "show" => {
                    // 从托盘恢复：把隐藏的主窗口重新带到前台。
                    window_handle
                        .update(cx, |_, window, _| window.activate_window())
                        .ok();
                }
                _ => {}
            }
        });
    });
}
