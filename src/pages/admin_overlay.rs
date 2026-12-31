//! 管理员账户的几个界面：登录、注册、更改、管理
//!
//! 登录/注册/管理整窗覆盖（和启动动画一个观感），
//! 更改只盖内容区，左侧导航还在，符合「只覆盖设置页」的预期。

use eframe::egui;

use crate::admin::{
    AdminState, MAX_TIMEOUT, MIN_TIMEOUT, Overlay, Strength, load_password, strength_of,
};
use crate::widgets::{ToastLevel, ToastManager};

const FORM_W: f32 = 340.0;
const ROW_H: f32 = 24.0;
/// 「小眼睛」按钮宽度：只留一个窄条，别把密码框挤短
pub(crate) const EYE_W: f32 = 26.0;

/// 整窗覆盖的三个界面
pub fn show_full(ui: &mut egui::Ui, admin: &mut AdminState, toast: &mut ToastManager) {
    let overlay = admin.overlay;
    let full = ui.max_rect();
    let top = ((full.height() - 380.0) * 0.5).max(12.0);
    ui.add_space(top);

    // 整块居中，但块内部按左对齐排版：标题、标签、输入框都从同一条竖线起头。
    // 注意别把卡片直接塞进 horizontal，那样卡片会继承横向布局，所有行挤成一行。
    let content_w = FORM_W + 40.0;
    ui.horizontal(|ui| {
        let pad = ((ui.available_width() - content_w) * 0.5).max(0.0);
        ui.add_space(pad);
        ui.vertical(|ui| {
            egui::Frame::group(ui.style())
                .inner_margin(egui::Margin::same(20))
                .show(ui, |ui| {
                    ui.set_width(FORM_W);
                    match overlay {
                        Some(Overlay::Login) => login(ui, admin, toast),
                        Some(Overlay::Register) => register(ui, admin, toast),
                        Some(Overlay::Manage) => manage(ui, admin, toast),
                        _ => {}
                    }
                });
        });
    });
}

/// 只盖内容区的界面：更改管理员账户、删除管理员账户
pub fn show_change(ui: &mut egui::Ui, admin: &mut AdminState, toast: &mut ToastManager) {
    if admin.overlay == Some(Overlay::Delete) {
        delete_form(ui, admin, toast);
        return;
    }
    ui.add(egui::Label::new(
        egui::RichText::new("更改管理员账户").heading(),
    ));
    ui.separator();
    change_form(ui, admin, toast);
}

/// 删除管理员账户：输入密码 + 一字不差抄确认文字（#25）
///
/// 授权文件登录时例外：那种会话本来就没有目标账户的密码，
/// 也不该再让维护者抄一遍确认文字，直接点删除即可。
fn delete_form(ui: &mut egui::Ui, admin: &mut AdminState, toast: &mut ToastManager) {
    ui.add(egui::Label::new(
        egui::RichText::new("删除管理员账户").heading(),
    ));
    ui.separator();
    ui.add_space(6.0);

    ui.label(format!("要删除的账户:{}", admin.delete.target));

    if admin.license_session() {
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new("当前是授权文件登录，删除不需要再输入密码和确认文字")
                .small()
                .weak(),
        );
    } else {
        ui.add_space(6.0);
        ui.add(egui::Label::new("密码:").selectable(false));
        password_field(
            ui,
            "admin_del_pw",
            &mut admin.delete.password,
            &mut admin.delete.show_password,
            "当前账户的密码",
        );
        ui.label(
            egui::RichText::new("Tip:需要输入当前账户的密码才可删除")
                .small()
                .weak(),
        );

        ui.add_space(6.0);
        let expect = format!("我确定要删除{}这个管理员账户", admin.delete.target);
        // 这句是照抄用的对照文本，别让人直接选中复制，得自己敲
        ui.add(egui::Label::new(format!("请输入:“{expect}”")).selectable(false));
        ui.add_sized(
            [FORM_W, ROW_H],
            egui::TextEdit::singleline(&mut admin.delete.confirm)
                .id_salt("admin_del_confirm")
                .hint_text("在这里填入确认删除文本"),
        );
    }

    if let Some(err) = &admin.delete.error {
        ui.add_space(4.0);
        // 报错里也会带上那句确认文字，一样不许选中复制
        ui.add(
            egui::Label::new(
                egui::RichText::new(err.as_str()).color(crate::theme::gh::colors(ui.ctx()).danger),
            )
            .selectable(false),
        );
    }

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        let label = egui::RichText::new("删除").color(crate::theme::gh::colors(ui.ctx()).danger);
        if ui.add_sized([90.0, 28.0], egui::Button::new(label)).clicked() {
            admin.delete_submit(toast);
        }
        if ui.add_sized([90.0, 28.0], egui::Button::new("取消")).clicked() {
            admin.delete_cancel();
        }
    });
}

// --------------------------------------------------------------------- 登录
fn login(ui: &mut egui::Ui, admin: &mut AdminState, toast: &mut ToastManager) {
    // 标题连点 10 次才露出授权登录，平时看不出这个后门
    let title = ui
        .vertical_centered(|ui| {
            ui.add(
                egui::Label::new(egui::RichText::new("登录管理员账户").size(20.0).strong())
                    .sense(egui::Sense::click())
                    .selectable(false),
            )
        })
        .inner;
    if title.clicked() {
        admin.click_title();
    }

    ui.add_space(14.0);
    ui.add(egui::Label::new("用户名:").selectable(false));
    ui.add_sized(
        [FORM_W, ROW_H],
        egui::TextEdit::singleline(&mut admin.login.username)
            .id_salt("admin_login_user")
            .hint_text("英文大小写 / 数字 / 下划线"),
    );

    ui.add_space(6.0);
    ui.add(egui::Label::new("密码:").selectable(false));
    password_field(
        ui,
        "admin_login_pwd",
        &mut admin.login.password,
        &mut admin.login.show_password,
        "管理员密码",
    );

    if let Some(err) = &admin.login.error {
        ui.add_space(4.0);
        ui.colored_label(crate::theme::gh::colors(ui.ctx()).danger, err);
        // 密码错了才需要这条出路，用户名打错这种自己改就行
        if err.contains("用户名或密码错误") {
            ui.label(
                egui::RichText::new("如果忘记管理员账户密码,请联系xinghai_717@outlook.com")
                    .small()
                    .weak(),
            );
        }
    }

    ui.add_space(14.0);
    let submit = ui
        .add_sized(
            [FORM_W, 30.0],
            egui::Button::new(egui::RichText::new("登录").strong()).fill(crate::theme::gh::colors(ui.ctx()).primary).stroke(egui::Stroke::NONE),
        )
        .clicked()
        || ui.input(|i| i.key_pressed(egui::Key::Enter));
    if submit {
        admin.login_submit(toast);
    }

    if admin.license_login_visible {
        ui.add_space(6.0);
        if ui
            .add_sized([FORM_W, 26.0], egui::Button::new("使用授权文件登录"))
            .on_hover_text("L3 直接进入且不再超时；L2 进入但照常超时；L1 不给进")
            .clicked()
        {
            admin.license_login(toast);
        }
    }

    // 已经登录的人主动点开登录（切换账户）时得能退出去，不然就被关在这一页了
    if admin.authenticated() {
        ui.add_space(6.0);
        if ui
            .add_sized([FORM_W, 26.0], egui::Button::new("取消"))
            .clicked()
        {
            admin.close_overlay();
        }
    }

    ui.add_space(8.0);
    ui.label(
        egui::RichText::new("登录后才能修改软件设置")
            .small()
            .weak(),
    );
}

// --------------------------------------------------------------------- 注册
fn register(ui: &mut egui::Ui, admin: &mut AdminState, toast: &mut ToastManager) {
    ui.vertical_centered(|ui| {
        ui.add(egui::Label::new(
            egui::RichText::new("管理员账户注册").size(20.0).strong(),
        ));
    });
    ui.add_space(14.0);

    ui.add(egui::Label::new("用户名:").selectable(false));
    ui.add_sized(
        [FORM_W, ROW_H],
        egui::TextEdit::singleline(&mut admin.register.username)
            .id_salt("admin_reg_user")
            .hint_text("只能包含英文大小写 / 下划线 / 数字"),
    );

    ui.add_space(6.0);
    ui.add(egui::Label::new("密码:").selectable(false));
    password_field(
        ui,
        "admin_reg_pwd",
        &mut admin.register.password,
        &mut admin.register.show_password,
        "至少 6 位",
    );
    strength_meter(ui, &admin.register.password);

    ui.add_space(6.0);
    ui.add(egui::Label::new("确认密码:").selectable(false));
    let can_confirm = !admin.register.password.is_empty();
    ui.add_enabled_ui(can_confirm, |ui| {
        password_field(
            ui,
            "admin_reg_confirm",
            &mut admin.register.confirm,
            &mut admin.register.show_password,
            "再输一遍",
        );
    });

    if let Some(err) = &admin.register.error {
        ui.add_space(4.0);
        ui.colored_label(crate::theme::gh::colors(ui.ctx()).danger, err);
    }

    ui.add_space(14.0);
    ui.horizontal(|ui| {
        if ui
            .add_sized([FORM_W * 0.5 - 4.0, 30.0], egui::Button::new("注册").fill(crate::theme::gh::colors(ui.ctx()).primary).stroke(egui::Stroke::NONE))
            .clicked()
        {
            admin.register_submit(toast);
        }
        if ui
            .add_sized([FORM_W * 0.5 - 4.0, 30.0], egui::Button::new("取消"))
            .clicked()
        {
            admin.close_overlay();
        }
    });
}

// --------------------------------------------------------------------- 更改
fn change_form(ui: &mut egui::Ui, admin: &mut AdminState, toast: &mut ToastManager) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add(egui::Label::new("用户名:").selectable(false));
        let width = FORM_W * 0.62;
        ui.add_sized(
            [width, ROW_H],
            egui::TextEdit::singleline(&mut admin.change.username)
                .id_salt("admin_chg_user")
                .hint_text("要改的账户"),
        );
    });

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add(egui::Label::new("旧密码:").selectable(false));
        ui.add_sized(
            [FORM_W * 0.62, ROW_H],
            egui::TextEdit::singleline(&mut admin.change.old_password)
                .id_salt("admin_chg_old")
                .password(!admin.change.show_password)
                .hint_text("已登录本人可不填"),
        );
        if eye_button(ui, admin.change.show_password).clicked() {
            admin.change.show_password = !admin.change.show_password;
        }
    });

    ui.add_space(4.0);
    ui.add(egui::Label::new("新密码:").selectable(false));
    password_field(
        ui,
        "admin_chg_new",
        &mut admin.change.password,
        &mut admin.change.show_password,
        "至少 6 位",
    );
    strength_meter(ui, &admin.change.password);

    ui.add_space(4.0);
    ui.add(egui::Label::new("确认新密码:").selectable(false));
    let can_confirm = !admin.change.password.is_empty();
    ui.add_enabled_ui(can_confirm, |ui| {
        password_field(
            ui,
            "admin_chg_confirm",
            &mut admin.change.confirm,
            &mut admin.change.show_password,
            "再输一遍新密码",
        );
    });

    if let Some(err) = &admin.change.error {
        ui.add_space(4.0);
        ui.colored_label(crate::theme::gh::colors(ui.ctx()).danger, err);
    }

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        if ui.add_sized([90.0, 28.0], egui::Button::new("更改")).clicked() {
            admin.change_submit(toast);
        }
        if ui.add_sized([90.0, 28.0], egui::Button::new("取消")).clicked() {
            admin.close_overlay();
        }
    });
}

// --------------------------------------------------------------------- 管理
fn manage(ui: &mut egui::Ui, admin: &mut AdminState, toast: &mut ToastManager) {
    ui.vertical_centered(|ui| {
        ui.add(egui::Label::new(
            egui::RichText::new("管理管理员账户").size(20.0).strong(),
        ));
    });
    ui.add_space(14.0);

    if admin.accounts.is_empty() {
        ui.label("还没有注册任何管理员账户。");
        ui.add_space(10.0);
        if ui.button("取消").clicked() {
            admin.close_overlay();
        }
        return;
    }

    let mut selected = admin.manage_selected.min(admin.accounts.len() - 1);
    let current = admin.accounts[selected].username.clone();

    ui.horizontal(|ui| {
        ui.add(egui::Label::new("选择管理员账户:").selectable(false));
        egui::ComboBox::from_id_salt("admin_manage_combo")
            .selected_text(current.clone())
            .show_ui(ui, |ui| {
                for (idx, acc) in admin.accounts.iter().enumerate() {
                    ui.selectable_value(&mut selected, idx, acc.username.clone());
                }
            });
    });
    if selected != admin.manage_selected {
        admin.manage_selected = selected;
        admin.manage_reveal = false;
        admin.manage_password = None;
        // 换了个账户就别把上一个账户的编辑内容留着
        admin.manage_edit.clear();
    }

    let account = admin.accounts[selected].clone();
    ui.add_space(8.0);

    // 点过「更改」之后：用户名、密码都变成可改的输入框，密码预填当前密码
    if admin.manage_edit.editing {
        ui.horizontal(|ui| {
            ui.add(egui::Label::new("用户名:").selectable(false));
            ui.add_sized(
                [FORM_W * 0.62, ROW_H],
                egui::TextEdit::singleline(&mut admin.manage_edit.username)
                    .id_salt("admin_manage_name")
                    .hint_text("英文大小写/数字/下划线"),
            );
        });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(egui::Label::new("密码:").selectable(false));
            ui.add_sized(
                [FORM_W * 0.62, ROW_H],
                egui::TextEdit::singleline(&mut admin.manage_edit.password)
                    .id_salt("admin_manage_pwd")
                    .password(!admin.manage_edit.show_password),
            );
            if eye_button(ui, admin.manage_edit.show_password).clicked() {
                admin.manage_edit.show_password = !admin.manage_edit.show_password;
            }
        });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(egui::Label::new("注册时间:").selectable(false));
            ui.label(AdminState::format_created(account.created_at));
        });

        if let Some(err) = &admin.manage_edit.error {
            ui.add_space(6.0);
            ui.colored_label(crate::theme::gh::colors(ui.ctx()).danger, err);
        }

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui
                .add_sized([90.0, 28.0], egui::Button::new("保存更改").fill(crate::theme::gh::colors(ui.ctx()).primary).stroke(egui::Stroke::NONE))
                .clicked()
            {
                admin.manage_edit_submit(toast);
            }
            if ui
                .add_sized([90.0, 28.0], egui::Button::new("取消更改"))
                .clicked()
            {
                admin.manage_edit_cancel();
            }
        });
        return;
    }

    egui::Grid::new("admin_manage_grid")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("用户名:");
            ui.label(account.username.as_str());
            ui.end_row();

            ui.label("密码:");
            ui.horizontal(|ui| {
                match (admin.manage_reveal, &admin.manage_password) {
                    (true, Some(pwd)) => {
                        ui.label(pwd.as_str());
                    }
                    _ => {
                        ui.label("••••••••");
                    }
                }
                let btn_text = if admin.manage_reveal { "隐藏" } else { "显示" };
                if ui.button(btn_text).clicked() {
                    if admin.manage_reveal {
                        admin.manage_reveal = false;
                        admin.manage_password = None;
                    } else {
                        match load_password(&account.username) {
                            Ok(Some(pwd)) => {
                                admin.manage_password = Some(pwd);
                                admin.manage_reveal = true;
                            }
                            Ok(None) => {
                                toast.push(ToastLevel::Error, "这个账户的密码丢了，请重新注册");
                            }
                            Err(e) => {
                                toast.push(ToastLevel::Error, e);
                            }
                        }
                    }
                }
            });
            ui.end_row();

            ui.label("注册时间:");
            ui.label(AdminState::format_created(account.created_at));
            ui.end_row();
        });

    ui.add_space(14.0);
    ui.horizontal(|ui| {
        if ui.add_sized([90.0, 28.0], egui::Button::new("更改")).clicked() {
            admin.open_manage_edit(toast);
        }
        let label = egui::RichText::new("删除").color(crate::theme::gh::colors(ui.ctx()).danger);
        if ui.add_sized([90.0, 28.0], egui::Button::new(label)).clicked() {
            admin.open_delete(Some(current.as_str()));
        }
        if ui.add_sized([90.0, 28.0], egui::Button::new("取消")).clicked() {
            admin.close_overlay();
        }
    });
}

// --------------------------------------------------------------------- 公共件
/// 带「小眼睛」的密码输入框
fn password_field(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut String,
    show: &mut bool,
    hint: &str,
) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [FORM_W - EYE_W - 8.0, ROW_H],
            egui::TextEdit::singleline(value)
                .id_salt(id)
                .password(!*show)
                .hint_text(hint),
        );
        if eye_button(ui, *show).clicked() {
            *show = !*show;
        }
    });
}

/// 手画的小眼睛按钮：不依赖字体里有没有 emoji，形状始终一致
pub(crate) fn eye_button(ui: &mut egui::Ui, open: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(EYE_W, ROW_H), egui::Sense::click());
    let visuals = ui.style().interact(&resp);
    let painter = ui.painter();
    painter.rect(
        rect,
        egui::CornerRadius::same(4),
        visuals.bg_fill,
        visuals.bg_stroke,
        egui::StrokeKind::Inside,
    );

    let c = rect.center();
    let color = visuals.fg_stroke.color;
    let half_w = 6.5;
    let half_h = 3.6;
    let stroke = egui::Stroke::new(1.2, color);

    let arc = |sign: f32| -> Vec<egui::Pos2> {
        (0..=16)
            .map(|i| {
                let t = i as f32 / 16.0;
                let angle = std::f32::consts::PI * t;
                egui::pos2(c.x - half_w * angle.cos(), c.y + sign * half_h * angle.sin())
            })
            .collect()
    };
    painter.add(egui::Shape::line(arc(-1.0), stroke));
    painter.add(egui::Shape::line(arc(1.0), stroke));
    painter.circle_filled(c, 1.9, color);
    if !open {
        // 闭眼：一道斜杠划过去
        painter.line_segment(
            [
                egui::pos2(c.x - 6.0, c.y + 4.5),
                egui::pos2(c.x + 6.0, c.y - 4.5),
            ],
            stroke,
        );
    }

    resp.on_hover_text(if open { "隐藏密码" } else { "显示密码" })
}

/// 三格强度条 + 弱/中/强
fn strength_meter(ui: &mut egui::Ui, password: &str) {
    let strength = strength_of(password);
    ui.horizontal(|ui| {
        ui.add(egui::Label::new(
            egui::RichText::new("密码安全性:").small().weak(),
        ));
        let (rect, _) = ui.allocate_exact_size(egui::vec2(96.0, 6.0), egui::Sense::hover());
        let painter = ui.painter();
        let gap = 4.0;
        let seg_w = (rect.width() - gap * 2.0) / 3.0;
        let empty = ui.visuals().widgets.inactive.bg_fill;
        let color = match strength {
            Strength::Weak => crate::theme::gh::colors(ui.ctx()).danger,
            Strength::Medium => crate::theme::gh::colors(ui.ctx()).warn,
            Strength::Strong => crate::theme::gh::colors(ui.ctx()).success,
        };
        for i in 0..3 {
            let mut seg = egui::Rect::from_min_size(
                egui::pos2(rect.left() + i as f32 * (seg_w + gap), rect.top()),
                egui::vec2(seg_w, rect.height()),
            );
            seg = seg.expand2(egui::vec2(0.0, 1.0));
            let fill = if (i as usize) < strength.level() {
                color
            } else {
                empty
            };
            painter.rect_filled(seg, egui::CornerRadius::same(3), fill);
        }
        ui.add_space(4.0);
        ui.label(egui::RichText::new(strength.label()).small().color(color));
    });
}

/// 高级里那两个管理员相关的控件
pub fn advanced_admin_controls(ui: &mut egui::Ui, admin: &mut AdminState, toast: &mut ToastManager) {
    if ui
        .button("管理管理员账户")
        .on_hover_text("查看已注册的管理员账户")
        .clicked()
    {
        admin.open_manage(toast);
    }

    ui.horizontal(|ui| {
        ui.label("管理员账户登录超时时间:");
        let mut secs = admin.timeout_secs;
        // 还没注册管理员时也能先定好超时时间，注册完就按这个值锁
        let editable = admin.authenticated() || !admin.has_accounts();
        let resp = ui.add_enabled(
            editable,
            egui::DragValue::new(&mut secs)
                .range(MIN_TIMEOUT..=MAX_TIMEOUT)
                .speed(1.0)
                .suffix(" 秒"),
        );
        if resp.changed() {
            if let Err(e) = admin.set_timeout(secs) {
                tracing::error!("保存管理员超时时间失败: {}", e);
                toast.push(ToastLevel::Error, "保存超时时间失败");
            }
        }
    });
    ui.label(
        egui::RichText::new(format!("范围:{MIN_TIMEOUT}-{MAX_TIMEOUT}秒"))
            .small()
            .weak(),
    );
}