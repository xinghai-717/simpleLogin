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

/// 登录页路径：探针探不到认证入口时的兜底。
/// 注意不能用 `/smp/commonauth` —— 那是 POST 提交接口，GET 它只会被踢到
/// `/smp/null` 那种框架页，解析不出任何字段。
const PORTAL_PATH: &str = "/smp/portal";

/// 内嵌的默认认证地址：探针拿不到拦截入口时直接用它。
/// 实测同一台设备、同一网段的 `s` / `id` / `serialno` 反复请求都不变，
/// 所以整条 URL 可以直接内嵌；`userip` 是网关按本机 IP 算的密串，
/// 换 IP（重新 DHCP）后这条就失效，此时会退回下面的常量拼表单。
/// 想换学校/换网段时改这里，或者在 smp.toml 里写 `auth_url` 覆盖，不必重新编译。
///
/// 注：真正提交时 `encryptIp` 已经改发明文 IP（见 `prepare_login`），
/// 这条 URL 里的密串只在回退时用得上。
pub const DEFAULT_AUTH_URL: &str = "http://192.168.8.206:80/smp/commonauth\
?s=33644168a839cb30a41ee6aea0e737c5\
&mac=ae24884a2f9c0dce7f5d08cacda17d45\
&vid=cac695760b38e7e3\
&port=6920aa7a9d9e1951\
&url=19023911f91196f338a98d3851c7bf627802bc4988f8d8671b122a62d1789c8c1c8e67f4a790cf77bc73e75461f17ac3\
&userip=aa9e1ffd17f927d3e327a2c548f1e08b\
&id=eb230c54556d8a6cabe805797f5f81c3\
&serialno=9644934ca331d98493792d4cda133324\
&apmac=&ssid=&t=";

/// 内嵌的门户常量：探针和登录页都拿不到表单时，用它们把提交体拼起来。
/// 值是 2026-12 在 192.168.8.206 这套网络实测抓到的；换校区要同步更新。
pub const DEFAULT_AUTH_FIELDS: &[(&str, &str)] = &[
    ("nasIp", "192.168.8.201"),
    ("port", "7"),
    ("vid", "0"),
    ("exponent", "10001"),
    (
        "module",
        "be0e53baf79fe012c653ca40ded4a1dd89b97f7c13542b061cab04d1ec4fbc25\
         f16ceb231b179db5198b14a2fa477c8db3d1fe84114e442c5e2d5ba38fb8f62d\
         2015a98ea133d876dd3b78abd9f594660f10a44df19fd7b32c4575bca875de8d\
         d383b5c627de1c1af74cdd5f294bacded7d6f08d897d7c2a58cb8af37450ef37",
    ),
];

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
///
/// 返回 `Ok(None)` 表示这页没有判据价值（常见：`GET /` 返回 404 空正文），
/// 此时调用方应该换别的判据，**不能当成在线**——以前正是这里把 404 判成了在线。
pub fn probe_portal(client: &Client, origin: &str) -> Result<Option<AuthStatus>, Error> {
    let resp = client.get(origin).send()?;
    let base = resp.url().clone();
    // status 要在 bytes() 之前取：bytes() 会消费 resp
    let status = resp.status();

    // 门户自己 302 到认证入口
    if let Some(loc) = resp
        .headers()
        .get("Location")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
    {
        let target = base.join(loc).map(|u| u.to_string()).unwrap_or_else(|_| loc.to_string());
        tracing::debug!("门户直探 {origin}：status={status} 302 到 {target}，判为被拦截");
        return Ok(Some(AuthStatus::Offline { intercept_url: target }));
    }

    // 非 2xx 的页面没有判据价值（门户根路径本来就可能没有首页，返回 404）
    if !status.is_success() {
        tracing::debug!("门户直探 {origin}：status={status} 不是 2xx，本次无结论");
        return Ok(None);
    }

    let bytes = resp.bytes()?;
    let text = String::from_utf8_lossy(&bytes);
    let fields = parse_hidden_fields(&text);

    if fields.contains_key("module") || fields.contains_key("userIndex") {
        // 门户能打开且带登录表单/在线信息 → 处于被拦截状态
        tracing::debug!(
            "门户直探 {origin}：status={status} 正文长度={} 字段数={}，判为被拦截",
            text.len(),
            fields.len()
        );
        return Ok(Some(AuthStatus::Offline { intercept_url: origin.to_string() }));
    }

    // 没有表单字段但正文像门户页（commonauth / smp/ 之类），同样是被拦截
    if body_looks_like_portal(&text) {
        tracing::debug!(
            "门户直探 {origin}：status={status} 正文长度={} 像门户页，判为被拦截",
            text.len()
        );
        return Ok(Some(AuthStatus::Offline { intercept_url: origin.to_string() }));
    }

    // 空正文：可能是中间设备吞了响应，也可能真是空白页，无结论
    if text.trim().is_empty() {
        tracing::debug!("门户直探 {origin}：status={status} 正文为空，本次无结论");
        return Ok(None);
    }

    tracing::debug!(
        "门户直探 {origin}：status={status} 正文长度={} 没有登录表单，判为在线",
        text.len()
    );
    Ok(Some(AuthStatus::Online))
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

/// 探针期望的“在线”正文：微软 / 安卓探针的固定文本
///
/// 注意：**空正文不算在线**。中间设备吞掉响应时也会给一个空的 200，
/// 把它当在线正是「界面显示在线、点下线却说已离线」的根源。
fn is_online_body(body: &str) -> bool {
    let t = body.trim();
    !t.is_empty() && (t.contains("Microsoft Connect Test") || t.contains("NetworkManager"))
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
    // 是否遇到过 2xx：所有探针都给不出明确结论时，宁可判在线，也别把能上网误判成离线
    let mut saw_success = false;

    for probe in PROBE_URLS {
        let raw = match raw_http_get(probe, Duration::from_secs(3)) {
            Ok(raw) => raw,
            Err(e) => {
                tracing::debug!("探测 {probe}：请求失败（{e}），换下一个");
                last_err = format!("{probe} -> {e}");
                continue;
            }
        };

        tracing::debug!(
            "探测 {probe}：status={:?} location={:?} 正文长度={}",
            raw.status,
            raw.location,
            raw.body.len()
        );

        if raw.status.map(|s| (200..300).contains(&s)).unwrap_or(false) {
            saw_success = true;
        }

        // 1) 响应头直接给了跳转
        if let Some(loc) = raw.location.as_deref() {
            let target = absolute_url(probe, loc);
            tracing::debug!("{probe}：302 跳转到 {target}，判为被拦截");
            return Ok(Some(target));
        }

        // 2) 正文里塞了 JS 跳转（这台网络的典型形态）
        if let Some(href) = extract_script_redirect(&raw.body) {
            let target = absolute_url(probe, &href);
            tracing::debug!("{probe}：页内 JS 跳转到 {target}，判为被拦截");
            return Ok(Some(target));
        }

        // 3) 204 是探针的标准在线应答
        if raw.status == Some(204) {
            tracing::debug!("{probe}：204，判为在线");
            return Ok(None);
        }

        // 4) 微软 / 安卓探针的固定在线正文
        if is_online_body(&raw.body) {
            tracing::debug!("{probe}：命中在线正文，判为在线");
            return Ok(None);
        }

        // 5) 200 但正文像门户页面：被拦截，只是没给跳转地址
        if body_looks_like_portal(&raw.body) {
            tracing::debug!("{probe}：正文像门户页面，判为被拦截");
            return Ok(Some(probe.to_string()));
        }

        // 6) 空正文：多半被中间设备吞了，这次探测不可信，换下一个
        if raw.body.trim().is_empty() {
            tracing::debug!("{probe}：正文为空（status={:?}），本次不可信，换下一个", raw.status);
            last_err = format!("{probe} -> 响应为空，无法判断");
            continue;
        }

        // 7) 有正文但不像门户：按在线处理
        tracing::debug!("{probe}：未知正文，暂按在线处理");
        return Ok(None);
    }

    if saw_success {
        tracing::warn!("所有探针都没给出明确结论（但都返回了 2xx），按在线处理");
        return Ok(None);
    }

    Err(last_err)
}

/// 当前网络状态枚举
#[derive(Debug, Clone)]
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
    // 兜底用的门户地址：优先登录时缓存下来的那个
    let fallback = portal_origin.unwrap_or(DEFAULT_PORTAL);

    // 1) 有缓存门户地址就直接打门户
    if let Some(origin) = portal_origin {
        match probe_portal(&client, origin) {
            Ok(Some(s)) => {
                tracing::debug!("状态判定：门户直探 {origin} -> {s:?}");
                return s;
            }
            Ok(None) => {
                tracing::debug!("门户直探 {origin} 没有判据，回退公网探针");
            }
            Err(e) => tracing::debug!("门户直探失败: {e:?}，回退公网探针"),
        }
    }

    // 2) 公网探针（裸 TCP，绕过 hyper 的严格校验）
    match get_intercept_url() {
        Ok(Some(url)) => {
            tracing::debug!("状态判定：公网探针被拦截 -> {url}");
            AuthStatus::Offline { intercept_url: url }
        }
        Ok(None) => {
            tracing::debug!("状态判定：公网探针判定为在线");
            AuthStatus::Online
        }
        Err(e) => {
            // 3) 公网探针一个字节都没收到，再看门户还活着没有
            match probe_portal(&client, fallback) {
                Ok(Some(s)) => {
                    tracing::debug!("状态判定：门户直探 {fallback} -> {s:?}");
                    s
                }
                // 门户能回 HTTP（404 也算）说明网是通的，只是出不去，也就是未认证。
                // 以前这里报 Failed，界面就卡在「状态获取失败」：既显示不了离线，
                // 也点不了上线，守护也没法自动重连。
                Ok(None) => {
                    // 这条每轮轮询都会走一次，用 debug：界面上已经显示离线了
                    tracing::debug!(
                        "状态判定：公网探针全部无响应、门户 {fallback} 可达，判为离线"
                    );
                    AuthStatus::Offline { intercept_url: fallback.to_string() }
                }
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
    /// 登录成功，附带成功页字段、门户根地址与本次用到的认证参数
    Success {
        online_fields: HashMap<String, String>,
        visible: String,
        title: String,
        /// 本次登录用的门户根地址（scheme://host:port），登出时复用
        portal_origin: String,
        /// 本次登录用的认证参数（module / exponent / nasIp / port / vid），
        /// 落盘后供下次探针失灵时复用
        auth_cache: HashMap<String, String>,
        /// 成功页里的「当前账号在线数」（#37：多设备同账号会互相顶下线，界面要能提醒）
        online_count: Option<u32>,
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
    /// 门户要求验证码：自动登录没法替用户看图，只能转人工
    CaptchaRequired {
        message: String,
    },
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
    /// 上次登录成功时缓存的认证参数，登录页拿不到表单时兜底
    pub auth_cache: Option<HashMap<String, String>>,
    /// 手填的默认认证地址（smp.toml 的 auth_url），优先于内嵌常量
    pub default_auth_url: Option<String>,
    /// 绕过验证码：门户要验证码也直接提交（不带 validcode），不等用户填（issue #40）
    pub bypass_captcha: bool,
}

/// 按响应头 / 内容猜测字符集解码。
///
/// 华为门户页面基本都是 GBK，直接 `from_utf8_lossy` 会把中文变成一串「֤ʧ」。
fn decode_body(bytes: &[u8], content_type: Option<&str>) -> String {
    // 1) 响应头里声明了 charset 就照它来
    if let Some(ct) = content_type {
        let lower = ct.to_ascii_lowercase();
        if let Some(pos) = lower.find("charset=") {
            let label = ct[pos + "charset=".len()..]
                .split(|c: char| c == ';' || c.is_whitespace())
                .next()
                .unwrap_or("")
                .trim_matches('"')
                .trim_matches('\'');
            if !label.is_empty() {
                if let Some(enc) = encoding_rs::Encoding::for_label(label.as_bytes()) {
                    let (text, _, _) = enc.decode(bytes);
                    return text.into_owned();
                }
            }
        }
    }

    // 2) 本身就是合法 UTF-8
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_string();
    }

    // 3) 兜底按 GBK 解（GB18030 的常用子集，华为门户默认页就是它）
    let (text, _, _) = encoding_rs::GBK.decode(bytes);
    text.into_owned()
}

/// 取响应头里的 Content-Type，供 `decode_body` 判断字符集
fn content_type_of(resp: &reqwest::blocking::Response) -> Option<String> {
    resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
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

        let ct = content_type_of(&resp);
        let bytes = resp.bytes().map_err(|e| e.to_string())?;
        return Ok((base, decode_body(&bytes, ct.as_deref())));
    }

    // 跳转次数用尽，最后再取一次
    let resp = client.get(&current).send().map_err(|e| e.to_string())?;
    let base = resp.url().clone();
    let ct = content_type_of(&resp);
    let bytes = resp.bytes().map_err(|e| e.to_string())?;
    Ok((base, decode_body(&bytes, ct.as_deref())))
}

/// 拉取登录页：跟随 3xx 与页内二级跳转，直到解析出带 module 的表单
fn fetch_login_page(
    client: &Client,
    entry_url: &str,
) -> Result<(String, String, HashMap<String, String>), String> {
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

    Ok((last_url, last_text, last_fields))
}

/// 只在字段缺失或为空时写入，页面已有值一律不动
fn fill_if_empty(body: &mut HashMap<String, String>, key: &str, value: &str) {
    if value.is_empty() {
        return;
    }
    let need = body.get(key).map(|v| v.is_empty()).unwrap_or(true);
    if need {
        body.insert(key.to_string(), value.to_string());
    }
}

/// 登录第一阶段的结果：拦截已探测、登录页已抓取、表单已组装，但**没有提交**
///
/// 带验证码的门户里，验证码是绑在这一次会话（cookie）上的；如果重新走一遍登录，
/// 会重新 GET 登录页、服务端重新生成验证码，用户刚看到的那张图就作废了。
/// 所以登录拆成两段：`prepare_login` 备好表单与验证码图片，用户填完再调用
/// `submit_login`，用**同一个** `Client` 提交，会话不变。
#[derive(Clone)]
pub struct LoginPrepared {
    /// 拦截页地址（带 s / id / serialno 等签名参数），提交时作为 Referer
    pub intercept_url: String,
    /// 门户根地址 scheme://host:port
    pub portal_origin: String,
    /// 已组装好的表单字段（缺 password / validcode）
    body: HashMap<String, String>,
    /// 登录页原始隐藏字段，用来对比我们改了哪些值
    page_fields: HashMap<String, String>,
    module: String,
    exponent: String,
    mac: String,
    /// 本次提交要用的用户 IP（换过 IP 时已经替换成本机当前 IP）
    user_ip: String,
    /// 登录页/拦截地址上原本写的 userIp（可能是别的设备或上一次会话留下的旧 IP），
    /// 门户死活不认本机 IP 时最后一档回退用（#37/#41）
    user_ip_page: String,
    /// 页面/拦截地址给出的 encryptIp 密串，明文试不通时回退用
    encrypt_ip_page: String,
    /// 门户是否要求验证码
    pub needs_captcha: bool,
    /// 验证码图片字节
    pub captcha_image: Option<Vec<u8>>,
    /// 验证码图片地址
    captcha_url: Option<String>,
}

impl LoginPrepared {
    /// 本次登录用到的、下次还能复用的认证参数。
    /// 只留门户下发的静态值，mac / userIp 会随网卡和 DHCP 变化，不缓存。
    pub fn auth_cache(&self) -> HashMap<String, String> {
        const KEYS: &[&str] = &["module", "exponent", "nasIp", "port", "vid"];
        KEYS.iter()
            .filter_map(|k| {
                self.body
                    .get(*k)
                    .filter(|v| !v.is_empty())
                    .map(|v| ((*k).to_string(), v.clone()))
            })
            .collect()
    }
}

/// 登录页里是否带验证码输入框
fn page_needs_captcha(html: &str) -> bool {
    static CAPTCHA_INPUT_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)<input\b[^>]*name\s*=\s*["']?validcode"#).unwrap()
    });
    CAPTCHA_INPUT_RE.is_match(html)
}

/// 验证码图片地址：优先取页面里 `<img src>` 的真实值，取不到就按约定用 `./validcode`
fn page_captcha_src(html: &str) -> Option<String> {
    static CAPTCHA_IMG_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)<img\b[^>]*src\s*=\s*["']?([^"'\s>]*validcode[^"'\s>]*)"#).unwrap()
    });
    CAPTCHA_IMG_RE
        .captures(html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

/// 直接拉验证码图片字节（同一 Client 才有同一 cookie 会话）
fn fetch_captcha_bytes(client: &Client, url: &str) -> Result<Vec<u8>, String> {
    let resp = client
        .get(url)
        .header("Cache-Control", "no-cache")
        .send()
        .map_err(|e| format!("请求验证码失败: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("验证码请求返回 {}", resp.status()));
    }

    let bytes = resp.bytes().map_err(|e| format!("读取验证码失败: {e}"))?.to_vec();
    if bytes.is_empty() {
        return Err("验证码图片为空".to_string());
    }
    Ok(bytes)
}

/// 重新拉一张验证码（点“换一张”时调用），沿用同一会话
pub fn fetch_captcha(client: &Client, prepared: &LoginPrepared) -> Result<Vec<u8>, String> {
    let url = prepared
        .captcha_url
        .as_deref()
        .ok_or_else(|| "该登录会话没有验证码地址".to_string())?;
    fetch_captcha_bytes(client, url)
}

pub fn prepare_login(client: &Client, params: &LoginParams) -> Result<LoginPrepared, LoginResult> {
    // 0) 设置里手填的「静态认证链接」优先级最高：网络环境诡异、探针被吞时只能靠它。
    //    填了就别再去撞探针，直接拿这条地址走后续流程。
    let static_url = params
        .default_auth_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let intercept_url = match static_url {
        Some(url) => {
            tracing::info!("使用静态认证链接: {url}");
            url.to_string()
        }
        None => match get_intercept_url() {
            Ok(None) => return Err(LoginResult::AlreadyOnline),
            Ok(Some(url)) => url,
            Err(e) => {
                // 探针被中间设备吞掉/掐断时，先试内置的默认认证地址（带完整参数的那条），
                // 再退回门户根地址拼 /smp/portal
                let builtin = Some(DEFAULT_AUTH_URL.to_string()).filter(|s| !s.is_empty());
                match builtin {
                    Some(url) => {
                        tracing::warn!("公网探针不可用（{e}），改用内置默认认证地址: {url}");
                        url
                    }
                    None => {
                        let origin = params
                            .portal_origin
                            .clone()
                            .unwrap_or_else(|| DEFAULT_PORTAL.to_string());
                        tracing::warn!("公网探针不可用（{e}），改用门户地址直连: {origin}");
                        format!("{origin}{PORTAL_PATH}")
                    }
                }
            }
        },
    };

    let intercept = match Url::parse(&intercept_url) {
        Ok(u) => u,
        Err(e) => return Err(LoginResult::NetworkError(format!("拦截地址非法: {e}"))),
    };

    // 2) 保留完整的 scheme://host:port，别退化成裸 host
    let portal_origin = portal_origin_of(&intercept);
    let portal_host = intercept
        .host_str()
        .map(|s| s.to_string())
        .unwrap_or_else(|| "192.168.8.206".to_string());

    // 3) GET 登录页，解析隐藏字段；页面里的明文才是真值
    let (page_url, page_text, fields) = match fetch_login_page(client, &intercept_url) {
        Ok(v) => v,
        Err(e) => return Err(LoginResult::NetworkError(format!("GET 登录页失败: {e}"))),
    };
    tracing::info!(
        "登录准备：拦截地址={intercept_url} 门户={portal_origin} 登录页={page_url} 解析字段数={}",
        fields.len()
    );

    let mac = fields.get("mac").cloned().filter(|s| !s.is_empty()).unwrap_or_else(local_mac);
    let local_ip = local_ip_to(&portal_host);
    // 内嵌认证入口里的 userip 是网关按“当时的 IP”算的密串，换 IP 后就对不上了，
    // 这条日志是排查「明明地址对却登录失败」的第一现场
    if let Some(page_ip) = fields.get("userIp").filter(|s| !s.is_empty()) {
        if !local_ip.is_empty() && page_ip != &local_ip {
            tracing::warn!(
                "登录页的 userIp={page_ip} 与本机当前 IP={local_ip} 不一致，内嵌认证入口可能已失效"
            );
        }
    }
    let user_ip_page = fields
        .get("userIp")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    // #37/#41：登录页里写的是「网关当时按那一台设备/上一次会话算出来的 IP」，
    // 拿它去认证等于替别的设备上线——门户要么回「访问出错」，要么把会话绑到错的 IP 上，
    // 表现为本机实际没网。所以只要跟本机当前 IP 不一致，就一律改用本机自己的 IP。
    let local_now = local_ip_to(&portal_host);
    let user_ip = if !user_ip_page.is_empty() && !local_now.is_empty() && user_ip_page != local_now
    {
        tracing::warn!(
            "登录页 userIp={user_ip_page} 与本机 IP={local_now} 不一致：本次认证改用本机 IP（#37/#41）"
        );
        local_now
    } else if !user_ip_page.is_empty() {
        user_ip_page.clone()
    } else {
        local_now
    };
    // 4) 页面拿不到的静态参数，退回上次登录成功时缓存的值。
    //    网关吞掉探针正文、门户只回框架页时，这些值是唯一还能用的线索。
    let cached = params.auth_cache.clone().unwrap_or_default();
    let cached_of = |key: &str| cached.get(key).cloned().filter(|s| !s.is_empty());
    let builtin_of = |key: &str| {
        DEFAULT_AUTH_FIELDS
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| (*v).to_string())
    };
    // 取值顺序：页面 > 上次登录成功缓存 > 内嵌常量
    let pick = |page: &HashMap<String, String>, key: &str| {
        page.get(key)
            .cloned()
            .filter(|s| !s.is_empty())
            .or_else(|| cached_of(key))
            .or_else(|| builtin_of(key))
    };

    let nas_ip = pick(&fields, "nasIp").unwrap_or_default();
    let port = pick(&fields, "port").unwrap_or_else(|| "7".to_string());
    let vid = pick(&fields, "vid").unwrap_or_else(|| "0".to_string());
    let exponent = pick(&fields, "exponent").unwrap_or_else(|| "10001".to_string());
    let module = match pick(&fields, "module") {
        Some(m) => {
            if !fields.get("module").map(|v| !v.is_empty()).unwrap_or(false) {
                tracing::warn!("登录页没有 module，改用缓存/内嵌的认证参数继续");
            }
            m
        }
        None => return Err(LoginResult::MissingModule),
    };

    // 页面给的 encryptIp 先留着，回退时用；拦截 URL 上的 userip 是混淆串，只能当最后一档
    let encrypt_ip_page = fields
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

    // 实测（tools/smp-plain-ip-test.py）：门户接受 encryptIp 直接填明文 IP，
    // 也就是说那个网关侧的密串不是必须的。明文更好——换 IP、换网段都不会失配，
    // 也不用再指望登录页能解析出 encryptIp。真正的明文值在拼 body 时按 userIp 取。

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

    // 页面给了值的字段一律以页面为准，只补空缺。
    // 以前这里把 sccpTimestamp / findPswUrl 按本地算出来硬覆盖，等于改了服务端
    // 会话里的那几个值，锐捷 SMP 直接回「系统提示 / 访问出错!」。
    // 正常流程固定 preLogin（页面 authSubmit 也是这么写的）；排查期可用
    // SIMPLELOGIN_KIND 覆盖，A/B 试不同取值不必重新编译
    let kind = std::env::var("SIMPLELOGIN_KIND").unwrap_or_else(|_| "preLogin".to_string());
    if kind != "preLogin" {
        tracing::warn!("按 SIMPLELOGIN_KIND 覆盖 kind={kind}");
    }
    body.insert("kind".to_string(), kind);
    fill_if_empty(&mut body, "mac", &mac);
    fill_if_empty(&mut body, "port", &port);
    fill_if_empty(&mut body, "vid", &vid);
    // 这里要覆盖而不是补空：页面的值可能就是那个错的 IP（见上面 user_ip 的判定）
    if body.get("userIp").map(|v| v.is_empty()).unwrap_or(true) {
        body.insert("userIp".to_string(), user_ip.clone());
    } else if body.get("userIp").cloned().unwrap_or_default() != user_ip && !user_ip.is_empty() {
        body.insert("userIp".to_string(), user_ip.clone());
    }
    fill_if_empty(&mut body, "nasIp", &nas_ip);
    fill_if_empty(&mut body, "exponent", &exponent);
    fill_if_empty(&mut body, "module", &module);
    // 这里必须覆盖而不是补空：页面原本给的是密串，要换成明文 IP。
    // 取表单里最终的 userIp（页面给了就按页面），保证两个字段指向同一个地址
    let plain_ip = body.get("userIp").cloned().unwrap_or_default();
    let encrypt_ip = if plain_ip.is_empty() {
        encrypt_ip_page.clone()
    } else {
        plain_ip
    };
    body.insert("encryptIp".to_string(), encrypt_ip);
    fill_if_empty(&mut body, "sccpServerIp", &sccp_server_ip);
    fill_if_empty(&mut body, "sccpTimestamp", &now.to_string());
    fill_if_empty(
        &mut body,
        "findPswUrl",
        &format!("./passwordprotectionservlet?kind=toFindPasswordPage&userIp={user_ip}"),
    );
    body.insert("userId".to_string(), params.username.clone());

    tracing::info!(
        "encryptIp 用的是{}：userIp={} 页面密串={}字",
        if body.get("encryptIp") == Some(&encrypt_ip_page) {
            "页面密串"
        } else {
            "明文 IP"
        },
        body.get("userIp").cloned().unwrap_or_default(),
        encrypt_ip_page.chars().count()
    );

    // 5) 验证码：门户要求时先拉一张图，交给用户识别
    let needs_captcha = page_needs_captcha(&page_text);
    let captcha_src = page_captcha_src(&page_text).unwrap_or_else(|| "./validcode".to_string());
    let captcha_url = Url::parse(&page_url)
        .ok()
        .and_then(|base| base.join(&captcha_src).ok())
        .or_else(|| {
            Url::parse(&portal_origin)
                .ok()
                .and_then(|base| base.join(&captcha_src).ok())
        })
        .map(|u| u.to_string());

    let captcha_image = if needs_captcha {
        match captcha_url.as_deref() {
            Some(url) => match fetch_captcha_bytes(client, url) {
                Ok(bytes) => Some(bytes),
                Err(e) => {
                    tracing::warn!("拉取验证码失败: {e}");
                    None
                }
            },
            None => None,
        }
    } else {
        None
    };

    if needs_captcha {
        tracing::info!("门户要求验证码，登录转人工输入");
    }

    Ok(LoginPrepared {
        intercept_url,
        portal_origin,
        page_fields: fields,
        body,
        module,
        exponent,
        mac,
        user_ip,
        user_ip_page,
        encrypt_ip_page,
        needs_captcha,
        captcha_image,
        captcha_url,
    })
}

/// 从成功页文字里抠出「当前账号在线数：N」（抠不到返回 None）
fn online_count_of(visible: &str) -> Option<u32> {
    static COUNT_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:当前账号)?在线数[：: ]*\s*(\d+)").unwrap()
    });
    COUNT_RE
        .captures(visible)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<u32>().ok())
}

/// 失败页常常被压成一大段文字，只挑出关键那一句，避免提示框糊一大坨
fn failure_reason(title: &str, visible: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "验证码错误", "验证码", "密码错误", "用户名不存在", "已欠费", "被锁定", "失败", "错误",
        "出错", "非法", "超时", "已过期", "会话",
    ];

    let chars: Vec<char> = visible.chars().collect();
    let total = chars.len();

    for kw in KEYWORDS {
        if let Some(pos) = visible.find(kw) {
            let cpos = visible[..pos].chars().count();
            let start = cpos.saturating_sub(8);
            let end = (cpos + kw.chars().count() + 24).min(total);
            let snippet: String = chars[start..end].iter().collect();
            let snippet = snippet.trim();
            if !snippet.is_empty() {
                return with_hint(snippet);
            }
        }
    }

    // 没有关键词命中时，正文本身比特有标题有用得多：
    // 以前这里先返回 <title>，于是整页只有 <title>RG-SMP 安全管理平台</title> 时，
    // 提示框就只剩“RG-SMP 安全管理平台”，完全看不出发生了什么。
    let fallback: String = chars.iter().take(60).collect();
    let fallback = fallback.trim();
    if !fallback.is_empty() {
        return with_hint(fallback);
    }

    title.trim().to_string()
}

/// 给几种门户通用异常页补一句人话，避免用户只能看到“访问出错!”
fn with_hint(snippet: &str) -> String {
    if snippet.contains("访问出错") {
        return format!("{snippet}（门户异常页：多为账号或会话参数与门户不匹配，先确认账号是否正确）");
    }
    snippet.to_string()
}

/// 提交一次认证请求：POST 到门户的 commonauth，返回状态码与已解码的正文
fn post_auth(
    client: &Client,
    prepared: &LoginPrepared,
    body: &HashMap<String, String>,
) -> Result<(reqwest::StatusCode, String), String> {
    let post_url = format!("{}{}", prepared.portal_origin, AUTH_PATH);
    let resp = client
        .post(&post_url)
        .header("Referer", &prepared.intercept_url)
        .header("Origin", &prepared.portal_origin)
        .form(body)
        .send()
        .map_err(|e| format!("POST 登录失败: {e}"))?;

    let ct = content_type_of(&resp);
    let status = resp.status();
    let bytes = resp.bytes().map_err(|e| format!("读取响应失败: {e}"))?;
    Ok((status, decode_body(&bytes, ct.as_deref())))
}

/// 把要提交的表单写进 debug 日志：密码打码、超长值截断，
/// 这样能和浏览器 F12 抓到的请求逐项对照，又不至于把日志撑爆
fn log_form(tag: &str, body: &HashMap<String, String>) {
    let mut pairs: Vec<(String, String)> = body
        .iter()
        .map(|(k, v)| {
            let shown = if k == "password" {
                "***".to_string()
            } else if v.chars().count() > 96 {
                let head: String = v.chars().take(96).collect();
                format!("{head}…(共{}字)", v.chars().count())
            } else {
                v.clone()
            };
            (k.clone(), shown)
        })
        .collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    tracing::debug!("{tag}表单 {} 项: {pairs:?}", pairs.len());
}

/// 记录一次认证响应：控制台只给可见文字，完整 HTML 另存到日志目录
fn log_response(stage: u8, status: reqwest::StatusCode, text: &str) {
    let visible = extract_visible_text(text);
    let preview: String = visible.trim().chars().take(300).collect();
    tracing::info!(
        "登录第{stage}跳响应 {status}：正文{}字，可见文字={}",
        text.chars().count(),
        if preview.is_empty() { "（无）".to_string() } else { preview }
    );
    if let Some(path) = dump_response(stage, text) {
        tracing::info!("登录第{stage}跳响应全文已保存: {}", path.display());
    }
}

/// 响应全文落盘（`%APPDATA%\SimpleLogin\logs\login_stageN.html`，每次覆盖）
///
/// 门户的错误提示藏在 body 深处，只截前 600 字全是 `<head>` 的 CSS/JS，
/// 看不到任何有用信息——所以完整存一份，浏览器直接打开就能看。
fn dump_response(stage: u8, text: &str) -> Option<std::path::PathBuf> {
    // client 属于 lib crate，logger 模块只声明在 bin 里（`src/main.rs`），
    // 这里不能写 crate::logger，CI 上单独编译 lib 会直接报 E0433
    let dir = crate::paths::data_dir().join("logs");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("login_stage{stage}.html"));
    let body = format!("<meta charset=\"utf-8\">\n{text}");
    std::fs::write(&path, body.as_bytes()).ok()?;
    Some(path)
}

/// 网络是否已经放行：探针不再被拦截 = 真正上线
///
/// 页面文字判据太脆（同一套 `RG-SMP` 模板既渲染“成功”也渲染“失败”，
/// 还有“访问出错!”这种和登录结果无关的异常页），所以成败最终看这一条。
fn network_online() -> bool {
    match get_intercept_url() {
        Ok(None) => true,
        Ok(Some(url)) => {
            tracing::info!("登录后探针仍被拦截: {url}");
            false
        }
        Err(e) => {
            tracing::warn!("登录后探针失败: {e}");
            false
        }
    }
}

/// 页面是否明确写着失败（写了就别再往下一跳折腾，直接把原话抛给用户）
fn page_says_failure(html: &str) -> bool {
    const WORDS: &[&str] = &["失败", "错误", "出错", "不存在", "已锁定", "已欠费"];
    let visible = extract_visible_text(html);
    WORDS.iter().any(|w| visible.contains(w))
}

/// 识别“认证中间页”，返回**这一页自己要提交的隐藏域**
///
/// 中间页已经是独立的表单（表单页才有非空 `module`），第二跳该提交的是它自带的
/// 隐藏域，而不是把上一跳的整张表单重发一遍——照第一跳原样重发，锐捷 SMP 会直接
/// 回一张“系统提示 / 访问出错!”。
fn second_stage_body(html: &str) -> Option<HashMap<String, String>> {
    static AUTO_SUBMIT_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)(document\.[A-Za-z0-9_$]+\.submit\s*\(|window\.location\.(href|replace)|location\.href\s*=\s*["'])"#,
        )
        .unwrap()
    });

    let fields = parse_hidden_fields(html);

    // 非空 module = 登录表单页，不是中间页
    if fields.get("module").map(|m| !m.is_empty()).unwrap_or(false) {
        return None;
    }
    if fields.is_empty() || !html.contains("commonauth") {
        return None;
    }
    if !AUTO_SUBMIT_RE.is_match(html) {
        return None;
    }

    let mut body = fields;
    let kind = body.get("kind").cloned().unwrap_or_default();
    if kind.is_empty() || kind.eq_ignore_ascii_case("preLogin") {
        body.insert("kind".to_string(), "login".to_string());
    }
    Some(body)
}

/// 登录第二阶段：RSA 加密密码，连同验证码一起 POST
///
/// `prepared` 必须来自 `prepare_login`，并用同一个 `Client` 提交，
/// 否则 cookie 会话对不上，验证码一定失效。
pub fn submit_login(
    client: &Client,
    prepared: &LoginPrepared,
    password: &str,
    secret_format: SecretFormat,
    validcode: Option<&str>,
) -> LoginResult {
    submit_login_with_encrypt_ip(client, prepared, password, secret_format, validcode, None)
}

/// 同上，但可以临时换掉 `encryptIp`（明文试不通时回退成页面给的密串）
fn submit_login_with_encrypt_ip(
    client: &Client,
    prepared: &LoginPrepared,
    password: &str,
    secret_format: SecretFormat,
    validcode: Option<&str>,
    encrypt_ip: Option<&str>,
) -> LoginResult {
    submit_login_with_overrides(
        client,
        prepared,
        password,
        secret_format,
        validcode,
        encrypt_ip,
        None,
    )
}

/// 同上，但可以同时临时换掉 `userIp` / `encryptIp`（门户不认本机 IP 时的回退路径）
fn submit_login_with_overrides(
    client: &Client,
    prepared: &LoginPrepared,
    password: &str,
    secret_format: SecretFormat,
    validcode: Option<&str>,
    encrypt_ip: Option<&str>,
    user_ip: Option<&str>,
) -> LoginResult {
    let mut body = prepared.body.clone();
    if let Some(ip) = user_ip {
        body.insert("userIp".to_string(), ip.to_string());
    }
    if let Some(ip) = encrypt_ip {
        body.insert("encryptIp".to_string(), ip.to_string());
    }

    // 加密密码：用这次真正提交的 userIp（被覆盖时不能还拿默认那份算）
    let effective_ip = body
        .get("userIp")
        .cloned()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| prepared.user_ip.clone());
    let secret = build_secret(password, secret_format, &prepared.mac, &effective_ip);
    let cipher = rsa_encrypt(&secret, &prepared.exponent, &prepared.module);
    tracing::info!(
        "密码明文长度={} 格式={secret_format:?} 密文长度={} 密文前缀={}",
        secret.len(),
        cipher.len(),
        cipher.chars().take(16).collect::<String>()
    );
    body.insert("password".to_string(), cipher);

    // 验证码由用户填写
    if let Some(code) = validcode {
        let code = code.trim();
        if !code.is_empty() {
            body.insert("validcode".to_string(), code.to_string());
        }
    }

    tracing::info!(
        "提交登录：POST {}{} 带验证码={}",
        prepared.portal_origin,
        AUTH_PATH,
        body.get("validcode").map(|c| !c.is_empty()).unwrap_or(false)
    );
    log_form("提交登录", &body);

    // 和登录页原始字段逐项对比：把我们改动/新增的地方单独列出来
    {
        let mut changed: Vec<String> = Vec::new();
        for (k, v) in &body {
            let shown = if v.chars().count() > 40 {
                format!("{}…({}字)", v.chars().take(40).collect::<String>(), v.chars().count())
            } else {
                v.clone()
            };
            match prepared.page_fields.get(k) {
                Some(orig) if orig == v => {}
                Some(orig) => changed.push(format!("{k}: {orig:?} -> {shown:?}")),
                None => changed.push(format!("{k}: 新增 {shown:?}")),
            }
        }
        changed.sort();
        tracing::info!("相对登录页改动 {} 处: {changed:?}", changed.len());
    }

    let (status, text) = match post_auth(client, prepared, &body) {
        Ok(v) => v,
        Err(e) => return LoginResult::NetworkError(e),
    };
    log_response(1, status, &text);

    // 页面明确写着失败就直接收工；否则先探一次网络，放行了就不用再折腾下一跳
    let mut resp_text = text;
    let mut online = false;
    if !page_says_failure(&resp_text) {
        online = network_online();
        if !online {
            if let Some(next_body) = second_stage_body(&resp_text) {
                tracing::info!("认证返回中间页，按二次提交继续（只发该页自带的隐藏域）");
                log_form("二次提交", &next_body);
                match post_auth(client, prepared, &next_body) {
                    Ok((s, t)) => {
                        log_response(2, s, &t);
                        resp_text = t;
                        online = network_online();
                    }
                    Err(e) => return LoginResult::NetworkError(format!("二次提交失败: {e}")),
                }
            }
        }
    }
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

    // 最终判据：网络放行优先，其次才看页面是否自称成功
    tracing::info!(
        "登录判定：title={title:?} 页面自称成功={ok} 命中失败词={has_bad} 网络已放行={online}"
    );

    if online || (ok && !has_bad) {
        let online_fields = parse_hidden_fields(&resp_text);
        // 成功页会写「当前账号在线数：2」（#37）：同一账号在别的设备上也认证着，
        // 两边会互相顶下线，界面得提示一句，不然用户只会看到"莫名其妙掉线"
        let online_count = online_count_of(&visible);
        if let Some(n) = online_count {
            tracing::info!("成功页显示该账号在线设备数：{n}（门户给的原文含义：本次登录完成后的账号在线数）");
        }
        LoginResult::Success {
            online_fields,
            visible,
            title,
            portal_origin: prepared.portal_origin.clone(),
            auth_cache: prepared.auth_cache(),
            online_count,
        }
    } else {
        let reason = failure_reason(&title, &visible);
        LoginResult::Failed { title, visible: reason }
    }
}

/// 带 IP 回退的提交（#37/#41）：先按本机当前 IP 明文提交；门户回「访问出错」这类
/// 参数被拒时，依次换成「页面给的 encryptIp 密串」→「页面上的 userIp」，共三档。
///
/// 学校里同一账号可能在别的设备上也认证过，门户页面里带的 userIp 就不是这台机器的，
/// 用它认证等于替别的机器上线：本机实际没网、状态也判成无认证。先把本机 IP 摆在第一档，
/// 老门户只认页面上那份密串时再逐档退回去。
pub fn submit_login_with_fallbacks(
    client: &Client,
    prepared: &LoginPrepared,
    password: &str,
    secret_format: SecretFormat,
    validcode: Option<&str>,
) -> LoginResult {
    // 第 1 档：本机当前 IP 明文
    let mut last = submit_login(client, prepared, password, secret_format, validcode);
    let mut visible = match &last {
        LoginResult::Failed { visible, .. } => visible.clone(),
        _ => return last,
    };
    if !portal_rejected_params(&visible) {
        return last;
    }

    // 第 2 档：页面/拦截地址给的 encryptIp 密串（老门户可能只认这一份）
    let has_cipher = !prepared.encrypt_ip_page.is_empty()
        && prepared.encrypt_ip_page != prepared.user_ip;
    if !has_cipher {
        return last;
    }
    tracing::warn!("明文 encryptIp 被门户拒绝（{visible}），改用页面密串重试一次");
    last = submit_login_with_encrypt_ip(
        client,
        prepared,
        password,
        secret_format,
        validcode,
        Some(&prepared.encrypt_ip_page),
    );
    visible = match &last {
        LoginResult::Failed { visible, .. } => visible.clone(),
        _ => return last,
    };
    if !portal_rejected_params(&visible) {
        return last;
    }

    // 第 3 档：登录页上原本的 userIp（可能是别的设备留下的旧 IP，最后再试一次）
    if prepared.user_ip_page.is_empty() || prepared.user_ip_page == prepared.user_ip {
        return last;
    }
    tracing::warn!(
        "页面密串也被拒绝（{visible}），改用登录页的 userIp={} 再试一次",
        prepared.user_ip_page
    );
    submit_login_with_overrides(
        client,
        prepared,
        password,
        secret_format,
        validcode,
        Some(&prepared.user_ip_page),
        Some(&prepared.user_ip_page),
    )
}

/// 一步到位的登录（自动重连用）：门户要验证码时直接返回 `CaptchaRequired`，
/// 因为自动流程没法替用户看图，只能请用户手动登录一次。
pub fn do_login(client: &Client, params: LoginParams) -> LoginResult {
    let prepared = match prepare_login(client, &params) {
        Ok(p) => p,
        Err(r) => return r,
    };

    // 勾了「绕过验证码」就不在这儿停：直接把请求发出去，让门户自己判（issue #40）
    if prepared.needs_captcha && !params.bypass_captcha {
        return LoginResult::CaptchaRequired {
            message: "门户要求输入验证码，已停止自动登录，请手动完成一次登录".to_string(),
        };
    }
    if prepared.needs_captcha {
        tracing::info!("已启用「绕过验证码」，本次登录不带 validcode 直接提交");
    }

    // 明文 encryptIp 是实测能过的，但别的网段/别的门户版本未必认，
    // 所以统一走「本机 IP 明文 → 页面密串 → 页面 userIp」这条回退链
    submit_login_with_fallbacks(client, &prepared, &params.password, params.secret_format, None)
}

/// 门户把参数当成不合法时的典型回复，用来决定要不要回退 encryptIp
fn portal_rejected_params(visible: &str) -> bool {
    ["访问出错", "系统提示", "会话已过期", "非法", "请求参数"]
        .iter()
        .any(|k| visible.contains(k))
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

pub fn do_logout(
    client: &Client,
    config: &SmpConfig,
    current_status: Option<&AuthStatus>,
) -> LogoutResult {
    // 判据优先沿用界面上的状态：界面显示在线就照在线执行，界面显示离线就直接返回。
    // 以前这里单独再探一次，探针抖一下就跟界面打架，于是出现
    // 「明明显示在线，点下线却提示已经下线」。
    let resolved = match current_status {
        Some(status) => {
            tracing::info!("登出前判断：沿用界面状态 {status:?}");
            status.clone()
        }
        None => do_status(config.portal_origin.as_deref()),
    };

    match &resolved {
        AuthStatus::Offline { intercept_url } => {
            tracing::info!("登出前判断：已经离线（拦截地址 {intercept_url}），无需登出");
            return LogoutResult::AlreadyOffline;
        }
        AuthStatus::Online => {
            tracing::info!("登出前判断：在线，继续走登出流程");
        }
        AuthStatus::Failed(e) => {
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
                let ct = content_type_of(&resp);
                if let Ok(bytes) = resp.bytes() {
                    let text = decode_body(&bytes, ct.as_deref());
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

    let ct = content_type_of(&resp);
    let bytes = match resp.bytes() {
        Ok(b) => b,
        Err(e) => return LogoutResult::NetworkError(format!("读取响应失败: {e}")),
    };
    let text = decode_body(&bytes, ct.as_deref());
    let visible = extract_visible_text(&text);
    {
        let snippet: String = text.chars().take(600).collect();
        tracing::debug!("登出响应: {snippet}");
    }

    // 复探：登出成功后应重新被拦截（同样用 do_status，保持判据一致）
    std::thread::sleep(Duration::from_secs(1));
    match do_status(Some(&portal_origin)) {
        AuthStatus::Offline { .. } => {
            tracing::info!("登出后复探：已被拦截，登出成功");
            LogoutResult::Success
        }
        AuthStatus::Online => {
            tracing::warn!("登出后复探：仍在线，登出未生效");
            LogoutResult::Failed { title: String::new(), visible: failure_reason("", &visible) }
        }
        AuthStatus::Failed(e) => LogoutResult::NetworkError(format!("复探失败: {e}")),
    }
}
