# VNC 连不上怎么办

VNC 是最简单的远程桌面协议，出问题通常集中在「服务没起」「密码不对」「端口不对」三类。按下面顺序排查。

---

## 一、确认 VNC 服务在跑

VNC 需要服务端先启动一个服务进程，客户端才能连。常见服务端：

| 服务端 | 安装 / 启动 |
|---|---|
| TigerVNC | `sudo apt install tigervnc-standalone-server` → `vncserver :1` |
| x11vnc（共享现有桌面） | `sudo apt install x11vnc` → `x11vnc -forever -nopw` |
| GNOME 桌面共享 | 设置 → 共享 → 开启「屏幕共享」 |

确认监听（VNC 默认从 5900 开始，`:1` 对应 5901）：

```bash
ss -tlnp | grep 590
```

---

## 二、端口要对应显示号

VNC 端口 = `5900 + 显示号`：

| 显示号 | 端口 |
|---|---|
| `:0` | 5900 |
| `:1` | 5901 |
| `:2` | 5902 |

RuTerm 里端口填错是最常见的连不上原因。若服务端起的是 `vncserver :1`，端口就要填 **5901**。地址也可以直接写成 `192.168.1.100:5901`。

---

## 三、认证失败 / 要求密码

- **TigerVNC**：第一次运行 `vncserver` 会让你设置 VNC 密码（与系统登录密码是两回事），RuTerm 里填的是这个 VNC 密码。
- **重置密码**：`vncpasswd`。
- **无密码服务**（如 `x11vnc -nopw`）：RuTerm 密码留空即可。
- 若报 `认证失败`，先确认填的是 VNC 密码而不是 Linux 账号密码。

---

## 四、连上但黑屏 / 画面不动

- **TigerVNC 新会话是空桌面**：第一次连接看到的是纯黑或灰色桌面，属正常——需要你在服务端配置 `~/.vnc/xstartup` 启动桌面环境（如 `startxfce4 &`），否则没有窗口管理器。
- **x11vnc 黑屏**：确认服务端 X 会话存在（`echo $DISPLAY`），且没锁屏。
- **画面不动 / 很卡**：调低 RuTerm 里的色彩深度，或换用 TigerVNC（性能优于 x11vnc）。

---

## 五、连接被拒绝 / 超时

| 现象 | 原因 | 处理 |
|---|---|---|
| `Connection refused` | VNC 服务没起、端口不对 | 按第一节启动服务，确认端口 |
| `Network is unreachable` / 超时 | IP 错误、防火墙拦截 | `ip addr` 确认 IP；`sudo ufw allow 5901/tcp`；云服务器放行安全组 |
| 连上立刻断开 | 协议版本 / 认证方式不兼容 | 换一个 VNC 服务端（优先 TigerVNC） |

---

## 六、反馈问题时附上这些信息

失败卡片上有「复制错误」按钮，反馈时请附上：

1. 「复制错误」的完整内容；
2. VNC 服务端类型和版本（`vncserver -version` 或 `x11vnc -version`）；
3. 服务端监听端口（`ss -tlnp | grep 590`）。

---

## 相关

- `docs/rdp-troubleshooting.md`：RDP / xrdp 排障指南。
- `docs/docker-xrdp-repro.md`：用 Docker 起一个可正常连接的 xrdp 参考环境。
