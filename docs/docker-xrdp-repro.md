# 用 Docker 复现 xrdp 远程桌面连接（RuTerm RDP 测试环境）

本文用于在**本地 Docker** 里快速起一个「Ubuntu 默认安装的 xrdp」服务端，供 RuTerm 做 RDP
连接诊断与回归测试。目标是让 AI 或用户在没有真实 Ubuntu 机器的情况下，也能稳定复现
协商 / TLS 握手 / 登录全过程。

> 测试机：Windows + Docker Desktop 29.9.2。目标服务端：Ubuntu 24.04 + `apt install xrdp`
> （不做任何额外配置），与 issue #314 讨论的默认安装场景一致。

---

## 1. 连接参数速查表

部署完成后，RuTerm / mstsc / 诊断脚本统一使用以下参数：

| 项目 | 值 |
|---|---|
| 容器名 | `rdp-test` |
| 宿主机 RDP 端口 | `3390`（映射到容器内 3389，避免与本机 RDP 冲突） |
| 连接地址 | `127.0.0.1:3390` |
| 用户名 | `ubuntu` |
| 密码 | `rdp123456` |
| 桌面环境 | xrdp 默认（Xvnc / Xorg 由 xrdp 自动选择） |
| 会话类型 | X11（xrdp 默认） |

RuTerm 里新建 RDP 主机时填：地址 `127.0.0.1`，端口 `3390`，用户名 `ubuntu`，密码 `rdp123456`。

> **为什么要输两次密码？** RDP 有两层认证：第一层是连接层的 NLA/CredSSP（或 TLS），由 RuTerm
> 主机配置里的用户名/密码自动完成；第二层是进入桌面前 xrdp 自己弹出的图形登录框
> （`Login to <hostname>`，Session=Xorg），要再输一次 **Linux 系统账号** `ubuntu` / `rdp123456`。
> 默认安装的 xrdp 是非 NLA 的 TLS-alone 模式，连接层凭据不会自动填进这个登录框，所以配置里
> 填了密码仍需手动输一次——这是 xrdp 的机制，不是 RuTerm 的 bug，mstsc 连默认 xrdp 也一样。
> 只有启用 NLA（CredSSP）且服务端配置允许单点登录时，才可能免去第二次输入。

### 1.1 主机已预置（本机）

本机 RuTerm 的加密凭据库里已预置一台收藏主机 **「Docker xrdp 测试」**（`127.0.0.1:3390`，
协议 RDP、用户 `ubuntu`、密码已加密入库），打开程序即可在列表里看到并直接点连接，
无需手动新建。密码采用程序默认策略存入库内字段加密列，连接时自动带入。

其它用户若要在自己的 RuTerm 里复现，手动新建即可：
1. 侧栏右键 →「新建主机」（或菜单里的添加主机）。
2. 协议选 **RDP**；地址填 `127.0.0.1`、端口 `3390`、用户名 `ubuntu`。
3. 认证选密码，填 `rdp123456`；可勾选收藏置顶；保存。
4. 在列表点击这台主机即可连接（前提：按第 3 节起好了容器）。

> 主机与密码存在加密库（`ruterm.db`，全局模式走系统 keyring），不在 `settings.json`
> 明文里，所以改配置文件加不了主机——必须走界面新建，或用一次性工具通过 vault 接口写入。

---

## 2. 环境前提

- Docker Desktop 已安装并启动（`docker info` 能返回 ServerVersion 即可）。
- 宿主机使用了**代理软件**（Clash 等，Windows 系统代理 `127.0.0.1:7897`）。
  Docker 容器内的 `127.0.0.1` 指向容器自己，必须用 `host.docker.internal` 才能访问宿主机代理。

> **踩坑记录**：容器默认 DNS 会把域名解析到 `198.18.x.x`（代理的 fake-ip 网段），
> 但容器流量不经过代理进程，直接连这些地址必然超时。所以 apt 必须显式带
> `http_proxy=http://host.docker.internal:7897`。若你的代理端口不是 7897，按实际端口替换。

先确认代理端口在容器里可达：

```bash
docker exec rdp-test bash -c "timeout 5 bash -c 'cat < /dev/null > /dev/tcp/host.docker.internal/7897' && echo PROXY_OK || echo PROXY_FAIL"
```

---

## 3. 部署步骤（可直接顺序执行）

### 3.1 启动容器

宿主机已有 `ubuntu:24.04` 镜像；没有就先 `docker pull ubuntu:24.04`。

```bash
docker rm -f rdp-test 2>/dev/null
docker run -d --name rdp-test -p 3390:3389 ubuntu:24.04 sleep infinity
docker ps --filter name=rdp-test --format '{{.Names}} {{.Status}} {{.Ports}}'
```

### 3.2 配置 apt 源并安装 xrdp

Ubuntu 官方镜像默认用 `http://archive.ubuntu.com`，走代理可访问。**不要换成 https 镜像源**——
基础镜像里没有 `ca-certificates`，https 会因证书不受信任全部失败。

```bash
# 1) apt update（走代理，官方源约 3 分钟）
docker exec \
  -e http_proxy=http://host.docker.internal:7897 \
  -e https_proxy=http://host.docker.internal:7897 \
  rdp-test bash -c "apt-get update -qq"

# 2) 安装 xrdp —— 必须加 --no-install-recommends！
docker exec \
  -e http_proxy=http://host.docker.internal:7897 \
  -e https_proxy=http://host.docker.internal:7897 \
  rdp-test bash -c "DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends xrdp"
```

> **关键**：`xrdp` 的 Recommends 会拉入 xorg 全家桶、gnome、大量文档包（数百个 deb），
> 走代理下载极慢甚至卡死。加 `--no-install-recommends` 后只需约 40 个必需包，几分钟装完。
> 实测默认安装（`apt install xrdp`）装出的版本是 `0.9.24-4ubuntu0.1`，会自动生成
> `/etc/xrdp/rsakeys.ini`（RSA 2048），与真实 Ubuntu 默认安装一致。
>
> 若之前装到一半卡死，先清理：
> `docker exec rdp-test bash -c "pkill -9 -f apt-get; pkill -9 -f /usr/lib/apt/methods; rm -f /var/lib/dpkg/lock* /var/cache/apt/archives/lock; dpkg --configure -a"`
>
> 若你之前改过源为 https 导致失败，先改回 http：
> `docker exec rdp-test sed -i 's|https://|http://|g' /etc/apt/sources.list.d/ubuntu.sources`

#### 3.2.1 补齐桌面组件（否则登录框之后卡在青屏）

**关键坑**：`--no-install-recommends` 会把 `xorgxrdp` 和整个 Xorg 一起跳过。此时 RDP 连接、TLS
握手、xrdp 登录框都能正常出现，但输入密码后 sesman 起不来 X server，画面永远停在纯青色背景，
日志报 `Error calling exec (executable: /usr/lib/xorg/Xorg ...) errno: 2, No such file or directory`。
若要真正进入 Ubuntu 桌面（而不是只验证协商阶段），必须显式补装最小 X 会话：

```bash
docker exec \
  -e http_proxy=http://host.docker.internal:7897 \
  -e https_proxy=http://host.docker.internal:7897 \
  rdp-test bash -c "DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    xserver-xorg-core xorgxrdp xauth xinit x11-xserver-utils openbox xterm"
```

> 该批约 123 MB、走代理约 9 分钟，偶发 502 时重跑并加 `--fix-missing` 即可（已下载的包会缓存）。
> `openbox` 是轻量窗口管理器，配合 `xorgxrdp` 提供的 `xrdpdev/xrdpmouse/xrdpkeyb` 驱动即可渲染桌面。
> 装完确认 `/usr/lib/xorg/Xorg` 存在、`/etc/X11/Xsession` 可执行、`x-session-manager` 指向 openbox。

### 3.3 设置测试用户密码

xrdp 使用系统账号登录。给 `ubuntu` 用户设密码（若镜像里没有该用户则先创建）：

```bash
docker exec rdp-test bash -c "id ubuntu >/dev/null 2>&1 || useradd -m -s /bin/bash ubuntu; echo 'ubuntu:rdp123456' | chpasswd"
```

### 3.4 启动 xrdp 服务

容器没有 systemd，直接前台命令启动守护进程：

```bash
docker exec rdp-test bash -c "/usr/sbin/xrdp-sesman && /usr/sbin/xrdp -n"
```

另开一个终端确认 3389 已监听：

```bash
docker exec rdp-test bash -c "ss -tlnp 2>/dev/null | grep 3389 || netstat -tlnp 2>/dev/null | grep 3389"
```

### 3.5 验证宿主机可达

```bash
# Windows PowerShell
Test-NetConnection 127.0.0.1 -Port 3390
```

---

## 4. 用 RuTerm 做连接诊断

### 4.1 手动诊断测试（打印协商细节与完整错误链）

RuTerm 源码里有一个 `#[ignore]` 的诊断测试，环境变量指定目标：

```bash
cd C:/code/ruterm
RDP_PROBE_HOST=127.0.0.1 RDP_PROBE_PORT=3390 \
RDP_PROBE_USER=ubuntu RDP_PROBE_PASS=rdp123456 \
RUTERM_DUMP_NEGO=1 \
cargo test --bin ruterm probe_live_security_negotiation -- --ignored --nocapture
```

关键输出：

- `[NEGO-DUMP] advertised=... bits=0x... bytes=...` —— 客户端实际发出的 X.224 协商字节，
  SSL 位对应 `0x01`，HYBRID=`0x02`，HYBRID_EX=`0x08`。
- `[NEGO-DUMP] Server selected=... bits=0x...` —— 服务端选中的安全协议。
  `0x0` 表示 STANDARD（明文/RC4），`0x1` 表示 SSL/TLS，`0x2` 表示 HYBRID（NLA）。
- `[FAIL] report: ...` / `[TERM] ...` —— 完整错误链。

### 4.2 判断结论

| 服务端选择 | 含义 | RuTerm 能否连接 |
|---|---|---|
| `SSL (0x1)` | TLS-alone 模式 | **能**（已实测验证） |
| `HYBRID (0x2)` | NLA | 能 |
| `STANDARD (0x0)` | 明文 / RC4 经典安全 | 不能（IronRDP 只支持无加密标准安全，见 issue #314） |

### 4.3 实测结果（2026-12-16，xrdp 0.9.24-4ubuntu0.1）

在本容器上跑诊断，`Negotiated` 档位**完整连上并出图**：

```
[NEGO-DUMP] advertised=SecurityProtocol(SSL | HYBRID | HYBRID_EX) bits=0xb
            bytes=[..., 01, 00, 08, 00, 0B, 00, 00, 00]   ← 协商位 0xB 正确发出
[NEGO-DUMP] Server selected=SecurityProtocol(SSL) bits=0x1   ← 默认 xrdp 选 SSL
[event] Authentication / ServerInputFlags / DesktopSize(1024x768)
[event] Connected                                              ← 会话建立成功
[event] PointerBitmap / FastPath 画面帧                         ← 正常出图
```

**结论**：RuTerm 的 RDP 实现与默认安装的 xrdp 完全兼容，issue #314 的判断正确。
之前真实机器（192.168.31.6）协商回 `0x0`（STANDARD）导致连不上，是**那台机器特有的
服务端状态**（典型原因：snakeoil TLS 私钥权限导致 xrdp 静默降级），不是 RuTerm 客户端 bug。

`StandardOnly` 档位如预期失败（`can't satisfy server security settings`）——它本就是给
TLS 私钥损坏时的降级尝试，默认 xrdp 走 SSL 时用不到。

---

## 4.4 真实服务端排查（连不上时）

若对真实 Ubuntu/xrdp 机器跑诊断发现服务端选 `0x0`（STANDARD），按下面顺序排查：

1. **确认这是服务端侧问题**：用上面同一套 RuTerm 连本 Docker 容器，若容器能连、真实机不能连，
   差异必在服务端状态，不在 RuTerm。
2. **TLS 私钥权限**（最常见）：默认安装的 `/etc/xrdp/key.pem` 指向 snakeoil 私钥，
   xrdp 用户若不在 `ssl-cert` 组就读不到，xrdp 会静默降级成 STANDARD。修复：

   ```bash
   sudo adduser xrdp ssl-cert
   sudo systemctl restart xrdp
   sudo -u xrdp test -r /etc/xrdp/key.pem && echo OK
   ```

3. **xrdp 日志**：`sudo journalctl -u xrdp -n 100`，看 TLS 初始化是否报错。
4. **确认修复**：重跑 4.1 诊断，`Server selected` 应从 `0x0` 变成 `SSL (0x1)`。

> 若服务端无法改动，客户端侧没有可行解法：IronRDP 按设计不支持 RC4 经典加密
> （issue #314 中官方明确拒绝实现），mstsc 能连是因为它实现了 RC4。

---

## 5. 对照实验（可选）

用 IronRDP 官方示例连同一容器，区分「客户端配置问题」还是「服务端环境问题」：

```bash
cd temp/IronRDP
cargo run --example screenshot --features "session,connector,graphics,native-tls" -p ironrdp -- \
  --host 127.0.0.1 --port 3390 --username ubuntu --password rdp123456 \
  --tls-enabled true --credssp-enabled false
```

- 官方示例能连 → RuTerm 的 vendor patch / 配置有问题，对症修。
- 官方示例也失败 → 服务端 / 网络环境问题。

---

## 6. 清理

```bash
docker rm -f rdp-test
```

---

## 7. 相关背景

- issue #314：<https://github.com/Devolutions/IronRDP/issues/314> —— 官方确认 IronRDP 支持连
  默认 xrdp（TLS-alone 模式），拒绝实现 RC4；关键是要 advertise SSL 位。
- 本项目之前的诊断：客户端已 advertise `SSL|HYBRID|HYBRID_EX`，但真实服务端仍回 `0x0`。
  本容器环境用于确认这是「服务端 TLS 能力问题」还是「客户端字节问题」。
- 静态核对结论：IronRDP 0.18 已包含 issue #314 的全部 xrdp 显示层兼容修复
  （短 DeactivateAll、bitmap 行 padding、DVC V2、ShareControlHeader 6 字节 header）。
