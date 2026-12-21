//! //! 跨模块共用的小部件与帮助函数：输入框样式、步进按钮、右键菜单构建等。

use rgpui::input_ui::{Input, InputState};
use rgpui::{
    App, Button, ButtonVariants, ClickEvent, Context, Entity, IconName, IntoElement, ParentElement,
    PopupMenu, PopupMenuItem, SharedString, Styled, Window, div, px, v_flex,
};

use crate::local_shell::NetTool;
use crate::sessions::AuthMethod;
use crate::tr;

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
        // 「新建主机…」落在右键目标所在的分组：分组上直接进该组，
        // 主机上沿用该主机的组，空白处则是未分组。
        let target_group = match &target {
            MenuTarget::Group(name) if name.as_str() != UNGROUPED => Some(name.clone()),
            MenuTarget::HostId(_) => current_group.clone(),
            _ => None,
        };
        // 服务器重装 / 改密码后，用户需要同时重记主机指纹和改保存的密码。
        // 只对 SSH 主机显示；私钥与密码主机都适用。
        // 机器的全部端点与默认打开端点：右键「打开」按协议直连，勾选标记默认项。
        let (machine_protocols, machine_hosts, default_endpoint): (
            Vec<ProtocolKind>,
            Vec<HostConfig>,
            Option<i64>,
        ) = match &target {
            MenuTarget::HostId(id) => {
                let app = entity.read(cx);
                let ids = app.machine_member_ids(*id);
                let members: Vec<HostConfig> = app
                    .hosts
                    .iter()
                    .filter(|host| ids.contains(&host.id))
                    .cloned()
                    .collect();
                let default = app.machine_default_id(*id);
                (
                    members.iter().map(|host| host.protocol).collect(),
                    members,
                    default,
                )
            }
            _ => (Vec::new(), Vec::new(), None),
        };
        let is_ssh = machine_protocols.contains(&ProtocolKind::Ssh);
        let menu = match &target {
            MenuTarget::HostId(id) => {
                let id = *id;
                let mut menu = menu;
                if machine_hosts.len() > 1 {
                    // 多协议机器：右键「打开」列出全部端点，选哪个协议直接连哪个。
                    // 子菜单标签取最短可区分形式：协议唯一时只写协议名，同协议多条才带 host:port。
                    let mut protocol_counts: std::collections::HashMap<ProtocolKind, usize> =
                        std::collections::HashMap::new();
                    for member in &machine_hosts {
                        *protocol_counts.entry(member.protocol).or_insert(0) += 1;
                    }
                    let labels: Vec<(i64, SharedString)> = machine_hosts
                        .iter()
                        .map(|member| {
                            let label =
                                if protocol_counts.get(&member.protocol).copied().unwrap_or(0) <= 1
                                {
                                    member.protocol.label().to_string()
                                } else if member.protocol == ProtocolKind::Serial {
                                    format!("{} · {}", member.protocol.label(), member.host)
                                } else {
                                    format!(
                                        "{} · {}:{}",
                                        member.protocol.label(),
                                        member.host,
                                        member.port
                                    )
                                };
                            (member.id, SharedString::from(label))
                        })
                        .collect();
                    let sub_entity = entity.clone();
                    let default = default_endpoint;
                    menu = menu.submenu(tr!(cx, "打开"), window, cx, move |submenu, _, _| {
                        let mut submenu = submenu;
                        for (member_id, label) in labels.clone() {
                            let sub_entity = sub_entity.clone();
                            submenu = submenu.item(Self::menu_item(
                                sub_entity,
                                label,
                                None,
                                false,
                                default == Some(member_id),
                                move |this, window, cx| this.click_host(member_id, window, cx),
                            ));
                        }
                        submenu
                    });
                } else {
                    let target_id = machine_hosts.first().map(|host| host.id).unwrap_or(id);
                    menu = menu.item(Self::menu_item(
                        entity.clone(),
                        tr!(cx, "打开"),
                        None,
                        false,
                        false,
                        move |this, window, cx| this.click_host(target_id, window, cx),
                    ));
                }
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
                // 三项排序收进二级菜单，主菜单不再被占三行；非手动排序下子项禁用，
                // 禁用比隐藏更容易让人看懂现在为什么不动。
                let up_label = tr!(cx, "上移一位");
                let down_label = tr!(cx, "下移一位");
                let top_label = tr!(cx, "移到组内最前");
                let order_entity = entity.clone();
                menu = menu.submenu(tr!(cx, "调整顺序"), window, cx, move |submenu, _, _| {
                    let mut submenu = submenu;
                    for (label, action) in [
                        (up_label.clone(), ReorderAction::Up),
                        (down_label.clone(), ReorderAction::Down),
                        (top_label.clone(), ReorderAction::Top),
                    ] {
                        let item_entity = order_entity.clone();
                        submenu = submenu.item(
                            Self::menu_item(
                                item_entity,
                                label,
                                None,
                                false,
                                false,
                                move |this, _, cx| this.reorder_host(id, action, cx),
                            )
                            .disabled(sort != SidebarSort::Manual),
                        );
                    }
                    submenu
                });
                // Ping / 路由追踪属于辅助网络工具，同样收进二级菜单，减少主菜单噪音。
                let ping_entity = entity.clone();
                let trace_entity = entity.clone();
                let trace_label = tr!(cx, "路由追踪");
                menu = menu
                    .submenu(tr!(cx, "网络工具"), window, cx, move |submenu, _, _| {
                        submenu
                            .item(Self::menu_item(
                                ping_entity.clone(),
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
                                trace_entity.clone(),
                                trace_label.clone(),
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
                    })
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
                let sub_entity = entity.clone();
                let sub_groups = groups.clone();
                // 分组可能很多，收进二级菜单，主菜单不再被一串组名撑长。
                menu.separator().submenu(
                    tr!(cx, "移动到分组"),
                    window,
                    cx,
                    move |submenu, _, _| {
                        let mut submenu = submenu;
                        submenu = submenu.item(Self::menu_item(
                            sub_entity.clone(),
                            UNGROUPED,
                            None,
                            false,
                            current.is_none(),
                            move |this, _, cx| {
                                this.move_host(id, None, cx);
                            },
                        ));
                        for name in sub_groups.clone() {
                            let group = name.clone();
                            let checked = current.as_ref() == Some(&name);
                            submenu = submenu.item(Self::menu_item(
                                sub_entity.clone(),
                                name,
                                Some(IconName::Folder),
                                false,
                                checked,
                                move |this, _, cx| {
                                    this.move_host(id, Some(group.clone()), cx);
                                },
                            ));
                        }
                        submenu
                    },
                )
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
