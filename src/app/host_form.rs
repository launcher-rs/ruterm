//! //! 新建 / 编辑主机表单：字段收集、私钥（文件 / 内嵌）保存、跳板机与协议偏好持久化。

use rgpui::components::Select;
use rgpui::input_ui::{Input, InputContentType, InputState};
use rgpui::prelude::*;
use rgpui::{
    AnyElement, Button, ButtonVariants, Context, Entity, FontWeight, Icon, IconName,
    InteractiveElement, IntoElement, MouseButton, ParentElement, ScrollableElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, h_flex, px, v_flex,
};

use crate::NewHost;
use crate::sessions::{
    AuthMethod, HostConfig, HostExtras, ProtocolKind, ProxyChoice, SerialFlow, SerialParams,
    SerialParity, WsMode, WsParams,
};
use crate::tr;

use super::remote_desktop::{desktop_cache_key, store_desktop_secret_after_save};
use super::*;

/// 新建表单的预填种子：局域网发现 / "为机器添加协议"都会用它带初值进入表单。
pub(super) struct FormSeed {
    /// 目标协议。
    pub(super) protocol: ProtocolKind,
    /// 主机地址（串口为设备路径）。
    pub(super) host: String,
    /// 端口；`None` 表示用协议默认端口（桌面 / SSH 通常如此）。
    pub(super) port: Option<u16>,
    /// 展示名预填（"为机器添加协议"沿用机器展示名）。
    pub(super) name: Option<String>,
    /// 登录用户预填。
    pub(super) user: Option<String>,
    /// 新建端点要归属的机器 id；0＝新建一台机器（迁移时按地址再归并）。
    pub(super) machine_id: i64,
}

/// 表单左侧导航的分栏（参考 WindTerm 新建会话页的分类导航）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FormSection {
    /// 会话：展示名、地址、端口、用户名、密码、分组 / 跳板机。
    Session,
    /// 认证（仅 SSH）：认证方式、私钥来源 / 路径、口令。
    Auth,
    /// 终端（仅 SSH）：X11 转发等终端行为。
    Terminal,
    /// 串口（仅串口）：检测到的端口与串口参数。
    Serial,
    /// WebSocket（仅 WS）：对端类型、URL 路径、TLS。
    Ws,
    /// 代理（除串口外的 TCP 类协议）：继承全局 / 直连 / 自定义。
    Proxy,
}

impl FormSection {
    fn label(self) -> &'static str {
        match self {
            FormSection::Session => "会话",
            FormSection::Auth => "认证",
            FormSection::Terminal => "终端",
            FormSection::Serial => "串口",
            FormSection::Ws => "WebSocket",
            FormSection::Proxy => "代理",
        }
    }

    /// 当前协议下可见的分栏（顺序即左侧导航顺序）。
    fn for_protocol(protocol: ProtocolKind) -> Vec<FormSection> {
        let mut sections = vec![FormSection::Session];
        match protocol {
            ProtocolKind::Ssh => {
                sections.extend([FormSection::Auth, FormSection::Terminal, FormSection::Proxy])
            }
            ProtocolKind::Serial => sections.push(FormSection::Serial),
            ProtocolKind::Ws => sections.extend([FormSection::Ws, FormSection::Proxy]),
            ProtocolKind::Telnet | ProtocolKind::Tcp | ProtocolKind::Rdp | ProtocolKind::Vnc => {
                sections.push(FormSection::Proxy)
            }
        }
        sections
    }

    /// 表单分栏对应的协议图标。
    fn icon(self, protocol: ProtocolKind) -> rgpui::IconName {
        match self {
            FormSection::Session => protocol_icon(protocol),
            FormSection::Auth => rgpui::IconName::File,
            FormSection::Terminal => rgpui::IconName::Network,
            FormSection::Serial => rgpui::IconName::Cpu,
            FormSection::Ws => rgpui::IconName::Globe,
            FormSection::Proxy => rgpui::IconName::Network,
        }
    }
}

/// 协议在多行分段与表单标签页上的图标（与主机列表 `host_icon` 的协议口径一致）。
fn protocol_icon(protocol: ProtocolKind) -> rgpui::IconName {
    match protocol {
        ProtocolKind::Telnet | ProtocolKind::Ws => rgpui::IconName::Globe,
        ProtocolKind::Tcp | ProtocolKind::Ssh => rgpui::IconName::Network,
        ProtocolKind::Serial => rgpui::IconName::Cpu,
        ProtocolKind::Rdp | ProtocolKind::Vnc => rgpui::IconName::Frame,
    }
}

/// 新建/编辑主机表单（各字段为受控输入状态）。
pub(super) struct NewHostForm {
    /// 连接协议：决定下方哪些字段与认证方式有效。
    pub(super) protocol: ProtocolKind,
    pub(super) name: Entity<InputState>,
    pub(super) host: Entity<InputState>,
    pub(super) port: Entity<InputState>,
    pub(super) user: Entity<InputState>,
    pub(super) key_path: Entity<InputState>,
    /// 私钥来源：true＝内嵌到加密库（PEM 存库），false＝本地文件路径。
    pub(super) key_inline: bool,
    /// 本次表单里新导入的私钥 PEM（仅内存；保存时才写入加密库）。
    pub(super) key_data: Option<String>,
    /// 导入的私钥文件名，仅用于界面提示（绝不展示内容）。
    pub(super) key_label: Option<String>,
    /// 加密私钥口令（可选）。保存时勾选入库则写加密库，否则仅本次内存缓存；绝不落明文。
    pub(super) passphrase: Entity<InputState>,
    /// 远程桌面（RDP / VNC）新密码。已保存的密码不会回填显示；留空＝不改动。
    pub(super) password: Entity<InputState>,
    /// 表单层"保存口令到加密库"开关（默认否＝仅本次内存持有）。
    pub(super) save_secret: bool,
    pub(super) auth: AuthMethod,
    /// 保存到的分组；None＝未分组。从分组右键进入时预填该组，编辑时预填原归属。
    pub(super) group: Option<SharedString>,
    /// 跳板机（另一台已保存主机的 id）；None＝直连。
    pub(super) jump: Option<i64>,
    /// 串口波特率（仅 Serial 协议有效）。
    pub(super) baud: u32,
    /// 串口数据位（5–8）。
    pub(super) data_bits: u8,
    /// 串口校验位。
    pub(super) parity: SerialParity,
    /// 串口停止位（1 / 2）。
    pub(super) stop_bits: u8,
    /// 串口流控。
    pub(super) flow: SerialFlow,
    /// WebSocket URL 路径（仅 Ws 协议有效；空串按 "/" 处理）。
    pub(super) ws_path: Entity<InputState>,
    /// WebSocket 是否走 TLS（wss://）。
    pub(super) ws_tls: bool,
    /// WebSocket 对端类型（原始字节 / ttyd / GoTTY / 自动识别）。
    pub(super) ws_mode: WsMode,
    /// 左侧导航当前停留的分栏。
    pub(super) section: FormSection,
    /// 表单打开时枚举到的本机串口（点「刷新」重取）。
    pub(super) serial_ports: Vec<String>,
    /// SSH 是否请求 X11 转发（仅 Ssh 协议有效）。
    pub(super) x11_forward: bool,
    /// 代理选择（跟随默认 / 强制直连 / 指定某个代理档案）。
    pub(super) proxy_choice: ProxyChoice,
    /// Some(id)＝编辑既有主机（保存时按该 id 原位替换）。
    /// 用 id 而非下标：表单开着时列表可能被后台整表替换，下标会指向别的行。
    pub(super) editing: Option<i64>,
    /// 当前编辑的机器名下全部端点 id（含正在编辑的那个）。
    /// 多协议机器打开编辑时，协议标签据此把已配置协议都标成选中态，并可点击切换端点。
    pub(super) machine_members: Vec<i64>,
    /// 保存后端点归属的机器 id；编辑沿用原值，"为机器添加协议"沿用该机器。
    /// 0＝新建机器，迁移阶段按地址分配。
    pub(super) machine_id: i64,
}

impl RuTermApp {
    /// 打开新建主机表单（未分组）。
    pub(super) fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_form_at(None, None, window, cx);
    }

    /// 打开新建主机表单并预选分组（分组右键「新建主机…」进入）。
    pub(super) fn open_form_in_group(
        &mut self,
        group: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_form_at(None, group, window, cx);
    }

    /// 打开新建 / 编辑表单；edit_id 为 Some 时以该主机字段预填。
    /// `group` 是新建主机的预选分组（编辑时为 None，按原归属预填）。
    pub(super) fn open_form_at(
        &mut self,
        edit_id: Option<i64>,
        group: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_form_with(edit_id, None, group, window, cx);
    }

    /// 从局域网发现新建主机：协议 / 地址 / 端口预填，认证方式留给表单里的用户。
    pub(super) fn open_form_prefilled(
        &mut self,
        protocol: ProtocolKind,
        host: String,
        port: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_form_with(
            None,
            Some(FormSeed {
                protocol,
                host,
                port: Some(port),
                name: None,
                user: None,
                machine_id: 0,
            }),
            None,
            window,
            cx,
        );
    }

    fn open_form_with(
        &mut self,
        edit_id: Option<i64>,
        seed: Option<FormSeed>,
        group: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = edit_id.and_then(|id| self.hosts.iter().find(|host| host.id == id).cloned());
        let editing = existing.is_some();
        let protocol = existing
            .as_ref()
            .map(|host| host.protocol)
            .or_else(|| seed.as_ref().map(|seed| seed.protocol))
            .unwrap_or_default();
        let auth = existing
            .as_ref()
            .map(|host| host.auth)
            .unwrap_or(AuthMethod::Agent);
        let edit_id = if editing { edit_id } else { None };
        // 新建用调用方给的分组；编辑回填主机当前归属（可在表单里改）。
        let group = match existing.as_ref() {
            Some(host) => self
                .sidebar
                .group_of(host.id)
                .map(|name| SharedString::from(name.to_string())),
            None => group,
        };
        let placeholder_name: SharedString = if editing {
            "".into()
        } else {
            tr!(cx, "展示名（留空用主机地址）")
        };
        // 串口 / WebSocket 的附加参数：编辑时回填主机记录，新建按默认 115200 8-N-1 与 ws://。
        let saved_extras = existing
            .as_ref()
            .map(|host| host.extras.clone())
            .unwrap_or_default();
        let saved_serial = saved_extras.serial.unwrap_or_default();
        let saved_ws = saved_extras.ws.unwrap_or_default();
        let saved_ssh = saved_extras.ssh.unwrap_or_default();
        let mut saved_proxy = saved_extras.proxy.unwrap_or(ProxyChoice::Inherit);
        // 旧版主机内联自定义代理：并入代理管理器，表单改用具名档案选择。
        if let ProxyChoice::Custom(config) = &saved_proxy {
            let name_hint = existing
                .as_ref()
                .map(|host| {
                    if host.name.trim().is_empty() {
                        host.host.clone()
                    } else {
                        host.name.clone()
                    }
                })
                .unwrap_or_default();
            let id = self.ensure_proxy_profile(&name_hint, config, cx);
            saved_proxy = ProxyChoice::Profile(id);
        }
        // 指向已删除代理档案的旧值回退为跟随默认，避免保存后仍引用不存在的档案。
        if matches!(saved_proxy, ProxyChoice::Profile(id) if self.network_prefs.profile(id).is_none())
        {
            saved_proxy = ProxyChoice::Inherit;
        }
        // 机器名下全部端点：编辑既有端点按当前归属查；"为机器添加协议"按 seed 的
        // machine_id 查（新端点尚未入库，也要把机器已有协议高亮出来）。
        let machine_members: Vec<i64> = match (&existing, seed.as_ref().map(|seed| seed.machine_id))
        {
            (Some(host), _) => self.machine_member_ids(host.id),
            (None, Some(machine_id)) if machine_id != 0 => self.machines.members_of(machine_id),
            _ => Vec::new(),
        };
        let form = NewHostForm {
            protocol,
            name: cx.new(|cx| {
                let input = InputState::new(window, cx).placeholder(placeholder_name);
                match &existing {
                    Some(host) => input.default_value(host.name.clone()),
                    None => match seed.as_ref().and_then(|seed| seed.name.as_ref()) {
                        Some(name) => input.default_value(name.clone()),
                        None => input,
                    },
                }
            }),
            host: cx.new(|cx| {
                // 串口的 host 字段装的是设备路径，占位文案跟着换。
                let host_placeholder = if protocol == ProtocolKind::Serial {
                    tr!(cx, "设备路径（COM3 / /dev/ttyUSB0）")
                } else {
                    tr!(cx, "host 或 IP")
                };
                let input = InputState::new(window, cx).placeholder(host_placeholder);
                match &existing {
                    Some(host) => input.default_value(host.host.clone()),
                    None => match seed.as_ref().map(|seed| seed.host.as_str()) {
                        Some(host) if !host.is_empty() => input.default_value(host.to_string()),
                        _ => input,
                    },
                }
            }),
            port: cx.new(|cx| {
                // 没有默认端口的协议（裸 TCP 必填、串口无端口）留空，不预填 0。
                // seed 显式给了端口（局域网发现）就用它；否则按协议默认端口。
                let default_port = seed
                    .as_ref()
                    .and_then(|seed| seed.port)
                    .map(|port| port.to_string())
                    .unwrap_or_else(|| {
                        let port = protocol.default_port();
                        if port == 0 {
                            String::new()
                        } else {
                            port.to_string()
                        }
                    });
                match &existing {
                    Some(host) => InputState::new(window, cx).default_value(host.port.to_string()),
                    None => InputState::new(window, cx).default_value(default_port),
                }
            }),
            user: cx.new(|cx| {
                let input = InputState::new(window, cx).placeholder(tr!(cx, "登录用户名"));
                match &existing {
                    Some(host) => input.default_value(host.user.clone()),
                    None => match seed.as_ref().and_then(|seed| seed.user.as_ref()) {
                        Some(user) => input.default_value(user.clone()),
                        None => input,
                    },
                }
            }),
            key_path: cx.new(|cx| {
                let input = InputState::new(window, cx).placeholder("~/.ssh/id_ed25519");
                match &existing {
                    Some(host) => input.default_value(host.key_path.clone()),
                    None => input,
                }
            }),
            // 口令永不回填：编辑时留空即"不改动已保存的秘密"。
            passphrase: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(tr!(cx, "私钥口令（可选，留空则连接时按需询问）"))
            }),
            password: cx.new(|cx| {
                InputState::new(window, cx).placeholder(tr!(cx, "已保存密码不会显示，留空则不改动"))
            }),
            key_inline: existing.as_ref().is_some_and(|host| host.key_inline),
            key_data: None,
            key_label: None,
            save_secret: false,
            auth,
            group,
            jump: existing.as_ref().and_then(|host| host.proxy_jump),
            baud: saved_serial.baud,
            data_bits: saved_serial.data_bits,
            parity: saved_serial.parity,
            stop_bits: saved_serial.stop_bits,
            flow: saved_serial.flow,
            ws_path: cx.new(|cx| {
                let input = InputState::new(window, cx)
                    .placeholder(tr!(cx, "留空：网关默认 /ws，原始字节为 /"));
                if saved_ws.path.is_empty() {
                    input
                } else {
                    input.default_value(saved_ws.path.clone())
                }
            }),
            ws_tls: saved_ws.tls,
            // 新建默认自动识别网关；编辑沿用已保存类型（旧配置缺省为原始字节）。
            ws_mode: if existing.is_some() {
                saved_ws.mode
            } else {
                WsMode::Auto
            },
            section: FormSection::Session,
            serial_ports: crate::protocols::serial::available_ports(),
            x11_forward: saved_ssh.x11_forward,
            proxy_choice: saved_proxy,
            editing: edit_id,
            machine_members,
            machine_id: existing
                .as_ref()
                .map(|host| host.machine_id)
                .or_else(|| seed.as_ref().map(|seed| seed.machine_id))
                .unwrap_or(0),
        };
        self.new_host = Some(form);
        // 表单打开即把焦点交给"主机地址"输入框：退格/删除等键位动作只在输入框
        // 持有焦点（"Input" 键位上下文激活）时才会派发，主动聚焦让删除键即时可用。
        if let Some(form) = self.new_host.as_ref() {
            form.host.update(cx, |state, cx| state.focus(window, cx));
        }
        self.status = if editing {
            tr!(cx, "编辑主机")
        } else {
            tr!(cx, "填写主机信息")
        };
        cx.notify();
    }

    /// 该机器名下是否挂着串口端点（串口是本机设备，不与其他协议共享机器实体）。
    fn machine_has_serial(&self, machine_id: i64) -> bool {
        if machine_id == 0 {
            return false;
        }
        let members = self.machines.members_of(machine_id);
        self.hosts
            .iter()
            .any(|host| members.contains(&host.id) && host.protocol == ProtocolKind::Serial)
    }

    /// 当前表单保存后是否会并入既有机器（新增端点）；串口 / 串口机器一律另起机器。
    fn form_attaches_machine(&self, form: &NewHostForm) -> bool {
        form.editing.is_none()
            && form.protocol != ProtocolKind::Serial
            && form.machine_id != 0
            && !form.machine_members.is_empty()
            && !self.machine_has_serial(form.machine_id)
    }

    /// Esc（HostForm 上下文）：等同取消按钮，关闭表单。
    pub(super) fn close_host_form_action(
        &mut self,
        _: &crate::CloseHostForm,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.new_host.is_some() {
            self.cancel_form(cx);
        }
    }

    /// 关闭新建表单（不保存）。
    pub(super) fn cancel_form(&mut self, cx: &mut Context<Self>) {
        self.new_host = None;
        self.status = tr!(cx, "就绪");
        cx.notify();
    }

    /// 保存新建/编辑表单到列表并持久化；校验失败则保留表单。
    pub(super) fn save_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.new_host.as_ref() else {
            return;
        };
        let editing = form.editing;
        let protocol = form.protocol;
        // 新端点归属的机器：串口是本机设备，永不并入远端机器；从串口机器切到别的协议
        // 同样另起新机器。编辑既有端点沿用原归属（编辑不会跨协议）。
        let machine_id = if editing.is_some() {
            form.machine_id
        } else if protocol == ProtocolKind::Serial
            || (form.machine_id != 0 && self.machine_has_serial(form.machine_id))
        {
            0
        } else {
            form.machine_id
        };
        // 在既有机器上新增协议端点（编辑中点未配置协议 tab 进入，尚未入库）。
        let adding_to_machine = editing.is_none() && machine_id != 0;
        // 只有 SSH 使用认证材料：Telnet / 桌面协议一律归零，
        // 避免把旧 SSH 主机的私钥配置带到别的会话里。
        let auth = if protocol == ProtocolKind::Ssh {
            form.auth
        } else {
            AuthMethod::Agent
        };
        let passphrase = form.passphrase.read(cx).value().trim().to_string();
        let password = form.password.read(cx).value().trim().to_string();
        let save_secret = form.save_secret;
        let group = form.group.clone();
        // 跳板机是 SSH 专属：切到其它协议时连同旧值一起清掉，
        // 避免之后被当成 SSH 跳板机去连接一个非 SSH 端口。
        let jump = if protocol == ProtocolKind::Ssh {
            form.jump
        } else {
            None
        };
        let key_inline = protocol == ProtocolKind::Ssh && form.key_inline;
        let key_data = form.key_data.clone();
        let host_raw = form.host.read(cx).value().trim().to_string();
        let key_path = form.key_path.read(cx).value().trim().to_string();
        // 端口留空沿用协议默认；填了但解析不出（如 22q2、超 u16 的 99999）必须
        // 显式报错——静默改写成默认端口会让「保存的」和「输入的」悄悄不一致，
        // 之后连接失败极难归因。串口没有端口概念，恒为 0。
        let port_raw = form.port.read(cx).value().trim().to_string();
        let port = if protocol == ProtocolKind::Serial {
            0
        } else if port_raw.is_empty() {
            protocol.default_port()
        } else {
            match port_raw.parse::<u16>() {
                Ok(port) if port != 0 => port,
                _ => {
                    self.status = tr!(
                        cx,
                        "保存失败：端口「{port_raw}」无效（应为 1-65535 的数字）",
                        port_raw = port_raw
                    );
                    cx.notify();
                    return;
                }
            }
        };
        // 协议附加参数：只收当前协议有意义的那份（另一类不写，改协议不留残值）。
        let ws_path_raw = form.ws_path.read(cx).value().trim().to_string();
        let extras = HostExtras {
            serial: (protocol == ProtocolKind::Serial).then_some(SerialParams {
                baud: form.baud,
                data_bits: form.data_bits,
                parity: form.parity,
                stop_bits: form.stop_bits,
                flow: form.flow,
            }),
            ws: (protocol == ProtocolKind::Ws).then_some(WsParams {
                path: ws_path_raw,
                tls: form.ws_tls,
                mode: form.ws_mode,
            }),
            ssh: (protocol == ProtocolKind::Ssh).then_some(crate::sessions::SshParams {
                x11_forward: form.x11_forward,
            }),
            proxy: if protocol == ProtocolKind::Serial {
                None
            } else {
                match &form.proxy_choice {
                    // 跟随默认无需写库（缺字段即跟随），避免留空记录。
                    ProxyChoice::Inherit => None,
                    ProxyChoice::Direct => Some(ProxyChoice::Direct),
                    ProxyChoice::Profile(id) if self.network_prefs.profile(*id).is_some() => {
                        Some(ProxyChoice::Profile(*id))
                    }
                    // 指向已删除档案的引用不再写库，回退为跟随默认。
                    ProxyChoice::Profile(_) => None,
                    ProxyChoice::Custom(cfg) => Some(ProxyChoice::Custom(cfg.clone())),
                }
            },
        };
        let mut host = HostConfig {
            protocol,
            id: 0,
            machine_id,
            name: form.name.read(cx).value().trim().to_string(),
            host: host_raw.clone(),
            port,
            user: form.user.read(cx).value().trim().to_string(),
            auth,
            key_path: if key_inline { String::new() } else { key_path },
            key_inline: auth == AuthMethod::IdentityFile && key_inline,
            favorite: false,
            proxy_jump: jump,
            extras,
        };
        if host.protocol == ProtocolKind::Ssh && host.key_inline {
            if self.vault.is_none() {
                self.status = tr!(
                    cx,
                    "内嵌私钥需要加密凭据库（当前不可用），请改用本地私钥文件"
                );
                cx.notify();
                return;
            }
            let existing = editing
                .and_then(|id| self.hosts.iter().find(|host| host.id == id))
                .is_some_and(|current| current.key_inline);
            if key_data.is_none() && !existing {
                self.status = tr!(
                    cx,
                    "请先导入私钥文件（选择「内嵌到加密库」后点「导入私钥…」）"
                );
                cx.notify();
                return;
            }
        }
        if let Some(error) = host.validate() {
            log::warn!("保存主机失败: {error}");
            self.status = tr!(cx, "保存失败：{error}", error = error);
            cx.notify();
            return;
        }
        // 跳板机引用必须是仍存在的另一台主机，且不能自己挂自己或形成两级以上链。
        if let Some(jump_id) = host.proxy_jump {
            let self_id = editing
                .and_then(|id| self.hosts.iter().find(|host| host.id == id))
                .map(|host| host.id);
            match self.hosts.iter().find(|item| item.id == jump_id) {
                None => {
                    self.status = tr!(cx, "所选跳板机已不存在，请重新选择");
                    cx.notify();
                    return;
                }
                Some(jump) if Some(jump.id) == self_id => {
                    self.status = tr!(cx, "不能把主机自己设为跳板机");
                    cx.notify();
                    return;
                }
                Some(jump) if jump.proxy_jump.is_some() => {
                    self.status = tr!(cx, "跳板机不能再挂跳板机，请先解除它的跳板机设置");
                    cx.notify();
                    return;
                }
                Some(_) => {}
            }
        }
        let label = if host.name.is_empty() {
            host.host.clone()
        } else {
            host.name.clone()
        };
        let group_note = group
            .as_deref()
            .map(|name| tr!(cx, "（分组：{name}）", name = name).to_string())
            .unwrap_or_default();
        if let Some(edit_id) = editing {
            // 原位替换：id 与收藏标记沿用原主机；已保存的密码/口令不受影响。
            // 凭 id 定位——列表可能在表单打开期间被后台整表替换。
            if let Some(index) = self.hosts.iter().position(|item| item.id == edit_id) {
                let current = self.hosts[index].clone();
                host.id = current.id;
                host.favorite = current.favorite;
                let was_inline = current.key_inline;
                let machine_changed = self.machines.assign(&mut host);
                // 编辑代表端点的展示名即改机器名：机器是一等公民，整行统一显示。
                let renamed = self.machines.rename(host.machine_id, &host.name);
                self.hosts[index] = host.clone();
                self.persist_host(&host, cx);
                if machine_changed || renamed {
                    self.persist_machines(cx);
                }
                self.note_jump(&host, cx);
                self.note_protocol(&host, cx);
                self.note_host_extras(&host, cx);
                let note = self.store_form_secret(&host, passphrase.clone(), save_secret, cx);
                let password_note =
                    self.store_desktop_form_secret(&host, password.clone(), save_secret, cx);
                let key_note = self.store_form_key(&host, key_data, was_inline, cx);
                self.apply_form_group(&host, group, cx);
                self.new_host = None;
                self.status = tr!(
                    cx,
                    "已更新主机 {label}{notes}{group_note}",
                    label = label,
                    notes = join_notes(Some(join_notes(note, password_note)), key_note),
                    group_note = group_note,
                );
                cx.notify();
                return;
            }
            // 编辑态找不到原主机（打开期间被并发替换 / 删除）：明确告知，
            // 别让「我以为在编辑」悄悄变成「多出一台新主机」。
            self.status = tr!(cx, "原主机已不存在，本次保存按新主机写入");
        }
        // 新建：加密库可用时同步分配主键（max+1，与库内 INSERT 显式 id 对齐）；
        // 降级模式沿用旧 JSON（id=0，boot_vault 成功回填时会补发）。
        if self.vault.is_some() {
            host.id = self.hosts.iter().map(|item| item.id).max().unwrap_or(0) + 1;
        }
        let machine_changed = self.machines.assign(&mut host);
        self.hosts.push(host.clone());
        self.persist_host(&host, cx);
        if machine_changed {
            self.persist_machines(cx);
        }
        self.note_jump(&host, cx);
        self.note_protocol(&host, cx);
        self.note_host_extras(&host, cx);
        let note = self.store_form_secret(&host, passphrase, save_secret, cx);
        let password_note = self.store_desktop_form_secret(&host, password, save_secret, cx);
        let key_note = self.store_form_key(&host, key_data, false, cx);
        self.apply_form_group(&host, group, cx);
        self.new_host = None;
        self.status = if adding_to_machine {
            tr!(
                cx,
                "已为机器添加 {protocol} 连接 {label}{notes}{group_note}",
                protocol = protocol.label(),
                label = label,
                notes = join_notes(Some(join_notes(note, password_note)), key_note),
                group_note = group_note,
            )
        } else {
            tr!(
                cx,
                "已保存主机 {label}{notes}{group_note}",
                label = label,
                notes = join_notes(Some(join_notes(note, password_note)), key_note),
                group_note = group_note,
            )
        };
        cx.notify();
    }

    /// 把刚保存的主机落到表单选定的分组，并展开该组让新主机立刻可见。
    /// 未分组（None）同时清掉旧归属。
    pub(super) fn apply_form_group(
        &mut self,
        host: &HostConfig,
        group: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let name = group.as_ref().map(|name| name.to_string());
        self.sidebar.assign_to(host.id, name.as_deref());
        if let Some(name) = name.as_deref() {
            self.sidebar.expand(name);
        }
        self.persist_sidebar(cx);
    }

    /// 表单私钥口令的两档落点：勾选入库（加密库）或仅本次内存缓存。
    /// 空白口令＝不改动既有秘密。返回附注文案（None 表示无需提示）。
    pub(super) fn store_form_secret(
        &mut self,
        host: &HostConfig,
        passphrase: String,
        save: bool,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if host.auth != AuthMethod::IdentityFile || passphrase.is_empty() {
            return None;
        }
        if save {
            if let (Some(vault), true) = (self.vault.clone(), host.id != 0) {
                let id = host.id;
                self.password_cache.insert(host.addr(), passphrase.clone());
                cx.spawn(async move |_, _| {
                    if let Err(error) = vault.set_password(id, Some(&passphrase)).await {
                        log::warn!("保存私钥口令失败: {error}");
                    }
                })
                .detach();
                return Some(tr!(cx, "（口令已加密入库）").to_string());
            }
            // 加密库不可用：绝不降级为明文保存，退回本次内存持有。
            self.password_cache.insert(host.addr(), passphrase);
            return Some(tr!(cx, "（加密库不可用，口令仅本次内存持有）").to_string());
        }
        self.password_cache.insert(host.addr(), passphrase);
        Some(tr!(cx, "（口令仅本次内存持有）").to_string())
    }

    /// 远程桌面主机密码的落点。与 SSH 口令共用「保存口令」开关，但按桌面的
    /// 缓存键与凭据库写入路径处理；空密码＝不改动已保存的凭据。
    pub(super) fn store_desktop_form_secret(
        &mut self,
        host: &HostConfig,
        password: String,
        save: bool,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if !matches!(host.protocol, ProtocolKind::Rdp | ProtocolKind::Vnc) || password.is_empty() {
            return None;
        }
        // 进程内缓存按桌面口径（账号 + 地址 + 端口）记，连接时才能直接命中。
        let key = desktop_cache_key(&host.host, host.port, &host.user, "");
        self.password_cache.insert(key, password.clone());
        if save {
            let written =
                store_desktop_secret_after_save(self.vault.clone(), host.clone(), &password, cx);
            return Some(
                if written {
                    tr!(cx, "（密码已加密入库）")
                } else {
                    tr!(cx, "（加密库不可用，密码仅本次内存持有）")
                }
                .to_string(),
            );
        }
        Some(tr!(cx, "（密码仅本次内存持有）").to_string())
    }

    /// 内嵌私钥的落点：新导入的写入加密库，取消内嵌则清除库内旧条目。
    ///
    /// 编辑时没重新导入（key_data 为空）且原本就是内嵌的，视为"保持原样"；
    /// 删除永远不会降级为明文——加密库不可用时内嵌选项根本不可选。
    pub(super) fn store_form_key(
        &mut self,
        host: &HostConfig,
        key_data: Option<String>,
        was_inline: bool,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if host.key_inline {
            let pem = key_data?;
            if let (Some(vault), true) = (self.vault.clone(), host.id != 0) {
                let id = host.id;
                self.inline_keys.insert(id, pem.clone());
                cx.spawn(async move |_, _| {
                    if let Err(error) = vault.set_host_key(id, Some(&pem)).await {
                        log::warn!("保存内嵌私钥失败: {error}");
                    }
                })
                .detach();
            }
            return Some(tr!(cx, "（私钥已加密入库）").to_string());
        }
        if was_inline {
            let id = host.id;
            self.inline_keys.remove(&id);
            if let (Some(vault), true) = (self.vault.clone(), id != 0) {
                cx.spawn(async move |_, _| {
                    if let Err(error) = vault.set_host_key(id, None).await {
                        log::warn!("清除内嵌私钥失败: {error}");
                    }
                })
                .detach();
            }
            return Some(tr!(cx, "（已移除内嵌私钥）").to_string());
        }
        None
    }

    /// 选择私钥文件并读入表单（只在保存时写入加密库，读取后原文仅存内存）。
    ///
    /// 导入即做一次格式校验：能解析或"是加密私钥"才收下，避免把随便一个文本
    /// 存进库、等到连接时才失败。
    pub(super) fn import_inline_key(&mut self, cx: &mut Context<Self>) {
        if self.vault.is_none() {
            self.status = tr!(cx, "内嵌私钥需要加密凭据库（当前不可用）");
            cx.notify();
            return;
        }
        if self.new_host.is_none() {
            return;
        }
        let entity = cx.entity();
        let entity_id = entity.entity_id();
        let rx = cx.prompt_for_paths(rgpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr!(cx, "选择私钥文件")),
        });
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.first().cloned() else {
                return;
            };
            let label = path
                .path()
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.path().display().to_string());
            // 先按文件大小预检再整读：误选 ISO / 视频等大文件时，不至于把
            // 几 GB 先同步读进内存再做 64 KB 上限判定。
            let read = match std::fs::metadata(path.path()) {
                Ok(metadata) if metadata.len() > MAX_INLINE_KEY_BYTES as u64 => Err(
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "文件过大"),
                ),
                _ => std::fs::read_to_string(path.path()),
            };
            let _ = cx.with_window(entity_id, move |_, cx| {
                entity.update(cx, move |this, cx| {
                    this.apply_imported_key(label, read, cx);
                });
            });
        })
        .detach();
    }

    /// 校验并暂存导入的私钥（UI 线程侧）。
    pub(super) fn apply_imported_key(
        &mut self,
        label: String,
        read: std::io::Result<String>,
        cx: &mut Context<Self>,
    ) {
        let text = match read {
            Ok(text) if text.len() > MAX_INLINE_KEY_BYTES => {
                self.status = tr!(cx, "私钥文件过大（超过 64 KB），已拒绝导入");
                cx.notify();
                return;
            }
            Ok(text) => text,
            Err(error) => {
                log::warn!("读取私钥 {label} 失败: {error}");
                self.status = tr!(
                    cx,
                    "读取私钥文件 {label} 失败：{error}",
                    label = label,
                    error = error
                );
                cx.notify();
                return;
            }
        };
        // 能解析、或是"加密私钥"才收下；其余内容当误选文件处理。
        if let Err(error) = russh::keys::decode_secret_key(&text, None)
            && !matches!(error, russh::keys::Error::KeyIsEncrypted)
        {
            log::warn!("导入私钥失败（{label}）: {error}");
            self.status = tr!(cx, "无法识别私钥文件 {label}", label = label);
            cx.notify();
            return;
        }
        let Some(form) = self.new_host.as_mut() else {
            return;
        };
        form.key_data = Some(text);
        form.key_label = Some(label);
        form.key_inline = true;
        self.status = tr!(cx, "私钥已读入，保存主机时写入加密凭据库");
        cx.notify();
    }

    /// 打开系统文件对话框选择私钥文件，回填表单"私钥路径"。
    pub(super) fn browse_key_path(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.new_host.as_ref() else {
            return;
        };
        let input = form.key_path.clone();
        let entity = cx.entity();
        let entity_id = entity.entity_id();
        let rx = cx.prompt_for_paths(rgpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr!(cx, "选择私钥文件")),
        });
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.first()
            {
                let value = path.path().to_string_lossy().into_owned();
                let _ = cx.with_window(entity_id, move |window, cx| {
                    input.update(cx, |state, cx| {
                        state.set_value(value, window, cx);
                    });
                });
            }
        })
        .detach();
    }

    /// Ctrl+N / 菜单项：打开新建主机表单。
    pub(super) fn new_host(&mut self, _: &NewHost, window: &mut Window, cx: &mut Context<Self>) {
        self.open_form(window, cx);
    }

    /// 新建/编辑主机：参考 WindTerm 新建会话页的双栏弹窗——顶部协议标签页、
    /// 左侧分栏导航、右侧字段区、底部保存 / 取消。遮罩只挡交互、点击不关闭
    /// （防误丢已填内容），关闭仅走"取消"按钮或右上角 ×。
    pub(super) fn render_form_dialog(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let pal = self.palette(cx);
        let Some(form) = self.new_host.as_ref() else {
            return div().into_any_element();
        };
        let protocol = form.protocol;
        let sections = FormSection::for_protocol(protocol);
        // 切换协议后旧分栏可能不再属于当前协议：渲染时兜底回会话页。
        let section = if sections.contains(&form.section) {
            form.section
        } else {
            FormSection::Session
        };
        let editing = form.editing.is_some();
        // 在既有机器上新增协议端点：保存后并入同一台机器，不覆盖原端点。
        let adding_to_machine = self.form_attaches_machine(form);
        let viewport = window.viewport_size();
        // 顶部留白固定、高度随分栏内容伸缩：切换协议 / 分栏时标签栏与导航不上下跳动，
        // 只从底部伸缩（WindTerm 新建会话窗口同样是左上锚定的固定外框）。
        let max_height = (viewport.height - px(112.0)).max(px(320.0));
        // 头部（标题 + 协议标签页）与底部按钮固定，中间字段区也固定高度：
        // 切换协议 / 分栏时弹窗尺寸完全不跳，字段多出部分由右侧内容区滚动。
        let chrome_height = px(188.0);
        let body_max = (max_height - chrome_height).max(px(150.0));
        const FORM_BODY_HEIGHT: f32 = 540.0;
        let body_height = px(FORM_BODY_HEIGHT).min(body_max);
        let dialog_width = px(760.0).min((viewport.width - px(40.0)).max(px(460.0)));
        v_flex()
            .id("form-backdrop")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .items_center()
            .justify_start()
            .pt(px(56.0))
            .bg(rgpui::hsla(0.0, 0.0, 0.0, 0.45))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(
                v_flex()
                    .id("host-form")
                    .key_context("HostForm")
                    .on_action(cx.listener(Self::close_host_form_action))
                    .w(dialog_width)
                    .max_h(max_height)
                    .rounded(px(10.0))
                    .bg(pal.card_bg)
                    .border_1()
                    .border_color(pal.border)
                    .shadow_md()
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .px_5()
                            .pt_4()
                            .pb_3()
                            .child(
                                v_flex()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(rgpui::FontWeight(600.0))
                                            .child(if editing {
                                                tr!(cx, "编辑主机")
                                            } else if adding_to_machine {
                                                tr!(cx, "添加协议连接")
                                            } else {
                                                tr!(cx, "新建主机")
                                            }),
                                    )
                                    .child(div().text_xs().text_color(pal.muted).child(
                                        if editing {
                                            tr!(cx, "修改连接参数，保存后立即生效")
                                        } else if adding_to_machine {
                                            tr!(
                                                cx,
                                                "为这台机器添加 {protocol} 连接，保存后并入同一台机器",
                                                protocol = protocol.label()
                                            )
                                        } else {
                                            tr!(cx, "配置连接信息，保存后出现在主机列表")
                                        },
                                    )),
                            )
                            .child(
                                Button::new("close-form")
                                    .label("×")
                                    .ghost()
                                    .compact()
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel_form(cx))),
                            ),
                    )
                    .child(self.render_protocol_tabs(cx, form, &pal))
                    .child(
                        h_flex()
                            .w_full()
                            .h(body_height)
                            .min_h_0()
                            .child(self.render_form_nav(cx, form, sections, section, &pal))
                            .child(
                                v_flex()
                                    .id("host-form-fields")
                                    .flex_1()
                                    .h_full()
                                    .min_w_0()
                                    .min_h_0()
                                    .overflow_y_scrollbar()
                                    .p_4()
                                    .child(self.render_form_section(cx, form, section, &pal)),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .px_5()
                            .py_3()
                            .border_t_1()
                            .border_color(pal.border)
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .items_center()
                                    .gap_3()
                                    .when(editing && form.machine_members.len() > 1, |this| {
                                        let edit_id = form.editing.unwrap_or_default();
                                        // 破坏性操作放页脚左侧、远离取消/保存，用轻量危险文字按钮，
                                        // 不再和主操作挤在一起抢视觉。
                                        this.child(
                                            h_flex()
                                                .id("delete-endpoint")
                                                .flex_shrink_0()
                                                .items_center()
                                                .gap_1()
                                                .px_2()
                                                .py_1()
                                                .rounded(px(5.0))
                                                .cursor_pointer()
                                                .text_sm()
                                                .text_color(pal.danger)
                                                .hover(|style| style.bg(pal.card_hover))
                                                .child(
                                                    Icon::new(IconName::Delete)
                                                        .small()
                                                        .text_color(pal.danger),
                                                )
                                                .child(tr!(cx, "删除此协议连接"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.ask_delete_endpoint(edit_id, cx);
                                                })),
                                        )
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_ellipsis()
                                            .text_xs()
                                            .text_color(pal.muted)
                                            .child(tr!(cx, "凭据不会明文写入磁盘")),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .flex_shrink_0()
                                    .child(
                                        Button::new("cancel-host")
                                            .label(tr!(cx, "取消"))
                                            .ghost()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_form(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("save-host")
                                            .icon(IconName::CircleCheck)
                                            .label(if editing {
                                                tr!(cx, "保存修改")
                                            } else {
                                                tr!(cx, "保存")
                                            })
                                            .primary()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.save_form(cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// 顶部协议标签页：全部协议并排，带图标与选中态（WindTerm「新建会话」同款导航）。
    /// 多协议机器编辑时，机器已配置的其它协议也显示为选中态（描边 + 强调色 + 圆点），
    /// 当前正在编辑的那个用实心强调色区分。
    fn render_protocol_tabs(
        &self,
        cx: &Context<Self>,
        form: &NewHostForm,
        pal: &Palette,
    ) -> AnyElement {
        const OPTIONS: [ProtocolKind; 7] = [
            ProtocolKind::Ssh,
            ProtocolKind::Telnet,
            ProtocolKind::Tcp,
            ProtocolKind::Ws,
            ProtocolKind::Serial,
            ProtocolKind::Rdp,
            ProtocolKind::Vnc,
        ];
        // 同一台机器上其它端点已有的协议（不含当前编辑端点）。
        let configured: Vec<ProtocolKind> = form
            .machine_members
            .iter()
            .filter(|id| Some(**id) != form.editing)
            .filter_map(|id| self.hosts.iter().find(|host| host.id == *id))
            .map(|host| host.protocol)
            .collect();
        // 同一协议在一台机器上有多个端点时，点击该协议标签会在它们之间轮换。
        let has_same_protocol_multi = OPTIONS.iter().any(|option| {
            form.machine_members
                .iter()
                .filter_map(|id| self.hosts.iter().find(|host| host.id == *id))
                .filter(|host| host.protocol == *option)
                .count()
                > 1
        });
        // 编辑既有端点时给一句操作提示：已配置的协议可点击切换，未配置的可点击新增。
        let tab_hint: Option<SharedString> = if form.editing.is_some() {
            Some(if form.machine_members.len() > 1 {
                if has_same_protocol_multi {
                    tr!(cx, "点已配置协议切换（同协议多条会轮换），未配置则新增")
                } else {
                    tr!(cx, "点其它协议：已配置则切换，未配置则新增")
                }
            } else {
                tr!(cx, "点其它协议可为这台机器新增连接")
            })
        } else if self.form_attaches_machine(form) {
            Some(tr!(cx, "正在为这台机器新增协议连接"))
        } else {
            None
        };
        h_flex()
            .id("host-form-tabs")
            .w_full()
            .items_center()
            .gap_1()
            .px_4()
            .pb_3()
            .border_b_1()
            .border_color(pal.border)
            .children(OPTIONS.into_iter().map(|option| {
                let selected = form.protocol == option;
                let configured_here = !selected && configured.contains(&option);
                h_flex()
                    .id(SharedString::from(format!("protocol-{}", option.label())))
                    .px_3()
                    .py_1()
                    .gap_1()
                    .items_center()
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .text_sm()
                    .border_1()
                    .border_color(if configured_here {
                        pal.accent
                    } else {
                        rgpui::Hsla::transparent_black()
                    })
                    .bg(if selected { pal.accent } else { pal.segment_bg })
                    .text_color(if selected {
                        cx.theme().primary_foreground
                    } else if configured_here {
                        pal.accent
                    } else {
                        pal.text
                    })
                    .when(selected, |this| this.font_weight(FontWeight::BOLD))
                    .when(configured_here, |this| this.font_weight(FontWeight(600.0)))
                    .child(
                        Icon::new(protocol_icon(option))
                            .small()
                            .text_color(if selected {
                                cx.theme().primary_foreground
                            } else if configured_here {
                                pal.accent
                            } else {
                                pal.muted
                            }),
                    )
                    .child(option.label())
                    .when(configured_here, |this| {
                        this.child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(pal.accent))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.switch_form_protocol(option, window, cx);
                    }))
            }))
            .when_some(tab_hint, |this, hint| {
                this.child(
                    div()
                        .ml_auto()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(pal.muted)
                        .child(hint),
                )
            })
            .into_any_element()
    }

    /// 切换协议：按新协议重置连接参数（端口默认值、专属字段等），
    /// 当前分栏不属于新协议时回到「会话」页。
    /// 多协议机器编辑时：点到机器已有的其它协议 → 载入并编辑那个端点；
    /// 点到未配置协议 → 为这台机器新增一个该协议的端点（不覆盖当前端点）。
    fn switch_form_protocol(
        &mut self,
        option: ProtocolKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 先取当前协议 / 正在编辑的端点 / 机器成员（凭 id 查找，避免持有 self 的可变借用）。
        let (current_protocol, current_editing, members) = {
            let Some(form) = self.new_host.as_ref() else {
                return;
            };
            (form.protocol, form.editing, form.machine_members.clone())
        };
        let target_endpoint = if option == current_protocol {
            // 点当前协议标签：同协议有多个端点时按成员顺序轮换到下一个。
            let same: Vec<HostConfig> = members
                .iter()
                .filter_map(|id| {
                    self.hosts
                        .iter()
                        .find(|host| host.id == *id && host.protocol == option)
                        .cloned()
                })
                .collect();
            if same.len() > 1 {
                let index = same
                    .iter()
                    .position(|host| Some(host.id) == current_editing)
                    .unwrap_or(same.len() - 1);
                Some(same[(index + 1) % same.len()].clone())
            } else {
                None
            }
        } else {
            members
                .iter()
                .filter(|id| Some(**id) != current_editing)
                .find_map(|id| {
                    self.hosts
                        .iter()
                        .find(|host| host.id == *id && host.protocol == option)
                        .cloned()
                })
        };
        if let Some(mut host) = target_endpoint {
            // 旧版内联代理并入代理管理器；悬空引用回退为跟随默认。
            self.prepare_form_proxy(&mut host, cx);
            if let Some(form) = self.new_host.as_mut() {
                load_host_into_form(form, &host, window, cx);
                cx.notify();
            }
            return;
        }
        if option == current_protocol {
            return;
        }
        let Some(form) = self.new_host.as_mut() else {
            return;
        };
        // 编辑既有端点时点到未配置协议：为这台机器新增端点（保存时并入同一台机器），
        // 不覆盖正在编辑的既有端点——单端点机器同样走新增，协议转换通过删除后重建完成。
        if form.editing.is_some() {
            form.editing = None;
        }
        let previous = form.protocol;
        let host_placeholder = if option == ProtocolKind::Serial {
            tr!(cx, "设备路径（COM3 / /dev/ttyUSB0）")
        } else {
            tr!(cx, "host 或 IP")
        };
        form.protocol = option;
        // 地址占位文案随协议切换（串口填设备路径，其余填主机地址）。
        form.host.update(cx, |state, cx| {
            state.set_placeholder(host_placeholder, window, cx);
        });
        // 端口按新协议重置为默认值（裸 TCP / 串口没有默认端口，留空）：
        // 旧协议的自定义端口（如 SSH 的 2222）不能原样带到 RDP / VNC 上。
        let next_port = match option.default_port() {
            0 => String::new(),
            port => port.to_string(),
        };
        form.port.update(cx, |state, cx| {
            state.set_value(next_port, window, cx);
        });
        // 串口填的是本机设备路径、其余协议填网络地址：跨串口边界时清空，
        // 避免把 "COM3" 当主机地址，或把 "localhost" 当设备路径。
        if previous == ProtocolKind::Serial || option == ProtocolKind::Serial {
            form.host.update(cx, |state, cx| {
                state.set_value(String::new(), window, cx);
            });
        }
        // 用户名只有 SSH / RDP 界面在用：切到不显示用户名的协议时清空，避免旧值被静默保存。
        if !matches!(option, ProtocolKind::Ssh | ProtocolKind::Rdp) {
            form.user.update(cx, |state, cx| {
                state.set_value(String::new(), window, cx);
            });
        }
        // 桌面密码是本次针对原协议输入的临时值，切协议一律清空，不跨协议沿用。
        form.password.update(cx, |state, cx| {
            state.set_value(String::new(), window, cx);
        });
        if !matches!(option, ProtocolKind::Rdp | ProtocolKind::Vnc) {
            form.save_secret = false;
        }
        // 离开 SSH：认证材料、跳板机、X11 转发都是 SSH 专属，恢复默认，
        // 避免残留到其它协议或切回 SSH 时冒出来冒充"上次配置"。
        if previous == ProtocolKind::Ssh && option != ProtocolKind::Ssh {
            form.auth = AuthMethod::Agent;
            form.key_inline = false;
            form.key_data = None;
            form.key_label = None;
            form.jump = None;
            form.x11_forward = false;
            form.key_path.update(cx, |state, cx| {
                state.set_value(String::new(), window, cx);
            });
            form.passphrase.update(cx, |state, cx| {
                state.set_value(String::new(), window, cx);
            });
        }
        // 离开串口：串口参数恢复默认（115200 8-N-1 无流控）。
        if previous == ProtocolKind::Serial && option != ProtocolKind::Serial {
            let defaults = SerialParams::default();
            form.baud = defaults.baud;
            form.data_bits = defaults.data_bits;
            form.parity = defaults.parity;
            form.stop_bits = defaults.stop_bits;
            form.flow = defaults.flow;
        }
        // 离开 WebSocket：路径 / TLS / 对端类型恢复默认。
        if previous == ProtocolKind::Ws && option != ProtocolKind::Ws {
            form.ws_mode = WsMode::Auto;
            form.ws_tls = false;
            form.ws_path.update(cx, |state, cx| {
                state.set_value(String::new(), window, cx);
            });
        }
        if !FormSection::for_protocol(option).contains(&form.section) {
            form.section = FormSection::Session;
        }
        cx.notify();
    }

    /// 把待载入表单的端点代理选择规范化：旧版内联配置并入代理管理器；指向已删除
    /// 档案的悬空引用清回「跟随默认」，避免载入后预览与保存结果不一致。
    pub(super) fn prepare_form_proxy(&mut self, host: &mut HostConfig, cx: &mut Context<Self>) {
        match host.extras.proxy.clone().unwrap_or(ProxyChoice::Inherit) {
            ProxyChoice::Custom(config) => {
                let name_hint = if host.name.trim().is_empty() {
                    host.host.clone()
                } else {
                    host.name.clone()
                };
                let id = self.ensure_proxy_profile(&name_hint, &config, cx);
                host.extras.proxy = Some(ProxyChoice::Profile(id));
            }
            ProxyChoice::Profile(id) if self.network_prefs.profile(id).is_none() => {
                host.extras.proxy = None;
            }
            _ => {}
        }
    }

    /// 左侧分栏导航：只列出当前协议可见的分栏，非默认配置带一个强调色圆点。
    fn render_form_nav(
        &self,
        cx: &Context<Self>,
        form: &NewHostForm,
        sections: Vec<FormSection>,
        active: FormSection,
        pal: &Palette,
    ) -> AnyElement {
        v_flex()
            .id("host-form-nav")
            .w(px(148.0))
            .h_full()
            .flex_shrink_0()
            // 父级 h_flex 默认 items_center：不撑满高度时导航会被垂直居中，需显式撑满并顶部对齐。
            .justify_start()
            .bg(pal.sidebar_bg)
            .border_r_1()
            .border_color(pal.border)
            .p_2()
            .gap_1()
            .children(sections.into_iter().map(|section| {
                let is_active = section == active;
                let customized = section_has_custom(cx, form, section);
                h_flex()
                    .id(SharedString::from(format!(
                        "form-section-{}",
                        section.label()
                    )))
                    .w_full()
                    .px_2()
                    .py_1p5()
                    .gap_1p5()
                    .items_center()
                    .rounded(px(5.0))
                    .cursor_pointer()
                    // 左侧强调条常驻占位：仅切颜色，选中/未选中内容不会横向抖动。
                    .border_l_2()
                    .border_color(if is_active {
                        pal.accent
                    } else {
                        rgpui::Hsla::transparent_black()
                    })
                    .when(is_active, |this| this.bg(pal.segment_bg))
                    .text_color(if is_active { pal.text } else { pal.muted })
                    .when(is_active, |this| this.font_weight(FontWeight(600.0)))
                    .child(
                        Icon::new(section.icon(form.protocol))
                            .small()
                            .text_color(if is_active { pal.accent } else { pal.muted }),
                    )
                    .child(div().text_sm().child(section_label(cx, section)))
                    .when(customized, |this| {
                        this.child(
                            div()
                                .ml_auto()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(pal.accent),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(form) = this.new_host.as_mut() {
                            form.section = section;
                            cx.notify();
                        }
                    }))
            }))
            .into_any_element()
    }

    fn render_form_section(
        &self,
        cx: &Context<Self>,
        form: &NewHostForm,
        section: FormSection,
        pal: &Palette,
    ) -> AnyElement {
        match section {
            FormSection::Session => self.render_session_section(cx, form, pal),
            FormSection::Auth => self.render_auth_section(cx, form, pal),
            FormSection::Terminal => self.render_terminal_section(cx, form, pal),
            FormSection::Serial => self.render_serial_section(cx, form, pal),
            FormSection::Ws => self.render_ws_section(cx, form, pal),
            FormSection::Proxy => self.render_proxy_section(cx, form, pal),
        }
    }

    /// 会话分栏：展示名、地址、端口 / 用户名、桌面密码、分组 / 跳板机。
    fn render_session_section(
        &self,
        cx: &Context<Self>,
        form: &NewHostForm,
        pal: &Palette,
    ) -> AnyElement {
        let protocol = form.protocol;
        let mut column = v_flex()
            .gap_3()
            .child(section_header(
                tr!(cx, "会话"),
                protocol_hint(cx, protocol),
                pal,
            ))
            .child(labeled_field(tr!(cx, "展示名"), &form.name, pal))
            .child(labeled_field(
                if protocol == ProtocolKind::Serial {
                    tr!(cx, "设备路径")
                } else {
                    tr!(cx, "主机地址")
                },
                &form.host,
                pal,
            ))
            .child(
                h_flex()
                    .gap_3()
                    .when(protocol != ProtocolKind::Serial, |this| {
                        this.child(div().flex_1().child(labeled_field(
                            tr!(cx, "端口"),
                            &form.port,
                            pal,
                        )))
                    })
                    .when(
                        matches!(protocol, ProtocolKind::Ssh | ProtocolKind::Rdp),
                        |this| {
                            this.child(div().flex_1().child(labeled_field(
                                tr!(cx, "用户名"),
                                &form.user,
                                pal,
                            )))
                        },
                    ),
            );
        if matches!(protocol, ProtocolKind::Rdp | ProtocolKind::Vnc) {
            column = column.child(desktop_password_block(cx, self.vault.is_some(), form, pal));
        }
        column
            .child(self.render_group_jump_row(cx, form, protocol))
            .into_any_element()
    }

    /// 分组 / 跳板机并排一行（跳板机仅 SSH 可见）。
    fn render_group_jump_row(
        &self,
        cx: &Context<Self>,
        form: &NewHostForm,
        protocol: ProtocolKind,
    ) -> AnyElement {
        h_flex()
            .gap_2()
            .child({
                let mut options: Vec<SharedString> = vec![SharedString::from(UNGROUPED)];
                options.extend(
                    self.sidebar
                        .names()
                        .map(|name| SharedString::from(name.to_string())),
                );
                let selected = form
                    .group
                    .as_ref()
                    .and_then(|group| options.iter().position(|option| option == group))
                    .or(Some(0));
                let change_options = options.clone();
                let entity = cx.entity();
                div().flex_1().child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().child(tr!(cx, "分组")))
                        .child(
                            Select::new(options)
                                .id("host-group")
                                .selected(selected)
                                .w_full()
                                .on_change(move |index, _name, _window, cx| {
                                    let group = if index == 0 {
                                        None
                                    } else {
                                        change_options.get(index).cloned()
                                    };
                                    entity.update(cx, |this, cx| {
                                        if let Some(form) = this.new_host.as_mut() {
                                            form.group = group;
                                            cx.notify();
                                        }
                                    });
                                }),
                        ),
                )
            })
            .when(protocol == ProtocolKind::Ssh, |this| {
                this.child({
                    // 跳板机：排除自己与已挂跳板机的主机（避免自环与多级链）；
                    // 降级模式没有稳定主机 id，只给「直连」。
                    let self_id = form
                        .editing
                        .and_then(|id| self.hosts.iter().find(|host| host.id == id))
                        .map(|host| host.id);
                    let mut options: Vec<SharedString> = vec![tr!(cx, "直连（无跳板机）")];
                    let mut ids: Vec<Option<i64>> = vec![None];
                    if self.vault.is_some() {
                        for host in &self.hosts {
                            if Some(host.id) == self_id || host.proxy_jump.is_some() {
                                continue;
                            }
                            let label = if host.name.trim().is_empty() {
                                host.addr()
                            } else {
                                host.name.clone()
                            };
                            ids.push(Some(host.id));
                            options.push(tr!(
                                cx,
                                "{name}（{addr}）",
                                name = label,
                                addr = host.addr()
                            ));
                        }
                    }
                    let selected = form
                        .jump
                        .and_then(|id| ids.iter().position(|item| *item == Some(id)))
                        .or(Some(0));
                    let change_ids = ids.clone();
                    let entity = cx.entity();
                    div().flex_1().child(
                        v_flex()
                            .gap_1()
                            .child(div().text_sm().child(tr!(cx, "跳板机")))
                            .child(
                                Select::new(options)
                                    .id("host-jump")
                                    .selected(selected)
                                    .w_full()
                                    .on_change(move |index, _name, _window, cx| {
                                        let jump = change_ids.get(index).copied().flatten();
                                        entity.update(cx, |this, cx| {
                                            if let Some(form) = this.new_host.as_mut() {
                                                form.jump = jump;
                                                cx.notify();
                                            }
                                        });
                                    }),
                            ),
                    )
                })
            })
            .into_any_element()
    }

    /// 认证分栏（仅 SSH）：认证方式切换 + 私钥来源 / 路径 / 导入 / 口令。
    fn render_auth_section(
        &self,
        cx: &Context<Self>,
        form: &NewHostForm,
        pal: &Palette,
    ) -> AnyElement {
        let methods = [
            AuthMethod::Agent,
            AuthMethod::IdentityFile,
            AuthMethod::Password,
        ];
        let selected = form.auth;
        let save_checked = form.save_secret;
        let mut column = v_flex()
            .gap_3()
            .child(section_header(
                tr!(cx, "认证"),
                tr!(
                    cx,
                    "选择 SSH 认证方式；私钥与口令只在保存后写入本地加密凭据库，绝不落明文"
                ),
                pal,
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(tr!(cx, "认证方式")))
                    .child(h_flex().gap_2().children(methods.into_iter().map(|method| {
                        let auth_id =
                            SharedString::from(format!("auth-{}", auth_label(cx, method)));
                        let is_selected = method == selected;
                        div()
                            .id(auth_id)
                            .px_3()
                            .py_1()
                            .rounded(px(5.0))
                            .text_sm()
                            .cursor_pointer()
                            .bg(if is_selected {
                                pal.accent
                            } else {
                                pal.segment_bg
                            })
                            // 选中段文字用主题的 primary_foreground（与主按钮同规则），
                            // 否则强调色底上会沿用默认文字色导致看不清。
                            .text_color(if is_selected {
                                cx.theme().primary_foreground
                            } else {
                                pal.text
                            })
                            .when(is_selected, |this| this.font_weight(FontWeight::BOLD))
                            .child(auth_label(cx, method))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(form) = this.new_host.as_mut() {
                                    form.auth = method;
                                }
                                cx.notify();
                            }))
                    }))),
            );
        // 密码认证不在这里填写：说明密码的输入与保存时机，避免用户以为漏了输入框。
        if selected == AuthMethod::Password {
            return column
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .text_color(pal.muted)
                                .child(tr!(cx, "密码在连接时输入")),
                        )
                        .child(
                            div().text_xs().text_color(pal.muted).child(tr!(
                                cx,
                                "点击主机连接后会弹出密码框，可勾选「保存密码」加密存入本地凭据库，之后自动使用；服务器拒绝已保存密码时会自动清除并重新提示。需要主动清除时，可在主机右键菜单选择「重设 SSH 凭据」。"
                            )),
                        ),
                )
                .into_any_element();
        }
        if selected != AuthMethod::IdentityFile {
            return column.into_any_element();
        }
        // 私钥来源：本地文件 / 内嵌加密库。两段切换不改变行数（路径行 ↔ 导入行）。
        let source_block = {
            let inline_available = self.vault.is_some();
            let source_id = |label: &str| SharedString::from(format!("key-source-{label}"));
            let seg = |label: &'static str, inline: bool| {
                let is_selected = form.key_inline == inline;
                let enabled = !inline || inline_available;
                div()
                    .id(source_id(label))
                    .px_3()
                    .py_1()
                    .rounded(px(5.0))
                    .text_sm()
                    .cursor_pointer()
                    .bg(if is_selected {
                        pal.accent
                    } else {
                        pal.segment_bg
                    })
                    .text_color(if is_selected {
                        cx.theme().primary_foreground
                    } else if enabled {
                        pal.text
                    } else {
                        pal.muted
                    })
                    .when(is_selected, |this| this.font_weight(FontWeight::BOLD))
                    .child(crate::i18n::translate(cx, label, &[]))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if inline && this.vault.is_none() {
                            this.status = tr!(cx, "内嵌私钥需要加密凭据库（当前不可用）");
                            cx.notify();
                            return;
                        }
                        if let Some(form) = this.new_host.as_mut() {
                            form.key_inline = inline;
                        }
                        cx.notify();
                    }))
            };
            v_flex()
                .gap_1()
                .child(div().text_sm().child(tr!(cx, "私钥来源")))
                .child(
                    h_flex()
                        .gap_2()
                        .child(seg("本地文件", false))
                        .child(seg("内嵌到加密库", true)),
                )
        };
        column = column.child(source_block);
        if !form.key_inline {
            column = column.child(
                h_flex()
                    .gap_2()
                    .items_end()
                    .child(div().flex_1().child(labeled_field(
                        tr!(cx, "私钥路径"),
                        &form.key_path,
                        pal,
                    )))
                    .child(
                        Button::new("browse-key")
                            .label(tr!(cx, "浏览…"))
                            .ghost()
                            .flex_shrink_0()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.browse_key_path(cx);
                            })),
                    ),
            );
        } else {
            // 已导入的私钥只显示文件名与字节数，界面里绝不出现内容。
            let note = match (&form.key_label, &form.key_data) {
                (Some(name), Some(pem)) => tr!(
                    cx,
                    "待保存：{name}（{bytes} 字节）",
                    name = name,
                    bytes = pem.len()
                ),
                _ if form.editing.is_some() => {
                    tr!(cx, "已内嵌在加密库（重新导入可替换）")
                }
                _ => tr!(cx, "尚未导入私钥"),
            };
            column = column.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(pal.muted)
                            .truncate()
                            .child(note),
                    )
                    .child(
                        Button::new("import-key")
                            .label(tr!(cx, "导入私钥…"))
                            .ghost()
                            .flex_shrink_0()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.import_inline_key(cx);
                            })),
                    ),
            );
        }
        let vault_available = self.vault.is_some();
        column
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(div().text_sm().child(tr!(cx, "私钥口令")))
                            .child(
                                h_flex()
                                    .id("save-passphrase")
                                    .gap_2()
                                    .items_center()
                                    .when(vault_available, |this| {
                                        this.cursor_pointer().on_click(cx.listener(
                                            |this, _, _, cx| {
                                                if let Some(form) = this.new_host.as_mut() {
                                                    form.save_secret = !form.save_secret;
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if !vault_available {
                                                pal.muted
                                            } else if save_checked {
                                                pal.text
                                            } else {
                                                pal.muted
                                            })
                                            .child(if vault_available {
                                                if save_checked {
                                                    tr!(cx, "☑ 保存口令到加密库")
                                                } else {
                                                    tr!(cx, "☐ 保存口令到加密库")
                                                }
                                            } else {
                                                tr!(cx, "口令仅本次内存持有")
                                            }),
                                    ),
                            ),
                    )
                    .child(styled_input(
                        Input::new(&form.passphrase)
                            // 口令长且没有回显机会，给就地显隐切换；掩码状态记在
                            // 这个 InputState 上，表单关掉即重置。
                            .content_type(InputContentType::Password)
                            .mask_toggle(),
                        pal,
                    )),
            )
            .into_any_element()
    }

    /// 终端分栏（仅 SSH）：X11 转发等终端行为。
    fn render_terminal_section(
        &self,
        cx: &Context<Self>,
        form: &NewHostForm,
        pal: &Palette,
    ) -> AnyElement {
        v_flex()
            .gap_3()
            .child(section_header(
                tr!(cx, "终端"),
                tr!(cx, "SSH 终端行为开关；默认保持精简，不改变远端 shell"),
                pal,
            ))
            .child(x11_forward_row(cx, form, pal))
            .child(
                div()
                    .text_xs()
                    .text_color(pal.muted)
                    .child(tr!(
                        cx,
                        "开启 X11 转发后，远端 GUI 程序可把窗口转发到本机 X server（Windows 可用 VcXsrv / Xming，需以 -ac 启动）。"
                    )),
            )
            .into_any_element()
    }

    /// 串口分栏（仅 Serial）：本机串口下拉 + 刷新 + 波特率 / 帧格式 / 流控。
    fn render_serial_section(
        &self,
        cx: &Context<Self>,
        form: &NewHostForm,
        pal: &Palette,
    ) -> AnyElement {
        let options: Vec<SharedString> = std::iter::once(tr!(cx, "手动输入…"))
            .chain(form.serial_ports.iter().cloned().map(SharedString::from))
            .collect();
        let current = form.host.read(cx).value().trim().to_string();
        let selected = form
            .serial_ports
            .iter()
            .position(|port| *port == current)
            .map(|index| index + 1);
        let ports = form.serial_ports.clone();
        let host_input = form.host.clone();
        let entity = cx.entity();
        let picker = h_flex()
            .gap_2()
            .items_end()
            .child(
                div().flex_1().child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().child(tr!(cx, "检测到的串口")))
                        .child(
                            Select::new(options)
                                .id("serial-port")
                                .selected(selected)
                                .w_full()
                                .on_change(move |index, _name, window, cx| {
                                    let Some(port) = (index > 0)
                                        .then(|| ports.get(index - 1).cloned())
                                        .flatten()
                                    else {
                                        return;
                                    };
                                    host_input.update(cx, |state, cx| {
                                        state.set_value(port.clone(), window, cx);
                                    });
                                    entity.update(cx, |_, cx| cx.notify());
                                }),
                        ),
                ),
            )
            .child(
                Button::new("refresh-serial-ports")
                    .label(tr!(cx, "刷新"))
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(form) = this.new_host.as_mut() {
                            form.serial_ports = crate::protocols::serial::available_ports();
                            cx.notify();
                        }
                    })),
            );
        let mut column = v_flex()
            .gap_3()
            .child(section_header(
                tr!(cx, "串口"),
                tr!(
                    cx,
                    "连接本机串口设备（COM 口 / USB 转串口），用于路由器、开发板 Console 等"
                ),
                pal,
            ))
            .child(picker);
        if form.serial_ports.is_empty() {
            column = column.child(div().text_xs().text_color(pal.muted).child(tr!(
                cx,
                "未检测到串口，可在「会话」页手动填写设备路径（如 COM3 / /dev/ttyUSB0）"
            )));
        }
        column
            .child(serial_params_block(cx, form))
            .into_any_element()
    }

    /// WebSocket 分栏（仅 WS）：对端类型、URL 路径、TLS。
    fn render_ws_section(
        &self,
        cx: &Context<Self>,
        form: &NewHostForm,
        pal: &Palette,
    ) -> AnyElement {
        const MODES: [WsMode; 4] = [WsMode::Auto, WsMode::Raw, WsMode::Ttyd, WsMode::Gotty];
        let labels: Vec<SharedString> = MODES.iter().map(|mode| ws_mode_label(cx, *mode)).collect();
        let selected = MODES
            .iter()
            .position(|mode| *mode == form.ws_mode)
            .unwrap_or(0);
        v_flex()
            .gap_3()
            .child(section_header(
                tr!(cx, "WebSocket"),
                tr!(
                    cx,
                    "连接远程 Web 终端网关（ttyd / GoTTY）或自定义 WebSocket 后端"
                ),
                pal,
            ))
            .child(labeled_select(
                cx,
                "ws-mode",
                tr!(cx, "对端类型"),
                labels,
                selected,
                move |index, form| {
                    form.ws_mode = MODES.get(index).copied().unwrap_or_default();
                },
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(pal.muted)
                    .child(ws_mode_hint(cx, form.ws_mode)),
            )
            .child(labeled_field(tr!(cx, "URL 路径"), &form.ws_path, pal))
            .child(ws_tls_row(cx, form, pal))
            .into_any_element()
    }

    /// 代理分栏：跟随默认 / 强制直连 / 指定某个代理档案，并预览连接路径。
    fn render_proxy_section(
        &self,
        cx: &Context<Self>,
        form: &NewHostForm,
        pal: &Palette,
    ) -> AnyElement {
        let default_label = match self.network_prefs.default_profile() {
            Some(profile) => tr!(cx, "跟随默认（{name}）", name = profile.display_name()),
            None => tr!(cx, "跟随默认（当前直连）"),
        };
        let mut options: Vec<SharedString> = vec![default_label, tr!(cx, "强制直连")];
        let mut choices: Vec<ProxyChoice> = vec![ProxyChoice::Inherit, ProxyChoice::Direct];
        for profile in &self.network_prefs.proxies {
            options.push(tr!(
                cx,
                "{name}（{kind} {addr}）",
                name = profile.display_name(),
                kind = profile.kind.label(),
                addr = profile.addr()
            ));
            choices.push(ProxyChoice::Profile(profile.id));
        }
        let selected = choices
            .iter()
            .position(|choice| *choice == form.proxy_choice)
            .unwrap_or(0);
        let pick_choices = choices;

        let mut column = v_flex()
            .gap_3()
            .child(section_header(
                tr!(cx, "代理"),
                tr!(
                    cx,
                    "让这台主机的连接经代理到达（RDP 经本地桥接，NLA 场景可能受限）"
                ),
                pal,
            ))
            .child(labeled_select(
                cx,
                "proxy-choice",
                tr!(cx, "代理方式"),
                options,
                selected,
                move |index, form| {
                    form.proxy_choice = pick_choices
                        .get(index)
                        .cloned()
                        .unwrap_or(ProxyChoice::Inherit);
                },
            ))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("proxy-manage")
                            .label(tr!(cx, "管理代理…"))
                            .secondary()
                            .outline()
                            .compact()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings_at(SETTINGS_TAB_NETWORK, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(pal.muted)
                            .child(tr!(cx, "在设置里新增、编辑或删除代理")),
                    ),
            )
            .child(
                div()
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(pal.border)
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(pal.muted)
                    .child(self.proxy_route_preview(cx, form)),
            );
        // 有跳板机时说明第一跳的代理归属，避免在目标主机上配的代理被误解。
        if let Some(jump) = form
            .jump
            .and_then(|id| self.hosts.iter().find(|host| host.id == id))
        {
            let jump_override = jump
                .extras
                .proxy
                .as_ref()
                .is_some_and(|choice| !matches!(choice, ProxyChoice::Inherit));
            let hint = if jump_override {
                tr!(
                    cx,
                    "第一跳经跳板机连接，优先使用跳板机「{name}」自身的代理设置。",
                    name = Self::host_title(jump)
                )
            } else {
                tr!(
                    cx,
                    "第一跳经跳板机连接；跳板机未单独设置代理，沿用这里的代理选择。"
                )
            };
            column = column.child(div().text_xs().text_color(pal.muted).child(hint));
        }
        column.into_any_element()
    }

    /// 连接路径预览：本机 → [代理] → [跳板机] → 目标。
    fn proxy_route_preview(&self, cx: &Context<Self>, form: &NewHostForm) -> SharedString {
        let host = form.host.read(cx).value().trim().to_string();
        let port = form.port.read(cx).value().trim().to_string();
        let target = if host.is_empty() {
            tr!(cx, "目标").to_string()
        } else if port.is_empty() {
            host
        } else {
            format!("{host}:{port}")
        };
        let jump = form
            .jump
            .and_then(|id| self.hosts.iter().find(|item| item.id == id));
        // 第一跳（本机 → 跳板机或目标）的代理：跳板机显式配置优先，否则用目标的选择。
        let effective = match jump {
            Some(jump) => match jump.extras.proxy.as_ref() {
                Some(choice) if !matches!(choice, ProxyChoice::Inherit) => Some(choice.clone()),
                _ => Some(form.proxy_choice.clone()),
            },
            None => Some(form.proxy_choice.clone()),
        };
        let default_proxy_name = || {
            self.network_prefs
                .default_profile()
                .map(|profile| SharedString::from(profile.display_name()))
        };
        let proxy_name: Option<SharedString> = match effective {
            Some(ProxyChoice::Direct) => None,
            // 档案已被删除：保存时会回退为跟随默认，预览同样按跟随默认展示。
            Some(ProxyChoice::Profile(id)) => self
                .network_prefs
                .profile(id)
                .map(|profile| SharedString::from(profile.display_name()))
                .or_else(default_proxy_name),
            Some(ProxyChoice::Custom(cfg)) => Some(tr!(cx, "自定义 {addr}", addr = cfg.addr())),
            Some(ProxyChoice::Inherit) | None => default_proxy_name(),
        };
        let mut route = tr!(cx, "本机").to_string();
        if let Some(name) = proxy_name {
            route.push_str(&tr!(cx, " → 代理（{name}）", name = name));
        }
        if let Some(jump) = jump {
            route.push_str(&tr!(
                cx,
                " → 跳板机（{name}）",
                name = Self::host_title(jump)
            ));
        }
        route.push_str(&tr!(cx, " → 目标（{target}）", target = target));
        SharedString::from(route)
    }

    /// 分组偏好落库；加密库不可用时退回旧 settings.json。
    /// 把跳板机映射回填到主机列表。
    ///
    /// 只对加密库模式生效：降级模式下 `proxy_jump` 直接序列化在 sessions.json 里，
    /// 这里再按（可能全为 0 的）id 覆盖反而会把它抹掉。
    pub(super) fn apply_jumps(&mut self) {
        if self.vault.is_none() {
            return;
        }
        for host in &mut self.hosts {
            host.proxy_jump = self.jumps.jump_of(host.id);
        }
    }

    /// 记录主机与跳板机的绑定关系。
    ///
    /// 加密库模式写 `settings` 的 `jumps` 键；降级模式跳板机字段直接随
    /// sessions.json 落盘，这里不动（否则会按 id=0 覆盖成空）。
    pub(super) fn note_jump(&mut self, host: &HostConfig, cx: &mut Context<Self>) {
        if self.vault.is_none() || self.jumps.jump_of(host.id) == host.proxy_jump {
            return;
        }
        self.jumps.set(host.id, host.proxy_jump);
        self.persist_jumps(cx);
    }

    /// 跳板机映射落库；加密库不可用时退回旧 settings.json。
    pub(super) fn persist_jumps(&self, cx: &mut Context<Self>) {
        let json = self.jumps.to_json();
        let Some(vault) = self.vault.clone() else {
            self.store.save_jumps(&json);
            return;
        };
        cx.spawn(async move |_, _| {
            if let Err(error) = vault.set_setting("jumps", &json).await {
                log::warn!("写入库内跳板机映射失败: {error}");
            }
        })
        .detach();
    }

    /// 把协议映射回填到主机列表（只对加密库模式生效，理由同 [`Self::apply_jumps`]）。
    pub(super) fn apply_protocols(&mut self) {
        if self.vault.is_none() {
            return;
        }
        for host in &mut self.hosts {
            host.protocol = self.protocols.protocol_of(host.id).unwrap_or_default();
        }
    }

    /// 记录某主机的协议选择；降级模式下协议已随 sessions.json 落盘，这里不动。
    pub(super) fn note_protocol(&mut self, host: &HostConfig, cx: &mut Context<Self>) {
        if self.vault.is_none()
            || self.protocols.protocol_of(host.id).unwrap_or_default() == host.protocol
        {
            return;
        }
        if self.protocols.set(host.id, host.protocol) {
            self.persist_protocols(cx);
        }
    }

    /// 协议映射落库；加密库不可用时退回旧 settings.json。
    pub(super) fn persist_protocols(&self, cx: &mut Context<Self>) {
        let json = self.protocols.to_json();
        let Some(vault) = self.vault.clone() else {
            self.store.save_protocols(&json);
            return;
        };
        cx.spawn(async move |_, _| {
            if let Err(error) = vault.set_setting("protocols", &json).await {
                log::warn!("写入库内协议映射失败: {error}");
            }
        })
        .detach();
    }

    /// 把协议附加参数（串口 / WebSocket）回填到主机列表。
    ///
    /// 只对加密库模式生效：降级模式下参数直接序列化在 sessions.json 的主机
    /// 记录里（主机 id 可能为 0，按 id 回填反而会把它抹掉），理由同
    /// [`Self::apply_jumps`]。
    pub(super) fn apply_host_extras(&mut self) {
        if self.vault.is_none() {
            return;
        }
        for host in &mut self.hosts {
            host.extras = self.host_extras.of(host.id).relevant_to(host.protocol);
        }
    }

    /// 记录某主机的协议附加参数（保存表单时调用；host.extras 已带上新值）。
    ///
    /// 只保存对该协议有意义的部分：协议改掉后残留的旧参数一并清掉，
    /// 全默认值删键。加密库模式写 `settings` 的 `host_extras` 键；降级模式下
    /// 参数已随 sessions.json 落盘，这里不动（否则会按 id=0 覆盖成空）。
    pub(super) fn note_host_extras(&mut self, host: &HostConfig, cx: &mut Context<Self>) {
        if self.vault.is_none() {
            return;
        }
        let relevant = host.extras.relevant_to(host.protocol);
        if self.host_extras.of(host.id) == relevant {
            return;
        }
        if self.host_extras.set(host.id, relevant) {
            self.persist_host_extras(cx);
        }
    }

    /// 协议附加参数落库；加密库不可用时退回旧 settings.json。
    pub(super) fn persist_host_extras(&self, cx: &mut Context<Self>) {
        let json = self.host_extras.to_json();
        let Some(vault) = self.vault.clone() else {
            self.store.save_host_extras(&json);
            return;
        };
        cx.spawn(async move |_, _| {
            if let Err(error) = vault.set_setting("host_extras", &json).await {
                log::warn!("写入库内协议附加参数失败: {error}");
            }
        })
        .detach();
    }

    /// 机器实体与端点归属落库；加密库不可用时退回旧 settings.json。
    pub(super) fn persist_machines(&self, cx: &mut Context<Self>) {
        let json = self.machines.to_json();
        let Some(vault) = self.vault.clone() else {
            self.store.save_machines(&json);
            return;
        };
        cx.spawn(async move |_, _| {
            if let Err(error) = vault.set_setting("machines", &json).await {
                log::warn!("写入库内机器实体失败: {error}");
            }
        })
        .detach();
    }
}

/// 把一台既有端点的字段完整载入表单（多协议机器编辑时点击另一个协议标签切换端点）。
/// 密码 / 私钥口令 / 导入的私钥只保留在内存，不回填；切端点后清空，避免带到别的端点。
pub(super) fn load_host_into_form(
    form: &mut NewHostForm,
    host: &HostConfig,
    window: &mut Window,
    cx: &mut Context<RuTermApp>,
) {
    form.protocol = host.protocol;
    form.editing = Some(host.id);
    form.machine_id = host.machine_id;
    let host_placeholder = if host.protocol == ProtocolKind::Serial {
        tr!(cx, "设备路径（COM3 / /dev/ttyUSB0）")
    } else {
        tr!(cx, "host 或 IP")
    };
    form.host.update(cx, |state, cx| {
        state.set_placeholder(host_placeholder, window, cx);
        state.set_value(host.host.clone(), window, cx);
    });
    form.name.update(cx, |state, cx| {
        state.set_value(host.name.clone(), window, cx);
    });
    form.port.update(cx, |state, cx| {
        state.set_value(host.port.to_string(), window, cx);
    });
    form.user.update(cx, |state, cx| {
        state.set_value(host.user.clone(), window, cx);
    });
    form.key_path.update(cx, |state, cx| {
        state.set_value(host.key_path.clone(), window, cx);
    });
    form.passphrase.update(cx, |state, cx| {
        state.set_value(String::new(), window, cx);
    });
    form.password.update(cx, |state, cx| {
        state.set_value(String::new(), window, cx);
    });
    form.key_inline = host.key_inline;
    form.key_data = None;
    form.key_label = None;
    form.save_secret = false;
    form.auth = host.auth;
    form.jump = host.proxy_jump;
    let serial = host.extras.serial.unwrap_or_default();
    form.baud = serial.baud;
    form.data_bits = serial.data_bits;
    form.parity = serial.parity;
    form.stop_bits = serial.stop_bits;
    form.flow = serial.flow;
    let ws = host.extras.ws.clone().unwrap_or_default();
    form.ws_path.update(cx, |state, cx| {
        state.set_value(ws.path.clone(), window, cx);
    });
    form.ws_tls = ws.tls;
    form.ws_mode = ws.mode;
    form.x11_forward = host.extras.ssh.clone().unwrap_or_default().x11_forward;
    form.proxy_choice = match host.extras.proxy.clone().unwrap_or(ProxyChoice::Inherit) {
        // 旧版内联配置在进入表单前已并入代理管理器；这里兜底回退到跟随默认。
        ProxyChoice::Custom(_) => ProxyChoice::Inherit,
        choice => choice,
    };
    if !FormSection::for_protocol(host.protocol).contains(&form.section) {
        form.section = FormSection::Session;
    }
}

/// 分栏标题 + 一行说明（WindTerm 表单页顶部同款结构）。
fn section_header(title: SharedString, description: SharedString, pal: &Palette) -> AnyElement {
    v_flex()
        .gap_1()
        .child(div().text_sm().font_weight(FontWeight(600.0)).child(title))
        .child(div().text_xs().text_color(pal.muted).child(description))
        .into_any_element()
}

/// 左侧导航分栏名（走翻译表；写成字面量便于词条覆盖测试收集）。
fn section_label(cx: &Context<RuTermApp>, section: FormSection) -> SharedString {
    match section {
        FormSection::Session => tr!(cx, "会话"),
        FormSection::Auth => tr!(cx, "认证"),
        FormSection::Terminal => tr!(cx, "终端"),
        FormSection::Serial => tr!(cx, "串口"),
        FormSection::Ws => tr!(cx, "WebSocket"),
        FormSection::Proxy => tr!(cx, "代理"),
    }
}

/// 协议说明：说明 TCP / WS / 串口分别连什么，避免被误当成"测试端口"。
fn protocol_hint(cx: &Context<RuTermApp>, protocol: ProtocolKind) -> SharedString {
    match protocol {
        ProtocolKind::Ssh => tr!(cx, "SSH：加密远程终端与 SFTP 文件传输"),
        ProtocolKind::Telnet => tr!(cx, "Telnet：明文远程终端"),
        ProtocolKind::Tcp => tr!(
            cx,
            "裸 TCP：直连远程主机的任意端口，不叠加协议协商（串口服务器、自定义服务等）"
        ),
        ProtocolKind::Ws => tr!(
            cx,
            "WebSocket：连接远程 Web 终端网关（ttyd / GoTTY）或 WebSocket 后端"
        ),
        ProtocolKind::Serial => tr!(
            cx,
            "串口：连接本机 COM 口 / USB 转串口设备（路由器、开发板 Console）"
        ),
        ProtocolKind::Rdp => tr!(cx, "RDP：Windows 远程桌面"),
        ProtocolKind::Vnc => tr!(cx, "VNC：跨平台远程桌面"),
    }
}

/// WebSocket 对端类型下拉标签。
fn ws_mode_label(cx: &Context<RuTermApp>, mode: WsMode) -> SharedString {
    match mode {
        WsMode::Auto => tr!(cx, "自动识别"),
        WsMode::Raw => tr!(cx, "原始字节"),
        WsMode::Ttyd => SharedString::from("ttyd"),
        WsMode::Gotty => SharedString::from("GoTTY"),
    }
}

/// WebSocket 对端类型说明。
fn ws_mode_hint(cx: &Context<RuTermApp>, mode: WsMode) -> SharedString {
    match mode {
        WsMode::Auto => tr!(
            cx,
            "自动识别：按服务端回选子协议进入 ttyd / GoTTY，否则按原始字节收发（路径留空先试 /ws，再试 /）"
        ),
        WsMode::Raw => tr!(
            cx,
            "原始字节：帧内容原样收发，适合 websockify 或自建 WebSocket 后端"
        ),
        WsMode::Ttyd => tr!(
            cx,
            "ttyd：首条 JSON 初始化；输入以 '0' 开头、窗口尺寸以 '1' 开头，服务端 '0' 帧为输出（默认路径 /ws）"
        ),
        WsMode::Gotty => tr!(
            cx,
            "GoTTY：输入以 '1' 开头、窗口尺寸以 '3' 开头，服务端 '1' 帧为 base64 输出（默认路径 /ws）"
        ),
    }
}

/// 分栏是否有非默认配置：导航项右侧显示小圆点提示。
fn section_has_custom(cx: &Context<RuTermApp>, form: &NewHostForm, section: FormSection) -> bool {
    match section {
        FormSection::Session => false,
        FormSection::Auth => {
            form.auth != AuthMethod::Agent
                || (form.auth == AuthMethod::IdentityFile
                    && (form.key_inline
                        || !form.key_path.read(cx).value().trim().is_empty()
                        || !form.passphrase.read(cx).value().trim().is_empty()))
        }
        FormSection::Terminal => form.x11_forward,
        FormSection::Serial => {
            SerialParams {
                baud: form.baud,
                data_bits: form.data_bits,
                parity: form.parity,
                stop_bits: form.stop_bits,
                flow: form.flow,
            } != SerialParams::default()
        }
        FormSection::Ws => {
            form.ws_mode != WsMode::Auto
                || form.ws_tls
                || !form.ws_path.read(cx).value().trim().is_empty()
        }
        FormSection::Proxy => !matches!(form.proxy_choice, ProxyChoice::Inherit),
    }
}

/// 桌面协议（RDP / VNC）的密码输入块：不回填已保存密码，勾选决定是否写入加密库。
fn desktop_password_block(
    cx: &Context<RuTermApp>,
    vault_available: bool,
    form: &NewHostForm,
    pal: &Palette,
) -> AnyElement {
    let save_checked = form.save_secret;
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(div().text_sm().child(tr!(cx, "密码")))
                .child(
                    h_flex()
                        .id("save-desktop-password")
                        .gap_2()
                        .items_center()
                        .when(vault_available, |this| {
                            this.cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(form) = this.new_host.as_mut() {
                                        form.save_secret = !form.save_secret;
                                        cx.notify();
                                    }
                                }))
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(if !vault_available {
                                    pal.muted
                                } else if save_checked {
                                    pal.text
                                } else {
                                    pal.muted
                                })
                                .child(if vault_available {
                                    if save_checked {
                                        tr!(cx, "☑ 保存密码到加密库")
                                    } else {
                                        tr!(cx, "☐ 保存密码到加密库")
                                    }
                                } else {
                                    tr!(cx, "密码仅本次内存持有")
                                }),
                        ),
                ),
        )
        .child(styled_input(
            Input::new(&form.password)
                .content_type(InputContentType::Password)
                .mask_toggle(),
            pal,
        ))
        .into_any_element()
}

/// 带标签的下拉选择，选中值经 `pick` 写回表单（表单实体内按 id 重新取用，
/// 与跳板机下拉同一套借用法）。
fn labeled_select(
    cx: &Context<RuTermApp>,
    id: &'static str,
    label: SharedString,
    options: Vec<SharedString>,
    selected: usize,
    pick: impl Fn(usize, &mut NewHostForm) + Send + Sync + 'static,
) -> AnyElement {
    let entity = cx.entity();
    v_flex()
        .gap_1()
        .child(div().text_sm().child(label))
        .child(
            Select::new(options)
                .id(id)
                .selected(Some(selected))
                .w_full()
                .on_change(move |index, _name, _window, cx| {
                    entity.update(cx, |this, cx| {
                        if let Some(form) = this.new_host.as_mut() {
                            pick(index, form);
                            cx.notify();
                        }
                    });
                }),
        )
        .into_any_element()
}

/// 串口参数块：波特率 / 数据位 / 校验位 / 停止位 / 流控五项下拉
/// （字段语义与 MobaXterm 串口会话一致），默认 115200 8-N-1 无流控。
fn serial_params_block(cx: &Context<RuTermApp>, form: &NewHostForm) -> AnyElement {
    const BAUDS: [u32; 15] = [
        300, 600, 1200, 2400, 4800, 9600, 14400, 19200, 28800, 38400, 57600, 115200, 230400,
        460800, 921600,
    ];
    let baud_labels: Vec<SharedString> = BAUDS
        .iter()
        .map(|baud| SharedString::from(baud.to_string()))
        .collect();
    let baud_selected = BAUDS
        .iter()
        .position(|baud| *baud == form.baud)
        .unwrap_or(11);
    const DATA_BITS: [u8; 4] = [5, 6, 7, 8];
    let data_labels: Vec<SharedString> = DATA_BITS
        .iter()
        .map(|bits| SharedString::from(bits.to_string()))
        .collect();
    let data_selected = DATA_BITS
        .iter()
        .position(|bits| *bits == form.data_bits)
        .unwrap_or(3);
    const PARITIES: [SerialParity; 3] = [SerialParity::None, SerialParity::Odd, SerialParity::Even];
    let parity_labels: Vec<SharedString> =
        vec![tr!(cx, "无"), tr!(cx, "奇校验"), tr!(cx, "偶校验")];
    let parity_selected = PARITIES
        .iter()
        .position(|parity| *parity == form.parity)
        .unwrap_or(0);
    const STOP_BITS: [u8; 2] = [1, 2];
    let stop_labels: Vec<SharedString> = STOP_BITS
        .iter()
        .map(|bits| SharedString::from(bits.to_string()))
        .collect();
    let stop_selected = STOP_BITS
        .iter()
        .position(|bits| *bits == form.stop_bits)
        .unwrap_or(0);
    const FLOWS: [SerialFlow; 3] = [SerialFlow::None, SerialFlow::Software, SerialFlow::Hardware];
    let flow_labels: Vec<SharedString> = vec![
        tr!(cx, "无"),
        tr!(cx, "软件（XON/XOFF）"),
        tr!(cx, "硬件（RTS/CTS）"),
    ];
    let flow_selected = FLOWS
        .iter()
        .position(|flow| *flow == form.flow)
        .unwrap_or(0);

    v_flex()
        .gap_2()
        .child(div().text_sm().child(tr!(cx, "串口参数")))
        .child(
            h_flex()
                .gap_2()
                .child(div().flex_1().child(labeled_select(
                    cx,
                    "serial-baud",
                    tr!(cx, "波特率"),
                    baud_labels,
                    baud_selected,
                    move |index, form| {
                        form.baud = BAUDS.get(index).copied().unwrap_or(115_200);
                    },
                )))
                .child(div().flex_1().child(labeled_select(
                    cx,
                    "serial-data-bits",
                    tr!(cx, "数据位"),
                    data_labels,
                    data_selected,
                    move |index, form| {
                        form.data_bits = DATA_BITS.get(index).copied().unwrap_or(8);
                    },
                ))),
        )
        .child(
            h_flex()
                .gap_2()
                .child(div().flex_1().child(labeled_select(
                    cx,
                    "serial-parity",
                    tr!(cx, "校验位"),
                    parity_labels,
                    parity_selected,
                    move |index, form| {
                        form.parity = PARITIES.get(index).copied().unwrap_or_default();
                    },
                )))
                .child(div().flex_1().child(labeled_select(
                    cx,
                    "serial-stop-bits",
                    tr!(cx, "停止位"),
                    stop_labels,
                    stop_selected,
                    move |index, form| {
                        form.stop_bits = STOP_BITS.get(index).copied().unwrap_or(1);
                    },
                ))),
        )
        .child(labeled_select(
            cx,
            "serial-flow",
            tr!(cx, "流控"),
            flow_labels,
            flow_selected,
            move |index, form| {
                form.flow = FLOWS.get(index).copied().unwrap_or_default();
            },
        ))
        .into_any_element()
}

/// WebSocket「加密（wss://）」开关行（勾选态直接用字符前缀，与桌面密码开关一致）。
/// SSH 的 X11 转发开关：开启后服务端会把 GUI 程序的窗口转发到本机 X server。
/// Windows 需用户自装 VcXsrv / Xming 并以 -ac 启动（RuTerm 不内置 X server）。
fn x11_forward_row(cx: &Context<RuTermApp>, form: &NewHostForm, pal: &Palette) -> AnyElement {
    let checked = form.x11_forward;
    h_flex()
        .id("x11-forward")
        .gap_2()
        .items_center()
        .cursor_pointer()
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(form) = this.new_host.as_mut() {
                form.x11_forward = !form.x11_forward;
                cx.notify();
            }
        }))
        .child(
            div()
                .text_xs()
                .text_color(if checked { pal.text } else { pal.muted })
                .child(if checked {
                    tr!(cx, "☑ X11 转发（需本机 X server）")
                } else {
                    tr!(cx, "☐ X11 转发（需本机 X server）")
                }),
        )
        .into_any_element()
}

fn ws_tls_row(cx: &Context<RuTermApp>, form: &NewHostForm, pal: &Palette) -> AnyElement {
    let checked = form.ws_tls;
    h_flex()
        .id("ws-tls")
        .gap_2()
        .items_center()
        .cursor_pointer()
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(form) = this.new_host.as_mut() {
                form.ws_tls = !form.ws_tls;
                cx.notify();
            }
        }))
        .child(
            div()
                .text_xs()
                .text_color(if checked { pal.text } else { pal.muted })
                .child(if checked {
                    tr!(cx, "☑ 加密传输（TLS）")
                } else {
                    tr!(cx, "☐ 加密传输（TLS）")
                }),
        )
        .into_any_element()
}
