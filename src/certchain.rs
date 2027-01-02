//! 证书链（v2 授权格式）
//!
//! 替代原来的单密钥授权：每张证书自带一对 Ed25519 公私钥，用*上一级证书的公钥*
//! 验证本级的签名，于是整条链能离线溯源到根证书。签发关系固定为：
//!
//! ```text
//! 根证书(ROOT) ──> 顶级证书(TOP) ──> L3 / L2 / L1
//!                 L3 ──> L2 / L1
//!                 L2 ──> L1
//! ```
//!
//! 同级、越级签发一律判为非法；L3 既可以逐级发 L2，也可以直接发 L1。区间线路：一行一张证书，叶证书在前、根证书在最后。
//!
//! 顺序很重要：解析时只拆 base64 和 JSON，**签名覆盖的是载荷原始字节**，
//! 所以任何重新序列化都会让验签失败，这里一律用 `body` 而不是重新 `to_string`。

use std::collections::HashMap;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

/// 内置根公钥：key id -> base64(32 字节 Ed25519 公钥)。
///
/// 由 `tools/certchain.py root` 生成，对应 `keys/root.key`。根证书被吊销或泄露时，
/// 换掉这一行、发新版即可，老版本继续认老根。
const ROOT_KEYS: &[(&str, &str)] = &[(
    "2026b",
    "aRvAF+/1NzLRhXykwodaNq4gQwE2z1kjHgkdur9uFsE=",
)];

/// 签发关系：某一级允许签发哪些下级
const CHILDREN_ROOT: &[CertLevel] = &[CertLevel::Top];
const CHILDREN_TOP: &[CertLevel] = &[
    CertLevel::L3,
    CertLevel::L2_5,
    CertLevel::L2,
    CertLevel::L1,
];
/// L3 可以逐级发 L2，也可以直接发 L1
const CHILDREN_L3: &[CertLevel] = &[CertLevel::L2_5, CertLevel::L2, CertLevel::L1];
/// L2.5 就是「能签发 L2 的 L2」（issue #39）：能发 L2，也能照 L2 的老规矩发 L1
const CHILDREN_L2_5: &[CertLevel] = &[CertLevel::L2, CertLevel::L1];
const CHILDREN_L2: &[CertLevel] = &[CertLevel::L1];
const CHILDREN_NONE: &[CertLevel] = &[];

/// 证书等级
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertLevel {
    Root,
    Top,
    L3,
    /// 宣传者：可签发 L2，其余与 L2 相同（issue #39）
    L2_5,
    L2,
    L1,
}

impl CertLevel {
    pub fn parse(text: &str) -> Option<CertLevel> {
        match text.trim().to_ascii_uppercase().as_str() {
            "ROOT" => Some(CertLevel::Root),
            "TOP" => Some(CertLevel::Top),
            "L3" | "L3-OWNER" => Some(CertLevel::L3),
            "L2.5" | "L2.5-ISSUEADMIN" | "L25" => Some(CertLevel::L2_5),
            "L2" | "L2-ADMIN" => Some(CertLevel::L2),
            "L1" | "L1-USER" => Some(CertLevel::L1),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            CertLevel::Root => "根证书",
            CertLevel::Top => "顶级证书",
            CertLevel::L3 => "L3-Owner",
            CertLevel::L2_5 => "L2.5-IssueAdmin",
            CertLevel::L2 => "L2-Admin",
            CertLevel::L1 => "L1-User",
        }
    }

    /// 这一级能签发哪些下级
    pub fn children(self) -> &'static [CertLevel] {
        match self {
            CertLevel::Root => CHILDREN_ROOT,
            CertLevel::Top => CHILDREN_TOP,
            CertLevel::L3 => CHILDREN_L3,
            CertLevel::L2_5 => CHILDREN_L2_5,
            CertLevel::L2 => CHILDREN_L2,
            CertLevel::L1 => CHILDREN_NONE,
        }
    }

    /// 映射到界面上的授权等级（根/顶级没有对应等级）
    pub fn license_level(self) -> Option<crate::license::Level> {
        match self {
            CertLevel::L3 => Some(crate::license::Level::L3Owner),
            CertLevel::L2_5 => Some(crate::license::Level::L2_5IssueAdmin),
            CertLevel::L2 => Some(crate::license::Level::L2Admin),
            CertLevel::L1 => Some(crate::license::Level::L1User),
            _ => None,
        }
    }
}

/// 证书载荷（字段名与签发工具输出逐字对应，别改名）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CertPayload {
    pub v: u32,
    pub kid: String,
    pub serial: String,
    pub subject: String,
    pub issuer: String,
    #[serde(default)]
    pub issuer_serial: Option<String>,
    pub pubkey: String,
    pub level: String,
    #[serde(default)]
    pub note: String,
    pub iat: i64,
    #[serde(default)]
    pub exp: Option<i64>,
    #[serde(default)]
    pub max_depth: Option<i32>,
}

impl CertPayload {
    pub fn level(&self) -> Option<CertLevel> {
        CertLevel::parse(&self.level)
    }

    pub fn is_expired(&self, now: i64) -> bool {
        self.exp.is_some_and(|ts| ts <= now)
    }
}

/// 一张解析好的证书
#[derive(Debug, Clone)]
pub struct Cert {
    pub payload: CertPayload,
    /// 原始载荷字节，验签用这个
    pub body: Vec<u8>,
    pub sig: Vec<u8>,
    /// 原始那一行，写回文件时原样保留
    pub raw: String,
}

impl Cert {
    /// 签名行的 base64，黑名单按这个匹配
    pub fn sig_b64(&self) -> String {
        STANDARD.encode(&self.sig)
    }
}

/// 拆一行证书
fn parse_one(line: &str) -> Result<Cert, String> {
    let text = line.trim();
    let (payload_b64, sig_b64) = text
        .split_once('.')
        .ok_or_else(|| "证书格式不对，应为 <载荷>.<签名>".to_string())?;

    let body = STANDARD
        .decode(payload_b64.trim())
        .map_err(|_| "证书载荷不是合法的 base64".to_string())?;
    let sig = STANDARD
        .decode(sig_b64.trim())
        .map_err(|_| "证书签名不是合法的 base64".to_string())?;

    // 先看版本：v1 是老的单密钥授权，给一句能看懂的话
    let value: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("证书载荷解析失败: {e}"))?;
    match value.get("v").and_then(|v| v.as_u64()) {
        Some(2) => {}
        Some(1) => {
            return Err("这是老的单密钥授权，v2 起只认证书链，请重新签发".to_string())
        }
        Some(other) => return Err(format!("不支持的证书版本 {other}")),
        None => return Err("证书缺少版本字段".to_string()),
    }

    let payload: CertPayload =
        serde_json::from_value(value).map_err(|e| format!("证书字段不完整: {e}"))?;

    Ok(Cert {
        payload,
        body,
        sig,
        raw: text.to_string(),
    })
}

/// 解析整条链（叶在前、根在后）
pub fn parse_chain(text: &str) -> Result<Vec<Cert>, String> {
    let mut certs = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        // 第一行可能是防跳级绑定行，它不是证书
        if is_bind_line(trimmed) {
            continue;
        }
        certs.push(parse_one(trimmed)?);
    }
    if certs.is_empty() {
        return Err("没有找到任何证书".to_string());
    }
    Ok(certs)
}

fn key_from_b64(b64: &str) -> Result<VerifyingKey, String> {
    let bytes = STANDARD
        .decode(b64.trim())
        .map_err(|_| "公钥不是合法的 base64".to_string())?;
    let array: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "公钥长度不对（应为 32 字节）".to_string())?;
    VerifyingKey::from_bytes(&array).map_err(|e| format!("公钥无效: {e}"))
}

fn verify_sig(pub_b64: &str, body: &[u8], sig: &[u8]) -> Result<(), String> {
    let key = key_from_b64(pub_b64)?;
    let array: [u8; 64] = sig
        .try_into()
        .map_err(|_| "签名长度不对（应为 64 字节）".to_string())?;
    key.verify(body, &Signature::from_bytes(&array))
        .map_err(|_| "签名验证失败，证书可能被改过".to_string())
}

/// 防跳级绑定行：签在 `SimpleLogin-Bind:v2:<kid>:<叶序列号>:<整条链的序列号>`
const BIND_PREFIX: &str = "SimpleLogin-Bind:v2:";

/// 一行绑定行。用叶证书的私钥签，所以只有真正的叶证书持有者能生成
#[derive(Debug, Clone)]
pub struct ChainBind {
    pub kid: String,
    pub leaf: String,
    pub serials: String,
    pub sig: Vec<u8>,
}

/// 这一行的载荷里 `type` 是不是 `bind`
fn is_bind_line(line: &str) -> bool {
    let Some((payload_b64, _)) = line.split_once('.') else {
        return false;
    };
    let Ok(body) = STANDARD.decode(payload_b64.trim()) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&body) else {
        return false;
    };
    value.get("type").and_then(|t| t.as_str()) == Some("bind")
}

/// 取出授权文本的第一条有效行，若它是绑定行就解析出来
pub fn parse_bind(text: &str) -> Result<Option<ChainBind>, String> {
    let Some(line) = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
    else {
        return Ok(None);
    };
    if !is_bind_line(line) {
        return Ok(None);
    }

    let (payload_b64, sig_b64) = line
        .split_once('.')
        .ok_or_else(|| "绑定行格式不对，应为 <载荷>.<签名>".to_string())?;
    let body = STANDARD
        .decode(payload_b64.trim())
        .map_err(|_| "绑定行载荷不是合法的 base64".to_string())?;
    let sig = STANDARD
        .decode(sig_b64.trim())
        .map_err(|_| "绑定行签名不是合法的 base64".to_string())?;
    let value: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("绑定行载荷解析失败: {e}"))?;

    let field = |name: &str| -> String {
        value
            .get(name)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    Ok(Some(ChainBind {
        kid: field("kid"),
        leaf: field("leaf"),
        serials: field("serials"),
        sig,
    }))
}

/// 校验绑定行与这条链是否互相吻合
///
/// 拦截的是「把 .lc 最上面那张证书删掉，直接把上级的链当自己的用」这种提权：
/// 删掉叶证书后文件里没有能验过的绑定行（签名要用叶私钥，攻击者拿不到）。
pub fn verify_bind(bind: &ChainBind, certs: &[Cert]) -> Result<(), String> {
    let leaf = certs
        .first()
        .ok_or_else(|| "没有找到任何证书".to_string())?;

    if bind.kid != leaf.payload.kid {
        return Err(format!(
            "绑定行的证书编号是 {}，本软件只认 {}",
            bind.kid, leaf.payload.kid
        ));
    }
    if bind.leaf != leaf.payload.serial {
        return Err(format!(
            "绑定行声明的叶证书是 {}，但文件第一张是 {}（文件被裁剪过？）",
            bind.leaf, leaf.payload.serial
        ));
    }

    let serials = certs
        .iter()
        .map(|c| c.payload.serial.as_str())
        .collect::<Vec<_>>()
        .join(",");
    if bind.serials != serials {
        return Err("绑定行记录的证书顺序与文件内容不一致（文件被改过？）".to_string());
    }

    let message = format!("{BIND_PREFIX}{}:{}:{}", bind.kid, bind.leaf, bind.serials);
    verify_sig(&leaf.payload.pubkey, message.as_bytes(), &bind.sig)
        .map_err(|_| "绑定行签名校验失败：只有叶证书的私钥才能生成这一行".to_string())
}

/// 按内置根公钥校验整条链
pub fn verify_chain(certs: &[Cert]) -> Result<(), String> {
    let root = certs.last().ok_or_else(|| "没有找到任何证书".to_string())?;
    let kid = root.payload.kid.as_str();
    let key_b64 = ROOT_KEYS
        .iter()
        .find(|(k, _)| *k == kid)
        .map(|(_, v)| *v)
        .ok_or_else(|| format!("未知的根证书编号 {kid}"))?;
    verify_chain_with(certs, key_b64)
}

/// 指定根公钥校验整条链（单测和「换根预览」用）
pub fn verify_chain_with(certs: &[Cert], root_key_b64: &str) -> Result<(), String> {
    let now = crate::license::now_unix();

    let root = certs.last().ok_or_else(|| "没有找到任何证书".to_string())?;
    if root.payload.level() != Some(CertLevel::Root) {
        return Err("链的最后一张必须是根证书".to_string());
    }
    // 根证书自签，用自己的公钥验；同时确认它就是客户端内置的那把
    let root_pub = key_from_b64(&root.payload.pubkey)?;
    if root_pub != key_from_b64(root_key_b64)? {
        return Err("根证书的公钥与客户端内置的不一致".to_string());
    }
    verify_sig(&root.payload.pubkey, &root.body, &root.sig)
        .map_err(|_| "根证书自签名校验失败".to_string())?;

    for cert in certs {
        cert.payload
            .level()
            .ok_or_else(|| format!("未知的证书等级 {}", cert.payload.level))?;
        if cert.payload.is_expired(now) {
            return Err(format!(
                "{} 的证书已于 {} 过期",
                cert.payload.subject,
                cert.payload
                    .exp
                    .map(crate::license::format_time)
                    .unwrap_or_default()
            ));
        }
    }

    for idx in (1..certs.len()).rev() {
        let child = &certs[idx - 1];
        let parent = &certs[idx];
        let cp = &child.payload;
        let pp = &parent.payload;

        let child_level = cp.level().ok_or_else(|| "未知的证书等级".to_string())?;
        let parent_level = pp.level().ok_or_else(|| "未知的证书等级".to_string())?;

        if cp.issuer_serial.as_deref() != Some(pp.serial.as_str()) {
            return Err(format!(
                "{} 的上级编号对不上：载荷写的是 {}，父证书是 {}",
                cp.subject,
                cp.issuer_serial.as_deref().unwrap_or("(空)"),
                pp.serial
            ));
        }

        verify_sig(&pp.pubkey, &child.body, &child.sig).map_err(|_| {
            format!("{} 的签名无法用 {} 的公钥验证", cp.subject, pp.subject)
        })?;

        if !parent_level.children().contains(&child_level) {
            let allowed: Vec<&str> = parent_level.children().iter().map(|l| l.code()).collect();
            return Err(format!(
                "{} 不能签发 {}（允许：{}）",
                parent_level.code(),
                child_level.code(),
                if allowed.is_empty() {
                    "无".to_string()
                } else {
                    allowed.join("、")
                }
            ));
        }

        // 有效期不能超过上级
        if let Some(parent_exp) = pp.exp {
            if cp.exp.is_none_or(|e| e > parent_exp) {
                return Err(format!(
                    "{} 的有效期超过上级 {}，最长只能到 {}",
                    cp.subject,
                    pp.subject,
                    crate::license::format_time(parent_exp)
                ));
            }
        }

        // 剩余可签发层数只能递减
        if let Some(pdepth) = pp.max_depth {
            if pdepth <= 0 {
                return Err(format!("{} 已用尽签发层数，不能再签下级", pp.subject));
            }
            if let Some(cdepth) = cp.max_depth {
                if cdepth > pdepth - 1 {
                    return Err(format!("{} 的 max_depth 超过了上级剩余额度", cp.subject));
                }
            }
        }
    }

    Ok(())
}

/// 云端黑名单：Key -> 原因。Key 既可能是证书签名（base64），也可能是 serial
#[derive(Debug, Clone, Default)]
pub struct BanList {
    pub entries: HashMap<String, String>,
}

impl BanList {
    /// 解析云端黑名单：`{"code":2,"data":{"Ban_1":{"Reason":"..","Key":".."}}}`
    ///
    /// `Key` 可以填证书签名，也可以填 serial
    pub fn from_json(text: &str) -> Result<BanList, String> {
        #[derive(Deserialize)]
        struct Entry {
            #[serde(rename = "Reason", default)]
            reason: String,
            #[serde(rename = "Key", default)]
            key: String,
        }

        #[derive(Deserialize)]
        struct Body {
            code: i64,
            #[serde(default)]
            data: HashMap<String, Entry>,
        }

        let body: Body =
            serde_json::from_str(text).map_err(|e| format!("黑名单格式不对: {e}"))?;
        if body.code != 2 {
            return Err(format!("黑名单返回码异常: {}", body.code));
        }

        let mut entries = HashMap::new();
        for entry in body.data.into_values() {
            if !entry.key.trim().is_empty() {
                entries.insert(entry.key.trim().to_string(), entry.reason);
            }
        }
        Ok(BanList { entries })
    }

    /// 命中返回原因
    pub fn reason_for(&self, cert: &Cert) -> Option<&str> {
        self.entries
            .get(&cert.sig_b64())
            .or_else(|| self.entries.get(&cert.payload.serial))
            .map(String::as_str)
    }

    /// 链上任何一张被拉黑，就返回它自己和原因
    pub fn first_hit<'a>(&'a self, certs: &'a [Cert]) -> Option<(&'a Cert, &'a str)> {
        certs.iter().find_map(|c| self.reason_for(c).map(|r| (c, r)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn sign_payload(payload: &CertPayload, seed: [u8; 32]) -> (Vec<u8>, Vec<u8>) {
        let body = serde_json::to_vec(payload).unwrap();
        let key = SigningKey::from_bytes(&seed);
        let sig = key.sign(&body).to_bytes().to_vec();
        (body, sig)
    }

    fn make_cert(
        level: CertLevel,
        subject: &str,
        issuer: &str,
        issuer_serial: Option<String>,
        self_pub: &str,
        seed: [u8; 32],
        serial: &str,
        exp: Option<i64>,
        max_depth: Option<i32>,
    ) -> Cert {
        let payload = CertPayload {
            v: 2,
            kid: "2026b".to_string(),
            serial: serial.to_string(),
            subject: subject.to_string(),
            issuer: issuer.to_string(),
            issuer_serial,
            pubkey: self_pub.to_string(),
            level: level.code().to_string(),
            note: String::new(),
            iat: crate::license::now_unix() - 10,
            exp,
            max_depth,
        };
        let (body, sig) = sign_payload(&payload, seed);
        Cert {
            payload,
            body,
            sig,
            raw: String::new(),
        }
    }

    fn pub_of(seed: [u8; 32]) -> String {
        let key = SigningKey::from_bytes(&seed);
        STANDARD.encode(key.verifying_key().to_bytes())
    }

    /// 造一条 根 → 顶级 → L3 → L2 的链；签名各自用自己的私钥，父证书用父私钥签
    fn build_chain(mut mutate: impl FnMut(&mut Vec<Cert>)) -> (Vec<Cert>, String) {
        let root_seed = [1u8; 32];
        let top_seed = [2u8; 32];
        let l3_seed = [3u8; 32];
        let l2_seed = [4u8; 32];

        let root_pub = pub_of(root_seed);
        let root = make_cert(
            CertLevel::Root,
            "星海",
            "星海",
            None,
            &root_pub,
            root_seed,
            "root0001",
            None,
            None,
        );

        let top_pub = pub_of(top_seed);
        // 子证书用父私钥签名，所以签名 seed 传父的
        let top = make_cert(
            CertLevel::Top,
            "Wrh_Top",
            "星海",
            Some("root0001".to_string()),
            &top_pub,
            root_seed,
            "top00001",
            None,
            None,
        );

        let l3_pub = pub_of(l3_seed);
        let l3 = make_cert(
            CertLevel::L3,
            "Bobo",
            "Wrh_Top",
            Some("top00001".to_string()),
            &l3_pub,
            top_seed,
            "l3000001",
            None,
            None,
        );

        let l2_pub = pub_of(l2_seed);
        let l2 = make_cert(
            CertLevel::L2,
            "Liu",
            "Bobo",
            Some("l3000001".to_string()),
            &l2_pub,
            l3_seed,
            "l2000001",
            None,
            None,
        );

        let mut certs = vec![l2, l3, top, root];
        mutate(&mut certs);
        (certs, root_pub)
    }

    #[test]
    fn valid_chain_passes() {
        let (certs, root_pub) = build_chain(|_| {});
        verify_chain_with(&certs, &root_pub).expect("合法的链应该通过");
    }

    #[test]
    fn same_level_is_rejected() {
        // 让 L3 再签一个 L3：签名是合法的，只有签发关系非法
        let (certs, root_pub) = build_chain(|_| {});
        let l3 = certs[1].clone();
        let seed = [3u8; 32];
        let fake = make_cert(
            CertLevel::L3,
            "Fake",
            "Bobo",
            Some(l3.payload.serial.clone()),
            &pub_of(seed),
            seed,
            "fake0001",
            None,
            None,
        );
        let mut chain = vec![fake];
        chain.extend(certs[1..].iter().cloned());
        let err = verify_chain_with(&chain, &root_pub).unwrap_err();
        assert!(err.contains("不能签发"), "实际错误: {err}");
    }

    #[test]
    fn tampered_payload_is_rejected() {
        let (mut certs, root_pub) = build_chain(|_| {});
        certs[0].payload.subject = "Hacker".to_string();
        assert!(verify_chain_with(&certs, &root_pub).is_err());
    }

    #[test]
    fn expired_leaf_is_rejected() {
        let (mut certs, root_pub) = build_chain(|_| {});
        certs[0].payload.exp = Some(crate::license::now_unix() - 1);
        let err = verify_chain_with(&certs, &root_pub).unwrap_err();
        assert!(err.contains("过期"), "实际错误: {err}");
    }

    #[test]
    fn wrong_root_key_is_rejected() {
        let (certs, _) = build_chain(|_| {});
        let other = pub_of([9u8; 32]);
        assert!(verify_chain_with(&certs, &other).is_err());
    }

    #[test]
    fn parse_rejects_v1() {
        let body = br#"{"v":1,"kid":"2026a","feature":"debug"}"#;
        let line = format!("{}.{}", STANDARD.encode(body), STANDARD.encode([0u8; 64]));
        let err = parse_chain(&line).unwrap_err();
        assert!(err.contains("单密钥"), "实际错误: {err}");
    }
}
