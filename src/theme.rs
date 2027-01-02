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

/// 预制主题色。选中 Custom 时用 AccentChoice.custom 里的 RGB。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccentPreset {
    Github,
    Ocean,
    Violet,
    Amber,
    Rose,
    Teal,
    Graphite,
    Custom,
}

impl AccentPreset {
    pub const ALL: [AccentPreset; 8] = [
        AccentPreset::Github,
        AccentPreset::Ocean,
        AccentPreset::Violet,
        AccentPreset::Amber,
        AccentPreset::Rose,
        AccentPreset::Teal,
        AccentPreset::Graphite,
        AccentPreset::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AccentPreset::Github => "GitHub 绿",
            AccentPreset::Ocean => "海蓝",
            AccentPreset::Violet => "紫罗兰",
            AccentPreset::Amber => "琥珀",
            AccentPreset::Rose => "玫红",
            AccentPreset::Teal => "青碧",
            AccentPreset::Graphite => "石墨",
            AccentPreset::Custom => "自定义",
        }
    }

    /// 预设的基准色；Custom 没有基准色
    pub fn base(self) -> Option<egui::Color32> {
        use egui::Color32;
        Some(match self {
            AccentPreset::Github => Color32::from_rgb(0x08, 0x87, 0x2b),
            AccentPreset::Ocean => Color32::from_rgb(0x0b, 0x5f, 0xc4),
            AccentPreset::Violet => Color32::from_rgb(0x6b, 0x3f, 0xd4),
            AccentPreset::Amber => Color32::from_rgb(0xb3, 0x54, 0x00),
            AccentPreset::Rose => Color32::from_rgb(0xc2, 0x28, 0x5f),
            AccentPreset::Teal => Color32::from_rgb(0x0b, 0x7d, 0x76),
            AccentPreset::Graphite => Color32::from_rgb(0x39, 0x40, 0x4a),
            AccentPreset::Custom => return None,
        })
    }
}

/// 用户选的主题色：预设 + 自定义 RGB（切到预设时自定义值保留，切回来还在）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccentChoice {
    pub preset: AccentPreset,
    pub custom: [u8; 3],
}

impl Default for AccentChoice {
    fn default() -> Self {
        Self {
            preset: AccentPreset::Ocean,
            custom: [0x0b, 0x5f, 0xc4],
        }
    }
}

impl AccentChoice {
    /// 真正拿去上色的那个颜色
    pub fn rgb(self) -> egui::Color32 {
        match self.preset.base() {
            Some(c) => c,
            None => egui::Color32::from_rgb(self.custom[0], self.custom[1], self.custom[2]),
        }
    }

    /// #08872B 这种写法，界面上显示用
    pub fn hex(self) -> String {
        let c = self.rgb();
        format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
    }

    pub fn set_custom(&mut self, rgb: [u8; 3]) {
        self.custom = rgb;
        self.preset = AccentPreset::Custom;
    }
}

/// 自检用（#31）：把系统主题探测完整跑一遍并返回给用户看的文字。
/// 真机验收只要 `simple_login --theme-probe` 一条命令，输出贴到 issue 里就够判断
/// 到底是「没探测到」还是「探测错了」。
pub fn theme_probe_report() -> String {
    #[cfg(target_os = "linux")]
    {
        // trace() 是靠这个环境变量开日志的；edition 2024 里改环境变量是 unsafe
        unsafe { std::env::set_var("SIMPLELOGIN_THEME_DEBUG", "1") };
        let theme = query_linux_theme();
        let mut out = String::new();
        out.push_str(&format!("平台：linux\n"));
        out.push_str(&format!(
            "探测结果：{}\n",
            match theme {
                Some(egui::Theme::Dark) => "Dark（深色）",
                Some(egui::Theme::Light) => "Light（浅色）",
                None => "探测不到，界面上会回落到 winit 上报的值",
            }
        ));
        out.push_str("上面 [theme] 开头的行是每一步的中间结果（portal / color-scheme / theme-name / prefer-dark / kde / 灰阶），\n");
        out.push_str("其中 xxx=None 表示这一步没问到，xxx=Some(Light) 之类表示这一步给出的判断。\n");
        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none()
        {
            out.push_str("提示：没有 DISPLAY/WAYLAND_DISPLAY，可能在纯 SSH 里跑的，\n");
            out.push_str("portal 那一步需要会话总线，建议在桌面终端里跑。\n");
        }
        out
    }
    #[cfg(not(target_os = "linux"))]
    {
        format!(
            "平台：{}\n该平台不做自探测，直接用系统（窗口层）上报的主题值。\n",
            std::env::consts::OS
        )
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

    // 只在结果变化时记一行：用户反馈「Linux 认不认系统主题」时，
    // 让他把日志里这一行发过来就够了，不用猜到底是没探测到还是探测错了
    static LAST_LOGGED: Mutex<Option<Option<egui::Theme>>> = Mutex::new(None);
    let mut last = LAST_LOGGED.lock().unwrap_or_else(|e| e.into_inner());
    if *last != Some(theme) {
        match theme {
            Some(t) => tracing::info!("Linux 系统主题探测结果：{t:?}"),
            None => tracing::info!("Linux 系统主题探测不到，回落到 winit 上报的值"),
        }
        *last = Some(theme);
    }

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


// ============================================================================
// GitHub 视觉规范
//
// 依据 design-md/github/DESIGN.md（VoltAgent/awesome-design-md，第三方分析，MIT）。
// 落到桌面应用时守住的几条：
//   1. 不用阴影，层次靠 1px 细线和半透明填充；
//   2. 容器直角，只有按钮/输入框这类控件才给 6px 圆角；
//   3. 一棵绿只给主操作和数字，蓝色只做链接；
//   4. 正文用灰绿而不是纯黑，让标题和绿色数字拿到对比度；
//   5. 数字、标签、等宽化（眼睛眉标大写 + 绿色方块游标）。
//
// 排版做了桌面化压缩：规范里 56/40px 是营销页尺寸，桌面工具用 21/15/14/12 一档。
// ============================================================================
/// GitHub 设计令牌。还没接入界面时整模块闲置，故允许未使用。
#[allow(dead_code)]
pub mod gh {
    use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle};

    /// 一套主题的语义色板，名字对齐 DESIGN.md 里的令牌
    #[derive(Clone, Copy, Debug)]
    pub struct Palette {
        pub dark: bool,
        /// 页面底色（规范 canvas）
        pub canvas: Color32,
        /// 次级面（pricing 带、页脚那种灰绿；桌面里当分组底和斑马纹）
        pub surface_soft: Color32,
        /// 更浅的胶囊底（pill）
        pub pill: Color32,
        /// 控件填充（次要按钮、输入框外框）
        pub control_fill: Color32,
        /// 控件悬停
        pub control_fill_soft: Color32,
        /// 细线三档
        pub hairline: Color32,
        pub hairline_soft: Color32,
        pub hairline_strong: Color32,
        /// 文字三档：标题 / 正文 / 次要
        pub ink: Color32,
        pub ink_body: Color32,
        pub ink_muted: Color32,
        /// 唯一强调色
        pub primary: Color32,
        /// 强调色的深/亮变体，用于按下态和暗色页
        pub primary_deep: Color32,
        pub on_primary: Color32,
        /// 只给链接和箭头
        pub link: Color32,
        /// 语义色（DESIGN.md 只给了 info，红黄绿取 Primer 的 fg 值）
        pub danger: Color32,
        pub warn: Color32,
        pub success: Color32,
        pub info_wash: Color32,
        /// 选中文本/选中行
        pub select_bg: Color32,
    }

    const fn rgb(hex: u32) -> Color32 {
        Color32::from_rgb(
            ((hex >> 16) & 0xff) as u8,
            ((hex >> 8) & 0xff) as u8,
            (hex & 0xff) as u8,
        )
    }

    pub fn light() -> Palette {
        Palette {
            dark: false,
            canvas: rgb(0xffffff),
            surface_soft: rgb(0xf2f5f3),
            pill: rgb(0xf9fbf9),
            control_fill: rgb(0xf0f0f0),
            control_fill_soft: rgb(0xe4e7e5),
            hairline: rgb(0xd2d9d4),
            hairline_soft: rgb(0xe4ebe6),
            hairline_strong: rgb(0xb6bfb8),
            ink: rgb(0x000000),
            ink_body: rgb(0x1f2328),
            ink_muted: rgb(0x58635b),
            primary: rgb(0x08872b),
            primary_deep: rgb(0x0d6731),
            on_primary: rgb(0xffffff),
            link: rgb(0x0055d5),
            danger: rgb(0xcf222e),
            warn: rgb(0x9a6700),
            success: rgb(0x1a7f37),
            info_wash: rgb(0xdeebf4),
            select_bg: Color32::from_rgba_unmultiplied(0x08, 0x87, 0x2b, 44),
        }
    }

    pub fn dark() -> Palette {
        Palette {
            dark: true,
            canvas: rgb(0x000000),
            surface_soft: rgb(0x0f1511),
            pill: rgb(0x0f1511),
            control_fill: rgb(0x1f1f1f),
            control_fill_soft: rgb(0x2a2f2c),
            hairline: rgb(0x191f1b),
            hairline_soft: rgb(0x242a26),
            hairline_strong: rgb(0x353d37),
            ink: rgb(0xffffff),
            ink_body: rgb(0xf0f6fc),
            ink_muted: rgb(0xa4aea6),
            primary: rgb(0x238636),
            primary_deep: rgb(0x5fed83),
            on_primary: rgb(0xffffff),
            link: rgb(0xa2daff),
            danger: rgb(0xff7b72),
            warn: rgb(0xd29922),
            success: rgb(0x3fb950),
            info_wash: Color32::from_rgba_unmultiplied(0xa2, 0xda, 0xff, 24),
            select_bg: Color32::from_rgba_unmultiplied(0x5f, 0xed, 0x83, 44),
        }
    }

    pub fn of(theme: egui::Theme) -> Palette {
        match theme {
            egui::Theme::Dark => dark(),
            egui::Theme::Light => light(),
        }
    }

    /// 主题色放在 Context 的临时数据里，渲染代码一行就能取到，不用层层传参
    const ACCENT_ID: &str = "simplelogin.gh.accent";

    /// 拿当前生效的色板（已灌入用户选的主题色）
    pub fn colors(ctx: &egui::Context) -> Palette {
        let theme = if ctx.global_style().visuals.dark_mode {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        let accent = ctx
            .data(|d| d.get_temp::<super::AccentChoice>(egui::Id::new(ACCENT_ID)))
            .unwrap_or_default();
        with_accent(of(theme), accent.rgb())
    }

    pub fn set_accent(ctx: &egui::Context, accent: super::AccentChoice) {
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(ACCENT_ID), accent));
    }

    /// 明度整体加减，用来从主题色推按下态和暗色变体
    fn lift(c: Color32, dv: f32) -> Color32 {
        let mut h = egui::ecolor::Hsva::from(c);
        h.v = (h.v + dv).clamp(0.0, 1.0);
        Color32::from(h)
    }

    /// 主色上的文字用黑还是白，按感知亮度算
    fn on_color(c: Color32) -> Color32 {
        let l = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
        if l > 150.0 { Color32::BLACK } else { Color32::WHITE }
    }

    /// 把主题色灌进色板：只换主色一族，链接蓝和红黄绿保持语义不变
    pub fn with_accent(mut p: Palette, accent: Color32) -> Palette {
        if p.dark {
            p.primary = lift(accent, 0.16);
            p.primary_deep = lift(accent, 0.28);
        } else {
            p.primary = accent;
            p.primary_deep = lift(accent, -0.14);
        }
        p.on_primary = on_color(p.primary);
        p.select_bg = Color32::from_rgba_unmultiplied(p.primary.r(), p.primary.g(), p.primary.b(), 44);
        p
    }

    fn widget(
        bg_fill: Color32,
        weak_bg_fill: Color32,
        bg_stroke: Stroke,
        corner: u8,
        fg_stroke: Stroke,
    ) -> egui::style::WidgetVisuals {
        egui::style::WidgetVisuals {
            bg_fill,
            weak_bg_fill,
            bg_stroke,
            corner_radius: CornerRadius::same(corner),
            fg_stroke,
            expansion: 0.0,
        }
    }

    /// 把色板翻成 egui 的 Visuals
    pub fn visuals(p: &Palette) -> egui::Visuals {
        let mut v = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };

        v.panel_fill = p.canvas;
        v.window_fill = p.canvas;
        v.extreme_bg_color = p.control_fill;
        v.faint_bg_color = p.surface_soft;
        v.code_bg_color = p.surface_soft;
        v.hyperlink_color = p.link;
        v.warn_fg_color = p.warn;
        v.error_fg_color = p.danger;

        // 容器直角、无阴影：规范的 Do/Don't 里明确不要投影
        v.window_corner_radius = CornerRadius::ZERO;
        v.window_stroke = Stroke::new(1.0, p.hairline_strong);
        v.window_shadow = egui::epaint::Shadow::NONE;
        v.popup_shadow = egui::epaint::Shadow::NONE;
        // 菜单/弹层例外给 6px，不然和内容糊在一起
        v.menu_corner_radius = CornerRadius::same(6);

        v.selection.bg_fill = p.select_bg;
        v.selection.stroke = Stroke::new(1.0, p.ink);

        v.button_frame = true;
        v.collapsing_header_frame = true;
        v.striped = false;
        v.indent_has_left_vline = true;
        v.slider_trailing_fill = true;

        v.widgets.noninteractive = widget(
            p.surface_soft,
            p.surface_soft,
            Stroke::new(1.0, p.hairline_soft),
            0,
            Stroke::new(1.0, p.ink_body),
        );
        v.widgets.inactive = widget(
            p.control_fill,
            p.control_fill,
            Stroke::new(1.0, p.hairline),
            6,
            Stroke::new(1.0, p.ink),
        );
        v.widgets.hovered = widget(
            p.control_fill_soft,
            p.control_fill_soft,
            Stroke::new(1.0, p.hairline_strong),
            6,
            Stroke::new(1.0, p.ink),
        );
        v.widgets.active = widget(
            p.primary_deep,
            p.primary_deep,
            Stroke::new(1.0, p.primary_deep),
            6,
            Stroke::new(1.0, p.on_primary),
        );
        v.widgets.open = widget(
            p.control_fill_soft,
            p.control_fill_soft,
            Stroke::new(1.0, p.hairline_strong),
            6,
            Stroke::new(1.0, p.ink),
        );
        v
    }

    /// 只染色、不动几何的视觉：圆角、阴影、内边距、控件尺寸全保留 egui 默认，
    /// 只在默认视觉上替换语义色和主题色，界面手感跟改造前一模一样。
    pub fn visuals_colors(p: &Palette) -> egui::Visuals {
        let mut v = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };

        v.hyperlink_color = p.link;
        v.warn_fg_color = p.warn;
        v.error_fg_color = p.danger;

        // 选中文字、滑块填充、勾选框都用这一层，主题色在这里最显眼。
        // selection.stroke 同时决定选中项的文字色和描边：egui 的 Button::selectable
        // 选中时会把 selection.bg_fill 当底、selection.stroke 当文字色，
        // 所以导航高亮、设置里的选中块都会跟着主题色走，不会残留默认的深蓝字。
        v.selection.bg_fill = p.select_bg;
        v.selection.stroke = Stroke::new(1.0, p.primary_deep);

        // 按下/激活态换成主题色，其他状态的底色和描边保持 egui 默认
        // 只换按下态的底色；文字色必须留默认，egui 的 .strong() 文本取的就是
        // widgets.active.fg_stroke，改了会让所有加粗标题变成白字
        v.widgets.active.bg_fill = p.primary;
        v.widgets.active.weak_bg_fill = p.primary;
        v.widgets.active.bg_stroke = Stroke::new(1.0, p.primary_deep);
        v
    }

    /// 字阶：21 / 14 / 12 一档（DESIGN.md 的 heading-sm / body / caption-mono）。
    ///
    /// 窗口设了 1.2 倍缩放（app.rs 的 set_zoom_factor），所以这里给逻辑值，
    /// 乘 1.2 才是屏幕像素：21.6 / 13.8 / 12。
    pub fn text_styles(style: &mut egui::Style) {
        style.text_styles = [
            (TextStyle::Heading, FontId::new(18.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(11.5, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(11.5, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(10.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(10.0, FontFamily::Monospace)),
        ]
        .into();
    }

    /// 8px 基数：控件之间 8，控件内 12/6，卡片内 16（同样要除 1.2）
    pub fn spacing(style: &mut egui::Style) {
        style.spacing.item_spacing = egui::vec2(7.0, 6.5);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size = egui::vec2(26.0, 26.0);
        style.spacing.window_margin = Margin::same(10);
        style.spacing.menu_margin = Margin::same(5);
        style.spacing.indent = 13.0;
        style.spacing.text_edit_width = 215.0;
        style.spacing.combo_width = 150.0;
        style.animation_time = 0.12;
    }

    /// 卡片/单元格：直角 + 1px 细线 + 16px 内边距
    pub fn card(ui: &egui::Ui) -> egui::Frame {
        let p = colors(ui.ctx());
        egui::Frame::default()
            .fill(p.canvas)
            .stroke(Stroke::new(1.0, p.hairline))
            .corner_radius(CornerRadius::ZERO)
            .inner_margin(Margin::same(13))
    }

    /// 次级面：灰绿底，放说明区、代码段外框
    pub fn card_soft(ui: &egui::Ui) -> egui::Frame {
        let p = colors(ui.ctx());
        egui::Frame::default()
            .fill(p.surface_soft)
            .stroke(Stroke::new(1.0, p.hairline_soft))
            .corner_radius(CornerRadius::ZERO)
            .inner_margin(Margin::same(13))
    }

    /// 页面标题：21px，不加粗（规范要求标题靠字号不靠字重）
    pub fn title(ui: &mut egui::Ui, text: impl Into<String>) {
        let p = colors(ui.ctx());
        ui.label(egui::RichText::new(text).size(18.0).color(p.ink));
    }

    /// 卡片小标题：15px，等宽化的小节名用 eyebrow
    pub fn section(ui: &mut egui::Ui, text: impl Into<String>) {
        let p = colors(ui.ctx());
        ui.label(egui::RichText::new(text).size(12.5).color(p.ink).strong());
    }

    /// 眼睛眉标：大写等宽小字 + 绿色方块游标，用作小节标签
    pub fn eyebrow(ui: &mut egui::Ui, text: impl Into<String>) {
        let p = colors(ui.ctx());
        let text = text.into().to_uppercase();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(egui::RichText::new(text).monospace().size(9.5).color(p.ink_muted));
            let (rect, _) = ui.allocate_exact_size(egui::vec2(6.0, 9.5), egui::Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::ZERO, p.primary);
        });
    }

    /// 主操作：一棵绿，页面里只能有一个
    pub fn primary_button(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
        let p = colors(ui.ctx());
        ui.add(
            egui::Button::new(text)
                .fill(p.primary)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(6))
                .min_size(egui::vec2(0.0, 27.0)),
        )
    }

    /// 次要操作：半透明灰底 + 1px 细线
    pub fn secondary_button(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
        let p = colors(ui.ctx());
        ui.add(
            egui::Button::new(text)
                .fill(p.control_fill)
                .stroke(Stroke::new(1.0, p.hairline))
                .corner_radius(CornerRadius::same(6))
                .min_size(egui::vec2(0.0, 27.0)),
        )
    }

    /// 内联链接文字（蓝），规范里蓝色只做链接
    pub fn link(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
        let p = colors(ui.ctx());
        ui.link(egui::RichText::new(text).size(11.5).color(p.link))
    }

    /// 不可再缩的说明文字
    pub fn muted(ui: &mut egui::Ui, text: impl Into<String>) {
        let p = colors(ui.ctx());
        ui.label(egui::RichText::new(text).size(10.0).color(p.ink_muted));
    }
}

/// 把主题色装进当前上下文：只染色，字号、间距、圆角、阴影一律不动。
#[allow(dead_code)]
pub fn apply(ctx: &egui::Context, accent: AccentChoice) {
    gh::set_accent(ctx, accent);
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let palette = gh::with_accent(gh::of(theme), accent.rgb());
        ctx.set_visuals_of(theme, gh::visuals_colors(&palette));
    }
}
