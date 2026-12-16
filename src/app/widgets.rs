//! //! 跨模块共用的小部件与帮助函数：输入框样式、步进按钮、右键菜单构建等。

use rgpui::input_ui::{Input, InputState};
use rgpui::{
    App, Button, ButtonVariants, ClickEvent, Context, Entity, IconName, IntoElement, ParentElement,
    PopupMenu, PopupMenuItem, SharedString, Styled, Window, div, px, v_flex,
};

use crate::local_shell::NetTool;
use crate::sessions::AuthMethod;
use crate::tr;

use crate::desktop::Protocol;

use super::*;

/// 认证方式的展示名（"SSH Agent" 是产品名，两种语言都原样显示）。
pub(super) fn auth_label(cx: &App, method: AuthMethod) -> SharedString {
    match method {
        AuthMethod::Agent => tr!(cx, "SSH Agent"),
        AuthMethod::IdentityFile => tr!(cx, "私钥"),
        AuthMethod::Password => tr!(cx, "密码"),
    }
}

/// 设置分页里的 −/＋ 步进按钮：中性描边小按钮，与「关闭」等按钮保持同一观感。
pub(super) fn stepper(
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + Send + Sync + 'static,
) -> Button {
    Button::new(id)
        .label(label)
        .secondary()
        .outline()
        .compact()
        .on_click(on_click)
}

/// 带标题的输入框行。
pub(super) fn labeled_field(
    label: impl Into<SharedString>,
    input: &Entity<InputState>,
    pal: &Palette,
) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().text_sm().child(label.into()))
        .child(styled_input(Input::new(input), pal))
}

/// 统一输入框外观：随主题取底色/文字/边框，保证未聚焦时文字与边框都清晰可辨。
pub(super) fn styled_input(input: Input, pal: &Palette) -> Input {
    input
        .bg(pal.input_bg)
        .text_color(pal.input_text)
        .border_1()
        .border_color(pal.input_border)
}

impl RuTermApp {
    /// 侧边栏右键菜单内容，按目标（空白处 / 分组 / 主机行）给出不同条目。
    /// 顶部常驻的「+ 新建主机」大按钮已取消，新建一律走这里或「会话」菜单。
    ///
    /// 走框架的 `PopupMenu`（`deferred + anchored` 独立图层）而不是手搭浮层：
    /// 手搭的绝对定位浮层留在普通图层里，会被后画的兄弟节点压住 hitbox，
    /// 菜单项收不到 mouse-up，点下去只关菜单不触发。
    #[allow(clippy::too_many_arguments)] // 菜单构建所需的上下文（目标/分组/排序/实体/窗口/菜单）
    pub(super) fn context_menu(
        target: MenuTarget,
        groups: Vec<SharedString>,
        current_group: Option<SharedString>,
        sort: SidebarSort,
        entity: Entity<RuTermApp>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let menu = menu.min_w(px(168.0));
        // 主机行右键「远程桌面…」：用该行地址预填；空白 / 分组处则打开空表单。
        let host_id = match &target {
            MenuTarget::HostId(id) => Some(*id),
            _ => None,
        };
        // 「新建主机…」落在右键目标所在的分组：分组上直接进该组，
        // 主机上沿用该主机的组，空白处则是未分组。
        let target_group = match &target {
            MenuTarget::Group(name) if name.as_str() != UNGROUPED => Some(name.clone()),
            MenuTarget::HostId(_) => current_group.clone(),
            _ => None,
        };
        // 服务器重装 / 改密码后，用户需要同时重记主机指纹和改保存的密码。
        // 只对 SSH 主机显示；私钥与密码主机都适用。
        // 一台机器已配置的协议：菜单只补未配置的那些（串口是本机设备路径，不复用地址）。
        let machine_protocols: Vec<ProtocolKind> = match &target {
            MenuTarget::HostId(id) => {
                let app = entity.read(cx);
                let ids = app.machine_member_ids(*id);
                app.hosts
                    .iter()
                    .filter(|host| ids.contains(&host.id))
                    .map(|host| host.protocol)
                    .collect()
            }
            _ => Vec::new(),
        };
        let is_ssh = machine_protocols.contains(&ProtocolKind::Ssh);
        let menu = match &target {
            MenuTarget::HostId(id) => {
                let id = *id;
                let mut menu = menu
                    .item(Self::menu_item(
                        entity.clone(),
                        tr!(cx, "编辑"),
                        None,
                        false,
                        false,
                        move |this, window, cx| {
                            this.open_form_at(Some(id), None, window, cx);
                        },
                    ))
                    .separator();
                // 「为这台机器添加协议」：同一地址换新协议（如 Ubuntu 上再加 RDP / VNC），
                // 保存后会自动并回同一行，只多一个 chip。
                let addable = [
                    ProtocolKind::Ssh,
                    ProtocolKind::Rdp,
                    ProtocolKind::Vnc,
                    ProtocolKind::Telnet,
                    ProtocolKind::Tcp,
                    ProtocolKind::Ws,
                ];
                let missing: Vec<ProtocolKind> = addable
                    .into_iter()
                    .filter(|protocol| !machine_protocols.contains(protocol))
                    .collect();
                if !missing.is_empty() {
                    // 收进二级菜单，避免主菜单被一串协议撑得过长。
                    let sub_entity = entity.clone();
                    menu = menu.submenu(
                        tr!(cx, "为这台机器添加连接"),
                        window,
                        cx,
                        move |submenu, _, _| {
                            let mut submenu = submenu;
                            for protocol in missing.clone() {
                                let label = protocol.label();
                                let sub_entity = sub_entity.clone();
                                submenu = submenu.item(Self::menu_item(
                                    sub_entity,
                                    label,
                                    None,
                                    false,
                                    false,
                                    move |this, window, cx| {
                                        this.open_form_for_machine(id, protocol, window, cx);
                                    },
                                ));
                            }
                            submenu
                        },
                    );
                    menu = menu.separator();
                }
                // 非手动排序下这几项不生效，禁用比隐藏更容易让人看懂现在为什么不动。
                menu = menu
                    .item(
                        Self::menu_item(
                            entity.clone(),
                            tr!(cx, "上移一位"),
                            None,
                            false,
                            false,
                            move |this, _, cx| this.reorder_host(id, ReorderAction::Up, cx),
                        )
                        .disabled(sort != SidebarSort::Manual),
                    )
                    .item(
                        Self::menu_item(
                            entity.clone(),
                            tr!(cx, "下移一位"),
                            None,
                            false,
                            false,
                            move |this, _, cx| this.reorder_host(id, ReorderAction::Down, cx),
                        )
                        .disabled(sort != SidebarSort::Manual),
                    )
                    .item(
                        Self::menu_item(
                            entity.clone(),
                            tr!(cx, "移到组内最前"),
                            None,
                            false,
                            false,
                            move |this, _, cx| this.reorder_host(id, ReorderAction::Top, cx),
                        )
                        .disabled(sort != SidebarSort::Manual),
                    )
                    .separator();
                menu = menu.item(Self::menu_item(
                        entity.clone(),
                        "Ping",
                        None,
                        false,
                        false,
                        move |this, _, cx| {
                            let Some(host) = this
                                .hosts
                                .iter()
                                .find(|host| host.id == id)
                                .map(|host| host.host.clone())
                            else {
                                return;
                            };
                            this.open_network_tool(&host, NetTool::Ping, cx);
                        },
                    ))
                    .item(Self::menu_item(
                        entity.clone(),
                        tr!(cx, "路由追踪"),
                        None,
                        false,
                        false,
                        move |this, _, cx| {
                            let Some(host) = this
                                .hosts
                                .iter()
                                .find(|host| host.id == id)
                                .map(|host| host.host.clone())
                            else {
                                return;
                            };
                            this.open_network_tool(&host, NetTool::TraceRoute, cx);
                        },
                    ))
                    .separator();
                if is_ssh {
                    menu.item(Self::menu_item(
                        entity.clone(),
                        tr!(cx, "重设 SSH 凭据（重装 / 改密码后）…"),
                        None,
                        false,
                        false,
                        move |this, _, cx| this.ask_reset_trust(id, cx),
                    ))
                } else {
                    menu
                }
            }
            _ => menu,
        };
        let menu = menu
            .item(Self::menu_item(
                entity.clone(),
                tr!(cx, "新建主机…"),
                None,
                false,
                false,
                move |this, window, cx| {
                    this.open_form_in_group(target_group.clone(), window, cx);
                },
            ))
            .item(Self::menu_item(
                entity.clone(),
                tr!(cx, "远程桌面…"),
                Some(IconName::Frame),
                false,
                false,
                move |this, window, cx| match host_id {
                    Some(id) => {
                        let ids = this.machine_member_ids(id);
                        // 机器里已有 RDP / VNC 端点就直接连它，而不是新开一个空表单。
                        let desktop = this
                            .hosts
                            .iter()
                            .find(|host| ids.contains(&host.id) && host.protocol.is_desktop())
                            .cloned();
                        if let Some(host) = desktop {
                            this.open_desktop_for_saved(&host, window, cx);
                            return;
                        }
                        let Some(host) = this.hosts.iter().find(|host| host.id == id).cloned()
                        else {
                            return;
                        };
                        this.open_desktop_prefilled(
                            Protocol::Vnc,
                            host.host,
                            Protocol::Vnc.default_port(),
                            window,
                            cx,
                        );
                    }
                    None => this.new_desktop_with(None, window, cx),
                },
            ))
            .item(Self::menu_item(
                entity.clone(),
                tr!(cx, "本地终端…"),
                Some(IconName::SquareTerminal),
                false,
                false,
                |this, _, cx| {
                    this.open_local_terminal(None, cx);
                },
            ))
            .item(Self::menu_item(
                entity.clone(),
                tr!(cx, "新建分组…"),
                Some(IconName::Folder),
                false,
                false,
                |this, window, cx| {
                    this.open_group_prompt(None, window, cx);
                },
            ));
        let menu = match &target {
            MenuTarget::Group(name) if name.as_str() != UNGROUPED => {
                let renaming = name.clone();
                let deleting = name.clone();
                menu.separator()
                    .item(Self::menu_item(
                        entity.clone(),
                        tr!(cx, "重命名分组…"),
                        None,
                        false,
                        false,
                        move |this, window, cx| {
                            this.open_group_prompt(Some(renaming.clone()), window, cx);
                        },
                    ))
                    .item(Self::menu_item(
                        entity.clone(),
                        tr!(cx, "删除分组"),
                        None,
                        true,
                        false,
                        move |this, _, cx| {
                            this.delete_group(&deleting, cx);
                        },
                    ))
            }
            _ => menu,
        };
        let menu = match &target {
            MenuTarget::HostId(id) => {
                let id = *id;
                let current = current_group.clone();
                let mut menu = menu
                    .separator()
                    .label(tr!(cx, "移动到分组"))
                    .item(Self::menu_item(
                        entity.clone(),
                        UNGROUPED,
                        None,
                        false,
                        current.is_none(),
                        move |this, _, cx| {
                            this.move_host(id, None, cx);
                        },
                    ));
                for name in groups {
                    let group = name.clone();
                    let checked = current.as_ref() == Some(&name);
                    menu = menu.item(Self::menu_item(
                        entity.clone(),
                        name,
                        Some(IconName::Folder),
                        false,
                        checked,
                        move |this, _, cx| {
                            this.move_host(id, Some(group.clone()), cx);
                        },
                    ));
                }
                menu
            }
            _ => menu,
        };
        // 空白处额外给一个批量入口（主机行菜单已经够长，不重复放），
        // 排序方式是全局设置，也只在这里切换，避免每个分组菜单都挂一份。
        let menu = match &target {
            MenuTarget::Blank => menu
                .separator()
                .item(Self::menu_item(
                    entity.clone(),
                    tr!(cx, "导入 ~/.ssh/config…"),
                    None,
                    false,
                    false,
                    |this, _, cx| this.import_ssh_config(cx),
                ))
                .separator()
                .label(tr!(cx, "排序方式"))
                .item(Self::menu_item(
                    entity.clone(),
                    tr!(cx, "手动排序"),
                    None,
                    false,
                    sort == SidebarSort::Manual,
                    |this, _, cx| this.set_host_sort(SidebarSort::Manual, cx),
                ))
                .item(Self::menu_item(
                    entity.clone(),
                    tr!(cx, "按名称排序"),
                    None,
                    false,
                    sort == SidebarSort::Name,
                    |this, _, cx| this.set_host_sort(SidebarSort::Name, cx),
                ))
                .item(Self::menu_item(
                    entity.clone(),
                    tr!(cx, "按最近连接排序"),
                    None,
                    false,
                    sort == SidebarSort::Recent,
                    |this, _, cx| this.set_host_sort(SidebarSort::Recent, cx),
                )),
            _ => menu,
        };
        match target {
            MenuTarget::HostId(id) => menu.separator().item(Self::menu_item(
                entity,
                tr!(cx, "删除"),
                Some(IconName::Delete),
                true,
                false,
                move |this, _, cx| {
                    this.ask_delete(id, cx);
                },
            )),
            _ => menu,
        }
    }

    /// 右键菜单的一项：回调要求 `Send + Sync`，故只捕获实体与标签，不捕获 `&self`。
    pub(super) fn menu_item(
        entity: Entity<RuTermApp>,
        label: impl Into<SharedString>,
        icon: Option<IconName>,
        danger: bool,
        checked: bool,
        run: impl Fn(&mut RuTermApp, &mut Window, &mut Context<RuTermApp>) + Send + Sync + 'static,
    ) -> PopupMenuItem {
        let label = label.into();
        let mut item = PopupMenuItem::new(label).danger(danger).checked(checked);
        if let Some(icon) = icon {
            item = item.icon(icon);
        }
        item.on_click(move |_, window, cx| {
            entity.update(cx, |this, cx| run(this, window, cx));
        })
    }
}
