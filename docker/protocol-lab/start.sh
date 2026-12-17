#!/bin/bash
# RuTerm 协议测试容器入口：所有服务跑在同一个容器里，便于一键复现。
set -e

# SSH：容器里没有 systemd，/run/sshd 需要手工建。
mkdir -p /run/sshd
echo 'ubuntu:lab123456' | chpasswd
/usr/sbin/sshd

# VNC：Xvfb 起一个空桌面，openbox + xterm 让它有可见内容。
Xvfb :1 -screen 0 1024x768x24 -nolisten tcp &
sleep 1
DISPLAY=:1 openbox &
DISPLAY=:1 xterm -geometry 80x24+0+0 &
DISPLAY=:1 x11vnc -display :1 -forever -shared -nopw \
    -listen 0.0.0.0 -rfbport 5901 &

# Python 服务：裸 TCP 回显(9000)、原始 WS 回显(9001)、GoTTY webtty(7682)。
python3 /opt/ruterm-lab/lab_server.py &

# 真实 ttyd（apt 安装，走 tty 子协议 + /ws 路径）。
# -W 必须加：ttyd 默认 readonly，输入帧会被丢弃，终端无法交互。
ttyd -W -i 0.0.0.0 -p 7681 bash -i &

# 串口桥：TCP 9002 <-> 容器内伪终端，宿主机可用虚拟串口对桥到 COM 口。
socat TCP-LISTEN:9002,reuseaddr,fork PTY,raw,echo=1 &

wait
