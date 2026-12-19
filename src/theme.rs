use eframe::egui;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppTheme {
    System,
    Light,
    Dark,
}

impl AppTheme {
    pub fn get_theme(&self, ctx: &egui::Context) -> egui::Theme {
        match self {
            // Linux 上 winit 上报的系统主题只在启动那一下准，用户在系统里换成亮色
            // 收不到 ThemeChanged 就永远停在旧值，所以优先用自己探测的结果，
            // 探测不到（没有 gsettings / kdeglobals）再退回 winit 给的值
            AppTheme::System => system_theme_fallback()
                .or_else(|| ctx.system_theme())
                .unwrap_or(egui::Theme::Light),
            AppTheme::Light => egui::Theme::Light,
            AppTheme::Dark => egui::Theme::Dark,
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn system_theme_fallback() -> Option<egui::Theme> {
    None
}

/// Linux 上自己去问桌面环境，问出来的结果缓存几秒，
/// 既不用每帧 fork 子进程，用户切了主题也能在一个 TTL 内跟上。
#[cfg(target_os = "linux")]
fn system_theme_fallback() -> Option<egui::Theme> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    const TTL: Duration = Duration::from_secs(3);
    static CACHE: Mutex<Option<(Instant, Option<egui::Theme>)>> = Mutex::new(None);

    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, theme)) = *cache {
        if at.elapsed() < TTL {
            return theme;
        }
    }
    let theme = query_linux_theme();
    *cache = Some((Instant::now(), theme));
    theme
}

#[cfg(target_os = "linux")]
fn query_linux_theme() -> Option<egui::Theme> {
    fn gsettings(args: &[&str]) -> Option<String> {
        let out = std::process::Command::new("gsettings")
            .args(args)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).to_ascii_lowercase())
    }

    // GNOME 42+ 的官方开关
    if let Some(scheme) = gsettings(&["get", "org.gnome.desktop.interface", "color-scheme"]) {
        if scheme.contains("prefer-dark") {
            return Some(egui::Theme::Dark);
        }
        if scheme.contains("prefer-light") {
            return Some(egui::Theme::Light);
        }
    }

    // 老一点的桌面只给了主题名，比如 Adwaita-dark
    if let Some(name) = gsettings(&["get", "org.gnome.desktop.interface", "gtk-theme"]) {
        if name.contains("dark") {
            return Some(egui::Theme::Dark);
        }
        if name.contains("light") {
            return Some(egui::Theme::Light);
        }
    }

    // KDE：配色方案名里带 Dark 就是深色
    if let Some(home) = std::env::var_os("HOME") {
        let path = std::path::Path::new(&home).join(".config/kdeglobals");
        if let Ok(text) = std::fs::read_to_string(path) {
            for line in text.lines() {
                let line = line.trim();
                if let Some(scheme) = line.strip_prefix("ColorScheme=") {
                    let scheme = scheme.to_ascii_lowercase();
                    if scheme.contains("dark") {
                        return Some(egui::Theme::Dark);
                    }
                    if !scheme.is_empty() {
                        return Some(egui::Theme::Light);
                    }
                }
            }
        }
    }

    // 手动指定的 GTK_THEME=Adwaita:dark 也算
    if let Ok(theme) = std::env::var("GTK_THEME") {
        if theme.to_ascii_lowercase().contains("dark") {
            return Some(egui::Theme::Dark);
        }
    }

    None
}
