#!/usr/bin/env python3
"""RuTerm 协议实验室：裸 TCP 回显、原始 WebSocket 回显、GoTTY(webtty) 兼容服务。

只用 Python 标准库，避免额外 pip 依赖；协议细节与 RuTerm 的 src/protocols/{tcp,ws}.rs 对齐：
- 原始 WS：Binary/Text 帧原样回写，Ping 自动 Pong，不回选任何子协议；
- GoTTY：握手回选 webtty，客户端输入 '1' 前缀、尺寸 '3' 前缀 JSON，
  服务端输出 '1' + base64(字节)。
"""

import base64
import fcntl
import hashlib
import json
import os
import pty
import socket
import struct
import termios
import threading

WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


def recv_exact(conn: socket.socket, size: int) -> bytes:
    buf = b""
    while len(buf) < size:
        chunk = conn.recv(size - len(buf))
        if not chunk:
            raise EOFError("连接已关闭")
        buf += chunk
    return buf


def send_frame(conn: socket.socket, opcode: int, payload: bytes) -> None:
    """服务端帧不加掩码（RFC 6455 要求客户端帧才掩码）。"""
    length = len(payload)
    head = bytes([0x80 | opcode])
    if length < 126:
        head += bytes([length])
    elif length < 65536:
        head += bytes([126]) + struct.pack("!H", length)
    else:
        head += bytes([127]) + struct.pack("!Q", length)
    conn.sendall(head + payload)


def read_frame(conn: socket.socket):
    first, second = recv_exact(conn, 2)
    fin = bool(first & 0x80)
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
    return fin, opcode, payload


def websocket_handshake(conn: socket.socket, subprotocol=None):
    """返回服务端实际回选的子协议（没回选则 None）。"""
    data = b""
    while b"\r\n\r\n" not in data:
        chunk = conn.recv(4096)
        if not chunk:
            return None
        data += chunk
        if len(data) > 65536:
            return None
    head = data.split(b"\r\n\r\n", 1)[0].decode("latin1")
    key, offered = "", []
    for line in head.split("\r\n")[1:]:
        name, sep, value = line.partition(":")
        if not sep:
            continue
        name = name.strip().lower()
        if name == "sec-websocket-key":
            key = value.strip()
        elif name == "sec-websocket-protocol":
            offered = [part.strip() for part in value.split(",")]
    if not key:
        return None
    accept = base64.b64encode(
        hashlib.sha1((key + WS_GUID).encode("ascii")).digest()
    ).decode("ascii")
    lines = [
        "HTTP/1.1 101 Switching Protocols",
        "Upgrade: websocket",
        "Connection: Upgrade",
        f"Sec-WebSocket-Accept: {accept}",
    ]
    selected = subprotocol if subprotocol and subprotocol in offered else None
    if selected:
        lines.append(f"Sec-WebSocket-Protocol: {selected}")
    conn.sendall(("\r\n".join(lines) + "\r\n\r\n").encode("ascii"))
    return selected


def spawn_shell():
    pid, master = pty.fork()
    if pid == 0:
        os.execvp("bash", ["bash", "-i"])
    return pid, master


def set_winsize(fd: int, cols: int, rows: int) -> None:
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))


def handle_raw_ws(conn: socket.socket) -> None:
    websocket_handshake(conn)  # 故意不回选子协议：验证 RuTerm 的 Auto -> Raw 回落
    while True:
        _, opcode, payload = read_frame(conn)
        if opcode == 8:
            send_frame(conn, 8, b"")
            return
        if opcode == 9:
            send_frame(conn, 10, payload)
            continue
        if opcode in (1, 2):
            send_frame(conn, opcode, payload)


def handle_gotty(conn: socket.socket) -> None:
    selected = websocket_handshake(conn, "webtty")
    if selected != "webtty":
        return
    pid, master = spawn_shell()
    set_winsize(master, 80, 24)
    alive = True

    def pump_output():
        try:
            while alive:
                data = os.read(master, 4096)
                if not data:
                    break
                send_frame(conn, 2, b"1" + base64.b64encode(data))
        except (OSError, EOFError):
            pass

    threading.Thread(target=pump_output, daemon=True).start()
    try:
        send_frame(conn, 2, b"1" + base64.b64encode(b"GoTTY lab ready\r\n"))
        while True:
            _, opcode, payload = read_frame(conn)
            if opcode == 8:
                return
            if opcode == 9:
                send_frame(conn, 10, payload)
                continue
            if opcode != 2 or not payload:
                continue
            tag, body = payload[:1], payload[1:]
            if tag == b"1":  # 输入
                os.write(master, body)
            elif tag == b"3":  # 尺寸
                try:
                    size = json.loads(body)
                    set_winsize(
                        master, int(size.get("Columns", 80)), int(size.get("Rows", 24))
                    )
                except (ValueError, TypeError):
                    pass
    except (OSError, EOFError):
        pass
    finally:
        alive = False
        for close in (lambda: os.close(master), lambda: os.kill(pid, 9), conn.close):
            try:
                close()
            except OSError:
                pass


def serve_tcp(port: int) -> None:
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("0.0.0.0", port))
    listener.listen()
    print(f"tcp echo on {port}", flush=True)
    while True:
        conn, _ = listener.accept()
        threading.Thread(target=echo_tcp, args=(conn,), daemon=True).start()


def echo_tcp(conn: socket.socket) -> None:
    try:
        while True:
            data = conn.recv(4096)
            if not data:
                return
            conn.sendall(data)
    except OSError:
        pass
    finally:
        conn.close()


def serve_ws(port: int, handler) -> None:
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("0.0.0.0", port))
    listener.listen()
    print(f"ws service on {port}", flush=True)
    while True:
        conn, _ = listener.accept()
        threading.Thread(target=handler, args=(conn,), daemon=True).start()


if __name__ == "__main__":
    for port, handler in (
        (9000, echo_tcp),
        (9001, handle_raw_ws),
        (7682, handle_gotty),
    ):
        target = serve_tcp if port == 9000 else serve_ws
        threading.Thread(
            target=target,
            args=(port, handler) if target is serve_ws else (port,),
            daemon=True,
        ).start()
    threading.Event().wait()
