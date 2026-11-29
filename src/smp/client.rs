use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;
use reqwest::blocking::Client;
use regex::Regex;
use std::sync::LazyLock;
use reqwest::Error;
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

use crate::smp::crypto::{build_secret, rsa_encrypt, SecretFormat};
use crate::smp::info::{local_ip_to, local_mac};
use crate::smp::parser::{extract_visible_text, parse_hidden_fields};
use crate::smp::config::SmpConfig;

/// 推导不出门户地址时的兜底
pub const DEFAULT_PORTAL: &str = "http://192.168.8.206";

/// 认证接口路径
const AUTH_PATH: &str = "/smp/commonauth";

/// 依次尝试的探测地址：第一个是 Android 系 204 探针，其余作为网络差异下的兜底
const PROBE_URLS: &[&str] = &[
    "http://connect.rom.miui.com/generate_204",
    "http://www.msftconnecttest.com/connecttest.txt",
];

/// 创建HTTP连接
///
/// 开启 cookie 会话：门户要先 GET 登录页拿到 JSESSIONID，再带着它 POST commonauth，
/// 否则会被当成“会话超时/请重新认证”。
pub fn make_client() -> Client {
    Client::builder()
        .no_proxy()
        .cookie_store(true)
        .timeout(Duration::from_secs(10))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36 Edg/156.0.0.0")
        .redirect(reqwest::redirect::Policy::none())// 302不自动跟随
        .build()
        .expect("无法创建HTTP连接")
}

/// 状态探测专用连接：短超时，避免门户不通时把界面卡住
pub fn make_probe_client() -> Client {
    Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36 Edg/156.0.0.0")
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("无法创建探测连接")
}

/// 直接探门户地址：能连上说明在该网络内，再用页面内容判断在线/离线
///
/// 公网探针会被中间设备改写（响应缺 Content-Length / chunked 未终止，hyper 报
/// `IncompleteMessage`），门户直连不受这种改写影响，是更可靠的判据。
pub fn probe_portal(client: &Client, origin: &str) -> Result<AuthStatus, Error> {
    let resp = client.get(origin).send()?;
    let base = resp.url().clone();

    // 门户自己 302 到认证入口
    if let Some(loc) = resp
        .headers()
        .get("Location")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
    {
        let target = base.join(loc).map(|u| u.to_string()).unwrap_or_else(|_| loc.to_string());
        return Ok(AuthStatus::Offline { intercept_url: target });
    }

    let bytes = resp.bytes()?;
    let text = String::from_utf8_lossy(&bytes);
    let fields = parse_hidden_fields(&text);

    if fields.contains_key("module") || fields.contains_key("userIndex") {
        // 门户能打开且带登录表单/在线信息 → 处于被拦截状态
        Ok(AuthStatus::Offline { intercept_url: origin.to_string() })
    } else {
        Ok(AuthStatus::Online)
    }
}

/// 门户根地址：保留 scheme/host/port，而不是退化成裸 host
fn portal_origin_of(url: &Url) -> String {
    match (url.scheme(), url.host_str()) {
        (scheme, Some(host)) if !scheme.is_empty() && !host.is_empty() => match url.port() {
            Some(port) => format!("{scheme}://{host}:{port}"),
            None => format!("{scheme}://{host}"),
        },
        _ => DEFAULT_PORTAL.to_string(),
    }
}

/// 从页面脚本里挖跳转地址
///
/// 覆盖 `location.href = '…'`、`self.location.href = '…'`、`window.location = '…'`、
/// `location.replace('…')` 这几种门户常见写法。
fn extract_script_redirect(html: &str) -> Option<String> {
    static ASSIGN_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(?:self\.|window\.|top\.|parent\.)?location(?:\s*\.\s*href)?\s*=\s*['"]([^'"]+)['"]"#).unwrap()
    });
    static REPLACE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)location\s*\.\s*replace\s*\(\s*['"]([^'"]+)['"]\s*\)"#).unwrap()
    });

    let unescaped = html_escape::decode_html_entities(html);

    ASSIGN_RE
        .captures(&unescaped)
        .or_else(|| REPLACE_RE.captures(&unescaped))
        .and_then(|cap| cap.get(1))
        .map(|m| m.as_str().to_string())
}

/// 用探测地址的 origin 把跳转串补成绝对地址
fn absolute_url(base: &str, href: &str) -> String {
    Url::parse(base)
        .and_then(|b| b.join(href))
        .map(|u| u.to_string())
        .unwrap_or_else(|_| href.to_string())
}

/// 原始 HTTP/1.1 响应。字段刻意宽松：状态行可能缺失，头尾可能只有 `\n`
struct RawResponse {
    status: Option<u16>,
    /// 响应头里的 Location，已经是原始值
    location: Option<String>,
    body: String,
}

/// 把头与正文切开：优先 `\r\n\r\n`，其次 `\n\n`
fn split_head_body(text: &str) -> (&str, &str) {
    match text.find("\r\n\r\n") {
        Some(i) => (&text[..i], &text[i + 4..]),
        None => match text.find("\n\n") {
            Some(i) => (&text[..i], &text[i + 2..]),
            None => (text, ""),
        },
    }
}

fn parse_raw_response(text: &str) -> RawResponse {
    let status = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok());

    let (head, body) = split_head_body(text);

    let location = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if name.trim().eq_ignore_ascii_case("location") {
            let v = value.trim();
            if v.is_empty() { None } else { Some(v.to_string()) }
        } else {
            None
        }
    });

    RawResponse {
        status,
        location,
        body: body.to_string(),
    }
}

/// 用裸 TCP 发一次 HTTP/1.1 GET，把收到的字节原样收下来
///
/// 校园网的响应注入器常常吐出不完整的 HTTP 帧（没有 Content-Length、chunked 不终止、
/// 或者提前断连），hyper 严格校验会直接报 `IncompleteMessage`，而 curl 这类宽松解析
/// 却能拿到正文。所以探测绕过 reqwest，自己收字节、自己宽松解析。
fn raw_http_get(url_str: &str, timeout: Duration) -> Result<RawResponse, String> {
    let url = Url::parse(url_str).map_err(|e| format!("地址非法: {e}"))?;
    if url.scheme() != "http" {
        return Err(format!("裸探测只支持 http: {url_str}"));
    }

    let host = url.host_str().ok_or_else(|| "缺少主机名".to_string())?.to_string();
    let port = url.port_or_known_default().unwrap_or(80);

    let path = {
        let mut p = url.path().to_string();
        if p.is_empty() {
            p.push('/');
        }
        if let Some(q) = url.query() {
            p.push('?');
            p.push_str(q);
        }
        p
    };

    let addrs: Vec<_> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("解析 {host} 失败: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("解析 {host} 失败: 没有可用地址"));
    }

    let mut stream = None;
    let mut last_err = format!("连接 {host}:{port} 失败");
    for addr in &addrs {
        match TcpStream::connect_timeout(addr, timeout) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last_err = format!("连接 {addr} 失败: {e}"),
        }
    }
    let mut stream = stream.ok_or(last_err)?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let request = format!(
        concat!(
            "GET {} HTTP/1.1\r\n",
            "Host: {}\r\n",
            "User-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 ",
            "(KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36 Edg/156.0.0.0\r\n",
            "Accept: */*\r\n",
            "Connection: close\r\n",
            "\r\n"
        ),
        path, host
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("发送请求失败: {e}"))?;
    let _ = stream.flush();

    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                // 注入器可能留着连接不关，读超时就算读完
                break;
            }
            Err(e) => {
                if buf.is_empty() {
                    return Err(format!("读取响应失败: {e}"));
                }
                break;
            }
        }
    }

    if buf.is_empty() {
        return Err("响应为空".to_string());
    }

    Ok(parse_raw_response(&String::from_utf8_lossy(&buf)))
}

/// 探针期望的“在线”正文：204 空正文，或微软/安卓的固定文本
fn is_online_body(body: &str) -> bool {
    let t = body.trim();
    t.is_empty() || t.contains("Microsoft Connect Test") || t.contains("NetworkManager")
}

/// 正文是不是门户页面（被拦截，但没给跳转地址时的判据）
fn body_looks_like_portal(body: &str) -> bool {
    body.contains("commonauth")
        || body.contains("userIndex")
        || body.contains("smp/")
        || body.contains("自服务")
}

/// 获取302重定向URL
///
/// 返回 `None` 表示在线；返回 `Some(url)` 表示被门户拦截，`url` 是认证入口（可能是相对地址，
/// 这里已经用探测地址补成绝对地址）。
///
/// 走裸 TCP 而不是 reqwest：校园网注入器回的是不完整 HTTP 帧，hyper 会报
/// `IncompleteMessage`，裸收字节才能读到那段 `<script>self.location.href=…</script>`。
pub fn get_intercept_url() -> Result<Option<String>, String> {
    let mut last_err = String::from("没有可用的探测地址");

    for probe in PROBE_URLS {
        let raw = match raw_http_get(probe, Duration::from_secs(3)) {
            Ok(raw) => raw,
            Err(e) => {
                last_err = format!("{probe} -> {e}");
                continue;
            }
        };

        // 1) 响应头直接给了跳转
        if let Some(loc) = raw.location.as_deref() {
            return Ok(Some(absolute_url(probe, loc)));
        }

        // 2) 正文里塞了 JS 跳转（这台网络的典型形态）
        if let Some(href) = extract_script_redirect(&raw.body) {
            return Ok(Some(absolute_url(probe, &href)));
        }

        // 3) 204，或探针的在线正文
        if raw.status == Some(204) || is_online_body(&raw.body) {
            return Ok(None);
        }

        // 4) 收到字节但既没状态行也没正文：这次探测不可信，换下一个
        if raw.status.is_none() && raw.body.trim().is_empty() {
            last_err = format!("{probe} -> 响应无法解析");
            continue;
        }

        // 5) 200 但正文像门户页面：被拦截，只是没给跳转地址
        if body_looks_like_portal(&raw.body) {
            return Ok(Some(probe.to_string()));
        }

        // 6) 其余按在线处理，避免把“能上网”误判成离线
        return Ok(None);
    }

    Err(last_err)
}

/// 当前网络状态枚举
#[derive(Debug)]
pub enum AuthStatus {
    /// 在线
    Online,
    /// 被拦截，附带拦截时的跳转 URL
    Offline { intercept_url: String },
    /// 发生错误（保留文本，便于展示与比较）
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum StatusKey {
    Unknown,
    Online,
    Offline { intercept_url: String },
    Failed(String),
}

impl AuthStatus {
    pub fn key(&self) -> StatusKey {
        match self {
            AuthStatus::Online => StatusKey::Online,
            AuthStatus::Offline { intercept_url } => StatusKey::Offline { intercept_url: intercept_url.clone() },
            AuthStatus::Failed(e) => StatusKey::Failed(e.clone()),
        }
    }
}

/// 获取当前网络状态
///
/// 优先直探门户（`portal_origin` 由登录成功时缓存）：公网 204 探针在会改写响应的
/// 网络里（hyper 报 `IncompleteMessage`）基本不可用，门户直连才是稳定判据。
pub fn do_status(portal_origin: Option<&str>) -> AuthStatus {
    let client = make_probe_client();

    // 1) 有缓存门户地址就直接打门户
    if let Some(origin) = portal_origin {
        match probe_portal(&client, origin) {
            Ok(s) => return s,
            Err(e) => tracing::debug!("门户直探失败: {:?}，回退公网探针", e),
        }
    }

    // 2) 公网探针（裸 TCP，绕过 hyper 的严格校验）
    match get_intercept_url() {
        Ok(Some(url)) => AuthStatus::Offline { intercept_url: url },
        Ok(None) => AuthStatus::Online,
        Err(e) => {
            // 3) 裸探测也不通时，再试一次默认门户地址
            match probe_portal(&client, DEFAULT_PORTAL) {
                Ok(s) => s,
                Err(pe) => AuthStatus::Failed(format!("{e}；门户直探失败: {pe}")),
            }
        }
    }
}

/// 登录结果
#[derive(Debug)]
pub enum LoginResult {
    /// 探测时已经在线，无需登录
    AlreadyOnline,
    /// 登录成功，附带成功页字段与门户根地址
    Success {
        online_fields: HashMap<String, String>,
        visible: String,
        title: String,
        /// 本次登录用的门户根地址（scheme://host:port），登出时复用
        portal_origin: String,
    },
    /// 登录被拒绝
    Failed {
        title: String,
        visible: String,
    },
    /// 网络层失败
    NetworkError(String),
    /// 登录页里没解析到RSA模数
    MissingModule,
}

/// SMP 登录参数。
///
/// RSA 加密由 `do_login` 内部完成
pub struct LoginParams {
    pub username: String,
    pub password: String,
    pub secret_format: SecretFormat,
    /// 登录成功后缓存的门户根地址；公网探针不可用时用它直接发起认证
    pub portal_origin: Option<String>,
}

/// GET 一个地址，手动跟随 302（客户端已禁用自动跟随），返回 (最终地址, 页面文本)
fn fetch_text(client: &Client, url: &str) -> Result<(Url, String), String> {
    let mut current = url.to_string();

    for _ in 0..3 {
        let resp = client.get(&current).send().map_err(|e| e.to_string())?;
        let base = resp.url().clone();

        if resp.status().is_redirection() {
            if let Some(loc) = resp
                .headers()
                .get("Location")
                .and_then(|v| v.to_str().ok())
                .filter(|s| !s.is_empty())
            {
                current = base.join(loc).map(|u| u.to_string()).unwrap_or_else(|_| loc.to_string());
                continue;
            }
        }

        let bytes = resp.bytes().map_err(|e| e.to_string())?;
        return Ok((base, String::from_utf8_lossy(&bytes).into_owned()));
    }

    // 跳转次数用尽，最后再取一次
    let resp = client.get(&current).send().map_err(|e| e.to_string())?;
    let base = resp.url().clone();
    let bytes = resp.bytes().map_err(|e| e.to_string())?;
    Ok((base, String::from_utf8_lossy(&bytes).into_owned()))
}

/// 拉取登录页：跟随 3xx 与页内二级跳转，直到解析出带 module 的表单
fn fetch_login_page(client: &Client, entry_url: &str) -> Result<(String, HashMap<String, String>), String> {
    let mut next = entry_url.to_string();
    let mut last_url = entry_url.to_string();
    let mut last_text = String::new();
    let mut last_fields: HashMap<String, String> = HashMap::new();

    for _ in 0..3 {
        let (base, text) = fetch_text(client, &next)?;
        let fields = parse_hidden_fields(&text);

        let has_module = fields.get("module").map(|m| !m.is_empty()).unwrap_or(false);
        let redirect = extract_script_redirect(&text);

        last_url = base.to_string();
        last_text = text;
        last_fields = fields;

        if has_module {
            break;
        }

        match redirect {
            Some(href) => next = base.join(&href).map(|u| u.to_string()).unwrap_or(href),
            None => break,
        }
    }

    if last_text.is_empty() {
        return Err("登录页内容为空".to_string());
    }

    // 解析不出 module 时留一份现场，方便排查门户改版
    if last_fields.get("module").map(|m| m.is_empty()).unwrap_or(true) {
        let snippet: String = last_text.chars().take(200).collect();
        tracing::warn!("登录页未解析到 module，最终地址: {}，正文片段: {}", last_url, snippet);
    }

    Ok((last_url, last_fields))
}

pub fn do_login(client: &Client, params: LoginParams) -> LoginResult {
    // 1) 探测拦截，拿到带签名的认证入口（里面含 s / id / serialno 等会话参数）
    let intercept_url = match get_intercept_url() {
        Ok(None) => return LoginResult::AlreadyOnline,
        Ok(Some(url)) => url,
        Err(e) => {
            // 公网探针被中间设备改写/掐断时，直接用缓存的门户地址作为认证入口
            let origin = params
                .portal_origin
                .clone()
                .unwrap_or_else(|| DEFAULT_PORTAL.to_string());
            tracing::warn!("公网探针不可用（{e}），改用门户地址直连: {origin}");
            format!("{origin}{AUTH_PATH}")
        }
    };

    let intercept = match Url::parse(&intercept_url) {
        Ok(u) => u,
        Err(e) => return LoginResult::NetworkError(format!("拦截地址非法: {e}")),
    };

    // 2) 保留完整的 scheme://host:port，别退化成裸 host
    let portal_origin = portal_origin_of(&intercept);
    let portal_host = intercept
        .host_str()
        .map(|s| s.to_string())
        .unwrap_or_else(|| "192.168.8.206".to_string());

    // 3) GET 登录页，解析隐藏字段；页面里的明文才是真值
    let (_page_url, fields) = match fetch_login_page(client, &intercept_url) {
        Ok(v) => v,
        Err(e) => return LoginResult::NetworkError(format!("GET 登录页失败: {e}")),
    };

    let mac = fields.get("mac").cloned().filter(|s| !s.is_empty()).unwrap_or_else(local_mac);
    let user_ip = fields
        .get("userIp")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| local_ip_to(&portal_host));
    let nas_ip = fields.get("nasIp").cloned().unwrap_or_default();
    let port = fields.get("port").cloned().filter(|s| !s.is_empty()).unwrap_or_else(|| "7".to_string());
    let vid = fields.get("vid").cloned().unwrap_or_else(|| "0".to_string());
    let exponent = fields
        .get("exponent")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "10001".to_string());
    let module = match fields.get("module") {
        Some(m) if !m.is_empty() => m.clone(),
        _ => return LoginResult::MissingModule,
    };

    // encryptIp 以页面为准；拦截 URL 上的 userip 是混淆串，只能兜底
    let encrypt_ip = fields
        .get("encryptIp")
        .cloned()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            intercept
                .query_pairs()
                .find(|(k, _)| k == "userip")
                .map(|(_, v)| v.to_string())
        })
        .unwrap_or_default();

    // 加密密码
    let secret = build_secret(&params.password, params.secret_format, &mac, &user_ip);
    let enc_pwd = rsa_encrypt(&secret, &exponent, &module);

    // 4) 组装 body：拦截 URL 的 query 打底（保住 s/id/serialno 等）→ 页面字段覆盖 → 计算值最终覆盖
    let mut body: HashMap<String, String> = intercept
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    for (k, v) in &fields {
        body.insert(k.clone(), v.clone());
    }

    const DEFAULTS: &[(&str, &str)] = &[
        ("isEnableNickNameAuth", ""),
        ("urlBeforeLogon", "http://www.msftconnecttest.com/redirect"),
        ("ssid", ""),
        ("apmac", ""),
        ("t", ""),
        ("enableEsaAuthen", ""),
        ("enableNormalUserLogin", "true"),
        ("normalUserNotifyMd5Cookie", ""),
        ("readPasswordFromCookie", ""),
        ("passwordInCookie", ""),
        ("userIdInCookie", ""),
        ("sccpServerPort", "53"),
        ("sccpClientPort", "138"),
        ("enableCookie", ""),
        ("isSubmit", ""),
        ("isFromCookie", "false"),
        ("commonDisclaimerEnable", "false"),
        ("disclaimerTitle", ""),
        ("disclaimerLoginBtn", ""),
        ("loginActionName", "./commonauth"),
        ("loginUrl", "commonauth"),
    ];
    for (k, v) in DEFAULTS {
        body.entry((*k).to_string()).or_insert_with(|| (*v).to_string());
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let sccp_server_ip = body
        .get("sccpServerIp")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| portal_host.clone());

    body.insert("kind".to_string(), "preLogin".to_string());
    body.insert("mac".to_string(), mac.clone());
    body.insert("port".to_string(), port.clone());
    body.insert("vid".to_string(), vid.clone());
    body.insert("userIp".to_string(), user_ip.clone());
    body.insert("nasIp".to_string(), nas_ip.clone());
    body.insert("exponent".to_string(), exponent.clone());
    body.insert("module".to_string(), module.clone());
    body.insert("encryptIp".to_string(), encrypt_ip.clone());
    body.insert("sccpServerIp".to_string(), sccp_server_ip);
    body.insert("sccpTimestamp".to_string(), now.to_string());
    body.insert(
        "findPswUrl".to_string(),
        format!("./passwordprotectionservlet?kind=toFindPasswordPage&userIp={user_ip}"),
    );
    body.insert("userId".to_string(), params.username.clone());
    body.insert("password".to_string(), enc_pwd);

    // POST
    let post_url = format!("{portal_origin}{AUTH_PATH}");
    let resp = match client
        .post(&post_url)
        .header("Referer", &intercept_url)
        .header("Origin", &portal_origin)
        .form(&body)
        .send()
        {
            Ok(r) => r,
            Err(e) => return LoginResult::NetworkError(format!("POST 登录失败: {e}")),
        };
    let resp_bytes = match resp.bytes() {
        Ok(b) => b,
        Err(e) => return LoginResult::NetworkError(format!("读取响应失败: {e}")),
    };
    let resp_text = String::from_utf8_lossy(&resp_bytes).into_owned();
    let visible = extract_visible_text(&resp_text);

    // 提取 title
    let title = {
        static TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?is)<title>(.*?)</title>").unwrap()
        });
        TITLE_RE
            .captures(&resp_text)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().trim().to_string())
            .unwrap_or_default()
    };

    // 判定
    let ok = title.contains("成功")
        || title.to_lowercase().contains("success")
        || visible.contains("在线");

    const BAD_KEYWORDS: &[&str] = &[
        "失败", "错误", "invalid", "fail", "密码错", "用户不存在", "已欠费", "绑定",
    ];

    let has_bad = BAD_KEYWORDS.iter().any(|k| {
        let k_lower = k.to_lowercase();
        visible.to_lowercase().contains(&k_lower) || title.to_lowercase().contains(&k_lower)
    });

    if ok && !has_bad {
        let online_fields = parse_hidden_fields(&resp_text);
        LoginResult::Success {
            online_fields,
            visible,
            title,
            portal_origin,
        }
    } else {
        LoginResult::Failed { title, visible }
    }
}

/// 登出结果。
#[derive(Debug)]
pub enum LogoutResult {
    /// 已离线
    AlreadyOffline,
    /// 登出成功
    Success,
    /// 登出失败
    Failed { title: String, visible: String },
    /// 没有可用的 online_fields
    NoOnlineInfo,
    /// 网络错误
    NetworkError(String),
}

pub fn do_logout(client: &Client, config: &SmpConfig) -> LogoutResult {
    // 已离线？
    match get_intercept_url() {
        Ok(Some(_)) => return LogoutResult::AlreadyOffline,
        Ok(None) => {}
        Err(e) => {
            // 探测不可用不要直接放弃：有门户地址就按“已登录”继续走登出
            if config.portal_origin.is_some() {
                tracing::warn!("探测失败（{e}），按已登录处理，继续登出");
            } else {
                return LogoutResult::NetworkError(format!("探测失败: {e}"));
            }
        }
    }

    // 门户根地址：优先用登录时缓存下来的，其次才回退默认值
    let portal_origin = config.portal_origin.clone().unwrap_or_else(|| DEFAULT_PORTAL.to_string());
    let portal_host = Url::parse(&portal_origin)
        .ok()
        .and_then(|u| u.host_str().map(|s| s.to_string()))
        .unwrap_or_else(|| "192.168.8.206".to_string());

    // 取在线字段：优先配置，其次 GET 门户在线页
    let mut online_fields = config.online_fields.clone().unwrap_or_default();

    if !online_fields.contains_key("userIndex") {
        for path in [AUTH_PATH, "/"] {
            let url = format!("{portal_origin}{path}");
            if let Ok(resp) = client.get(&url).send() {
                if let Ok(bytes) = resp.bytes() {
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    let f = parse_hidden_fields(&text);
                    if f.contains_key("userIndex") {
                        online_fields = f;
                        break;
                    }
                }
            }
        }
    }

    if !online_fields.contains_key("userIndex") {
        return LogoutResult::NoOnlineInfo;
    }

    // 构造登出 body
    let get = |k: &str,s: &str| online_fields.get(k).cloned().unwrap_or_else(|| s.to_string());
    let user_ip = if !get("userIp","").is_empty() { get("userIp","") } else { local_ip_to(&portal_host) };
    let mac = if !get("mac","").is_empty() { get("mac","") } else { local_mac() };
    let user_id = if !get("userId","").is_empty() { get("userId","") } else { config.username.clone() };
    let url_before = {
        let a = get("urlBeforeLogon", "");
        if !a.is_empty() { a } else {
            let b = get("urlBeforeLogin", "");
            if !b.is_empty() { b } else { "http://www.msftconnecttest.com/redirect".to_string() }
        }
    };
    let body: Vec<(&str, String)> = vec![
        ("kind", "logout".into()),
        ("loginUniqueCodeForOnline", get("loginUniqueCodeForOnline", "")),
        ("userId", user_id),
        ("nickName", get("nickName", "")),
        ("mac", mac),
        ("port", get("port", "7")),
        ("urlBeforeLogon", url_before.clone()),
        ("vid", get("vid", "0")),
        ("ssid", get("ssid", "")),
        ("apmac", get("apmac", "")),
        ("userIp", user_ip.clone()),
        ("t", get("t", "")),
        ("nasIp", get("nasIp", "")),
        ("secZoneName", "".into()),
        ("isMessageExist", "".into()),
        ("isPatchExist", "".into()),
        ("ssoUrl", "".into()),
        ("urlBeforeLogin", url_before.clone()),
        ("loginPublishUrl", "".into()),
        ("enableCookie", "true".into()),
        ("logoutCode", "1".into()),
        ("onlineTime",get("onlineTime", "0")),
        ("isRedirectModify", "true".into()),
        ("userIndex", get("userIndex", "")),
        ("pswProtectionUrl", format!(
            "./passwordprotectionservlet?kind=toPswProtectionConfigFromWeb\
             &urlBeforeLogin={url_before}&isFromSuccessPage=true&userIp={user_ip}"
        )),
        ("isFirstLogin", get("isFirstLogin", "false")),
        ("broadcastUrl", "".into()),
        ("onlineInfoShowEnable", "false".into()),
    ];

    // POST
    let post_url = format!("{portal_origin}{AUTH_PATH}");
    let resp = match client
        .post(&post_url)
        .header("Referer", &post_url)
        .header("Origin", &portal_origin)
        .form(&body)
        .send()
    {
        Ok(r) => r,
        Err(e) => return LogoutResult::NetworkError(format!("POST 登出失败: {e}")),
    };

    let bytes = match resp.bytes() {
        Ok(b) => b,
        Err(e) => return LogoutResult::NetworkError(format!("读取响应失败: {e}")),
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let visible = extract_visible_text(&text);

    // 复探：登出成功后应重新被拦截
    std::thread::sleep(Duration::from_secs(1));
    match get_intercept_url() {
        Ok(Some(_)) => LogoutResult::Success,
        Ok(None) => LogoutResult::Failed { title: String::new(), visible },
        Err(e) => LogoutResult::NetworkError(format!("复探失败: {e}")),
    }
}
