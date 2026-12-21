//! WebSocket 会话：把终端字节跑在 ws://（或 wss://）帧里（issue #3）。
//!
//! 同一套 WebSocket 能到达三类最常见的"浏览器才能开终端"远端：
//! - **原始字节（Raw）**：websockify / 自建 WS 终端后端，帧内容原样进出；
//! - **ttyd**：握手子协议 `tty`，首条消息是初始化 JSON（`AuthToken` / `columns` /
//!   `rows`），之后客户端输入帧以 `0` 开头、窗口尺寸帧以 `1` 开头 JSON，
//!   服务端输出帧以 `0` 开头（其余首字节为标题 / 偏好设置，忽略）；
//! - **GoTTY（webtty）**：握手子协议 `webtty`，客户端输入帧 `1` 前缀、尺寸帧
//!   `3` 前缀 JSON（`Columns` / `Rows`），服务端输出帧 `1` 前缀且载荷为 base64。
//!
//! `WsMode::Auto` 在握手时同时请求 `tty, webtty`，按服务端回选的子协议进入对应
//! 模式；服务端不返回子协议（RFC 6455 允许客户端据此断开）时自动改发不带子协议
//! 的握手，按原始字节继续，兼容普通 WS 服务。
//!
//! 网络 IO 全在 rgpui 的 tokio 运行时上异步进行，UI 线程零阻塞；
//! 下行字节灌入 [`LoggingFeed`]（可带会话日志），会话结束由 `end_session` 收尾，与 Telnet 一致。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt as _, StreamExt as _};
use rgpui::AppContext;
use rgpui_term::PtyBoundMessage;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::error::{Error as WsError, ProtocolError, SubProtocolError};
use tokio_tungstenite::tungstenite::handshake::client::Response;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::sessions::WsMode;

/// WebSocket 会话句柄；生命周期契约与 Telnet 完全一致。
pub type WsSession = crate::protocols::SessionHandle;

type WsStream = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;
type WsSink = SplitSink<WsStream, Message>;

/// 握手完成后实际采用的帧协议（`Auto` 解析后的结果）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gateway {
    Raw,
    Ttyd,
    Gotty,
}

impl Gateway {
    fn from_mode(mode: WsMode) -> Self {
        match mode {
            WsMode::Ttyd => Gateway::Ttyd,
            WsMode::Gotty => Gateway::Gotty,
            WsMode::Raw | WsMode::Auto => Gateway::Raw,
        }
    }
}

/// 在 rgpui 的 tokio 运行时上启动 WebSocket 会话。
///
/// `url` 已按 [`WsParams::effective_path`](crate::sessions::WsParams::effective_path)
/// 拼好；`fallback` 只给 `Auto` 且路径留空时用（先试 `/ws`，被 HTTP 拒绝再试 `/`）。
/// `mode` 决定握手子协议与帧编解码；`Auto` 以服务端回选的子协议为准。
/// `log` 是会话日志（None = 设置里未开启，`feed` 纯转发）。
#[allow(clippy::too_many_arguments)]
pub fn start<C: AppContext>(
    url: String,
    mode: WsMode,
    fallback: Option<String>,
    proxy: Option<crate::sessions::ProxyConfig>,
    handles: rgpui_term::ExternalHandles,
    connect_timeout: Duration,
    log: Option<crate::session::SessionLog>,
    cx: &C,
) -> WsSession {
    let rgpui_term::ExternalHandles { feed, rx } = handles;
    let feed = crate::session::session_log::LoggingFeed::new(feed, log);
    let (ui_tx, ui_rx) = mpsc::unbounded_channel::<PtyBoundMessage>();
    let (ready_tx, ready_rx) = oneshot::channel();
    let (disconnect_tx, disconnect_rx) = oneshot::channel();
    let started = Arc::new(AtomicBool::new(false));

    // 上行泵：把终端的阻塞通道接到 tokio 通道；send 非阻塞，泵线程只阻塞在 recv。
    std::thread::Builder::new()
        .name("ruterm-ws-uplink".to_string())
        .spawn(move || {
            while let Some(message) = rx.recv() {
                if ui_tx.send(message).is_err() {
                    break;
                }
            }
        })
        .expect("无法启动 ruterm WebSocket 上行泵线程");

    feed.feed(format!("\r\n[ruterm] 正在连接 WebSocket {url}…\r\n").into_bytes());

    let closing_feed = feed.clone();
    let started_flag = started.clone();
    let join = rgpui::tokio::Tokio::spawn_result(cx, async move {
        let result = run(
            url,
            fallback,
            mode,
            proxy,
            feed,
            ui_rx,
            started_flag,
            connect_timeout,
            disconnect_rx,
            ready_tx,
        )
        .await;
        if let Err(error) = &result {
            closing_feed.feed(
                format!(
                    "\r\n[ruterm] WebSocket 会话结束: {}\r\n",
                    crate::session::error_summary(error)
                )
                .into_bytes(),
            );
        }
        closing_feed.end_session();
        result
    });
    WsSession {
        join,
        started,
        ready: ready_rx,
        disconnect: disconnect_tx,
    }
}

/// 拼接 ws:// / wss:// URL；路径不带前导斜杠时补上，空路径按 `/`。
/// `pub(crate)`：建连层（connect.rs）要用同一个 URL 更新状态栏与重连快照。
pub(crate) fn build_url(host: &str, port: u16, path: &str, tls: bool) -> String {
    let path = path.trim();
    let path = if path.is_empty() {
        "/".to_string()
    } else if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    format!("{}://{host}:{port}{path}", if tls { "wss" } else { "ws" })
}

/// 建连（含自动子协议 / 空路径回退）→ 初始化 → 双向搬运 → 断线。
#[allow(clippy::too_many_arguments)]
async fn run(
    url: String,
    fallback: Option<String>,
    mode: WsMode,
    proxy: Option<crate::sessions::ProxyConfig>,
    feed: crate::session::session_log::LoggingFeed,
    mut up_rx: mpsc::UnboundedReceiver<PtyBoundMessage>,
    started: Arc<AtomicBool>,
    connect_timeout: Duration,
    mut disconnect: oneshot::Receiver<()>,
    ready: oneshot::Sender<()>,
) -> Result<()> {
    let (stream, gateway) = tokio::time::timeout(
        connect_timeout,
        connect_with_fallback(
            &url,
            fallback.as_deref(),
            mode,
            proxy.as_ref(),
            connect_timeout,
        ),
    )
    .await
    .map_err(|_| anyhow::anyhow!("连接超时（{} 秒）", connect_timeout.as_secs()))??;

    let (mut sink, mut stream) = stream.split();

    // 连接建立前终端可能已经推送过初始尺寸 / 早期输入：先捞出来，
    // 初始化帧里带上真实行列数，早期输入排在初始化之后发送。
    let mut cols: u16 = 80;
    let mut rows: u16 = 24;
    let mut pending_inputs: Vec<Vec<u8>> = Vec::new();
    while let Ok(message) = up_rx.try_recv() {
        match message {
            PtyBoundMessage::Input(bytes) if !bytes.is_empty() => pending_inputs.push(bytes),
            PtyBoundMessage::Resize(size) => {
                cols = size.num_cols.max(1);
                rows = size.num_lines.max(1);
            }
            _ => {}
        }
    }
    send_initial(&mut sink, gateway, cols, rows)
        .await
        .context("发送会话初始化消息失败")?;
    for bytes in &pending_inputs {
        send_input(&mut sink, gateway, bytes).await?;
    }

    started.store(true, Ordering::SeqCst);
    feed.feed(format!("\r\n[ruterm] 已连接 WebSocket {url}\r\n").into_bytes());
    let _ = ready.send(());

    loop {
        tokio::select! {
            _ = &mut disconnect => {
                feed.feed(format!("\r\n[ruterm] 已主动断开 WebSocket {url}\r\n").into_bytes());
                break;
            }
            message = up_rx.recv() => {
                let Some(message) = message else { break };
                match message {
                    PtyBoundMessage::Input(bytes) => {
                        if bytes.is_empty() {
                            continue;
                        }
                        send_input(&mut sink, gateway, &bytes).await?;
                    }
                    PtyBoundMessage::Resize(size) => {
                        let next_cols = size.num_cols.max(1);
                        let next_rows = size.num_lines.max(1);
                        if (next_cols, next_rows) != (cols, rows) {
                            cols = next_cols;
                            rows = next_rows;
                            send_resize(&mut sink, gateway, cols, rows).await?;
                        }
                    }
                }
            }
            frame = stream.next() => {
                let Some(frame) = frame else {
                    feed.feed(format!("\r\n[ruterm] WebSocket {url} 已关闭连接\r\n").into_bytes());
                    break;
                };
                let payload: Vec<u8> = match frame.context("读取失败")? {
                    Message::Binary(data) => data.to_vec(),
                    Message::Text(text) => text.as_str().as_bytes().to_vec(),
                    // 服务端探活：原样回 pong，否则网关按空闲超时踢人。
                    Message::Ping(payload) => {
                        sink.send(Message::Pong(payload))
                            .await
                            .context("心跳应答失败")?;
                        continue;
                    }
                    Message::Close(_) => {
                        feed.feed(format!("\r\n[ruterm] WebSocket {url} 已请求关闭\r\n").into_bytes());
                        break;
                    }
                    _ => continue,
                };
                if let Some(bytes) = decode_downlink(gateway, &payload) {
                    feed.feed(bytes);
                }
            }
        }
    }
    let _ = sink.close().await;
    Ok(())
}

/// 建连；`Auto` 在路径留空时先试 `/ws`，被 HTTP 拒绝（通常是 404）再回退 `/`。
async fn connect_with_fallback(
    url: &str,
    fallback: Option<&str>,
    mode: WsMode,
    proxy: Option<&crate::sessions::ProxyConfig>,
    connect_timeout: Duration,
) -> Result<(WsStream, Gateway)> {
    match open_socket(url, mode, proxy, connect_timeout).await {
        Ok(pair) => Ok(pair),
        Err(WsError::Http(_)) => {
            if let Some(fallback) = fallback {
                open_socket(fallback, mode, proxy, connect_timeout)
                    .await
                    .map_err(|error| {
                        anyhow::anyhow!("无法连接 {url}（已回退 {fallback}）：{error}")
                    })
            } else {
                Err(anyhow::anyhow!("无法连接 {url}：HTTP 握手被拒绝"))
            }
        }
        Err(error) => Err(anyhow::anyhow!("无法连接 {url}：{error}")),
    }
}

/// 按模式发起 WebSocket 握手并解析最终网关类型。
async fn open_socket(
    url: &str,
    mode: WsMode,
    proxy: Option<&crate::sessions::ProxyConfig>,
    connect_timeout: Duration,
) -> std::result::Result<(WsStream, Gateway), WsError> {
    if mode == WsMode::Auto {
        match connect_request(url, mode.subprotocol(), proxy, connect_timeout).await {
            Ok((stream, response)) => {
                let selected = response
                    .headers()
                    .get("sec-websocket-protocol")
                    .and_then(|value| value.to_str().ok())
                    .map(str::trim);
                let gateway = match selected {
                    Some("tty") => Gateway::Ttyd,
                    Some("webtty") => Gateway::Gotty,
                    _ => Gateway::Raw,
                };
                return Ok((stream, gateway));
            }
            // 服务端 101 升级成功但没回选任何子协议：按 RFC 6455 客户端必须失败，
            // 这里改发不带子协议的握手，按原始字节继续。
            Err(WsError::Protocol(ProtocolError::SecWebSocketSubProtocolError(
                SubProtocolError::NoSubProtocol,
            ))) => {
                let (stream, _) = connect_request(url, None, proxy, connect_timeout).await?;
                return Ok((stream, Gateway::Raw));
            }
            Err(error) => return Err(error),
        }
    }
    let (stream, _) = connect_request(url, mode.subprotocol(), proxy, connect_timeout).await?;
    Ok((stream, Gateway::from_mode(mode)))
}

/// 发起一次握手；`protocol` 给出时附加 `Sec-WebSocket-Protocol`。
///
/// 经代理时先用 [`crate::protocols::proxy::dial`] 建到目标的隧道流，再在它上面
/// 做 WS 握手：`client_async_tls` 会按 URL scheme 决定明文 / TLS（wss 走 native-tls），
/// HTTP Host 与 TLS SNI 仍取自 URL，因此代理只见目标地址、不改握手语义。
async fn connect_request(
    url: &str,
    protocol: Option<&'static str>,
    proxy: Option<&crate::sessions::ProxyConfig>,
    connect_timeout: Duration,
) -> std::result::Result<(WsStream, Response), WsError> {
    let mut request = url.into_client_request()?;
    if let Some(protocol) = protocol {
        request
            .headers_mut()
            .insert("sec-websocket-protocol", HeaderValue::from_static(protocol));
    }

    if proxy.is_none() {
        // 直连沿用 tungstenite 自带建连（含 DNS / TLS 的默认行为），零行为变化。
        return tokio_tungstenite::connect_async(request).await;
    }

    // 经代理：从 URL 取权威 host 与端口交给 dial（不要用 URI 的 host header 覆盖）。
    let uri = request.uri().clone();
    let host = uri.host().unwrap_or("").to_string();
    let port = uri
        .port_u16()
        .unwrap_or(if uri.scheme_str() == Some("wss") {
            443
        } else {
            80
        });
    let stream = crate::protocols::proxy::dial(&host, port, proxy, connect_timeout)
        .await
        .map_err(|error| WsError::Io(std::io::Error::other(format!("{error:#}"))))?;
    tokio_tungstenite::client_async_tls(request, stream).await
}

/// 连接后立即发送的初始化帧：
/// - ttyd：首条文本 JSON（`AuthToken` / `columns` / `rows`）；
/// - GoTTY：先发一条尺寸帧，服务端据此初始化 PTY 行列数；
/// - 原始字节：无初始化帧。
async fn send_initial(sink: &mut WsSink, gateway: Gateway, cols: u16, rows: u16) -> Result<()> {
    match gateway {
        Gateway::Raw => {}
        Gateway::Ttyd => {
            let json = format!("{{\"AuthToken\":\"\",\"columns\":{cols},\"rows\":{rows}}}");
            sink.send(Message::Text(json.into()))
                .await
                .context("发送 ttyd 初始化消息失败")?;
        }
        Gateway::Gotty => {
            send_resize(sink, gateway, cols, rows).await?;
        }
    }
    Ok(())
}

/// 上行按键编码：Raw 原样；ttyd 前置 `0`；GoTTY 前置 `1`。
async fn send_input(sink: &mut WsSink, gateway: Gateway, bytes: &[u8]) -> Result<()> {
    let frame: Vec<u8> = match gateway {
        Gateway::Raw => bytes.to_vec(),
        Gateway::Ttyd => prefix_frame(b'0', bytes),
        Gateway::Gotty => prefix_frame(b'1', bytes),
    };
    sink.send(Message::Binary(frame.into()))
        .await
        .context("上行写入失败")
}

/// 窗口尺寸编码：Raw 忽略；ttyd 前置 `1` + 小写 JSON；GoTTY 前置 `3` + 大写 JSON。
async fn send_resize(sink: &mut WsSink, gateway: Gateway, cols: u16, rows: u16) -> Result<()> {
    let Some(frame) = encode_resize(gateway, cols, rows) else {
        return Ok(());
    };
    sink.send(Message::Binary(frame.into()))
        .await
        .context("发送窗口尺寸失败")
}

fn encode_resize(gateway: Gateway, cols: u16, rows: u16) -> Option<Vec<u8>> {
    match gateway {
        Gateway::Raw => None,
        Gateway::Ttyd => Some(prefix_frame(
            b'1',
            format!("{{\"columns\":{cols},\"rows\":{rows}}}").as_bytes(),
        )),
        Gateway::Gotty => Some(prefix_frame(
            b'3',
            format!("{{\"Columns\":{cols},\"Rows\":{rows}}}").as_bytes(),
        )),
    }
}

fn prefix_frame(prefix: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 1);
    frame.push(prefix);
    frame.extend_from_slice(payload);
    frame
}

/// 下行帧解码：返回应灌入终端的字节；`None` 表示控制帧（标题 / 偏好 / 心跳等）。
fn decode_downlink(gateway: Gateway, payload: &[u8]) -> Option<Vec<u8>> {
    match gateway {
        Gateway::Raw => Some(payload.to_vec()),
        Gateway::Ttyd => match payload.split_first() {
            Some((&b'0', rest)) => Some(rest.to_vec()),
            _ => None,
        },
        Gateway::Gotty => match payload.split_first() {
            Some((&b'1', rest)) => BASE64.decode(rest).ok(),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::Duration;

    /// 与 tcp 测试同形的句柄包装：真实 FeedHandle + 日志 + 测试用上行通道。
    fn handles(
        log: Option<crate::session::SessionLog>,
    ) -> (
        crate::session::session_log::LoggingFeed,
        mpsc::UnboundedSender<PtyBoundMessage>,
        mpsc::UnboundedReceiver<PtyBoundMessage>,
    ) {
        let mut builder = rgpui_term::TerminalBuilder::new_external(None).expect("外联后端");
        let rgpui_term::ExternalHandles { feed, .. } =
            builder.take_external_handles().expect("外联句柄");
        let (up_tx, up_rx) = mpsc::unbounded_channel();
        (
            crate::session::session_log::LoggingFeed::new(feed, log),
            up_tx,
            up_rx,
        )
    }

    /// 起一个回显 WebSocket 服务：Binary / Text 帧原样回写，收帧上报。
    /// 循环接新连接——Auto 模式对不支持子协议的服务会先握手失败再重连一次。
    async fn echo_server() -> (u16, mpsc::UnboundedReceiver<Vec<u8>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (got_tx, got_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = listener.accept().await else {
                    break;
                };
                let got_tx = got_tx.clone();
                tokio::spawn(async move {
                    let Ok(mut ws) = tokio_tungstenite::accept_async(sock).await else {
                        return;
                    };
                    while let Some(frame) = ws.next().await {
                        match frame.expect("WS 读取") {
                            Message::Binary(data) => {
                                if got_tx.send(data.to_vec()).is_err() {
                                    break;
                                }
                                if ws.send(Message::Binary(data)).await.is_err() {
                                    break;
                                }
                            }
                            Message::Text(text) => {
                                if ws.send(Message::Text(text)).await.is_err() {
                                    break;
                                }
                            }
                            Message::Ping(payload) => {
                                let _ = ws.send(Message::Pong(payload)).await;
                            }
                            Message::Close(_) => break,
                            _ => {}
                        }
                    }
                });
            }
        });
        (port, got_rx)
    }

    #[tokio::test]
    async fn run_roundtrips_binary_frames_against_a_real_ws_server() {
        let (port, mut got_rx) = echo_server().await;
        let (feed, up_tx, up_rx) = handles(None);
        let started = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = oneshot::channel();
        let (disconnect_tx, disconnect_rx) = oneshot::channel();

        let task = tokio::spawn(run(
            format!("ws://127.0.0.1:{port}/echo"),
            None,
            WsMode::Raw,
            None,
            feed,
            up_rx,
            started.clone(),
            Duration::from_secs(5),
            disconnect_rx,
            ready_tx,
        ));

        tokio::time::timeout(Duration::from_secs(5), ready_rx)
            .await
            .expect("ready 超时")
            .expect("ready 关闭");
        assert!(started.load(Ordering::SeqCst));

        // 上行按键 → Binary 帧，服务器必须原样收到。
        up_tx.send(PtyBoundMessage::Input(b"hi".to_vec())).unwrap();
        let received = tokio::time::timeout(Duration::from_secs(5), got_rx.recv())
            .await
            .expect("等服务器收帧超时")
            .expect("服务器通道关闭");
        assert_eq!(received, b"hi");

        disconnect_tx.send(()).unwrap();
        let result = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("run 未在断开后退出")
            .expect("join 失败");
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn auto_mode_falls_back_to_raw_when_server_selects_no_subprotocol() {
        let (port, mut got_rx) = echo_server().await;
        let (feed, up_tx, up_rx) = handles(None);
        let started = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = oneshot::channel();
        let (disconnect_tx, disconnect_rx) = oneshot::channel();

        let task = tokio::spawn(run(
            format!("ws://127.0.0.1:{port}/ws"),
            None,
            WsMode::Auto,
            None,
            feed,
            up_rx,
            started.clone(),
            Duration::from_secs(5),
            disconnect_rx,
            ready_tx,
        ));
        tokio::time::timeout(Duration::from_secs(5), ready_rx)
            .await
            .expect("ready 超时")
            .expect("ready 关闭");
        up_tx.send(PtyBoundMessage::Input(b"raw".to_vec())).unwrap();
        let received = tokio::time::timeout(Duration::from_secs(5), got_rx.recv())
            .await
            .expect("等服务器收帧超时")
            .expect("服务器通道关闭");
        assert_eq!(received, b"raw", "Auto 回落原始字节后帧内容应原样到达");
        disconnect_tx.send(()).unwrap();
        let result = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("run 未退出")
            .expect("join 失败");
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn auto_mode_speaks_ttyd_when_server_selects_tty_subprotocol() {
        use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (frames_tx, mut frames_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_hdr_async(
                sock,
                |request: &Request, mut response: Response| {
                    let offered = request
                        .headers()
                        .get("sec-websocket-protocol")
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or_default();
                    assert!(offered.contains("tty"), "应请求 tty 子协议：{offered}");
                    response
                        .headers_mut()
                        .insert("sec-websocket-protocol", HeaderValue::from_static("tty"));
                    Ok(response)
                },
            )
            .await
            .unwrap();
            while let Some(frame) = ws.next().await {
                match frame.unwrap() {
                    Message::Text(text) => {
                        let _ = frames_tx.send(text.as_bytes().to_vec());
                    }
                    Message::Binary(data) => {
                        let _ = frames_tx.send(data.to_vec());
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        });

        let (feed, up_tx, up_rx) = handles(None);
        let started = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = oneshot::channel();
        let (disconnect_tx, disconnect_rx) = oneshot::channel();
        let task = tokio::spawn(run(
            format!("ws://127.0.0.1:{port}/ws"),
            None,
            WsMode::Auto,
            None,
            feed,
            up_rx,
            started,
            Duration::from_secs(5),
            disconnect_rx,
            ready_tx,
        ));
        tokio::time::timeout(Duration::from_secs(5), ready_rx)
            .await
            .expect("ready 超时")
            .expect("ready 关闭");

        // 第一条：ttyd 初始化 JSON，默认尺寸 80x24，带 AuthToken。
        let init = tokio::time::timeout(Duration::from_secs(5), frames_rx.recv())
            .await
            .expect("等初始化帧超时")
            .expect("帧通道关闭");
        let init: serde_json::Value = serde_json::from_slice(&init).expect("初始化帧应是 JSON");
        assert_eq!(init["columns"], 80);
        assert_eq!(init["rows"], 24);
        assert_eq!(init["AuthToken"], "");

        // 输入：'0' 前缀 + 原始按键。
        up_tx
            .send(PtyBoundMessage::Input(b"ls\r".to_vec()))
            .unwrap();
        let input = tokio::time::timeout(Duration::from_secs(5), frames_rx.recv())
            .await
            .expect("等输入帧超时")
            .expect("帧通道关闭");
        assert_eq!(input, b"0ls\r");

        disconnect_tx.send(()).unwrap();
        let result = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("run 未退出")
            .expect("join 失败");
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn run_fails_fast_on_a_dead_url() {
        // 端口无人监听：建连报错、started 不置位。
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let (feed, _up_tx, up_rx) = handles(None);
        let started = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = oneshot::channel();
        let (disconnect_tx, disconnect_rx) = oneshot::channel();

        let result = tokio::time::timeout(
            Duration::from_secs(5),
            run(
                format!("ws://127.0.0.1:{port}/echo"),
                None,
                WsMode::Raw,
                None,
                feed,
                up_rx,
                started.clone(),
                Duration::from_millis(300),
                disconnect_rx,
                ready_tx,
            ),
        )
        .await
        .expect("失败路径本身卡住");
        assert!(result.is_err(), "无人监听应报错");
        assert!(!started.load(Ordering::SeqCst));
        drop(disconnect_tx);
        drop(ready_rx);
    }

    #[test]
    fn url_defaults_path_to_slash() {
        assert_eq!(build_url("h", 80, "", false), "ws://h:80/");
        assert_eq!(build_url("h", 443, "", true), "wss://h:443/");
    }

    #[test]
    fn url_prefixes_leading_slash() {
        assert_eq!(build_url("h", 7681, "ws", false), "ws://h:7681/ws");
        assert_eq!(build_url("h", 7681, "/ws", false), "ws://h:7681/ws");
        assert_eq!(build_url("h", 7681, " /ws ", false), "ws://h:7681/ws");
    }

    #[test]
    fn resize_and_input_frames_match_gateway_wire_format() {
        assert_eq!(
            encode_resize(Gateway::Ttyd, 120, 40).unwrap(),
            b"1{\"columns\":120,\"rows\":40}"
        );
        assert_eq!(
            encode_resize(Gateway::Gotty, 120, 40).unwrap(),
            b"3{\"Columns\":120,\"Rows\":40}"
        );
        assert!(encode_resize(Gateway::Raw, 120, 40).is_none());
        assert_eq!(prefix_frame(b'0', b"abc"), b"0abc");
        assert_eq!(prefix_frame(b'1', b"abc"), b"1abc");
    }

    #[test]
    fn downlink_frames_are_decoded_per_gateway() {
        assert_eq!(decode_downlink(Gateway::Raw, b"\x00\x01"), Some(vec![0, 1]));
        // ttyd：'0' 开头是输出；标题帧（'1'）与偏好帧（'2'）丢弃。
        assert_eq!(
            decode_downlink(Gateway::Ttyd, b"0hello"),
            Some(b"hello".to_vec())
        );
        assert_eq!(decode_downlink(Gateway::Ttyd, b"1title"), None);
        assert_eq!(decode_downlink(Gateway::Ttyd, b"2{}"), None);
        // GoTTY：'1' 开头是 base64 输出；Pong（'2'）与标题（'3'）丢弃。
        assert_eq!(
            decode_downlink(Gateway::Gotty, b"1aGVsbG8="),
            Some(b"hello".to_vec())
        );
        assert_eq!(decode_downlink(Gateway::Gotty, b"2"), None);
        assert_eq!(decode_downlink(Gateway::Gotty, b"3title"), None);
    }
}
