//! 检查更新时顺手把本机证书的公开信息上报给 Worker。
//!
//! 只上报公开字段：序列号、主体、签发者、等级、公钥、签名、时间戳。
//! 私钥永远不会离开本机（证书文件里本来也只有公钥和签名）。
//!
//! 上报失败一律静默：这是可观测性，不是功能，不能影响更新检查。

use std::time::Duration;

use simple_login::certchain::Cert;
use simple_login::license::{self, LicenseState};

/// 上报端点。Worker 里对应 POST /cert/report
const REPORT_URL: &str = "https://simplelogin.wrh6.qzz.io/cert/report";

/// 上报一次。调用方在更新检查线程里跑，这里就是阻塞的。
pub fn report_if_licensed() {
    let LicenseState::Valid(license) = license::load() else {
        // 没导入证书、证书过期或被拉黑，都没什么可上报的
        return;
    };

    let certs: Vec<serde_json::Value> = license.chain.iter().map(cert_json).collect();
    if certs.is_empty() {
        return;
    }

    let payload = serde_json::json!({
        "v": 1,
        "app": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "certs": certs,
    });

    let client = match reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent(concat!("SimpleLogin/", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::debug!("证书上报客户端创建失败: {e}");
            return;
        }
    };

    // reqwest 没开 json feature，自己序列化后按原始字节发，省一个依赖特性
    let body = match serde_json::to_vec(&payload) {
        Ok(b) => b,
        Err(e) => {
            tracing::debug!("证书上报序列化失败: {e}");
            return;
        }
    };

    match client
        .post(REPORT_URL)
        .header("content-type", "application/json")
        .body(body)
        .send()
        .and_then(|r| r.error_for_status())
    {
        Ok(_) => tracing::info!("证书公开信息已上报（{} 张）", payload["certs"].as_array().map_or(0, |a| a.len())),
        Err(e) => tracing::debug!("证书上报失败（忽略）: {e}"),
    }
}

/// 一张证书的公开字段。字段名跟 Worker 里存储的一致，改这里记得同步改 worker/src/index.js
fn cert_json(cert: &Cert) -> serde_json::Value {
    let p = &cert.payload;
    serde_json::json!({
        "serial": p.serial,
        "subject": p.subject,
        "issuer": p.issuer,
        "issuer_serial": p.issuer_serial,
        "level": p.level,
        "kid": p.kid,
        "pubkey": p.pubkey,
        "iat": p.iat,
        "exp": p.exp,
        "max_depth": p.max_depth,
        "sig": cert.sig_b64(),
    })
}
