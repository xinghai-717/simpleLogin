//! 环境检测：判断当前网络是不是本校环境
//!
//! 判定方式尽量朴素，只看「连不连得上」：
//!
//! - 填了静态认证链接：先测这个链接的主机，通了就算通过（基础检测）
//! - 没填或没通：再看门户（上次登录缓存的门户地址，没有就用内置地址）
//! - 两边都连不上，说明根本不在本校网里，按「环境异常」处理
//!
//! 只建 TCP 连接，不发请求，几十毫秒就能出结果，也不会被门户的跳转逻辑干扰。

use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// 探测超时。太短在慢网里会误判，太长会把界面拖住（检测在后台线程里跑）
const TIMEOUT: Duration = Duration::from_secs(3);

/// 从 `http://host[:port]/path` 里取出可连接的 `host:port`
fn endpoint(url: &str) -> Option<(String, u16)> {
    let rest = url.trim();
    let rest = rest.split_once("://").map(|(_, r)| r).unwrap_or(rest);
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host_port.is_empty() {
        return None;
    }
    // 去掉 URL 里可能带的 user:pass@
    let host_port = host_port.rsplit('@').next().unwrap_or(host_port);
    if let Some((host, port)) = host_port.rsplit_once(':') {
        if let Ok(port) = port.parse::<u16>() {
            return Some((host.to_string(), port));
        }
    }
    Some((host_port.to_string(), 80))
}

/// 这个 URL 的主机能不能建立 TCP 连接
fn reachable(url: &str) -> bool {
    let Some((host, port)) = endpoint(url) else {
        return false;
    };
    let Ok(addrs) = (host.as_str(), port).to_socket_addrs() else {
        return false;
    };

    let deadline = Instant::now() + TIMEOUT;
    for addr in addrs {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        if TcpStream::connect_timeout(&addr, left).is_ok() {
            return true;
        }
    }
    false
}

/// 当前环境是否可用
///
/// `static_url` 是用户在设置里填的静态认证链接，`portal_origin` 是上次登录缓存的门户地址。
pub fn check(portal_origin: Option<&str>, static_url: Option<&str>) -> bool {
    if let Some(url) = static_url.map(str::trim).filter(|s| !s.is_empty()) {
        if reachable(url) {
            return true;
        }
        tracing::debug!("静态认证链接 {url} 不可达，回退门户检测");
    }

    let portal = portal_origin
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(simple_login::smp::DEFAULT_PORTAL);
    reachable(portal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_parsing() {
        assert_eq!(
            endpoint("http://192.168.8.206/smp/commonauth"),
            Some(("192.168.8.206".to_string(), 80))
        );
        assert_eq!(
            endpoint("https://example.com:8443/x"),
            Some(("example.com".to_string(), 8443))
        );
        assert_eq!(
            endpoint("http://user:pass@10.0.0.1:8080/a/b"),
            Some(("10.0.0.1".to_string(), 8080))
        );
        assert_eq!(endpoint(""), None);
    }

    #[test]
    fn unreachable_host_is_false() {
        // 保留地址，正常情况下连不上
        assert!(!reachable("http://192.0.2.1:9/"));
    }
}
