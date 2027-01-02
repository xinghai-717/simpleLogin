//! 配置与数据目录的解析（issue #38 便携版开关）。
//!
//! 默认老规矩：授权、管理员账户、缓存、日志都放在系统数据目录下的
//! `SimpleLogin` 里，`smp.toml` 放在项目配置目录里。
//!
//! 便携模式（用户勾了「配置文件存储在软件目录」）则把这两处都挪到**软件所在目录**，
//! 整个软件就是「exe + 同目录的配置/日志」，拷走一盘就能直接用，不再往 AppData 写东西。
//!
//! 开关本身必须放在系统数据目录下：启动时还不知道该用哪个目录，只能先按它判。

use std::path::{Path, PathBuf};

/// 开关文件名，固定放在系统数据目录的 `SimpleLogin` 下
const SWITCH_FILE: &str = "Config_Switch.json";

/// 便携模式下需要在软件目录里存的东西（只认这份名单：软件目录里还有 exe 和 dll，
/// 不能拿目录里的全部文件去搬）
const PORTABLE_FILES: &[&str] = &[
    "license.lc",
    "license.key",
    "license.key.old",
    "license.seen",
    "admin.toml",
    "ban_cache.json",
    "notice_cache.json",
    "update_seq.txt",
];

/// 日志目录名（两处都叫这个）
const LOGS_DIR: &str = "logs";

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct ConfigSwitch {
    /// true = 配置放在软件目录（便携），false = 放在系统数据目录
    #[serde(default)]
    portable: bool,
}

/// 系统数据目录下的 `SimpleLogin`（老位置，也是开关文件的固定位置）
pub fn system_dir() -> PathBuf {
    directories::BaseDirs::new()
        .map(|d| d.data_dir().join("SimpleLogin"))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 开关文件路径
fn switch_path() -> PathBuf {
    system_dir().join(SWITCH_FILE)
}

/// 软件所在目录（便携模式就把配置放这儿）
pub fn app_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 现在是不是便携模式
pub fn portable() -> bool {
    std::fs::read_to_string(switch_path())
        .ok()
        .and_then(|text| serde_json::from_str::<ConfigSwitch>(&text).ok())
        .map(|s| s.portable)
        .unwrap_or(false)
}

/// 数据目录：授权、管理员账户、缓存、日志都放这儿
pub fn data_dir() -> PathBuf {
    if portable() { app_dir() } else { system_dir() }
}

/// 老的 `smp.toml` 位置（非便携时用），和 4.0.0 之前一致，不能改：改了老用户的配置就找不到了
fn legacy_config_path() -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "SimpleLogin", "runtime")?;
    Some(dirs.config_dir().join("smp.toml"))
}

/// `smp.toml` 的完整路径
pub fn config_path() -> Option<PathBuf> {
    if portable() {
        return Some(app_dir().join("smp.toml"));
    }
    legacy_config_path()
}

/// 把源目录里的文件搬进目标目录（软失败：单个文件搬不动就记一条 warning 继续）
///
/// 返回成功搬过去的文件名，供界面提示。
fn move_known_files(from: &Path, to: &Path) -> Vec<String> {
    let mut moved = Vec::new();
    if from == to {
        return moved;
    }
    if let Err(e) = std::fs::create_dir_all(to) {
        tracing::warn!("创建目录 {} 失败: {e}", to.display());
        return moved;
    }

    for name in PORTABLE_FILES {
        let src = from.join(name);
        if !src.is_file() {
            continue;
        }
        let dst = to.join(name);
        match std::fs::rename(&src, &dst) {
            Ok(()) => {
                tracing::info!("便携模式迁移：{name} 已搬到 {}", to.display());
                moved.push((*name).to_string());
            }
            // 跨盘时 rename 会失败，退回复制再删
            Err(_) => match std::fs::copy(&src, &dst) {
                Ok(_) => {
                    let _ = std::fs::remove_file(&src);
                    tracing::info!("便携模式迁移：{name} 复制到 {}", to.display());
                    moved.push((*name).to_string());
                }
                Err(e) => tracing::warn!("迁移 {name} 失败: {e}"),
            },
        }
    }

    // 日志目录整个搬（里面是按次启动的 .log 和 login_stageN.html）
    let src_logs = from.join(LOGS_DIR);
    if src_logs.is_dir() {
        let dst_logs = to.join(LOGS_DIR);
        if let Err(e) = std::fs::create_dir_all(&dst_logs) {
            tracing::warn!("创建日志目录失败: {e}");
        } else if let Ok(entries) = std::fs::read_dir(&src_logs) {
            let mut count = 0;
            for entry in entries.flatten() {
                let src = entry.path();
                if !src.is_file() {
                    continue;
                }
                let Some(name) = src.file_name() else { continue };
                let dst = dst_logs.join(name);
                if std::fs::rename(&src, &dst).is_err()
                    && std::fs::copy(&src, &dst).is_ok()
                {
                    let _ = std::fs::remove_file(&src);
                }
                count += 1;
            }
            if count > 0 {
                tracing::info!("便携模式迁移：{count} 个日志文件已搬到 {}", dst_logs.display());
                moved.push(format!("logs（{count} 个文件）"));
            }
        }
    }

    moved
}

/// 打开/关闭便携模式：先确认目标目录可写、再搬文件、最后写开关。返回搬动了哪些东西
pub fn set_portable(on: bool) -> std::io::Result<Vec<String>> {
    let target = if on { app_dir() } else { system_dir() };
    std::fs::create_dir_all(&target)?;

    // 先探一下能不能写：装进 Program Files 的软件目录是只读的，
    // 那种情况下要当场报错，而不是把配置搬一半
    let probe = target.join(".simplelogin-write-test");
    std::fs::write(&probe, b"simplelogin")?;
    let _ = std::fs::remove_file(&probe);

    // smp.toml 单独处理：它不在数据目录里（非便携时在项目配置目录）
    let (old_config, new_config) = if on {
        (legacy_config_path(), Some(app_dir().join("smp.toml")))
    } else {
        (legacy_config_path().map(|_| app_dir().join("smp.toml")), legacy_config_path())
    };
    let mut moved = Vec::new();
    if let (Some(src), Some(dst)) = (old_config, new_config) {
        if src.is_file() && src != dst {
            if let Some(parent) = dst.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::rename(&src, &dst).is_err() && std::fs::copy(&src, &dst).is_ok() {
                let _ = std::fs::remove_file(&src);
            }
            tracing::info!("便携模式迁移：smp.toml 已搬到 {}", dst.display());
            moved.push("smp.toml".to_string());
        }
    }

    let (from, to) = if on {
        (system_dir(), app_dir())
    } else {
        (app_dir(), system_dir())
    };
    moved.extend(move_known_files(&from, &to));

    // 开关最后写：前面任何一步失败都不会让程序指着空目录启动
    let switch = ConfigSwitch { portable: on };
    let text = serde_json::to_string_pretty(&switch)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(switch_path(), text)?;
    tracing::info!("便携模式已{}，配置目录：{}", if on { "开启" } else { "关闭" }, data_dir().display());
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_json_roundtrip() {
        let text = serde_json::to_string(&ConfigSwitch { portable: true }).unwrap();
        let back: ConfigSwitch = serde_json::from_str(&text).unwrap();
        assert!(back.portable);
        // 老文件没有字段时按非便携处理
        let old: ConfigSwitch = serde_json::from_str("{}").unwrap();
        assert!(!old.portable);
    }
}
