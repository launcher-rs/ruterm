FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive
# 国内网络常需代理；在 build 时通过 --build-arg 传入，容器运行时不依赖它。
ARG http_proxy
ARG https_proxy

RUN apt-get update -qq && apt-get install -y --no-install-recommends \
      python3 ttyd xvfb x11vnc openbox xterm socat openssh-server \
    && rm -rf /var/lib/apt/lists/*

COPY lab_server.py start.sh /opt/ruterm-lab/
RUN chmod +x /opt/ruterm-lab/start.sh /opt/ruterm-lab/lab_server.py

EXPOSE 22 5901 7681 7682 9000 9001 9002
CMD ["/opt/ruterm-lab/start.sh"]
