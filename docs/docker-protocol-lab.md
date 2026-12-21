# 用 Docker 部署全协议测试环境（RuTerm 协议实验室）

参考《用 Docker 复现 xrdp 远程桌面连接》的写法，用一个 Ubuntu 24.04 容器同时提供
**SSH、VNC、裸 TCP、原始 WebSocket、ttyd、GoTTY(webtty)** 六种服务端，外加一个
**串口 PTY↔TCP 桥**，供 RuTerm 做连接回归、协议帧验证与手动演示。

> 与 RDP 复现环境分开：`rdp-test` 继续负责 3390 的 xrdp；本文容器叫 `proto-test`，
> 端口互不冲突，可同时运行。

---

## 1. 连接参数速查表

| 协议 / 服务 | 宿主机地址 | RuTerm 设置 | 备注 |
|---|---|---|---|
| SSH | `127.0.0.1:2222` | SSH，用户 `ubuntu`，密码 `lab123456` | 容器内 sshd，无 systemd |
| VNC | `127.0.0.1:5901` | VNC，端口 5901，密码留空 | Xvfb + openbox + xterm，`-nopw` |
| 裸 TCP | `127.0.0.1:9000` | TCP，路径无 | 收到什么回什么 |
| 原始 WS | `127.0.0.1:9001` | WS，对端类型「原始字节」或「自动识别」，路径留空（`/`） | 不回选子协议，Auto 会回落到 Raw |
| ttyd | `127.0.0.1:7681` | WS，对端类型「ttyd」或「自动识别」，路径留空（`/ws`） | apt 安装的真实 ttyd 1.7.4，子协议 `tty` |
| GoTTY | `127.0.0.1:7682` | WS，对端类型「GoTTY」或「自动识别」，路径留空（`/`） | 容器内 Python webtty 服务，子协议 `webtty` |
| 串口桥 | `127.0.0.1:9002` | 需宿主机虚拟串口对桥接后再选 Serial | 容器内 socat PTY，见第 4.7 节 |
| SOCKS5 代理 | `127.0.0.1:11080` | 设置→网络，类型 SOCKS5，账号 `ruuser` / `rupass` | 宿主机 Python 脚本，见第 4.8 节 |
| HTTP 代理 | `127.0.0.1:11081` | 设置→网络，类型 HTTP CONNECT，账号 `ruuser` / `rupass` | 宿主机 Python 脚本，见第 4.8 节 |

容器服务脚本在仓库 `docker/protocol-lab/`：`Dockerfile`、`start.sh`、`lab_server.py`；
代理脚本 `proxy_server.py` 跑在**宿主机**（不进容器）。

---

## 2. 环境前提

- Docker Desktop 已启动（`docker info` 能返回 ServerVersion），宿主机有 `ubuntu:24.04` 镜像。
- 若宿主机走代理（如 Clash，`127.0.0.1:7897`），**构建镜像时**必须显式传
  `http_proxy` / `https_proxy`：容器内的 `127.0.0.1` 指向容器自己，要用
  `host.docker.internal`。容器运行后 Services 不依赖外网。
- 端口 2222 / 5901 / 7681 / 7682 / 9000 / 9001 / 9002 未被占用；如已占用，改
  `docker run -p` 的宿主机侧端口，并在 RuTerm 里填改后的端口。
- 代理实验另需宿主机 11080 / 11081 空闲（跑 `proxy_server.py`）。

---

## 3. 一键构建与启动

在仓库根目录执行：

```bash
# 不需要代理时把两行 --build-arg 删掉
docker build \
  --build-arg http_proxy=http://host.docker.internal:7897 \
  --build-arg https_proxy=http://host.docker.internal:7897 \
  -t ruterm-protocol-lab:local docker/protocol-lab

docker rm -f proto-test 2>/dev/null
docker run -d --name proto-test \
  -p 2222:22 -p 5901:5901 -p 7681:7681 -p 7682:7682 \
  -p 9000:9000 -p 9001:9001 -p 9002:9002 \
  ruterm-protocol-lab:local

docker ps --filter name=proto-test --format '{{.Names}} {{.Status}} {{.Ports}}'
```

> 构建阶段 apt 装的是 `python3 ttyd xvfb x11vnc openbox xterm socat openssh-server`，
> 都带 `--no-install-recommends`，走代理约几分钟；若 apt 卡死，参考 RDP 文档里的
> 清理 dpkg 锁命令后重试。

等服务起来后，先在宿主机跑一遍协议自检（脚本按 RuTerm 的实际帧格式收发，覆盖七项服务）：

```bash
python docker/protocol-lab/verify.py
```

预期输出 `7/7 项通过`，每项会打印实际收到的回显或帧格式。若某项 FAIL，对应协议在
RuTerm 里也一定连不通，先按第 5 节排查服务端。

容器内确认监听：

```bash
docker exec proto-test bash -c \
  "ss -tlnp 2>/dev/null | grep -E '(:22|:5901|:7681|:7682|:9000|:9001|:9002)\b'"
```

宿主机侧快速探活（PowerShell）：

```powershell
2222,5901,7681,7682,9000,9001,9002 | ForEach-Object {
  "$_ : " + (Test-NetConnection 127.0.0.1 -Port $_).TcpTestSucceeded
}
```

---

## 4. 各协议验证

### 4.1 SSH

```bash
docker exec proto-test bash -c "sshd -T | grep -E 'port|passwordauthentication'"
# 宿主机：ssh -p 2222 ubuntu@127.0.0.1  -> 密码 lab123456
```

RuTerm：协议 SSH、地址 `127.0.0.1`、端口 `2222`、用户 `ubuntu`、密码认证。

### 4.2 VNC

容器内跑的是 `Xvfb :1` + `openbox` + `xterm`，`x11vnc` 在 5901 端口、无密码。

RuTerm：协议 VNC、端口 `5901`、密码留空。连上应看到一个带 xterm 的空白桌面；
VNC 是图形传输，无法用文本回显判断，失败时先看容器里 `x11vnc` 进程是否还在。

### 4.3 裸 TCP

```powershell
# 发一行文本，应原样收到
$client = [Net.Sockets.TcpClient]::new('127.0.0.1', 9000)
$stream = $client.GetStream()
$bytes = [Text.Encoding]::ASCII.GetBytes("hello`n")
$stream.Write($bytes, 0, $bytes.Length)
Start-Sleep -Milliseconds 200
$buf = New-Object byte[] 128
$n = $stream.Read($buf, 0, $buf.Length)
[Text.Encoding]::ASCII.GetString($buf, 0, $n)
```

RuTerm：协议 TCP、端口 `9000`，敲字应原样回显。注意裸 TCP 回车只发 `\r`，
只认 `\n` 的服务不会响应——这是预期行为。

### 4.4 原始 WebSocket

服务故意**不回选任何子协议**，用来验证 RuTerm 的「自动识别 → 原始字节」回落：

- RuTerm：协议 WS、端口 `9001`、对端类型「原始字节」、路径留空（`/`）→ 敲字回显。
- 再建一条对端类型「自动识别」的主机连同一端口，也应回显（握手先失败后以无子协议重连）。
- 浏览器打开 `ws://127.0.0.1:9001` 不是 HTTP 页面，属正常现象。

### 4.5 ttyd（真实网关）

```bash
docker exec proto-test bash -c "ps aux | grep '[t]tyd'"
```

RuTerm：协议 WS、端口 `7681`、对端类型「ttyd」或「自动识别」、路径留空（默认 `/ws`）。
浏览器同时打开 `http://127.0.0.1:7681`，两边应是同一个 bash 会话的两份视图：
一边敲 `echo hello`，另一边应能看到输出。

> 路径别填 `/`：ttyd 的 WebSocket 端点是 `/ws`，RuTerm 留空会自动用 `/ws`。

**实测记录（GUI 端到端已通过）**：新建主机协议选 WS、地址 `localhost`、端口 `7681`、
对端类型保持「自动识别」、路径留空、**不要勾「加密传输」**（勾了会走 `wss://`，
该容器只提供明文 `ws://`，状态栏会显示 `wss://...` 并连不上）。连接后终端依次显示
`正在连接 WebSocket ws://localhost:7681/ws` → `已连接` → 容器 shell 提示符
`root@<容器ID>:/#`。敲 `echo RUTERM_TTYD_OK` 回车能看到回显，说明 ttyd 输入帧
（`0` 前缀）与输出帧都正常。这次用的是「自动识别」模式，靠服务端回选 `tty`
子协议判定为 ttyd，无需手动指定类型。

> 主机地址用 `localhost` 而不是 `127.0.0.1`：RuTerm 按 host 把协议归并到同一台机器，
> 若之前给 `127.0.0.1` 建过带 TLS 的旧 WS 记录，两条记录的 chip 标签完全相同、无法区分，
> 点到的可能是旧记录。换一个 host 名建独立主机可避开这类测试数据冲突。

### 4.6 GoTTY（webtty 兼容）

`lab_server.py` 用 Python 标准库实现了 GoTTY 的 webtty 帧：输出 `'1' + base64`，
输入 `'1'` 前缀，尺寸 `'3'` 前缀 JSON。

RuTerm：协议 WS、端口 `7682`、对端类型「GoTTY」或「自动识别」、路径留空（`/`）。
连上先看到 `GoTTY lab ready`，之后是 bash 提示符；敲 `echo hello` 应有输出。

### 4.7 串口（Windows 宿主机）

Docker 容器无法直接提供物理 COM 口，容器内 `socat TCP-LISTEN:9002 PTY` 只是把
伪终端暴露成 TCP。要在 RuTerm 里以 Serial 协议连它，需要宿主机侧做一次桥接：

1. 用 com0com 装一对虚拟串口（如 `COM10 ↔ COM11`，驱动无 WHQL 签名需允许安装）。
2. 在宿主机用一个小程序把 `COM11` 与 `127.0.0.1:9002` 双向转发（socat for Windows：
   `socat COM11,raw,echo=0 TCP:127.0.0.1:9002`）。
3. RuTerm 新建 Serial 主机，设备填 `COM10`，115200 8-N-1；在 COM10 侧敲字，
   经 TCP 桥到容器 PTY 后再回显。

更简单的真机闭环：USB-TTL（CH340 / CP2102）把 TX/RX 短接，RuTerm 填实际 COM 口，
敲什么回什么。这一步不依赖 Docker，适合验证串口参数是否真的传给驱动；本机的
`RUTERM_TEST_SERIAL_PORT=COM1` 冒烟测试走的就是这条路。

### 4.8 出站代理（SOCKS5 / HTTP CONNECT）

容器里没有代理服务器，代理脚本跑在宿主机，把隧道接到容器的 TCP echo（9000），
用来验证 RuTerm「出站走代理」的完整链路。启动：

```bash
python docker/protocol-lab/proxy_server.py
# 监听 127.0.0.1:11080（SOCKS5）、127.0.0.1:11081（HTTP CONNECT）
# 两者都要求账号 ruuser / 密码 rupass
```

跑真实代理的端到端测试（默认目标 127.0.0.1:9000，可用 `RUTERM_TEST_ECHO` 覆盖）：

```bash
RUTERM_TEST_SOCKS5=127.0.0.1:11080 \
  cargo test --bin ruterm real_socks5 -- --ignored
RUTERM_TEST_HTTP_PROXY=127.0.0.1:11081 \
  cargo test --bin ruterm real_http -- --ignored
```

两项通过说明 `proxy::dial()` 与真实代理服务端握手、认证、隧道转发都正常。GUI 验证：
设置→网络里启用代理、选对应类型、填 `127.0.0.1` / 端口 / 账号密码并保存，再新建一条
TCP 主机连 `127.0.0.1:9000`，敲字应原样回显；把代理关掉后同一主机应直连（都不走代理
也能通，所以判断依据是抓代理脚本的日志或临时把 echo 端口改成只有代理侧可达的地址）。

> 这两个测试标了 `#[ignore]`（和串口真实测试一样需外部服务），平时 `cargo test` 不跑；
> 必须先起 `proxy_server.py` 再显式运行，否则会用环境变量缺失直接跳过。

---

## 5. 常见问题

- **apt 全部超时**：容器 DNS 解析到代理 fake-ip（198.18.x.x）但流量没经代理。
  构建时必须带 `--build-arg http_proxy=...`，不要把源改成 https（基础镜像没有 CA 证书）。
- **WS 自动识别连 9001 先失败一下**：RFC 6455 允许客户端在服务端不回选子协议时
  断开；RuTerm 捕获该错误后用无子协议握手重试，最终正常回显——日志里可能看到一次
  `NoSubProtocol`，不是 bug。
- **ttyd 连上但不能输入**：ttyd 默认 readonly，必须带 `-W`（容器入口脚本已加）。
- **ttyd 连不上**：确认路径是 `/ws`；容器里 `ttyd -W -p 7681` 进程在跑；
  端口映射没改错。
- **VNC 黑屏**：Xvfb :1 未启动或 openbox 崩了；`docker exec proto-test ps aux`
  检查，必要时 `docker restart proto-test` 让入口脚本重跑。
- **串口没反应**：核对 com0com 对的端口、宿主机桥接进程是否存活、容器 9002 监听；
  波特率不匹配通常表现为乱码而不是无输出。

---

## 6. 清理

```bash
docker rm -f proto-test
docker rmi ruterm-protocol-lab:local   # 不需要镜像时
```

RDP 环境不受影响（`rdp-test` 仍在 3390）。

## 相关

- 《用 Docker 复现 xrdp 远程桌面连接》：RDP 专用容器与协商诊断。
- 《协议手测指南》：串口 / TCP / WS 的回显服务脚本与 GUI 检查单。
- 《远程协议与服务端配置》：各协议服务端安装与验证的总入口。
