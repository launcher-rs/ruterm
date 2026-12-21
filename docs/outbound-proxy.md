# 出站代理：让 RuTerm 的连接经代理到达目标

RuTerm 支持两种方向相反的代理能力，别混淆：

- **动态转发 `-D`（已有）**：RuTerm 在本机开一个 SOCKS5 端口，让**别的程序**（浏览器、curl）经 RuTerm 的 SSH 隧道出去。RuTerm 在这里是「代理服务端」。
- **出站代理（本文）**：RuTerm 自己的连接先经一个 SOCKS5 / HTTP CONNECT 代理，再到目标主机。用于「目标只有经代理才能到达」的场景——公司内网代理、跳板代理机、本地 Clash / V2Ray 等。RuTerm 在这里是「代理客户端」。

## 配置

### 全局代理

「设置 → 网络」：

- **启用全局出站代理**：总开关，关闭时所有连接直连（除非主机显式覆盖）。
- **类型**：`SOCKS5`（RFC 1928，可选用户名密码认证，RFC 1929）或 `HTTP CONNECT`（Basic 认证）。
- **主机 / 端口 / 用户名 / 密码**：代理服务器地址与凭据。切换类型时端口框会预填该类型默认值（SOCKS5 1080 / HTTP 8080）。
- 点「保存代理设置」落库（加密库模式写 `settings.network`，降级模式写 `settings.json`）。

### 主机级覆盖

主机表单的「代理」分栏（除串口外的协议都有）：

- **继承全局设置**（默认）：跟随全局开关与参数。
- **强制直连**：这台主机忽略全局代理，直连目标。
- **自定义代理**：为这台主机单独指定类型、地址与凭据，覆盖全局。

解析优先级：**主机覆盖 > 全局 > 直连**。重连时重新解析，改了全局代理后重连立即生效。

## 各协议的支持方式

| 协议 | 方式 | 说明 |
|---|---|---|
| SSH | 注入隧道流 | 第一跳经代理建连，交给 russh 在流上握手；跳板机链后续跳走 `direct-tcpip`，不再经代理 |
| Telnet / 裸 TCP | 注入隧道流 | 直接替换 `TcpStream::connect` |
| WebSocket | 注入隧道流 | 在隧道上做 WS 握手，`client_async_tls` 按 `ws://`/`wss://` 决定明文/TLS，Host 与 SNI 仍取自 URL |
| VNC | 注入隧道流 | RFB 握手照常 |
| RDP | 本地一次性桥接 | IronRDP 内部自行建连，无法注入流；本机开桥把字节经代理转发到真实目标 |

### RDP 的限制

IronRDP 的连接目标同时用于 TCP 连接、TLS SNI 与 CredSSP 的 SPN。经代理时目标被改成本机桥地址 `127.0.0.1`，因此：

- 项目默认接受自签 / 主机名不匹配证书，TLS 层不受影响；
- **NLA / CredSSP 场景的 SPN 校验可能失败**（目标名变成 127.0.0.1）；连未启用 NLA 的 xrdp（走纯 TLS 档）通常正常；
- 桥只服务一条连接，**经代理的 RDP 不支持自动重连**。

如需经代理连启用了 NLA 的 Windows RDP，建议改用支持代理的专用 RDP 客户端，或在网络层做端口转发。

## DNS 解析

代理模式下目标地址以**域名**形式交给代理（SOCKS5 用 ATYP=3、HTTP CONNECT 写入请求行），由代理端解析。因此即使本机 DNS 解析不出目标、代理能解析也能连上。

## 与端口转发 / 跳板机的组合

- **出站代理 + 端口转发**：`-L` / `-R` / `-D` 建立在已经连好的 SSH 会话之上，会话本身若经代理，转发自然跟着走。
- **出站代理 + 跳板机**：只有第一跳（连最外层跳板机）经代理；后续跳在 SSH 通道内用 `direct-tcpip`，不重复走代理。

## 验证

`proxy::dial()` 有单元测试覆盖两种握手与错误路径，另有两项需外部服务的真实端到端测试
（标 `#[ignore]`，与串口真实测试同范式）。用《用 Docker 部署全协议测试环境》里的
`proxy_server.py` 起一个真实 SOCKS5 / HTTP CONNECT 代理后即可运行：

```bash
python docker/protocol-lab/proxy_server.py   # 11080=SOCKS5, 11081=HTTP CONNECT, 账号 ruuser/rupass

RUTERM_TEST_SOCKS5=127.0.0.1:11080 cargo test --bin ruterm real_socks5 -- --ignored
RUTERM_TEST_HTTP_PROXY=127.0.0.1:11081 cargo test --bin ruterm real_http -- --ignored
```

两项通过即证明与真实代理服务端的握手、认证、隧道转发正常；脚本把隧道接到协议实验室的
TCP echo（9000），故也验证了字节经代理往返无误。详见 `docs/docker-protocol-lab.md` 第 4.8 节。
