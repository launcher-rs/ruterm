# 远程协议与服务端配置指南

RuTerm 支持七类连接方式：**SSH、Telnet、RDP、VNC、串口（Serial）、裸 TCP、WebSocket（WS）**。
前五类是「连一台远端机器」，后两类是「连一个字节流服务」。

这篇文档讲**服务端怎么装、怎么配、怎么验证**——也就是你在远端（或本机）要先准备好什么，RuTerm 才能连上。
连接失败时看对应的排障文档（文末「相关」一节有入口）；本文只负责把它**搭起来**。

> 一个通用原则：RuTerm 是客户端，**不自带任何服务端**。RDP/VNC 需要远端装桌面与服务，SSH/Telnet 需要远端开守护进程，串口/TCP/WS 需要一个对端。连不上时先用 `ss -tlnp`（Linux）或 `Test-NetConnection`（Windows）确认端口真的在监听，再怀疑客户端。

---

## 〇、先选对协议

| 你的目标 | 用什么 | 默认端口 | 服务端软件 |
|---|---|---|---|
| 远程命令行、传文件、端口转发 | **SSH** | 22 | OpenSSH（`sshd`） |
| 远程命令行（老设备/无加密要求） | **Telnet** | 23 | `telnetd` |
| 完整图形桌面，体验最好 | **RDP** | 3389 | Windows 自带 / Linux `xrdp` |
| 完整图形桌面，轻量跨平台 | **VNC** | 5900+ | TigerVNC / x11vnc |
| 接交换机/路由器 Console、单片机 | **串口** | 无（COMn / ttyS*） | 无需服务，一根线 |
| 调自定义 TCP 服务、看原始报文 | **裸 TCP** | 自定义 | 任意 TCP 服务 |
| 连 Web 终端网关（`ttyd` 等） | **WS** | 7681 等 | `ttyd` / websocat |

> 只是偶尔在远程跑一两个图形程序（IDE、安装器），不用装整套远程桌面——用 SSH 的 **X11 转发**，见内置文档《SSH X11 转发指南》。

---

## 一、SSH 服务端（最常用）

SSH 是 RuTerm 的核心协议，支持密码 / 公钥认证、SFTP 文件面板、跳板机、X11 转发。

### 1.1 安装并启动

Ubuntu / Debian：

```bash
sudo apt update
sudo apt install -y openssh-server
sudo systemctl enable --now ssh
sudo systemctl status ssh
```

Fedora / RHEL / CentOS：

```bash
sudo dnf install -y openssh-server
sudo systemctl enable --now sshd
```

确认监听：

```bash
sudo ss -tlnp | grep -E ':22\b'
```

Windows 上要被 RuTerm 连接，需装 OpenSSH Server（设置 → 可选功能 → 添加「OpenSSH 服务器」），再以管理员启动：

```powershell
Start-Service sshd
Set-Service -Name sshd -StartupType Automatic
Test-NetConnection 127.0.0.1 -Port 22
```

### 1.2 关键配置 `/etc/ssh/sshd_config`

改完执行 `sudo systemctl restart ssh` 生效。常用项：

```
Port 22                       # 端口；改了RuTerm里要跟着改
PasswordAuthentication yes    # 允许密码登录（密钥登录稳定后可设 no）
PubkeyAuthentication yes      # 允许公钥登录
PermitRootLogin prohibit-password  # 建议：root 只允许密钥，或 no
X11Forwarding yes             # 要用 X11 转发时必须有（Ubuntu 默认已开）
```

> 改端口后**务必先放行防火墙、保持当前会话不断开**再重启 sshd，否则可能把自己锁在外面。

### 1.3 用公钥登录（推荐）

在 RuTerm 所在本机生成密钥，把公钥装到远端：

```bash
ssh-keygen -t ed25519          # 本机执行，一路回车
ssh-copy-id user@192.168.1.10  # 把 ~/.ssh/id_ed25519.pub 追加到远端 authorized_keys
```

远端要确认 `~/.ssh` 权限正确，否则 sshd 会拒绝使用公钥：

```bash
chmod 700 ~/.ssh && chmod 600 ~/.ssh/authorized_keys
```

RuTerm 主机配置里认证选「私钥」，填入私钥文件路径（及口令，如有）。

### 1.4 防火墙放行

```bash
sudo ufw allow 22/tcp && sudo ufw reload     # Ubuntu
sudo firewall-cmd --permanent --add-service=ssh && sudo firewall-cmd --reload  # RHEL
```

云服务器还要在控制台「安全组」放行 TCP 22。

### 1.5 验证

RuTerm 新建主机：协议 SSH、地址填 IP、端口 22、用户名 + 密码或私钥 → 连接。连上后用 SFTP 文件面板传文件，或勾选 X11 转发跑图形程序（见《SSH X11 转发指南》）。

---

## 二、Telnet 服务端

Telnet 是明文协议，**只建议在可信内网或老设备 management 口使用**。RuTerm 支持它主要是为了接旧设备。

```bash
sudo apt install -y telnetd xinetd
sudo systemctl enable --now xinetd
sudo ss -tlnp | grep ':23\b'
```

IEEE/老设备通常自带 Telnet，无需安装；RuTerm 里协议选 Telnet、端口填 23 即可。

> Telnet 不加密，账号密码在网络上明文传输。能上 SSH 的设备请优先用 SSH。

---

## 三、RDP 服务端

### 3.1 Windows（开箱即用）

Windows 10/11 专业版、企业版、Server 自带 RDP 服务端：设置 → 系统 → 远程桌面 → 启用。
需确认：网络级别身份验证（NLA）按需、防火墙放行 3389、用户有远程登录权限。

RuTerm 里协议选 RDP、端口 3389、填 Windows 用户名和密码即可。

> 家庭版默认没有 RDP 服务端，需换用 VNC 或第三方方案。

### 3.2 Linux（xrdp）

**最容易踩坑**：只装 `xrdp` 不带桌面环境，会卡在登录框 / 青屏。完整最小安装：

```bash
sudo apt update
sudo apt install -y xrdp xorgxrdp xfce4
echo "startxfce4" > ~/.xsession
sudo adduser xrdp ssl-cert          # 让 xrdp 能读 TLS 私钥，避免降级
sudo systemctl enable --now xrdp
sudo ufw allow 3389/tcp
```

Ubuntu 22.04/24.04 若用 Wayland，xrdp 不支持，需切回 X11（改 `/etc/gdm3/custom.conf` 的 `WaylandEnable=false`）。

RuTerm 里协议选 RDP、端口 3389；连接层的用户名/密码由主机配置带入，进桌面前 xrdp 还会弹自己的图形登录框，**要再输一次 Linux 系统账号**——这是 xrdp 的两层认证机制，不是 bug。

> 想在不改动真实机器的前提下先验证 RuTerm 能不能连，用内置文档《Docker + xrdp 复现手册》起一个参考环境；若容器能连、真实机不能，问题一定在服务端配置。连不上时看《RDP 连不上怎么办》。

---

## 四、VNC 服务端

VNC 端口 = `5900 + 显示号`，`:1` 对应 5901，`:2` 对应 5902。RuTerm 里端口要和显示号对上。

### 4.1 TigerVNC（独立会话，推荐）

```bash
sudo apt install -y tigervnc-standalone-server
vncpasswd                         # 首次设置 VNC 密码（和系统密码是两回事）
vncserver :1                      # 起 :1 会话，监听 5901
sudo ufw allow 5901/tcp
```

新会话默认是空桌面。要看到窗口管理器，编辑 `~/.vnc/xstartup` 启动桌面后重启会话：

```bash
#!/bin/sh
startxfce4 &
```

```bash
chmod +x ~/.vnc/xstartup
vncserver -kill :1 && vncserver :1
```

RuTerm 里协议选 VNC、端口 5901、密码填 **VNC 密码**（`vncpasswd` 设的那个）。

### 4.2 x11vnc（共享现有桌面）

如果你想连的是**远端已经登录的那个桌面**（而不是新开一个空会话），用 x11vnc：

```bash
sudo apt install -y x11vnc
x11vnc -forever -display :0       # 共享 :0 桌面；-nopw 可免密码
sudo ufw allow 5900/tcp
```

> x11vnc 需要在远端已有 X 会话（`echo $DISPLAY` 有值）。连上黑屏多半是没会话或锁屏。连不上时看《VNC 连不上怎么办》。

---

## 五、串口 / 裸 TCP / WebSocket

这三类不需要「安装服务端软件」那种部署，但需要一个对端：

- **串口**：一根 USB-TTL（CH340/CP2102）或 Console 线；TX/RX 短接可自测回环。RuTerm 里协议选 Serial、端口填 `COM3`（Windows）或 `/dev/ttyUSB0`（Linux），配 115200 8-N-1。
- **裸 TCP**：任意 TCP 服务。自测可用 `python -m http.server 8080` 看原始 HTTP 响应，或跑一个 echo 服务。RuTerm 里协议选 TCP、填地址和端口。
- **WS**：Web 终端网关 `ttyd -p 7681 cmd` / GoTTY `gotty -p 8080 cmd`（对端类型选「自动识别」或对应网关，默认路径 `/ws`），或 `websocat -s 9001` 做回显（对端类型选「原始字节」，路径 `/`）；`wss://` 要勾「加密传输」。

> 完整的回显服务脚本、参数验证和 GUI 检查单见内置文档《协议手测指南》。

---

## 六、连通性自检（通用）

无论哪种协议，连不上时先在**服务端本机**做这三步，能快速分清是服务端还是客户端问题：

```bash
# 1) 服务在跑吗
sudo systemctl status ssh      # 换成 ssh / xrdp / vncserver / xinetd

# 2) 端口在监听吗
sudo ss -tlnp

# 3) 本机防火墙放行了吗
sudo ufw status
```

Windows 侧从客户端机器测端口可达：

```powershell
Test-NetConnection 192.168.1.10 -Port 22
```

- `TcpTestSucceeded : True` → 网络通，问题在协议/认证配置；
- `False` → IP 填错、服务没起、或防火墙/安全组拦截。

---

## 相关

- 《RDP 连不上怎么办》《VNC 连不上怎么办》：连不上时按错误现象排查。
- 《SSH X11 转发指南》：在 SSH 上跑远程图形程序。
- 《Docker + xrdp 复现手册》：不改动真实机器、用 Docker 起一个可正常连接的 RDP 参考环境。
- 《协议手测指南》：串口 / TCP / WS 的回显服务脚本与验证清单。
- 《Docker 全协议测试环境》：一个容器同时跑 SSH / VNC / TCP / WS / ttyd / GoTTY / 串口桥，一键复现。
