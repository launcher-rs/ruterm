# 串口 / 裸 TCP / WebSocket 手测指南

> issue #3 三种新协议（Serial / TCP / WS）的测试方法。tcp / ws 的字节泵已有
> 真实回显服务的集成测试（`protocols::tcp` / `protocols::ws`，CI 覆盖建连、
> 上行、断开、服务端关闭、超时五条路径），本文侧重**手动场景**：GUI 接线、
> 真实服务对接与串口硬件。命令默认 Windows（开发机环境），Linux 同理。

## 一、裸 TCP（最简单）

**本地回显服务**（Python，无依赖）：

```python
# echo_tcp.py —— 收到什么回什么
import socket, threading
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", 9000)); s.listen()
print("TCP echo on 127.0.0.1:9000")
while True:
    c, _ = s.accept()
    def handle(c):
        try:
            while data := c.recv(4096): c.sendall(data)
        finally: c.close()
    threading.Thread(target=handle, args=(c,), daemon=True).start()
```

新建主机：协议选 **TCP**，地址 `127.0.0.1`，端口 `9000` → 连接 → 敲字应当原样回显。

**真实世界目标**：本机 HTTP 服务（`python -m http.server 8080`）上手打
`GET / HTTP/1.0` 看原始响应。

已知特性：裸 TCP 是字节级直通，**回车只发 `\r`**（没有 PTY 行编辑层帮忙转
`\n`），只认 `\n` 的行式服务可能不响应，属正常现象，不是 bug。

## 二、WebSocket

**方案 A：websocat**（单二进制，`cargo install websocat` 或 GitHub 下 release）：

```
websocat -s 9001
```

新建主机：协议 **WS**，`127.0.0.1:9001`，路径留空 → 连接 → 敲字回显。

**方案 B：ttyd**（真实场景 —— Web 终端网关）：

```
ttyd -p 7681 cmd
```

RuTerm 连 `127.0.0.1:7681`（路径留空 = `/`）。网页打开 `http://127.0.0.1:7681`
对比，两边应是同一个 shell 的两份视图。

**wss / TLS 链路**：连公共回显 `wss://ws.postman-echo.com/raw`
（主机 `ws.postman-echo.com`、端口 `443`、路径 `/raw`、勾「加密传输」），
敲字会被原样回推，验证 native-tls（Windows 上是 schannel）这条路。

## 三、串口

**无硬件 → 回环测试**（最经典）：USB-TTL 适配器（CH340 / CP2102）把 **TX 与 RX
短接**（DB9 则短接 2-3 脚），插入后设备管理器看实际端口号，新建 Serial 主机填
`COM3`（按实际）→ 敲什么回什么。

顺手验证参数链路：

- 改波特率 / 数据位 / 校验位 → 回显乱码或消失（收发参数不匹配）
- 改回 115200 8-N-1 → 恢复
- 说明五项参数确实传到了驱动层，而不是只存在表单里

**有硬件**：

- 交换机 / 路由器 Console 线（115200 8-N-1）、树莓派 GPIO 串口（115200）——
  连上应见登录提示符
- Arduino / ESP32：连接时 **DTR 拉高会复位板子**，这是预期行为（PuTTY /
  MobaXterm 同款）

**无硬件且不想动真口**：com0com 装虚拟串口对，一端 RuTerm、另一端 PuTTY，
互打字验证（驱动无 WHQL 签名，需允许安装或开测试签名）。

**常见现象**：波特率不匹配 = 乱码而非无输出；端口被别的程序占用 = 打开时报
错（显示在断开横幅里，可「复制错误」看原因链）。

## 四、三协议通用的 GUI 检查单

1. **表单**：切协议时分段高亮、端口默认值联动（TCP 不预填、串口隐藏端口行
   换成五参数区、WS 出现路径 + TLS 开关）
2. **列表**：副标题前缀（`TCP · host:port` / `WS · …` / `Serial · COM3`）与
   行图标
3. **会话**：状态栏「已连接 …」+ 协议名占住认证栏位置（SSH 在这一栏显示认证
   方式）
4. **断线**：杀掉服务端 → 断开横幅出现 → **回车重连** → 自动重连退避生效
5. **持久化**：改过串口波特率 / WS 路径后重启应用，参数还在（加密库
   `settings.host_extras` 键；降级模式在 sessions.json 的主机记录里）
6. **主机编辑**：串口主机改协议成 SSH，保存后再改回来，参数不残留

## 五、会话日志验证（顺带覆盖三协议）

设置 → 会话 → 勾「会话日志」→ 用上述三种协议各连一轮 → 点「打开日志文件夹」：

- 每个会话一个文件（`<UTC 时间戳>-<协议>-<地址>.log`），重连另起新文件
- 文件内容与终端输出一致（含连接横幅与远端回显）
- 自己输入的命令**不应**出现在日志里，除非远端回显了它（这正是「只记下行」
  的预期行为）
