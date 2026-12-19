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
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// 跑条命令拿 stdout，统一转小写方便匹配
    fn sh(cmd: &str, args: &[&str]) -> Option<String> {
        let out = Command::new(cmd).args(args).output().ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).to_ascii_lowercase())
    }

    fn home_file(rel: &str) -> Option<String> {
        let home = std::env::var_os("HOME")?;
        std::fs::read_to_string(Path::new(&home).join(rel)).ok()
    }

    /// 从 key=value 里取值，跳过不相关的行
    fn ini_get(text: &str, key: &str) -> Option<String> {
        text.lines()
            .filter_map(|line| line.trim().split_once('='))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
            .map(|(_, v)| v.trim().trim_matches('"').to_ascii_lowercase())
            .filter(|v| !v.is_empty())
    }

    /// XFCE 的 xsettings.xml，认 name="ThemeName" 也认扁平的 name="Net/ThemeName"
    fn xml_prop(text: &str, name: &str) -> Option<String> {
        let needle = format!("name=\"{name}\"");
        for line in text.lines() {
            let Some(at) = line.find(&needle) else { continue };
            let rest = &line[at + needle.len()..];
            let Some(at) = rest.find("value=\"") else {
                continue;
            };
            let rest = &rest[at + 7..];
            let Some(end) = rest.find('"') else { continue };
            let value = rest[..end].trim().to_ascii_lowercase();
            if !value.is_empty() {
                return Some(value);
            }
        }
        None
    }

    /// 主题按 CSS 里声明的背景色算亮度：主题名不带 dark/light 字样时靠这个
    fn css_theme(css: &str) -> Option<egui::Theme> {
        let text = css.to_ascii_lowercase();
        for key in [
            "@define-color theme_bg_color",
            "@define-color theme_base_color",
            "@define-color window_bg_color",
        ] {
            let Some(at) = text.find(key) else { continue };
            let rest = &text[at + key.len()..];
            let Some(at) = rest.find('#') else { continue };
            let hex = &rest[at + 1..];
            if hex.len() < 6 || !hex[..6].chars().all(|c| c.is_ascii_hexdigit()) {
                continue;
            }
            let Ok(rgb) = u32::from_str_radix(&hex[..6], 16) else {
                continue;
            };
            let (r, g, b) = ((rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff);
            let luma = (r * 299 + g * 587 + b * 114) / 1000;
            return Some(if luma < 128 {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            });
        }
        None
    }

    fn theme_by_css(name: &str) -> Option<egui::Theme> {
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Some(home) = std::env::var_os("HOME") {
            let home = Path::new(&home);
            roots.push(home.join(".themes").join(name));
            roots.push(home.join(".local/share/themes").join(name));
        }
        roots.push(Path::new("/usr/share/themes").join(name));
        for root in roots {
            for rel in ["gtk-3.0/gtk.css", "gtk-4.0/gtk.css"] {
                let Ok(css) = std::fs::read_to_string(root.join(rel)) else {
                    continue;
                };
                if let Some(theme) = css_theme(&css) {
                    return Some(theme);
                }
            }
        }
        None
    }

    /// SIMPLELOGIN_THEME_DEBUG=1 时把每一步探测结果打到 stderr，只打变化
    fn trace(steps: &[(String, Option<egui::Theme>)]) {
        use std::sync::Mutex;
        if std::env::var_os("SIMPLELOGIN_THEME_DEBUG").is_none() {
            return;
        }
        static LAST: Mutex<String> = Mutex::new(String::new());
        let text = steps
            .iter()
            .map(|(name, theme)| format!("{name}={theme:?}"))
            .collect::<Vec<_>>()
            .join("  ");
        let Ok(mut last) = LAST.lock() else { return };
        if *last == text {
            return;
        }
        eprintln!("[theme] {text}");
        *last = text;
    }

    fn settle(
        steps: &mut Vec<(String, Option<egui::Theme>)>,
        name: impl Into<String>,
        theme: Option<egui::Theme>,
    ) -> Option<egui::Theme> {
        steps.push((name.into(), theme));
        theme
    }

    let mut steps: Vec<(String, Option<egui::Theme>)> = Vec::new();

    // 1) XDG portal 的 color-scheme：GTK4 / libadwaita 真正读的那个值，
    //    GNOME、KDE、sway 都注册了它，比某个桌面的私有开关通用
    let portal = sh(
        "gdbus",
        &[
            "call",
            "--session",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
            "--method",
            "org.freedesktop.portal.Settings.Read",
            "org.freedesktop.appearance",
            "color-scheme",
        ],
    )
    .and_then(|out| {
        if out.contains("uint32 1") {
            Some(egui::Theme::Dark)
        } else if out.contains("uint32 2") {
            Some(egui::Theme::Light)
        } else {
            None
        }
    });
    if let Some(theme) = settle(&mut steps, "portal", portal) {
        trace(&steps);
        return Some(theme);
    }

    // 2) GNOME 42+ 自己的开关
    let scheme_raw = sh(
        "gsettings",
        &["get", "org.gnome.desktop.interface", "color-scheme"],
    );
    let scheme_answered = scheme_raw.is_some();
    let scheme = scheme_raw.as_deref().and_then(|scheme| {
        if scheme.contains("prefer-dark") {
            Some(egui::Theme::Dark)
        } else if scheme.contains("prefer-light") {
            Some(egui::Theme::Light)
        } else {
            None
        }
    });
    if let Some(theme) = settle(&mut steps, "color-scheme", scheme) {
        trace(&steps);
        return Some(theme);
    }

    // 3) 主题名：候选来源全收一遍，再挑里面带 dark/light 线索的那个。
    //    GNOME 走 gsettings，XFCE / i3 / Cinnamon 看 settings.ini 和 xsettings.xml。
    //    注意 XFCE 写的是嵌套结构：Net 下面的 ThemeName，不是扁平的 Net/ThemeName
    let mut names: Vec<String> = Vec::new();
    if let Some(name) = sh(
        "gsettings",
        &["get", "org.gnome.desktop.interface", "gtk-theme"],
    )
    .map(|name| name.trim().trim_matches('\'').to_string())
    {
        names.push(name);
    }
    for rel in [".config/gtk-3.0/settings.ini", ".config/gtk-4.0/settings.ini"] {
        if let Some(name) = home_file(rel).and_then(|text| ini_get(&text, "gtk-theme-name")) {
            names.push(name);
        }
    }
    if let Some(text) = home_file(".config/xfce4/xfconf/xfce-perchannel-xml/xsettings.xml") {
        for key in ["ThemeName", "Net/ThemeName"] {
            if let Some(name) = xml_prop(&text, key) {
                names.push(name);
                break;
            }
        }
    }
    let by_name = names.iter().find_map(|name| {
        if name.contains("dark") {
            Some(egui::Theme::Dark)
        } else if name.contains("light") {
            Some(egui::Theme::Light)
        } else {
            None
        }
    });
    if let Some(theme) = settle(&mut steps, format!("theme-name[{}]", names.join(" ")), by_name) {
        trace(&steps);
        return Some(theme);
    }

    // 4) gtk-application-prefer-dark-theme=1：不少 DE 切深色只动这一项
    let prefer_dark = [".config/gtk-3.0/settings.ini", ".config/gtk-4.0/settings.ini"]
        .iter()
        .filter_map(|rel| home_file(rel))
        .any(|text| {
            matches!(
                ini_get(&text, "gtk-application-prefer-dark-theme").as_deref(),
                Some("1") | Some("true") | Some("yes")
            )
        });
    if let Some(theme) = settle(&mut steps, "prefer-dark", prefer_dark.then_some(egui::Theme::Dark)) {
        trace(&steps);
        return Some(theme);
    }

    // 5) KDE：配色方案名带 Dark 就是深色，能读出来就一定能判
    let kde = home_file(".config/kdeglobals")
        .and_then(|text| ini_get(&text, "ColorScheme"))
        .map(|scheme| {
            if scheme.contains("dark") {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            }
        });
    if let Some(theme) = settle(&mut steps, "kdeglobals", kde) {
        trace(&steps);
        return Some(theme);
    }

    // 6) 手动指定的 GTK_THEME=Adwaita:dark
    let env_theme = std::env::var("GTK_THEME")
        .ok()
        .map(|value| value.to_ascii_lowercase())
        .and_then(|value| {
            if value.contains("dark") {
                Some(egui::Theme::Dark)
            } else {
                None
            }
        });
    if let Some(theme) = settle(&mut steps, "GTK_THEME", env_theme) {
        trace(&steps);
        return Some(theme);
    }

    // 7) 主题名既不写 dark 也不写 light（比如 Catppuccin-Mocha）：翻主题自己的 CSS 看背景色
    let by_css = names.iter().find_map(|name| theme_by_css(name));
    if let Some(theme) = settle(&mut steps, "theme-css", by_css) {
        trace(&steps);
        return Some(theme);
    }

    // 8) gsettings 明确回过 default、主题名也是普通名字：就是 GTK 默认的亮色
    let by_default = (scheme_answered && !names.is_empty()).then_some(egui::Theme::Light);
    settle(&mut steps, "default", by_default);
    trace(&steps);
    by_default
}
