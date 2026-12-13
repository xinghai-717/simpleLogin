//! 调试授权签发工具
//!
//! 只在维护者本机用，不随发布包走。
//!
//! ```text
//! cargo run --bin license-gen -- --licensee "某某" --days 90 --note "联调期临时开放"
//! cargo run --bin license-gen -- --licensee "某某"          # 不写 --days 就是永久
//! cargo run --bin license-gen -- --licensee "老师甲" --level L2 --days 30
//! ```
//!
//! 私钥默认读 `keys/license.key`（base64 的 32 字节 Ed25519 种子，已被 .gitignore 排除）。
//! 生成的授权直接打印到标准输出，可以 `--out license.key` 存成文件。

use simple_login::license::{self, Claims, Level};

const KEY_ID_HINT: &str = "keys/license.key";

fn main() {
    let mut licensee: Option<String> = None;
    let mut issuer = "星海".to_string();
    let mut level = Level::L3Owner;
    let mut note = String::new();
    let mut days: Option<i64> = None;
    let mut key_path = KEY_ID_HINT.to_string();
    let mut out: Option<String> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next().unwrap_or_else(|| {
                eprintln!("参数 {arg} 缺少取值");
                std::process::exit(2);
            })
        };
        match arg.as_str() {
            "--licensee" | "-l" => licensee = Some(value()),
            "--issuer" | "-i" => issuer = value(),
            "--level" | "-L" => {
                let raw = value();
                match Level::parse(&raw) {
                    Some(v) => level = v,
                    None => {
                        eprintln!("--level 只认 L1 / L2 / L3（也可写 L1-User / L2-Admin / L3-Owner），收到 {raw}");
                        std::process::exit(2);
                    }
                }
            }
            "--note" | "-n" => note = value(),
            "--days" | "-d" => {
                let raw = value();
                match raw.parse::<i64>() {
                    Ok(v) if v > 0 => days = Some(v),
                    _ => {
                        eprintln!("--days 需要一个正整数，收到 {raw}");
                        std::process::exit(2);
                    }
                }
            }
            "--key" | "-k" => key_path = value(),
            "--out" | "-o" => out = Some(value()),
            "--help" | "-h" => {
                print_usage();
                return;
            }
            other => {
                eprintln!("不认识的参数: {other}");
                print_usage();
                std::process::exit(2);
            }
        }
    }

    let Some(licensee) = licensee else {
        eprintln!("缺少 --licensee，不知道该授权给谁");
        print_usage();
        std::process::exit(2);
    };

    let seed_text = match std::fs::read_to_string(&key_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("读取私钥 {key_path} 失败: {e}");
            std::process::exit(1);
        }
    };
    let seed = match license::decode_seed(&seed_text) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("私钥无效: {e}");
            std::process::exit(1);
        }
    };

    let claims = Claims::new(level, &issuer, &licensee, &note, days);
    let token = match license::sign(&claims, &seed) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("签发失败: {e}");
            std::process::exit(1);
        }
    };

    // 先验一遍，别把签坏的授权发出去
    if let Err(e) = license::verify_text(&token) {
        eprintln!("自检失败，签发结果无法通过验签: {e}");
        std::process::exit(1);
    }

    eprintln!("授权人: {}", claims.issuer);
    eprintln!("被授权人: {}", claims.licensee);
    eprintln!("授权等级: {}（{}）", claims.level_label(), level.description());
    eprintln!(
        "功能: {}（调试模式）",
        claims.feature
    );
    if !claims.note.is_empty() {
        eprintln!("授权信息: {}", claims.note);
    }
    eprintln!(
        "有效期: {}",
        claims
            .exp
            .map(|exp| format!("至 {}", license::format_time(exp)))
            .unwrap_or_else(|| "永久".to_string())
    );

    if let Some(path) = out {
        if let Err(e) = std::fs::write(&path, &token) {
            eprintln!("写入 {path} 失败: {e}");
            std::process::exit(1);
        }
        eprintln!("已写入 {path}");
    }

    println!("{token}");
}

fn print_usage() {
    eprintln!(
        "用法: license-gen --licensee <名字> [--level L1|L2|L3] [--issuer <授权人>] [--note <说明>] \
[--days <天数>] [--key <私钥路径>] [--out <输出文件>]"
    );
    eprintln!("不写 --days 即永久授权，私钥默认 {KEY_ID_HINT}");
}