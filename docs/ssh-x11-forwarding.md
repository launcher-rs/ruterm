# SSH X11 转发：在远程跑图形程序

X11 转发让你在 SSH 连上的远程机器上启动图形界面程序（如 `gedit`、`firefox`、安装向导），**窗口显示在你本地电脑**，键盘鼠标操作本地完成，计算和文件都在远程。

RuTerm 只负责**转发通道**——它不内置 X server。所以你需要先在本地装一个 X server，这是唯一的前置条件。

---

## 一、快速判断要不要用

- 只是要一个远程终端 → 不需要 X11，普通 SSH 就够。
- 要远程桌面（完整桌面）→ 用 **RDP / VNC**，体验比 X11 转发好得多（见对应排障指南）。
- 只是偶尔远程跑**一两个图形程序**（IDE、安装器、GUI 调试器）→ X11 转发正合适，不用装整套远程桌面。

> X11 转发性能一般（★★☆☆☆）：图形数据走 SSH 加密通道，高延迟网络下拖动窗口会卡顿。局域网内可用。

---

## 二、三步配置

### 步骤 1：本机安装并启动 X server

| 系统 | 软件 | 安装与启动 |
|---|---|---|
| **Windows** | VcXsrv（推荐，免费开源） | 下载安装后运行 **XLaunch**，选 `Multiple windows` → `Start no client` → 最后一页**勾选 `Disable access control`** → 完成。任务栏出现 X 图标即已启动。 |
| **Windows** | Xming | 安装后启动 Xming，快捷方式加参数 `-ac`（等于禁用访问控制）。 |
| **macOS** | XQuartz | 安装后注销重登；`xhost +` 放行（终端里执行）。 |
| **Linux** | 通常自带 | 图形会话本身就是 X server，无需安装；确保 `echo $DISPLAY` 有输出。 |

> **为什么必须禁用访问控制**：RuTerm 采用透明字节转发，不解析/替换 X11 认证首包。本机 X server 若不禁用访问控制，远程程序连过来会被拒绝（表现为窗口起不来、报 `Authorization required`）。这只影响本机 X server，SSH 通道本身仍是加密的。

### 步骤 2：服务端开启 X11Forwarding

在**远程机器**上编辑 `/etc/ssh/sshd_config`：

```bash
sudo nano /etc/ssh/sshd_config
```

确认有这一行（Ubuntu 默认通常已开启）：

```
X11Forwarding yes
```

改完重启 sshd：

```bash
sudo systemctl restart sshd
```

远程机器还需装 `xauth`（大多数发行版自带）：

```bash
sudo apt install xauth        # Debian / Ubuntu
sudo dnf install xorg-x11-xauth  # Fedora / RHEL
```

### 步骤 3：RuTerm 里开启开关

编辑 SSH 主机，勾选 **「X11 转发（需本机 X server）」**，保存后连接。

连接成功后终端会提示 `[ruterm] 已请求 X11 转发`。此时远程会话的 `DISPLAY` 已自动设置，直接运行图形程序即可：

```bash
gedit &          # 文本编辑器
xeyes &          # 测试用小工具（装了 x11-apps 才有）
firefox &        # 浏览器
```

窗口应该出现在本地桌面。

---

## 三、本机 X server 不在默认端口怎么办

RuTerm 默认连本机 `127.0.0.1:6000`（即 `DISPLAY :0`）。如果你的 X server 用了别的地址，用环境变量 `RUTERM_X11_DISPLAY` 指定，支持两种写法：

```bash
# 写法一：host:port
RUTERM_X11_DISPLAY=192.168.1.10:6001 ruterm ...

# 写法二：:N（自动映射到 6000+N，例如 :1 → 6001）
RUTERM_X11_DISPLAY=:1 ruterm ...
```

---

## 四、连不上怎么排查

| 现象 | 原因 | 处理 |
|---|---|---|
| 终端提示「X11 转发请求失败」 | 服务端没开 X11Forwarding，或没装 xauth | 按步骤 2 检查 `sshd_config` 与 `xauth` |
| `Error: can't open display` | 远程会话没有 DISPLAY | 确认连接时勾了 X11 开关；重连 |
| 窗口起不来 / `Authorization required` | 本机 X server 没禁用访问控制 | Windows 用 XLaunch 重开并勾选 `Disable access control`；macOS/Linux 执行 `xhost +` |
| 窗口出现在远程而不是本地 | DISPLAY 被程序自己改了 | 不要手动 `export DISPLAY`，让 sshd 自动设置 |
| 很卡 | 网络延迟高 / 程序图形量大 | 换 RDP/VNC，或只在局域网用 |

在远程执行下面命令确认转发通道已建立：

```bash
echo $DISPLAY        # 应类似 localhost:10.0（sshd 分配的显示号）
xauth list           # 应有一条 MIT-MAGIC-COOKIE-1
```

---

## 五、安全说明

- **SSH 通道是加密的**：X11 流量全程跑在 SSH 加密连接里，不怕中间人窃听。
- **本机 X server 禁用访问控制有代价**：任何能连到你本机 6000 端口的程序都能操作你的桌面（截屏、键盘记录）。所以务必：
  - 只在本机/可信网络使用，不要把 6000 端口暴露到公网；
  - Windows 防火墙不要放行 6000 端口的入站连接。
- **跳板机不转发 X11**：只有最终目标主机会请求 X11 转发，经过跳板机时跳板机只承载 SSH 字节流，不会打开 X11 通道。

---

## 相关

- `docs/rdp-troubleshooting.md` / `docs/vnc-troubleshooting.md`：要完整远程桌面时用这两个协议。
- RFC 4254 §6.3.1（SSH X11 forwarding）与 OpenSSH `ssh -X` 的行为一致；RuTerm 基于 russh 实现。
