#!/usr/bin/env python3
"""按 RuTerm 的线上帧格式自检 Docker 协议实验室的所有服务端。

用法：python verify.py [127.0.0.1]
只依赖标准库；输出每项 PASS / FAIL，退出码非 0 表示有服务没起来或帧协议不匹配。
"""

import base64
import hashlib
import os
import socket
import struct
import sys

HOST = sys.argv[1] if len(sys.argv) > 1 else "127.0.0.1"
GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
results = []


def recv_exact(conn: socket.socket, size: int) -> bytes:
    buf = b""
    while len(buf) < size:
        chunk = conn.recv(size - len(buf))
        if not chunk:
            raise EOFError("连接已关闭")
        buf += chunk
    return buf


def read_frame(conn: socket.socket):
    first, second = recv_exact(conn, 2)
    opcode = first & 0x0F
    masked = bool(second & 0x80)
    length = second & 0x7F
    if length == 126:
        length = struct.unpack("!H", recv_exact(conn, 2))[0]
    elif length == 127:
        length = struct.unpack("!Q", recv_exact(conn, 8))[0]
    mask = recv_exact(conn, 4) if masked else None
    payload = recv_exact(conn, length)
    if mask:
        payload = bytes(byte ^ mask[i % 4] for i, byte in enumerate(payload))
    return bool(first & 0x80), opcode, payload


def check(name: str, fn) -> None:
    try:
        detail = fn()
        results.append((name, True, detail or ""))
        print(f"PASS {name}: {detail or ''}")
    except Exception as error:  # 单个服务失败不影响其余项
        results.append((name, False, str(error)))
        print(f"FAIL {name}: {error}")


def tcp(port: int) -> socket.socket:
    sock = socket.create_connection((HOST, port), timeout=5)
    sock.settimeout(5)
    return sock


def ws_handshake(port: int, path: str, protocols=None):
    sock = tcp(port)
    key = base64.b64encode(os.urandom(16)).decode("ascii")
    request = [
        f"GET {path} HTTP/1.1",
        f"Host: {HOST}:{port}",
        "Upgrade: websocket",
        "Connection: Upgrade",
        f"Sec-WebSocket-Key: {key}",
        "Sec-WebSocket-Version: 13",
    ]
    if protocols:
        request.append(f"Sec-WebSocket-Protocol: {protocols}")
    sock.sendall(("\r\n".join(request) + "\r\n\r\n").encode("ascii"))
    data = b""
    while b"\r\n\r\n" not in data:
        chunk = sock.recv(4096)
        if not chunk:
            raise RuntimeError("握手无响应")
        data += chunk
    head, _, rest = data.partition(b"\r\n\r\n")
    lines = head.decode("latin1").split("\r\n")
    if not lines[0].startswith("HTTP/1.1 101"):
        raise RuntimeError(f"握手失败：{lines[0]}")
    expect = base64.b64encode(
        hashlib.sha1((key + GUID).encode("ascii")).digest()
    ).decode("ascii")
    selected = ""
    for line in lines[1:]:
        name, sep, value = line.partition(":")
        if name.strip().lower() == "sec-websocket-accept" and value.strip() != expect:
            raise RuntimeError("Accept 校验失败")
        if name.strip().lower() == "sec-websocket-protocol":
            selected = value.strip()
    return sock, selected, rest


def ws_send(sock: socket.socket, opcode: int, payload: bytes) -> None:
    mask = os.urandom(4)
    length = len(payload)
    head = bytes([0x80 | opcode])
    if length < 126:
        head += bytes([0x80 | length])
    elif length < 65536:
        head += bytes([0x80 | 126]) + struct.pack("!H", length)
    else:
        head += bytes([0x80 | 127]) + struct.pack("!Q", length)
    masked = bytes(byte ^ mask[i % 4] for i, byte in enumerate(payload))
    sock.sendall(head + mask + masked)


def read_payload(sock: socket.socket, *, binary_only=False) -> bytes:
    for _ in range(32):
        _, opcode, payload = read_frame(sock)
        if opcode == 8:
            raise RuntimeError("服务端关闭了连接")
        if opcode == 9:
            continue
        if binary_only and opcode != 2:
            continue
        return payload
    raise RuntimeError("没有收到数据帧")


def test_tcp():
    sock = tcp(9000)
    sock.sendall(b"ping-tcp")
    got = recv_exact(sock, len(b"ping-tcp"))
    sock.close()
    assert got == b"ping-tcp", got
    return got.decode()


def test_raw_ws():
    # 模拟 RuTerm Auto：先请求 tty, webtty，服务端不回选 -> 改发无子协议握手。
    sock, selected, _ = ws_handshake(9001, "/", "tty, webtty")
    if selected:
        raise RuntimeError(f"原始 WS 不应回选子协议：{selected}")
    sock.close()
    sock, _, _ = ws_handshake(9001, "/")
    ws_send(sock, 2, b"ping-ws")
    got = read_payload(sock, binary_only=True)
    sock.close()
    assert got == b"ping-ws", got
    return "Auto 回落 + 二进制回显"


def test_ttyd():
    sock, selected, _ = ws_handshake(7681, "/ws", "tty")
    assert selected == "tty", f"ttyd 应回选 tty：{selected}"
    ws_send(sock, 1, b'{"AuthToken":"","columns":80,"rows":24}')
    ws_send(sock, 2, b"0echo TTydOK\r")
    for _ in range(32):
        payload = read_payload(sock, binary_only=True)
        if payload.startswith(b"0") and b"TTydOK" in payload:
            sock.close()
            return "初始化 JSON + '0' 输入帧 + '0' 输出帧"
    raise RuntimeError("没有收到带 TTydOK 的 '0' 输出帧")


def test_gotty():
    sock, selected, _ = ws_handshake(7682, "/", "webtty")
    assert selected == "webtty", f"GoTTY 应回选 webtty：{selected}"
    ws_send(sock, 2, b'3{"Columns":80,"Rows":24}')
    ws_send(sock, 2, b"1echo GottyOK\r")
    for _ in range(32):
        payload = read_payload(sock, binary_only=True)
        if payload.startswith(b"1"):
            data = base64.b64decode(payload[1:])
            if b"GottyOK" in data:
                sock.close()
                return "'3' 尺寸帧 + '1' 输入帧 + '1'+base64 输出帧"
    raise RuntimeError("没有收到带 GottyOK 的 base64 输出帧")


def test_vnc():
    sock = tcp(5901)
    banner = recv_exact(sock, 12)
    sock.close()
    assert banner.startswith(b"RFB "), banner
    return banner.decode().strip()


def test_ssh():
    sock = tcp(2222)
    banner = b""
    while not banner.endswith(b"\n"):
        banner += sock.recv(1)
    sock.close()
    assert banner.startswith(b"SSH-2.0-"), banner
    return banner.decode().strip()


def test_serial_bridge():
    sock = tcp(9002)
    sock.sendall(b"ping-serial")
    got = recv_exact(sock, len(b"ping-serial"))
    sock.close()
    assert got == b"ping-serial", got
    return got.decode()


if __name__ == "__main__":
    check("裸 TCP (9000)", test_tcp)
    check("原始 WS (9001)", test_raw_ws)
    check("ttyd (7681)", test_ttyd)
    check("GoTTY (7682)", test_gotty)
    check("VNC (5901)", test_vnc)
    check("SSH (2222)", test_ssh)
    check("串口桥 (9002)", test_serial_bridge)
    failed = [name for name, ok, _ in results if not ok]
    print(f"\n{len(results) - len(failed)}/{len(results)} 项通过")
    sys.exit(1 if failed else 0)
