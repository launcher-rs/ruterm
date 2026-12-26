//! 可配置快捷键：动作目录、用户覆盖、校验与 KeyBinding 生成。
//!
//! 分发模型：
//! - 动作目录里的每个应用动作都有默认键位，用户可在「设置 → 快捷键」里改键或解绑；
//!   覆盖存在非敏感的 `shortcuts.json` 镜像（锁库时也能在启动早期生效）和加密库
//!   `settings.shortcuts`（开库后以库内为准），镜像也可以手工编辑。
//! - 纯 `Ctrl+字母` 组合在终端聚焦时一律让位给 shell / tmux：为每个这类应用键位额外
//!   生成一条 `Terminal` 上下文的 `NoAction` 抢占，按键原样落到 PTY。因此 tmux 的
//!   `Ctrl+B`、readline 的 `Ctrl+W` / `Ctrl+N` / `Ctrl+T` 不会被应用快捷键吞掉；
//!   「终端内查找」显式豁免，保持终端内可唤起。
//! - 带 Shift / Alt 的组合（如 `Ctrl+Shift+B`）不产生放行抢占，终端里仍走应用动作。
//! - macOS 默认用 `Cmd+*`（canonical 串 `cmd-*`），不占用 shell 的 `Ctrl+字母`；
//!   固定剪贴板绑定也换成 `Cmd+C` / `Cmd+V`，终端里 `Ctrl+C` 原样作为 `^C` 送出。
//! - Esc 关闭弹窗、终端复制粘贴、Tab 补全放行属于固定绑定，不开放配置。

use std::any::TypeId;
use std::collections::BTreeMap;

use rgpui::{Action, KeyBinding, Keystroke, NoAction};
use serde::{Deserialize, Serialize};

/// 可配置的应用快捷键动作（设置页按 [`ShortcutAction::ALL`] 的顺序列出）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutAction {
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
    OpenSettings,
    FindInTerminal,
    OpenForward,
    SplitRight,
    SplitDown,
    MacroManager,
    ToggleSnippetPanel,
    ToggleHistoryPanel,
}

impl ShortcutAction {
    /// 设置页展示顺序；动作表的唯一来源。
    pub const ALL: &'static [ShortcutAction] = &[
        Self::ToggleSidebar,
        Self::ToggleFilePanel,
        Self::ToggleLocalPanel,
        Self::ToggleTheme,
        Self::LockVault,
        Self::NewHost,
        Self::NewLocalTerminal,
        Self::NewRemoteDesktop,
        Self::NextTab,
        Self::PrevTab,
        Self::CloseTab,
        Self::OpenSettings,
        Self::FindInTerminal,
        Self::OpenForward,
        Self::SplitRight,
        Self::SplitDown,
        Self::MacroManager,
        Self::ToggleSnippetPanel,
        Self::ToggleHistoryPanel,
    ];

    /// 持久化与覆盖表用的稳定 id（改名会丢失用户已保存的覆盖）。
    pub fn id(self) -> &'static str {
        match self {
            Self::ToggleSidebar => "toggle_sidebar",
            Self::ToggleFilePanel => "toggle_file_panel",
            Self::ToggleLocalPanel => "toggle_local_panel",
            Self::ToggleTheme => "toggle_theme",
            Self::LockVault => "lock_vault",
            Self::NewHost => "new_host",
            Self::NewLocalTerminal => "new_local_terminal",
            Self::NewRemoteDesktop => "new_remote_desktop",
            Self::NextTab => "next_tab",
            Self::PrevTab => "prev_tab",
            Self::CloseTab => "close_tab",
            Self::OpenSettings => "open_settings",
            Self::FindInTerminal => "find_in_terminal",
            Self::OpenForward => "open_forward",
            Self::SplitRight => "split_right",
            Self::SplitDown => "split_down",
            Self::MacroManager => "macro_manager",
            Self::ToggleSnippetPanel => "toggle_snippet_panel",
            Self::ToggleHistoryPanel => "toggle_history_panel",
        }
    }

    /// 设置页里的动作名（中文原文即 `tr!` / `translate` 的 key）。
    pub fn label(self) -> &'static str {
        match self {
            Self::ToggleSidebar => "折叠 / 展开侧栏面板",
            Self::ToggleFilePanel => "文件浏览器",
            Self::ToggleLocalPanel => "本机文件页",
            Self::ToggleTheme => "切换明暗主题",
            Self::LockVault => "锁定凭据库",
            Self::NewHost => "新建主机",
            Self::NewLocalTerminal => "本地终端",
            Self::NewRemoteDesktop => "远程桌面",
            Self::NextTab => "下一个标签",
            Self::PrevTab => "上一个标签",
            Self::CloseTab => "关闭标签",
            Self::OpenSettings => "设置…",
            Self::FindInTerminal => "终端内查找…",
            Self::OpenForward => "端口转发…",
            Self::SplitRight => "左右分屏",
            Self::SplitDown => "上下分屏",
            Self::MacroManager => "键宏…",
            Self::ToggleSnippetPanel => "命令片段",
            Self::ToggleHistoryPanel => "命令历史",
        }
    }

    /// 默认键位（按优先级排列；恢复默认时整组还原）。
    ///
    /// Windows / Linux 用 Ctrl；macOS 按平台惯例用 Cmd（`cmd-*`），只在标签切换等
    /// 被系统占用的组合上保留 Ctrl。存 canonical 串（`cmd-*` / `ctrl-*`），不写
    /// `secondary-`：后者解析后的 canonical 形态随平台变化，会让覆盖比对失配。
    #[cfg(not(target_os = "macos"))]
    pub fn defaults(self) -> &'static [&'static str] {
        match self {
            Self::ToggleSidebar => &["ctrl-b"],
            Self::ToggleFilePanel => &["ctrl-shift-b"],
            Self::ToggleLocalPanel => &["ctrl-shift-l"],
            Self::ToggleTheme => &["ctrl-t"],
            Self::LockVault => &["ctrl-shift-k"],
            Self::NewHost => &["ctrl-n"],
            Self::NewLocalTerminal => &["ctrl-shift-t"],
            Self::NewRemoteDesktop => &["ctrl-shift-r"],
            Self::NextTab => &["ctrl-tab", "ctrl-pagedown"],
            Self::PrevTab => &["ctrl-shift-tab", "ctrl-pageup"],
            Self::CloseTab => &["ctrl-w", "ctrl-shift-w"],
            Self::OpenSettings => &["ctrl-,"],
            Self::FindInTerminal => &["ctrl-f"],
            Self::OpenForward => &["ctrl-shift-f"],
            Self::SplitRight => &["ctrl-shift-d"],
            Self::SplitDown => &["ctrl-shift-e"],
            Self::MacroManager => &["ctrl-shift-m"],
            Self::ToggleSnippetPanel => &["ctrl-shift-s"],
            Self::ToggleHistoryPanel => &["ctrl-shift-h"],
        }
    }

    /// macOS 默认键位：Cmd 为主修饰键；`Cmd+Tab` 被系统应用切换占用，
    /// 标签切换保留 `Ctrl+Tab` / `Ctrl+PageUp|PageDown`。
    #[cfg(target_os = "macos")]
    pub fn defaults(self) -> &'static [&'static str] {
        // canonical 串里 cmd 排在 shift 之后（`canonical_trigger` 的固定顺序）。
        match self {
            Self::ToggleSidebar => &["cmd-b"],
            Self::ToggleFilePanel => &["shift-cmd-b"],
            Self::ToggleLocalPanel => &["shift-cmd-l"],
            Self::ToggleTheme => &["cmd-t"],
            Self::LockVault => &["shift-cmd-k"],
            Self::NewHost => &["cmd-n"],
            Self::NewLocalTerminal => &["shift-cmd-t"],
            Self::NewRemoteDesktop => &["shift-cmd-r"],
            Self::NextTab => &["ctrl-tab", "ctrl-pagedown"],
            Self::PrevTab => &["ctrl-shift-tab", "ctrl-pageup"],
            Self::CloseTab => &["cmd-w", "shift-cmd-w"],
            Self::OpenSettings => &["cmd-,"],
            Self::FindInTerminal => &["cmd-f"],
            Self::OpenForward => &["shift-cmd-f"],
            Self::SplitRight => &["shift-cmd-d"],
            Self::SplitDown => &["shift-cmd-e"],
            Self::MacroManager => &["shift-cmd-m"],
            Self::ToggleSnippetPanel => &["shift-cmd-s"],
            Self::ToggleHistoryPanel => &["shift-cmd-h"],
        }
    }

    /// 终端聚焦时是否仍作为应用快捷键拦截。
    /// 只有「终端内查找」专门服务终端，其余一律在终端里让位给 shell / tmux。
    pub fn terminal_ok(self) -> bool {
        matches!(self, Self::FindInTerminal)
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|action| action.id() == id)
    }

    /// 生成该动作的全局键绑定（无上下文）。
    pub fn binding(self, keystroke: &str) -> KeyBinding {
        match self {
            Self::ToggleSidebar => KeyBinding::new(keystroke, crate::ToggleSidebar, None),
            Self::ToggleFilePanel => KeyBinding::new(keystroke, crate::ToggleFilePanel, None),
            Self::ToggleLocalPanel => KeyBinding::new(keystroke, crate::ToggleLocalPanel, None),
            Self::ToggleTheme => KeyBinding::new(keystroke, crate::ToggleTheme, None),
            Self::LockVault => KeyBinding::new(keystroke, crate::LockVault, None),
            Self::NewHost => KeyBinding::new(keystroke, crate::NewHost, None),
            Self::NewLocalTerminal => KeyBinding::new(keystroke, crate::NewLocalTerminal, None),
            Self::NewRemoteDesktop => KeyBinding::new(keystroke, crate::NewRemoteDesktop, None),
            Self::NextTab => KeyBinding::new(keystroke, crate::NextTab, None),
            Self::PrevTab => KeyBinding::new(keystroke, crate::PrevTab, None),
            Self::CloseTab => KeyBinding::new(keystroke, crate::CloseTab, None),
            Self::OpenSettings => KeyBinding::new(keystroke, crate::OpenSettings, None),
            Self::FindInTerminal => KeyBinding::new(keystroke, crate::FindInTerminal, None),
            Self::OpenForward => KeyBinding::new(keystroke, crate::OpenForward, None),
            Self::SplitRight => KeyBinding::new(keystroke, crate::SplitRight, None),
            Self::SplitDown => KeyBinding::new(keystroke, crate::SplitDown, None),
            Self::MacroManager => KeyBinding::new(keystroke, crate::MacroManager, None),
            Self::ToggleSnippetPanel => KeyBinding::new(keystroke, crate::ToggleSnippetPanel, None),
            Self::ToggleHistoryPanel => KeyBinding::new(keystroke, crate::ToggleHistoryPanel, None),
        }
    }
}

/// 用户对默认键位的覆盖：动作 id → 键位列表。
///
/// 未出现的动作走默认键位；`overrides[id] = []` 表示该动作不绑任何键（只能走菜单）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutPrefs {
    #[serde(default)]
    pub overrides: BTreeMap<String, Vec<String>>,
}

impl ShortcutPrefs {
    /// 解析并清洗：未知动作、非法 / 被固定占用 / 重复的键位一律丢弃。
    /// 空串或损坏 JSON 返回默认。
    pub fn from_json(text: &str) -> Self {
        serde_json::from_str::<Self>(text)
            .unwrap_or_default()
            .sanitized()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }

    /// 清洗覆盖表：去掉未知动作与非法键位，等于默认值的覆盖直接删掉。
    pub fn sanitized(mut self) -> Self {
        let mut cleaned = BTreeMap::new();
        for (id, keys) in std::mem::take(&mut self.overrides) {
            let Some(action) = ShortcutAction::from_id(&id) else {
                continue;
            };
            let keys = normalize_key_list(&keys);
            if keys != default_keys(action) {
                cleaned.insert(action.id().to_string(), keys);
            }
        }
        self.overrides = cleaned;
        self
    }

    /// 某动作当前生效的键位（没覆盖就是默认）。
    pub fn keys_for(&self, action: ShortcutAction) -> Vec<String> {
        match self.overrides.get(action.id()) {
            Some(keys) => keys.clone(),
            None => default_keys(action),
        }
    }

    pub fn is_default(&self, action: ShortcutAction) -> bool {
        !self.overrides.contains_key(action.id())
    }

    /// 整组替换某动作的键位；与默认相同则删掉覆盖。
    pub fn set_keys(&mut self, action: ShortcutAction, keys: Vec<String>) {
        let keys = normalize_key_list(&keys);
        if keys == default_keys(action) {
            self.overrides.remove(action.id());
        } else {
            self.overrides.insert(action.id().to_string(), keys);
        }
    }

    /// 恢复单个动作的默认键位。
    pub fn reset(&mut self, action: ShortcutAction) {
        self.overrides.remove(action.id());
    }

    /// 全部恢复默认。
    pub fn reset_all(&mut self) {
        self.overrides.clear();
    }

    /// 键盘归属：哪个动作当前占用该组合（未占用 / 不合法返回 None）。
    pub fn owner_of(&self, key: &str) -> Option<ShortcutAction> {
        let key = canonical_key_string(key)?;
        self.effective_keys()
            .into_iter()
            .find_map(|(action, used)| (used == key).then_some(action))
    }

    /// 当前所有生效的应用快捷键（键位 → 动作），供冲突提示与键宏校验用。
    pub fn effective_keys(&self) -> Vec<(ShortcutAction, String)> {
        let mut out = Vec::new();
        for action in ShortcutAction::ALL {
            for key in self.keys_for(*action) {
                out.push((*action, key));
            }
        }
        out
    }
}

fn default_keys(action: ShortcutAction) -> Vec<String> {
    action
        .defaults()
        .iter()
        .map(|key| (*key).to_string())
        .collect()
}

/// 界面固定占用 / 终端与系统级的组合：不允许分配给应用动作。
/// Ctrl 与 Cmd 两套剪贴板键都列上（Windows/Linux 用 Ctrl，macOS 用 Cmd），
/// macOS 的 Cmd+Q 退出也被占用。
const FIXED_KEYS: &[&str] = &[
    "tab",
    "shift-tab",
    "escape",
    "ctrl-c",
    "ctrl-v",
    "ctrl-shift-c",
    "ctrl-shift-v",
    "cmd-c",
    "cmd-v",
    "shift-cmd-c",
    "shift-cmd-v",
    "cmd-q",
    "cmd-tab",
    "shift-insert",
    "alt-f4",
    "alt-tab",
    "alt-escape",
];

/// 把 keystroke 规范成存储串（修饰键固定顺序 + 小写键名）。
pub fn canonical_keystroke(keystroke: &Keystroke) -> String {
    let mut normalized = keystroke.clone();
    normalized.key = normalized.key.to_ascii_lowercase();
    crate::macros::canonical_trigger(&normalized)
}

/// 存储串 → canonical 串；解析失败或空键名返回 None。
pub fn canonical_key_string(raw: &str) -> Option<String> {
    let keystroke = Keystroke::parse(raw.trim()).ok()?;
    if keystroke.key.is_empty() {
        return None;
    }
    let canonical = canonical_keystroke(&keystroke);
    if FIXED_KEYS.contains(&canonical.as_str()) {
        None
    } else {
        Some(canonical)
    }
}

fn is_fkey(key: &str) -> bool {
    let bytes = key.as_bytes();
    bytes.len() >= 2
        && bytes.len() <= 4
        && bytes[0] == b'f'
        && bytes[1..].iter().all(u8::is_ascii_digit)
}

/// 校验一个待分配的组合键（只查格式与固定占用，不查动作间冲突）。
/// 错误文案是中文原文（同时是 i18n key）。
pub fn validate_keystroke(keystroke: &Keystroke) -> Result<String, String> {
    if keystroke.key.is_empty() {
        return Err("格式不对：应为 ctrl-alt-1 这样的组合键".into());
    }
    let has_primary = keystroke.modifiers.control
        || keystroke.modifiers.alt
        || (cfg!(target_os = "macos") && keystroke.modifiers.platform);
    if !is_fkey(&keystroke.key) && !has_primary {
        return Err("必须带 Ctrl、Cmd 或 Alt（或用 F1–F12）".into());
    }
    let canonical = canonical_keystroke(keystroke);
    if FIXED_KEYS.contains(&canonical.as_str()) {
        return Err("该组合已被终端或系统占用".into());
    }
    Ok(canonical)
}

fn normalize_key_list(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for key in raw {
        let Some(parsed) = Keystroke::parse(key.trim()).ok() else {
            continue;
        };
        let Ok(canonical) = validate_keystroke(&parsed) else {
            continue;
        };
        if !out.contains(&canonical) {
            out.push(canonical);
        }
    }
    out
}

/// 是否为纯 `Ctrl+字母`（无 Alt / Shift / Cmd）——终端里对应标准控制字符，
/// 必须让位给 shell / tmux（tmux 前缀、readline 行编辑都用这一片键位）。
pub fn is_shell_control(keystroke: &Keystroke) -> bool {
    let modifiers = keystroke.modifiers;
    modifiers.control
        && !modifiers.alt
        && !modifiers.shift
        && !modifiers.platform
        && keystroke.key.len() == 1
        && keystroke.key.as_bytes()[0].is_ascii_alphabetic()
}

/// 应用自己的全部键绑定：可配置动作 + 终端上下文放行 + 固定绑定。
pub fn app_bindings(prefs: &ShortcutPrefs) -> Vec<KeyBinding> {
    let mut bindings = Vec::new();
    // 1) 可配置动作（全局上下文）。
    for action in ShortcutAction::ALL {
        for key in prefs.keys_for(*action) {
            bindings.push(action.binding(&key));
        }
    }
    // 2) 终端上下文放行：纯 Ctrl+字母 让位给 shell / tmux。
    //    用户把动作改绑到别的键后，旧键位不再被占用，也就不会再生成放行；
    //    新键位若是纯 Ctrl+字母同样会被放行。
    let mut passthrough: Vec<String> = Vec::new();
    for action in ShortcutAction::ALL {
        if action.terminal_ok() {
            continue;
        }
        for key in prefs.keys_for(*action) {
            if let Ok(keystroke) = Keystroke::parse(&key)
                && is_shell_control(&keystroke)
                && !passthrough.contains(&key)
            {
                passthrough.push(key);
            }
        }
    }
    for key in passthrough {
        bindings.push(KeyBinding::new(&key, NoAction {}, Some("Terminal")));
    }
    // 3) 固定绑定：终端复制粘贴 / Tab 放行 / 各弹窗 Esc 取消。
    bindings.extend(fixed_bindings());
    bindings
}

fn fixed_bindings() -> Vec<KeyBinding> {
    let mut bindings = vec![
        // Tab 在 rgpui 的 Root 上下文里被绑成焦点切换，而按键绑定分发早于 on_key_down，
        // 终端元素因此永远收不到 \x09（shell 补全失效）。在 Terminal 上下文用 NoAction
        // 抢占：它比 Root 更深，分发解析到它就停止，按键原样落到 on_key_down 转发给 PTY。
        KeyBinding::new("tab", NoAction {}, Some("Terminal")),
        KeyBinding::new("shift-tab", NoAction {}, Some("Terminal")),
        // 就地改标签名时 Esc 取消（与查找条同一套路，不影响终端里的 Esc）。
        KeyBinding::new("escape", crate::CancelRename, Some("TabRename")),
        // 设置弹窗 / 主机表单：Esc 关闭（输入框持有焦点时也生效）。
        KeyBinding::new("escape", crate::CloseSettings, Some("SettingsDialog")),
        KeyBinding::new("escape", crate::CloseHostForm, Some("HostForm")),
        // 终端内查找：Esc 只在查找条里关闭（终端里的 Esc 仍原样送给 shell）。
        KeyBinding::new("escape", crate::CloseFind, Some("FindBar")),
        KeyBinding::new("escape", crate::CancelBroadcast, Some("BroadcastDialog")),
        // 命令占位符填写弹窗：Esc 只在弹窗内取消，不影响终端里的 Esc。
        KeyBinding::new(
            "escape",
            crate::CancelPlaceholder,
            Some("PlaceholderDialog"),
        ),
        KeyBinding::new("escape", crate::CloseMacroManager, Some("MacroManager")),
        // 键宏 / 片段 / 历史：Esc 只在各自弹窗内关闭。
        KeyBinding::new("escape", crate::CloseSnippetEditor, Some("SnippetEditor")),
        KeyBinding::new("escape", crate::CloseCommandHistory, Some("CommandHistory")),
    ];
    // 终端剪贴板与退出键按平台区分：
    // - macOS：Cmd+C 只复制选区（不打断 shell），Ctrl+C 不绑定、原样作为 ^C 送给 shell；
    //   Cmd+V 粘贴；Cmd+Q 退出。
    // - Windows / Linux：Ctrl+C 走「有选区复制、无选区中断」的经典终端语义；
    //   Ctrl+Shift+C 永远只复制，避免误发 ^C；Ctrl+V 被抢占后不再作为 ^V 送给 shell。
    #[cfg(target_os = "macos")]
    bindings.extend([
        KeyBinding::new("cmd-c", crate::TerminalCopyText, Some("Terminal")),
        KeyBinding::new("shift-cmd-c", crate::TerminalCopyText, Some("Terminal")),
        KeyBinding::new("cmd-v", crate::TerminalPaste, Some("Terminal")),
        KeyBinding::new("shift-cmd-v", crate::TerminalPaste, Some("Terminal")),
        KeyBinding::new("cmd-q", crate::QuitRuTerm, None),
    ]);
    #[cfg(not(target_os = "macos"))]
    bindings.extend([
        KeyBinding::new("ctrl-c", crate::TerminalCopy, Some("Terminal")),
        KeyBinding::new("ctrl-shift-c", crate::TerminalCopyText, Some("Terminal")),
        KeyBinding::new("ctrl-v", crate::TerminalPaste, Some("Terminal")),
        KeyBinding::new("ctrl-shift-v", crate::TerminalPaste, Some("Terminal")),
        KeyBinding::new("shift-insert", crate::TerminalPaste, Some("Terminal")),
    ]);
    bindings
}

/// 应用自己注册过的动作类型（重绑时据此把它们从现有 keymap 里摘掉，保留库绑定）。
fn app_action_type_ids() -> [TypeId; 33] {
    [
        TypeId::of::<crate::ToggleSidebar>(),
        TypeId::of::<crate::ToggleFilePanel>(),
        TypeId::of::<crate::ToggleLocalPanel>(),
        TypeId::of::<crate::ToggleTheme>(),
        TypeId::of::<crate::LockVault>(),
        TypeId::of::<crate::NewHost>(),
        TypeId::of::<crate::NewLocalTerminal>(),
        TypeId::of::<crate::NewRemoteDesktop>(),
        TypeId::of::<crate::NextTab>(),
        TypeId::of::<crate::PrevTab>(),
        TypeId::of::<crate::CloseTab>(),
        TypeId::of::<crate::OpenSettings>(),
        TypeId::of::<crate::FindInTerminal>(),
        TypeId::of::<crate::OpenForward>(),
        TypeId::of::<crate::SplitRight>(),
        TypeId::of::<crate::SplitDown>(),
        TypeId::of::<crate::MacroManager>(),
        TypeId::of::<crate::ToggleSnippetPanel>(),
        TypeId::of::<crate::ToggleHistoryPanel>(),
        TypeId::of::<crate::TerminalCopy>(),
        TypeId::of::<crate::TerminalCopyText>(),
        TypeId::of::<crate::TerminalPaste>(),
        TypeId::of::<crate::CancelRename>(),
        TypeId::of::<crate::CloseSettings>(),
        TypeId::of::<crate::CloseHostForm>(),
        TypeId::of::<crate::CloseFind>(),
        TypeId::of::<crate::CancelBroadcast>(),
        TypeId::of::<crate::CancelPlaceholder>(),
        TypeId::of::<crate::CloseMacroManager>(),
        TypeId::of::<crate::CloseSnippetEditor>(),
        TypeId::of::<crate::CloseCommandHistory>(),
        TypeId::of::<crate::ShowAbout>(),
        TypeId::of::<crate::QuitRuTerm>(),
    ]
}

fn is_app_owned(action: &dyn Action) -> bool {
    let id = action.as_any().type_id();
    id == TypeId::of::<NoAction>() || app_action_type_ids().contains(&id)
}

/// 按用户覆盖重建应用键绑定：保留 keymap 里库 / 第三方的绑定（Tab 焦点切换、
/// 输入框快捷键、菜单等），只替换应用自己的部分。启动时与设置页改键后都走这里。
pub fn apply(cx: &mut rgpui::App, prefs: &ShortcutPrefs) {
    let existing: Vec<KeyBinding> = {
        let keymap = cx.key_bindings();
        let borrowed = keymap.borrow();
        borrowed.bindings().cloned().collect()
    };
    let foreign: Vec<KeyBinding> = existing
        .into_iter()
        .filter(|binding| !is_app_owned(binding.action()))
        .collect();
    cx.clear_key_bindings();
    cx.bind_keys(foreign);
    cx.bind_keys(app_bindings(prefs));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefs_with(action: ShortcutAction, keys: &[&str]) -> ShortcutPrefs {
        let mut prefs = ShortcutPrefs::default();
        prefs.set_keys(action, keys.iter().map(|key| (*key).to_string()).collect());
        prefs
    }

    #[test]
    fn labels_and_error_messages_are_translated() {
        let table: BTreeMap<String, String> =
            serde_json::from_str(include_str!("../assets/locales/en.json"))
                .expect("en.json 必须是扁平字符串表");
        for action in ShortcutAction::ALL {
            assert!(
                table.contains_key(action.label()),
                "en.json 缺少动作名：{}",
                action.label()
            );
        }
        for key in [
            "格式不对：应为 ctrl-alt-1 这样的组合键",
            "必须带 Ctrl、Cmd 或 Alt（或用 F1–F12）",
            "该组合已被终端或系统占用",
            "该组合已被应用快捷键占用",
            "与「{label}」冲突",
            "与键宏「{name}」冲突",
        ] {
            assert!(table.contains_key(key), "en.json 缺少词条：{key}");
        }
    }

    #[test]
    fn defaults_are_valid_and_unique_across_actions() {
        let mut seen = Vec::new();
        for action in ShortcutAction::ALL {
            assert!(!action.defaults().is_empty(), "{:?} 应有默认键", action);
            for key in action.defaults() {
                let keystroke = Keystroke::parse(key).expect("默认键必须可解析");
                assert_eq!(
                    validate_keystroke(&keystroke).as_deref(),
                    Ok(*key),
                    "默认键本身必须通过校验"
                );
                assert!(
                    !seen.contains(&(*key).to_string()),
                    "默认键 {key} 被多个动作共用"
                );
                seen.push((*key).to_string());
            }
        }
        assert_eq!(
            ShortcutPrefs::default().effective_keys().len(),
            seen.len(),
            "默认配置应覆盖全部默认键"
        );
    }

    #[test]
    fn validate_keystroke_rules() {
        let ok = |raw: &str| validate_keystroke(&Keystroke::parse(raw).unwrap());
        assert_eq!(ok("ctrl-alt-1").as_deref(), Ok("ctrl-alt-1"));
        assert_eq!(ok("ctrl-shift-b").as_deref(), Ok("ctrl-shift-b"));
        assert_eq!(ok("f5").as_deref(), Ok("f5"));
        assert_eq!(ok("ctrl-,").as_deref(), Ok("ctrl-,"));
        // 不带主修饰键的普通键会在打字时误触发。
        assert!(ok("a").is_err());
        assert!(ok("shift-a").is_err());
        // 终端 / 界面 / 系统固定占用。
        assert!(ok("ctrl-c").is_err());
        assert!(ok("ctrl-shift-v").is_err());
        assert!(ok("tab").is_err());
        assert!(ok("escape").is_err());
        assert!(ok("alt-f4").is_err());
        #[cfg(target_os = "macos")]
        {
            // macOS 接受 Cmd 作为主修饰键；Cmd+C / Cmd+Q 属于固定占用。
            assert_eq!(ok("cmd-b").as_deref(), Ok("cmd-b"));
            assert!(ok("cmd-c").is_err());
            assert!(ok("cmd-q").is_err());
        }
        #[cfg(not(target_os = "macos"))]
        assert!(ok("cmd-b").is_err(), "非 macOS 不接受单独的 Cmd/Win");
    }

    #[test]
    fn overrides_roundtrip_and_reset() {
        let mut prefs = prefs_with(ShortcutAction::ToggleSidebar, &["ctrl-alt-b"]);
        assert_eq!(
            prefs.keys_for(ShortcutAction::ToggleSidebar),
            ["ctrl-alt-b"]
        );
        assert!(!prefs.is_default(ShortcutAction::ToggleSidebar));
        let restored = ShortcutPrefs::from_json(&prefs.to_json());
        assert_eq!(restored, prefs);

        // 与默认值相同的覆盖不落盘（默认键位按平台区分）。
        let default_key = ShortcutAction::ToggleSidebar.defaults()[0].to_string();
        prefs.set_keys(ShortcutAction::ToggleSidebar, vec![default_key]);
        assert!(prefs.is_default(ShortcutAction::ToggleSidebar));
        assert!(prefs.overrides.is_empty());

        // 空列表 = 解绑，仍然是否定覆盖。
        let unbound = prefs_with(ShortcutAction::ToggleTheme, &[]);
        assert!(!unbound.is_default(ShortcutAction::ToggleTheme));
        assert!(unbound.keys_for(ShortcutAction::ToggleTheme).is_empty());
        assert_eq!(
            ShortcutPrefs::from_json(&unbound.to_json()).keys_for(ShortcutAction::ToggleTheme),
            Vec::<String>::new()
        );
    }

    #[test]
    fn sanitize_drops_unknown_and_bad_entries() {
        let raw = format!(
            r#"{{
                "overrides": {{
                    "toggle_sidebar": ["ctrl-alt-b", "ctrl-alt-b", "a", "ctrl-c"],
                    "no_such_action": ["ctrl-alt-x"],
                    "split_right": ["{}"]
                }}
            }}"#,
            ShortcutAction::SplitRight.defaults()[0]
        );
        let prefs = ShortcutPrefs::from_json(&raw);
        assert_eq!(
            prefs.keys_for(ShortcutAction::ToggleSidebar),
            ["ctrl-alt-b"]
        );
        // 等于默认值的覆盖被清掉；未知动作被丢弃。
        assert!(prefs.is_default(ShortcutAction::SplitRight));
        assert_eq!(prefs.overrides.len(), 1);
        // 损坏 JSON 回默认。
        assert_eq!(
            ShortcutPrefs::from_json("{ not json"),
            ShortcutPrefs::default()
        );
    }

    #[test]
    fn conflict_detection_tracks_overrides() {
        let prefs = ShortcutPrefs::default();
        let default_key = ShortcutAction::ToggleSidebar.defaults()[0];
        assert_eq!(
            prefs.owner_of(default_key),
            Some(ShortcutAction::ToggleSidebar)
        );
        let prefs = prefs_with(ShortcutAction::ToggleSidebar, &["ctrl-alt-b"]);
        assert_eq!(prefs.owner_of(default_key), None, "旧键位改绑后应释放");
        assert_eq!(
            prefs.owner_of("ctrl-alt-b"),
            Some(ShortcutAction::ToggleSidebar)
        );
    }

    #[test]
    fn shell_control_only_matches_plain_ctrl_letters() {
        let shell = |raw: &str| is_shell_control(&Keystroke::parse(raw).unwrap());
        assert!(shell("ctrl-b"), "tmux 前缀");
        assert!(shell("ctrl-w"), "readline 删词");
        assert!(shell("ctrl-n"), "readline 下一条历史");
        assert!(!shell("ctrl-shift-b"));
        assert!(!shell("ctrl-alt-b"));
        assert!(!shell("ctrl-,"));
        assert!(!shell("ctrl-tab"));
        assert!(!shell("f5"));
    }

    #[test]
    fn bindings_pass_through_ctrl_b_in_terminal_context() {
        // 显式绑定到 Ctrl 组合，避免 macOS 默认 Cmd 键位让断言失去覆盖。
        let mut prefs = ShortcutPrefs::default();
        prefs.set_keys(ShortcutAction::ToggleSidebar, vec!["ctrl-b".into()]);
        prefs.set_keys(
            ShortcutAction::CloseTab,
            vec!["ctrl-w".into(), "ctrl-shift-w".into()],
        );
        prefs.set_keys(ShortcutAction::FindInTerminal, vec!["ctrl-f".into()]);
        let bindings = app_bindings(&prefs);
        let has = |key: &str, action: &str, context: &str| {
            bindings.iter().any(|binding| {
                let keys: Vec<String> = binding
                    .keystrokes()
                    .iter()
                    .map(|keystroke| keystroke.to_string())
                    .collect();
                let debug = format!("{binding:?}");
                keys.iter().any(|k| k.eq_ignore_ascii_case(key))
                    && binding.action().name().ends_with(action)
                    && debug.contains(context)
            })
        };
        // Ctrl+B 既是侧边栏快捷键（终端外），也在终端上下文放行给 tmux。
        assert!(has("ctrl-b", "::ToggleSidebar", "None"));
        assert!(has("ctrl-b", "::NoAction", "Terminal"));
        // Ctrl+W 同理；Ctrl+Shift+W 仍可在终端里关标签。
        assert!(has("ctrl-w", "::CloseTab", "None"));
        assert!(has("ctrl-w", "::NoAction", "Terminal"));
        assert!(has("ctrl-shift-w", "::CloseTab", "None"));
        assert!(!has("ctrl-shift-w", "::NoAction", "Terminal"));
        // 终端内查找显式豁免，终端里不生成放行。
        assert!(!has("ctrl-f", "::NoAction", "Terminal"));
    }

    #[test]
    fn rebinding_moves_terminal_passthrough_with_the_key() {
        let prefs = prefs_with(ShortcutAction::ToggleSidebar, &["ctrl-alt-shift-b"]);
        let bindings = app_bindings(&prefs);
        let debug_has = |key: &str, action: &str, context: &str| {
            bindings.iter().any(|binding| {
                let keys: Vec<String> = binding
                    .keystrokes()
                    .iter()
                    .map(|keystroke| keystroke.to_string())
                    .collect();
                keys.iter().any(|k| k.eq_ignore_ascii_case(key))
                    && binding.action().name().ends_with(action)
                    && format!("{binding:?}").contains(context)
            })
        };
        assert!(debug_has("ctrl-alt-shift-b", "::ToggleSidebar", "None"));
        assert!(!debug_has("ctrl-b", "::ToggleSidebar", "None"));
        assert!(!debug_has("ctrl-b", "::NoAction", "Terminal"));
        assert!(!debug_has("ctrl-alt-shift-b", "::NoAction", "Terminal"));
    }
}
