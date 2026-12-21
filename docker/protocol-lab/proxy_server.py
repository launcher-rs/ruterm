#!/usr/bin/env python3
"""极简 SOCKS5 + HTTP CONNECT 正向代理，仅用于协议实验，不依赖第三方库。

- SOCKS5：监听 11080，要求 RFC1929 用户名/密码认证（ruuser / rupass）。
- HTTP CONNECT：监听 11081，要求 Basic 认证（ruuser / rupass）。
- 两者都把隧道接到请求的 host:port（实验里即宿主机映射的 127.0.0.1:9000 TCP echo）。

用途：验证 ruterm 出站代理 `proxy::dial()` 与真实代理服务端的互操作性。
"""

import base64
import socket
import struct
import threading

USER = b"ruuser"
PASS = b"rupass"


def recv_exact(conn: socket.socket, n: int):
    buf = b""
    while len(buf) < n:
        chunk = conn.recv(n - len(buf))
        if not chunk:
            return None
        buf += chunk
    return buf


def relay(a: socket.socket, b: socket.socket) -> None:
    try:
        while True:
            data = a.recv(4096)
            if not data:
                break
            b.sendall(data)
    except OSError:
        pass
    finally:
        try:
            b.shutdown(socket.SHUT_WR)
        except OSError:
            pass


def bridge(conn: socket.socket, upstream: socket.socket) -> None:
    t1 = threading.Thread(target=relay, args=(conn, upstream), daemon=True)
    t2 = threading.Thread(target=relay, args=(upstream, conn), daemon=True)
    t1.start()
    t2.start()
    t1.join()
    t2.join()


def handle_socks5(conn: socket.socket) -> None:
    try:
        greeting = recv_exact(conn, 2)
        if not greeting or greeting[0] != 0x05:
            return
        methods = recv_exact(conn, greeting[1]) or b""
        if 0x02 in methods:
            conn.sendall(b"\x05\x02")
            auth = recv_exact(conn, 2)
            if not auth or auth[0] != 0x01:
                return
            user = recv_exact(conn, auth[1]) or b""
            plen = recv_exact(conn, 1)
            if not plen:
                return
            password = recv_exact(conn, plen[0]) or b""
            if user != USER or password != PASS:
                conn.sendall(b"\x01\x01")
                return
            conn.sendall(b"\x01\x00")
        elif 0x00 in methods:
            conn.sendall(b"\x05\x00")
        else:
            conn.sendall(b"\x05\xff")
            return

        head = recv_exact(conn, 4)
        if not head or head[0] != 0x05 or head[1] != 0x01:
            return
        atyp = head[3]
        if atyp == 0x01:
            addr = recv_exact(conn, 4)
            host = socket.inet_ntoa(addr)
        elif atyp == 0x03:
            length = recv_exact(conn, 1)
            if not length:
                return
            host = (recv_exact(conn, length[0]) or b"").decode()
        elif atyp == 0x04:
            addr = recv_exact(conn, 16)
            host = socket.inet_ntop(socket.AF_INET6, addr)
        else:
            return
        port_bytes = recv_exact(conn, 2)
        if not port_bytes:
            return
        port = struct.unpack("!H", port_bytes)[0]

        upstream = socket.create_connection((host, port), timeout=5)
        conn.sendall(
            b"\x05\x00\x00\x01" + socket.inet_aton("0.0.0.0") + struct.pack("!H", 0)
        )
        bridge(conn, upstream)
    except OSError:
        pass
    finally:
        conn.close()


def handle_http(conn: socket.socket) -> None:
    try:
        header = b""
        while b"\r\n\r\n" not in header and len(header) < 64 * 1024:
            chunk = conn.recv(1)
            if not chunk:
                return
            header += chunk
        line = header.split(b"\r\n")[0].decode(errors="replace")
        parts = line.split()
        if len(parts) < 3 or parts[0] != "CONNECT":
            conn.sendall(b"HTTP/1.1 400 Bad Request\r\n\r\n")
            return

        authorized = False
        for row in header.split(b"\r\n"):
            if row.lower().startswith(b"proxy-authorization: basic "):
                token = row.split(b" ", 2)[2].strip().decode(errors="replace")
                try:
                    authorized = base64.b64decode(token) == USER + b":" + PASS
                except Exception:
                    authorized = False
        if not authorized:
            conn.sendall(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
            return

        authority = parts[1]
        host, _, port = authority.rpartition(":")
        upstream = socket.create_connection((host, int(port)), timeout=5)
        conn.sendall(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        bridge(conn, upstream)
    except OSError:
        pass
    finally:
        conn.close()


def serve(port: int, handler) -> None:
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", port))
    listener.listen()
    print(f"proxy on {port}", flush=True)
    while True:
        conn, _ = listener.accept()
        threading.Thread(target=handler, args=(conn,), daemon=True).start()


if __name__ == "__main__":
    threading.Thread(target=serve, args=(11080, handle_socks5), daemon=True).start()
    serve(11081, handle_http)
