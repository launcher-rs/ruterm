//! 出站正向代理：让 RuTerm 自己的 TCP 连接先经 SOCKS5 / HTTP CONNECT 代理再到目标，
//! 解决「目标主机只有经代理才能到达」的场景（与 -D 动态转发的方向相反）。
//!
//! 核心是 [`dial`]：返回一个**已经连到目标主机**的 `tokio::net::TcpStream`。
//! 隧道握手（SOCKS5 CONNECT / HTTP CONNECT）在本地完成，之后这条流对上层协议栈
//! 就是一条普通的 TCP 连接——SSH / Telnet / TCP / VNC / WS 拿到它后照常握手即可，
//! 无需感知代理存在。这也是本模块不侵入各协议字节逻辑的关键。
//!
//! 支持 SOCKS5 无认证与用户名 / 密码认证（RFC 1928 + RFC 1929）、HTTP CONNECT
//! Basic 认证。DNS 解析交给代理端（CONNECT 请求携带域名而非本地解析后的 IP），
//! 这样即使本机 DNS 解析不出目标、代理能解析也能连上。

use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::sessions::{NetworkPrefs, ProxyChoice, ProxyConfig, ProxyKind};

/// 解析一台主机最终使用的代理：主机选择 > 默认代理 > 直连。
///
/// - `ProxyChoice::Direct`：这台主机强制直连，忽略默认代理。
/// - `ProxyChoice::Profile(id)`：使用代理管理器里对应档案（无需检查默认开关）。
/// - `ProxyChoice::Custom(cfg)`：旧版内联配置（兼容旧数据）。
/// - `ProxyChoice::Inherit`：跟随默认代理。
///
/// 宽松版：档案缺失 / 参数无效时返回 `None`（退化为直连）。
///
/// 仅供单测断言旧行为；连接路径一律用 [`resolve_checked`]，
/// 避免配置损坏时悄无声息地裸连目标。
#[cfg(test)]
pub fn resolve(choice: Option<&ProxyChoice>, global: &NetworkPrefs) -> Option<ProxyConfig> {
    resolve_checked(choice, global).ok().flatten()
}

/// 严格版解析：代理选择指向缺失 / 不完整的配置时返回错误，绝不静默降级为直连。
pub fn resolve_checked(
    choice: Option<&ProxyChoice>,
    global: &NetworkPrefs,
) -> Result<Option<ProxyConfig>> {
    match choice {
        Some(ProxyChoice::Direct) => Ok(None),
        Some(ProxyChoice::Profile(id)) => {
            let Some(profile) = global.profile(*id) else {
                bail!("所选代理档案已不存在，请到「设置 → 网络」重新选择");
            };
            if !profile.is_valid() {
                bail!(
                    "代理「{}」配置不完整（缺少主机或端口），请到设置中修正",
                    profile.display_name()
                );
            }
            Ok(Some(profile.config()))
        }
        Some(ProxyChoice::Custom(cfg)) => {
            if !cfg.is_valid() {
                bail!(
                    "主机自定义代理「{}」配置不完整（缺少主机或端口）",
                    cfg.addr()
                );
            }
            Ok(Some(cfg.clone()))
        }
        Some(ProxyChoice::Inherit) | None => match global.default_proxy {
            None => Ok(None),
            Some(id) => {
                let Some(profile) = global.profile(id) else {
                    bail!("默认代理（id={id}）已不存在，请到「设置 → 网络」重新选择默认代理");
                };
                if !profile.is_valid() {
                    bail!(
                        "默认代理「{}」配置不完整（缺少主机或端口），请到设置中修正",
                        profile.display_name()
                    );
                }
                Ok(Some(profile.config()))
            }
        },
    }
}

/// 经代理连到目标 `host:port`，返回可直接交给协议栈的 TCP 流。
///
/// `proxy` 为 `None` 时退化为普通 `TcpStream::connect`（直连）。
/// `timeout` 覆盖「连代理服务器 + 隧道握手」整个过程。
pub async fn dial(
    host: &str,
    port: u16,
    proxy: Option<&ProxyConfig>,
    timeout: Duration,
) -> Result<TcpStream> {
    let Some(proxy) = proxy else {
        return tokio::time::timeout(timeout, TcpStream::connect((host, port)))
            .await
            .context("直连超时")?
            .with_context(|| format!("无法连接到 {host}:{port}"));
    };

    if !proxy.is_valid() {
        bail!("代理地址不完整：{}", proxy.addr());
    }

    tokio::time::timeout(timeout, dial_inner(host, port, proxy))
        .await
        .with_context(|| format!("经代理 {} 连接 {host}:{port} 超时", proxy.addr()))?
}

async fn dial_inner(host: &str, port: u16, proxy: &ProxyConfig) -> Result<TcpStream> {
    let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
        .await
        .with_context(|| format!("无法连接代理服务器 {}", proxy.addr()))?;
    let _ = stream.set_nodelay(true);

    match proxy.kind {
        ProxyKind::Socks5 => socks5_connect(&mut stream, host, port, proxy).await?,
        ProxyKind::Http => http_connect(&mut stream, host, port, proxy).await?,
    }
    Ok(stream)
}

/// SOCKS5 CONNECT（RFC 1928）：问候 →（可选认证）→ CONNECT → 读应答。
async fn socks5_connect(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    proxy: &ProxyConfig,
) -> Result<()> {
    let use_auth = !proxy.username.is_empty();
    // 问候：版本 5，方法数，方法列表。带账号密码时同时提供 0x02，否则只提供 0x00。
    let greeting: Vec<u8> = if use_auth {
        vec![0x05, 0x02, 0x00, 0x02]
    } else {
        vec![0x05, 0x01, 0x00]
    };
    stream
        .write_all(&greeting)
        .await
        .context("发送 SOCKS5 问候失败")?;

    let method = read_exact(stream, 2, "SOCKS5 方法协商应答").await?;
    if method[0] != 0x05 {
        bail!("代理返回的不是 SOCKS5 协议（版本 {}）", method[0]);
    }
    match method[1] {
        0x00 => {}
        0x02 if use_auth => {
            // RFC 1929：子协商版本 1，用户名 / 密码各带 1 字节长度前缀。
            let user = proxy.username.as_bytes();
            let pass = proxy.password.as_bytes();
            if user.len() > 255 || pass.len() > 255 {
                bail!("SOCKS5 代理用户名 / 密码过长（上限 255 字节）");
            }
            let mut auth = Vec::with_capacity(2 + user.len() + 1 + pass.len());
            auth.push(0x01);
            auth.push(user.len() as u8);
            auth.extend_from_slice(user);
            auth.push(pass.len() as u8);
            auth.extend_from_slice(pass);
            stream
                .write_all(&auth)
                .await
                .context("发送 SOCKS5 认证失败")?;
            let reply = read_exact(stream, 2, "SOCKS5 认证应答").await?;
            if reply[0] != 0x01 || reply[1] != 0x00 {
                bail!("SOCKS5 代理认证失败（用户名或密码错误）");
            }
        }
        0xFF => bail!("SOCKS5 代理没有可接受的认证方法"),
        other => bail!("SOCKS5 代理选择了不支持的认证方法 0x{other:02x}"),
    }

    // CONNECT 请求：优先把域名交给代理解析（ATYP=3），解析不出才不回退——
    // 走代理的意义正是让代理侧决定可达性。
    let mut request = Vec::new();
    request.extend_from_slice(&[0x05, 0x01, 0x00]);
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        match ip {
            std::net::IpAddr::V4(v4) => {
                request.push(0x01);
                request.extend_from_slice(&v4.octets());
            }
            std::net::IpAddr::V6(v6) => {
                request.push(0x04);
                request.extend_from_slice(&v6.octets());
            }
        }
    } else {
        let name = host.as_bytes();
        if name.len() > 255 {
            bail!("目标域名过长，SOCKS5 无法承载（上限 255 字节）");
        }
        request.push(0x03);
        request.push(name.len() as u8);
        request.extend_from_slice(name);
    }
    request.extend_from_slice(&port.to_be_bytes());
    stream
        .write_all(&request)
        .await
        .context("发送 SOCKS5 CONNECT 失败")?;

    // 应答前 4 字节：VER / REP / RSV / ATYP。
    let head = read_exact(stream, 4, "SOCKS5 CONNECT 应答").await?;
    if head[0] != 0x05 {
        bail!("SOCKS5 CONNECT 应答版本错误（{}）", head[0]);
    }
    if head[1] != 0x00 {
        let reason = match head[1] {
            0x01 => "一般失败",
            0x02 => "规则禁止",
            0x03 => "网络不可达",
            0x04 => "主机不可达",
            0x05 => "连接被拒绝",
            0x06 => "TTL 超时",
            0x07 => "命令不支持",
            0x08 => "地址类型不支持",
            _ => "未知错误",
        };
        bail!(
            "SOCKS5 代理连接 {host}:{port} 失败：{reason}（0x{:02x}）",
            head[1]
        );
    }
    // 吃掉 BND.ADDR + BND.PORT（长度依 ATYP），these bytes are not needed.
    let addr_len = match head[3] {
        0x01 => 4,
        0x04 => 16,
        0x03 => read_exact(stream, 1, "SOCKS5 BND.ADDR 长度").await?[0] as usize,
        other => bail!("SOCKS5 应答的地址类型不支持（0x{other:02x}）"),
    };
    read_exact(stream, addr_len + 2, "SOCKS5 BND.ADDR").await?;
    Ok(())
}

/// HTTP CONNECT 隧道：发 `CONNECT host:port`，读到头部结束并检查状态码。
async fn http_connect(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    proxy: &ProxyConfig,
) -> Result<()> {
    // 域名直接写进请求行，由代理解析。
    let authority = format!("{host}:{port}");
    let mut request = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Connection: Keep-Alive\r\n"
    );
    if !proxy.username.is_empty() {
        let token = base64_encode(format!("{}:{}", proxy.username, proxy.password).as_bytes());
        request.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .context("发送 HTTP CONNECT 失败")?;

    // 逐字节读到 \r\n\r\n（响应头可能很长，但隧道建立前的头不会无限大）。
    let mut header = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    loop {
        let n = stream
            .read(&mut byte)
            .await
            .context("读取 HTTP CONNECT 应答失败")?;
        if n == 0 {
            bail!("代理在 HTTP CONNECT 应答前关闭了连接");
        }
        header.push(byte[0]);
        if header.len() >= 4 && &header[header.len() - 4..] == b"\r\n\r\n" {
            break;
        }
        if header.len() > 64 * 1024 {
            bail!("HTTP CONNECT 应答头过大（超过 64 KiB）");
        }
    }
    let header = String::from_utf8_lossy(&header);
    let status_line = header.lines().next().unwrap_or("");
    // 期望 `HTTP/1.1 200 ...`，兼容 1.0。
    let code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|part| part.parse::<u16>().ok())
        .unwrap_or(0);
    if code != 200 {
        let reason = if code == 407 {
            "代理认证失败（407）".to_string()
        } else if (400..600).contains(&code) {
            format!("代理返回 HTTP {code}")
        } else {
            format!("代理应答异常：{}", status_line.trim())
        };
        bail!("HTTP CONNECT 建立隧道失败：{reason}");
    }
    Ok(())
}

/// 读满 n 字节，EOF 提前出现时给出明确错误。
async fn read_exact(stream: &mut TcpStream, n: usize, what: &str) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    stream
        .read_exact(&mut buf)
        .await
        .with_context(|| format!("读取{what}失败（连接被提前关闭）"))?;
    Ok(buf)
}

/// 极简 base64 编码（仅用于 Proxy-Authorization: Basic，避免引入额外依赖）。
fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{ProxyConfig, ProxyProfile};

    fn cfg(kind: ProxyKind, host: &str, port: u16) -> ProxyConfig {
        ProxyConfig {
            kind,
            host: host.to_string(),
            port,
            username: String::new(),
            password: String::new(),
        }
    }

    #[test]
    fn base64_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"user:pass"), "dXNlcjpwYXNz");
    }

    fn prefs_with(default: Option<ProxyProfile>, others: Vec<ProxyProfile>) -> NetworkPrefs {
        let mut proxies = others;
        if let Some(profile) = default.clone() {
            proxies.push(profile);
        }
        NetworkPrefs::new(default.map(|profile| profile.id), proxies)
    }

    fn profile(id: i64, kind: ProxyKind, host: &str, port: u16) -> ProxyProfile {
        ProxyProfile::from_config(id, format!("p{id}"), &cfg(kind, host, port))
    }

    #[test]
    fn resolve_honors_direct_profile_inherit() {
        let global = prefs_with(
            Some(profile(1, ProxyKind::Socks5, "global.example", 1080)),
            vec![profile(2, ProxyKind::Http, "other.example", 8080)],
        );
        assert!(resolve(Some(&ProxyChoice::Direct), &global).is_none());

        assert_eq!(
            resolve(Some(&ProxyChoice::Profile(2)), &global)
                .unwrap()
                .addr(),
            "other.example:8080"
        );
        let custom = ProxyChoice::Custom(cfg(ProxyKind::Http, "custom.example", 8080));
        assert_eq!(
            resolve(Some(&custom), &global).unwrap().addr(),
            "custom.example:8080"
        );

        assert_eq!(
            resolve(Some(&ProxyChoice::Inherit), &global)
                .unwrap()
                .addr(),
            "global.example:1080"
        );
        assert_eq!(
            resolve(None, &global).unwrap().addr(),
            "global.example:1080"
        );

        let disabled = prefs_with(
            None,
            vec![profile(2, ProxyKind::Http, "other.example", 8080)],
        );
        assert!(resolve(None, &disabled).is_none());
        // 主机指定档案不受默认代理开关影响。
        assert!(resolve(Some(&ProxyChoice::Profile(2)), &disabled).is_some());
    }

    #[test]
    fn resolve_rejects_invalid_proxy() {
        let global = prefs_with(
            Some(profile(1, ProxyKind::Socks5, "", 0)),
            vec![profile(2, ProxyKind::Http, "ok.example", 0)],
        );
        assert!(resolve(None, &global).is_none());
        assert!(resolve(Some(&ProxyChoice::Profile(2)), &global).is_none());
        let custom = ProxyChoice::Custom(cfg(ProxyKind::Http, "ok.example", 0));
        assert!(resolve(Some(&custom), &global).is_none());
    }

    #[test]
    fn resolve_checked_reports_broken_config_instead_of_direct() {
        let global = prefs_with(
            Some(profile(1, ProxyKind::Socks5, "global.example", 1080)),
            vec![profile(2, ProxyKind::Http, "other.example", 8080)],
        );
        // 正常路径没有错误。
        assert!(
            resolve_checked(Some(&ProxyChoice::Direct), &global)
                .unwrap()
                .is_none()
        );
        assert!(
            resolve_checked(Some(&ProxyChoice::Profile(2)), &global)
                .unwrap()
                .is_some()
        );
        assert!(resolve_checked(None, &global).unwrap().is_some());
        // 指向不存在的档案：报错，不能静默直连。
        let err = resolve_checked(Some(&ProxyChoice::Profile(99)), &global).unwrap_err();
        assert!(format!("{err:#}").contains("已不存在"), "{err:#}");
        // 档案参数不完整：报错并点名档案。
        let broken = prefs_with(
            Some(profile(1, ProxyKind::Socks5, "", 0)),
            vec![profile(2, ProxyKind::Http, "ok.example", 0)],
        );
        let err = resolve_checked(Some(&ProxyChoice::Profile(2)), &broken).unwrap_err();
        assert!(format!("{err:#}").contains("配置不完整"), "{err:#}");
        let err = resolve_checked(None, &broken).unwrap_err();
        assert!(format!("{err:#}").contains("默认代理"), "{err:#}");
        // 没有默认代理是明确的直连，不是错误。
        assert!(
            resolve_checked(None, &NetworkPrefs::default())
                .unwrap()
                .is_none()
        );
        // 默认代理 id 悬空也要报错。
        let dangling = NetworkPrefs::new(Some(7), Vec::new());
        let err = resolve_checked(None, &dangling).unwrap_err();
        assert!(format!("{err:#}").contains("已不存在"), "{err:#}");
    }

    #[test]
    fn network_json_never_contains_proxy_password() {
        let mut prefs = prefs_with(
            Some(profile(1, ProxyKind::Socks5, "global.example", 1080)),
            vec![profile(2, ProxyKind::Http, "other.example", 8080)],
        );
        prefs
            .proxies
            .iter_mut()
            .find(|p| p.id == 1)
            .unwrap()
            .password = "top-secret".into();
        let json = prefs.to_json();
        assert!(
            !json.contains("top-secret"),
            "落盘 JSON 不应含明文密码：{json}"
        );
        // 密码单独保存，加载后能完整回填到内存。
        let secrets = prefs.password_map();
        assert_eq!(secrets.get(&1).map(String::as_str), Some("top-secret"));
        assert!(!secrets.contains_key(&2), "空密码不进密文表");
        let mut restored = NetworkPrefs::from_json(&json);
        assert!(restored.proxies.iter().all(|p| p.password.is_empty()));
        restored.apply_passwords(&secrets);
        assert_eq!(restored, prefs);
    }

    #[test]
    fn apply_passwords_keeps_legacy_plaintext_when_sealed_table_missing() {
        // 旧库 settings.network 里带明文密码，但 proxy_secrets  decrypt 失败/尚未建表：
        // 不能把内存里的密码抹掉，否则自动迁移会把用户密码静默丢掉。
        let legacy = r#"{"enabled":true,"proxy":{"kind":"http","host":"px.example","port":8080,"username":"u","password":"legacy-pw"}}"#;
        let mut prefs = NetworkPrefs::from_json(legacy);
        assert_eq!(
            prefs.password_map().get(&1).map(String::as_str),
            Some("legacy-pw")
        );
        prefs.apply_passwords(&std::collections::BTreeMap::new());
        assert_eq!(
            prefs.password_map().get(&1).map(String::as_str),
            Some("legacy-pw")
        );
        // 一旦密文表有对应档案，则以密文表为准（例如用户改过密码）。
        prefs.apply_passwords(&std::collections::BTreeMap::from([(
            1,
            "new-pw".to_string(),
        )]));
        assert_eq!(
            prefs.password_map().get(&1).map(String::as_str),
            Some("new-pw")
        );
    }

    #[test]
    fn legacy_network_prefs_migrates_to_profile() {
        let legacy = r#"{"enabled":true,"proxy":{"kind":"http","host":"legacy.example","port":3128,"username":"u","password":"p"}}"#;
        let prefs = NetworkPrefs::from_json(legacy);
        assert_eq!(prefs.proxies.len(), 1);
        assert_eq!(prefs.proxies[0].id, 1);
        assert_eq!(prefs.default_proxy, Some(1));
        // 迁移出的档案名不写死界面语言：留空后显示为地址。
        assert_eq!(prefs.proxies[0].display_name(), "legacy.example:3128");
        assert_eq!(resolve(None, &prefs).unwrap().addr(), "legacy.example:3128");
        // 重新序列化后不再写出旧字段，且旧版明文密码被剥离（改走加密密文表）。
        let json = prefs.to_json();
        assert!(!json.contains("\"enabled\""));
        assert!(!json.contains("\"proxy\""));
        assert!(
            !json.contains("\"p\""),
            "落盘 JSON 不应保留旧版明文密码：{json}"
        );
        let mut roundtrip = NetworkPrefs::from_json(&json);
        roundtrip.apply_passwords(&prefs.password_map());
        assert_eq!(roundtrip, prefs);

        let off = NetworkPrefs::from_json(
            r#"{"enabled":false,"proxy":{"kind":"socks5","host":"kept.example","port":1080}}"#,
        );
        assert_eq!(off.proxies.len(), 1);
        assert_eq!(off.default_proxy, None);
        assert!(resolve(None, &off).is_none());
    }

    #[tokio::test]
    async fn socks5_no_auth_handshake() {
        // 假代理：读问候 → 回 0x05 0x00 → 读 CONNECT 请求 → 回成功应答 → 回显交换。
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 16];
            let n = socket.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], &[0x05, 0x01, 0x00]);
            socket.write_all(&[0x05, 0x00]).await.unwrap();
            // CONNECT 请求：VER CMD RSV ATYP + len + "example.com" + port。
            let mut head = [0u8; 4];
            socket.read_exact(&mut head).await.unwrap();
            assert_eq!(head, [0x05, 0x01, 0x00, 0x03]);
            let len = socket.read_u8().await.unwrap() as usize;
            let mut name = vec![0u8; len];
            socket.read_exact(&mut name).await.unwrap();
            assert_eq!(name, b"example.com");
            let port = socket.read_u16().await.unwrap();
            assert_eq!(port, 4444);
            // 成功应答：VER REP RSV ATYP(IPv4) + 4 字节地址 + 2 字节端口。
            socket
                .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0x11, 0x70])
                .await
                .unwrap();
            // 隧道建立后回显一字节，验证 dial 返回的流可用。
            socket.write_all(&[0xAB]).await.unwrap();
        });

        let mut stream = dial(
            "example.com",
            4444,
            Some(&cfg(ProxyKind::Socks5, &addr.ip().to_string(), addr.port())),
            Duration::from_secs(3),
        )
        .await
        .unwrap();
        let mut echo = [0u8; 1];
        stream.read_exact(&mut echo).await.unwrap();
        assert_eq!(echo[0], 0xAB);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn socks5_user_pass_handshake() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 16];
            let n = socket.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], &[0x05, 0x02, 0x00, 0x02]);
            socket.write_all(&[0x05, 0x02]).await.unwrap();
            // RFC1929 子协商：VER ULEN UNAME PLEN PASSWD。
            let ver = socket.read_u8().await.unwrap();
            assert_eq!(ver, 0x01);
            let ulen = socket.read_u8().await.unwrap() as usize;
            let mut user = vec![0u8; ulen];
            socket.read_exact(&mut user).await.unwrap();
            assert_eq!(user, b"alice");
            let plen = socket.read_u8().await.unwrap() as usize;
            let mut pass = vec![0u8; plen];
            socket.read_exact(&mut pass).await.unwrap();
            assert_eq!(pass, b"s3cret");
            socket.write_all(&[0x01, 0x00]).await.unwrap();
            // CONNECT 阶段。
            let mut head = [0u8; 4];
            socket.read_exact(&mut head).await.unwrap();
            assert_eq!(head[3], 0x01); // IPv4
            let mut ip = [0u8; 4];
            socket.read_exact(&mut ip).await.unwrap();
            assert_eq!(ip, [10, 0, 0, 1]);
            assert_eq!(socket.read_u16().await.unwrap(), 22);
            socket
                .write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .await
                .unwrap();
        });

        let mut proxy = cfg(ProxyKind::Socks5, &addr.ip().to_string(), addr.port());
        proxy.username = "alice".into();
        proxy.password = "s3cret".into();
        dial("10.0.0.1", 22, Some(&proxy), Duration::from_secs(3))
            .await
            .unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn http_connect_with_basic_auth() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            // 读到 \r\n\r\n。
            let mut header = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                socket.read_exact(&mut byte).await.unwrap();
                header.push(byte[0]);
                if header.len() >= 4 && &header[header.len() - 4..] == b"\r\n\r\n" {
                    break;
                }
            }
            let text = String::from_utf8(header).unwrap();
            assert!(text.starts_with("CONNECT example.com:443 HTTP/1.1\r\n"));
            assert!(text.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
            socket
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
        });

        let mut proxy = cfg(ProxyKind::Http, &addr.ip().to_string(), addr.port());
        proxy.username = "user".into();
        proxy.password = "pass".into();
        dial("example.com", 443, Some(&proxy), Duration::from_secs(3))
            .await
            .unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn http_connect_rejects_407() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut header = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                socket.read_exact(&mut byte).await.unwrap();
                header.push(byte[0]);
                if header.len() >= 4 && &header[header.len() - 4..] == b"\r\n\r\n" {
                    break;
                }
            }
            socket
                .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                .await
                .unwrap();
        });
        let proxy = cfg(ProxyKind::Http, &addr.ip().to_string(), addr.port());
        let err = dial("example.com", 80, Some(&proxy), Duration::from_secs(3))
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("407"), "错误应含 407：{err:#}");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn socks5_reports_auth_failure() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 16];
            let n = socket.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], &[0x05, 0x02, 0x00, 0x02]);
            socket.write_all(&[0x05, 0x02]).await.unwrap();
            // 吞掉认证包（VER ULEN UNAME PLEN PASSWD）。
            let mut rest = [0u8; 16];
            let n = socket.read(&mut rest).await.unwrap();
            assert!(n >= 2);
            socket.write_all(&[0x01, 0x01]).await.unwrap(); // 认证失败
        });
        let mut proxy = cfg(ProxyKind::Socks5, &addr.ip().to_string(), addr.port());
        proxy.username = "bad".into();
        proxy.password = "bad".into();
        let err = dial("example.com", 80, Some(&proxy), Duration::from_secs(3))
            .await
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("认证失败"),
            "错误应提示认证失败：{err:#}"
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn socks5_end_to_end_echo_roundtrip() {
        // 真 echo 服务 + 假 SOCKS5 代理（把 CONNECT 的流接到 echo）→ dial 出的流双向往返。
        let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_addr = echo.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = echo.accept().await.unwrap();
            let mut buf = [0u8; 64];
            let n = socket.read(&mut buf).await.unwrap();
            socket.write_all(&buf[..n]).await.unwrap();
        });

        let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let target_port = echo_addr.port();
        tokio::spawn(async move {
            let (mut client, _) = proxy_listener.accept().await.unwrap();
            // 握手：问候 → 无认证 → CONNECT(IPv4) → 成功应答。
            let mut buf = [0u8; 16];
            let n = client.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], &[0x05, 0x01, 0x00]);
            client.write_all(&[0x05, 0x00]).await.unwrap();
            let mut head = [0u8; 4];
            client.read_exact(&mut head).await.unwrap();
            assert_eq!(head[3], 0x01);
            let mut ip = [0u8; 4];
            client.read_exact(&mut ip).await.unwrap();
            assert_eq!(ip, [127, 0, 0, 1]);
            assert_eq!(client.read_u16().await.unwrap(), target_port);
            client
                .write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .await
                .unwrap();
            // 把隧道接到真 echo 服务，双向转发。
            let mut upstream = TcpStream::connect(echo_addr).await.unwrap();
            tokio::io::copy_bidirectional(&mut client, &mut upstream)
                .await
                .unwrap();
        });

        let mut stream = dial(
            "127.0.0.1",
            target_port,
            Some(&cfg(
                ProxyKind::Socks5,
                &proxy_addr.ip().to_string(),
                proxy_addr.port(),
            )),
            Duration::from_secs(3),
        )
        .await
        .unwrap();
        stream.write_all(b"proxy-roundtrip").await.unwrap();
        let mut echo = [0u8; 15];
        stream.read_exact(&mut echo).await.unwrap();
        assert_eq!(&echo, b"proxy-roundtrip");
    }

    /// 真实 SOCKS5 代理端到端（需外部代理 + 目标 echo 服务，与串口真实测试同范式）。
    /// 运行：`RUTERM_TEST_SOCKS5=127.0.0.1:11080 cargo test --bin ruterm real_socks5 -- --ignored`
    /// 代理需支持用户名密码（脚本 docker/protocol-lab/proxy_server.py 用 ruuser/rupass）；
    /// 目标默认 127.0.0.1:9000（protocol-lab 的 TCP echo），可用 RUTERM_TEST_ECHO 覆盖。
    #[tokio::test]
    #[ignore = "需要真实 SOCKS5 代理：设置 RUTERM_TEST_SOCKS5 后显式运行"]
    async fn real_socks5_proxy_roundtrip() {
        let Ok(addr) = std::env::var("RUTERM_TEST_SOCKS5") else {
            return;
        };
        let (host, port) = split_addr(&addr).expect("RUTERM_TEST_SOCKS5 格式应为 host:port");
        let mut proxy = cfg(ProxyKind::Socks5, &host, port);
        proxy.username =
            std::env::var("RUTERM_TEST_PROXY_USER").unwrap_or_else(|_| "ruuser".into());
        proxy.password =
            std::env::var("RUTERM_TEST_PROXY_PASS").unwrap_or_else(|_| "rupass".into());
        let (target_host, target_port) = echo_target();
        let mut stream = dial(
            &target_host,
            target_port,
            Some(&proxy),
            Duration::from_secs(5),
        )
        .await
        .expect("经真实 SOCKS5 代理连接目标失败");
        stream.write_all(b"ruterm-real-socks5").await.unwrap();
        let mut echo = [0u8; 18];
        stream.read_exact(&mut echo).await.unwrap();
        assert_eq!(&echo, b"ruterm-real-socks5");
    }

    /// 真实 HTTP CONNECT 代理端到端。
    /// 运行：`RUTERM_TEST_HTTP_PROXY=127.0.0.1:11081 cargo test --bin ruterm real_http -- --ignored`
    #[tokio::test]
    #[ignore = "需要真实 HTTP CONNECT 代理：设置 RUTERM_TEST_HTTP_PROXY 后显式运行"]
    async fn real_http_proxy_roundtrip() {
        let Ok(addr) = std::env::var("RUTERM_TEST_HTTP_PROXY") else {
            return;
        };
        let (host, port) = split_addr(&addr).expect("RUTERM_TEST_HTTP_PROXY 格式应为 host:port");
        let mut proxy = cfg(ProxyKind::Http, &host, port);
        proxy.username =
            std::env::var("RUTERM_TEST_PROXY_USER").unwrap_or_else(|_| "ruuser".into());
        proxy.password =
            std::env::var("RUTERM_TEST_PROXY_PASS").unwrap_or_else(|_| "rupass".into());
        let (target_host, target_port) = echo_target();
        let mut stream = dial(
            &target_host,
            target_port,
            Some(&proxy),
            Duration::from_secs(5),
        )
        .await
        .expect("经真实 HTTP CONNECT 代理连接目标失败");
        stream.write_all(b"ruterm-real-http").await.unwrap();
        let mut echo = [0u8; 16];
        stream.read_exact(&mut echo).await.unwrap();
        assert_eq!(&echo, b"ruterm-real-http");
    }

    fn split_addr(addr: &str) -> Option<(String, u16)> {
        let (host, port) = addr.rsplit_once(':')?;
        Some((host.to_string(), port.parse().ok()?))
    }

    fn echo_target() -> (String, u16) {
        match std::env::var("RUTERM_TEST_ECHO") {
            Ok(addr) => split_addr(&addr).expect("RUTERM_TEST_ECHO 格式应为 host:port"),
            Err(_) => ("127.0.0.1".into(), 9000),
        }
    }
}
