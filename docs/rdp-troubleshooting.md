# 远程桌面（RDP）连不上怎么办

这篇指南帮你在**连接失败时**定位问题。绝大多数「Ubuntu / xrdp 连不上」都出在**服务端配置**，而不是 RuTerm 客户端。按下面的顺序排查，通常几分钟就能解决。

> 先做一个关键判断：用 **Windows 自带的远程桌面（mstsc）** 连同一台机器。
> - mstsc 也连不上 → 一定是服务端 / 网络问题，按本文改服务器。
> - mstsc 能连、RuTerm 不能 → 把「复制错误」的内容记下来，对照第 4 节看是不是 RC4 场景。

---

## 一、最常见的三个原因（按命中率排序）

### 1. 装了 xrdp，但没装桌面环境

xrdp 只负责「远程桌面协议」，**它本身不带图形桌面**。只装 xrdp 时，连接后会卡在蓝屏 / 黑屏，或者弹登录框后一直进不去。

确认方法（在 Ubuntu 上执行）：

```bash
systemctl status xrdp        # 看 xrdp 是否在跑
ls /usr/lib/xorg/Xorg        # 看 X server 是否存在
```

如果第二条报 `No such file or directory`，就是缺桌面组件。安装轻量桌面（推荐 XFCE）：

```bash
sudo apt update
sudo apt install -y xfce4 xfce4-goodies xorgxrdp
echo "startxfce4" > ~/.xsession
sudo systemctl restart xrdp
```

> 注意：不要用 `apt install xrdp --no-install-recommends` 单独装，那会漏掉 `xorgxrdp` 和 Xorg，正是「登录框之后卡住」的典型原因。

### 2. Ubuntu 用了 Wayland，xrdp 不支持

Ubuntu 22.04 / 24.04 默认用 Wayland 显示服务，xrdp 只支持 X11。表现为能连上但黑屏。

改成 X11：

```bash
sudo nano /etc/gdm3/custom.conf
```

把 `#WaylandEnable=false` 改成 `WaylandEnable=false`（去掉井号），然后重启：

```bash
sudo reboot
```

### 3. 防火墙没放行 3389 端口

同一局域网都连不上，先查防火墙：

```bash
sudo ufw status                    # 看防火墙状态
sudo ufw allow 3389/tcp            # 放行 RDP
sudo ufw reload
```

云服务器还要在控制台的「安全组」里放行 3389（TCP）。

---

## 二、连接被拒绝 / 超时

| 现象 | 原因 | 处理 |
|---|---|---|
| `Connection refused (os error 111)` | xrdp 没启动，或端口不对 | `sudo systemctl start xrdp`；确认 RuTerm 里端口填 3389 |
| `Network is unreachable` / 超时 | IP 填错、不同网段、防火墙拦截 | 在 Ubuntu 上 `ip addr` 确认 IP；`ping` 互通；查防火墙 |
| 连得上但立刻断开 | 用户名/密码错误，或会话已满 | 用 `passwd ubuntu` 重置密码；查 `sudo journalctl -u xrdp-sesman -n 50` |

确认 xrdp 真的在监听：

```bash
sudo ss -tlnp | grep 3389
```

---

## 三、能连上但卡在登录框 / 黑屏

这通常是**桌面会话没起来**，不是 RDP 连接问题。你看到的青色 / 黑色背景是 xrdp 的会话画面，登录框是 xrdp 自己的第二层认证。

**连接要等好几秒才出画面？** 先看界面提示：`正在建立安全连接…` → `已建立加密连接，正在登录…` → `会话已启动，正在等待远程桌面画面…`。耗时几乎全在**远端启动会话并画出首帧**，不是握手，也不是 DNS：

- 用 IP 连接时客户端没有任何 DNS 查询，更不会做反向解析；xrdp（0.9 / 0.10 源码）同样没有对客户端 IP 做 PTR 反查的代码。所以「跳过反向 DNS」这类开关在客户端没有可跳过的步骤，加了也不会更快。
- 实测一台 Hyper-V 里的 Arch xrdp：TCP 仅 38ms，认证阶段约 2 秒（xrdp 起登录窗口会话 + TLS），首帧约 5 秒（会话冷启动时可到几十秒）；本机 Docker 同版本 xrdp 则只要 0.2 秒 + 0.25 秒。差距全在 VM 里的 Xorg / 窗口管理器启动。

超过十几秒仍无画面，先看服务端日志定位卡在哪一段：

```bash
systemctl status xrdp
journalctl -u xrdp -u xrdp-sesman -n 50 --no-pager
ls -lt ~/.xorgxrdp.*.log 2>/dev/null | head
```

- `xrdp-sesman` 里会话反复 `starting` / `exiting`：窗口管理器没装或启动脚本失败（检查 `~/.xsession`、`/etc/xrdp/startwm.sh`）。
- 每次重连都从头启动会话：确认 `sesman.ini` 没把 `KillDisconnected` 设成 `true` / `DisconnectedTimeLimit` 设得很短——保留已有会话后重连会直接复用，几乎秒开。
- 想在服务端加速，按收益从高到低：`~/.xsession` / `startwm.sh` 直接 `exec` 轻量桌面（XFCE / LXQt），去掉开机自启里等网络的项；关掉窗口管理器合成；给 VM 足够的 vCPU / 内存（动态内存下限过低会明显拖慢 Xorg 首帧）；在 VM 的 `/etc/hosts` 写一条 `127.0.1.1 <主机名>`，避免桌面组件解析本机主机名时等 DNS 超时（这是正向解析本机名，常被误说成反向 DNS）。

1. **登录框里要手动再输一次 Linux 系统账号**。RuTerm 主机配置里的密码用于连接层，默认安装的 xrdp（非 NLA）不会把它带进图形登录框——mstsc 也是一样。
2. 登录框里 Session 选 **Xorg**（或 Xvnc），不要选 `vnc-any` 之类不存在的会话。
3. 如果输入正确密码后仍然卡住，看会话日志：

```bash
sudo tail -n 80 /var/log/xrdp-sesman.log
```

   出现 `Error calling exec (executable: /usr/lib/xorg/Xorg) errno: 2` 就是第一节的「缺桌面组件」，`Xorg` 路径不存在。

4. 如果桌面是纯黑但右键能弹菜单（Terminal emulator 等），说明**已经进桌面了**——只是没装壁纸、没开窗口。点「Terminal emulator」打开终端就有内容，这是正常的。

---

## 四、协商失败 / `can't satisfy server security settings`

这类错误表示服务端要求的是 **RC4 经典加密（STANDARD 安全）**，而 RuTerm 基于的 IronRDP 按设计不支持 RC4（官方 issue #314 明确拒绝实现）。mstsc 能连是因为它实现了 RC4。

**客户端侧无解**，需要在服务端让它走 SSL/TLS。最常见原因是 **xrdp 的 TLS 私钥读不到，静默降级成了不加密 / RC4**。修复：

```bash
# 把 xrdp 用户加进 ssl-cert 组，让它能读 snakeoil 私钥
sudo adduser xrdp ssl-cert
sudo systemctl restart xrdp

# 确认能读
sudo -u xrdp test -r /etc/xrdp/key.pem && echo OK
```

再看日志确认 TLS 初始化正常：

```bash
sudo journalctl -u xrdp -n 100
```

如果服务端完全无法改动，这种 RC4-only 的机器只能用 mstsc 或其他支持 RC4 的客户端连接。

---

## 五、怎么把信息给清楚（便于别人帮你）

连接失败卡片上有「复制错误」按钮，它包含每一档尝试的真实原因。反馈问题时请附上：

1. 「复制错误」的完整内容；
2. 服务端系统版本（`lsb_release -a`）和 xrdp 版本（`xrdp -v`）；
3. `sudo journalctl -u xrdp -n 50` 的最后 50 行。

---

## 相关

- `docs/docker-xrdp-repro.md`：用 Docker 一键起一个「默认安装、可正常连接」的 xrdp 参考环境，含详细诊断命令。若 Container 能连而你的机器不能，差异一定在服务端配置。
- 官方背景：<https://github.com/Devolutions/IronRDP/issues/314>
