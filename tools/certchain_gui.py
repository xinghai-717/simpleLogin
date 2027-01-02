#!/usr/bin/env python3
"""证书链签发工具（Qt 图形界面）

和命令行版 `tools/certchain.py` 共用同一套签名与校验逻辑，产出的证书链完全通用。

    python tools\\certchain_gui.py        （或双击 证书链工具.bat）

三个页签：生成根证书 / 签发下级证书 / 查看与校验。
私钥文件都在本地生成，不会联网、不会上传。
"""

from __future__ import annotations

import io
import sys
from pathlib import Path

from PySide6.QtCore import Qt, QTimer
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QComboBox,
    QFileDialog,
    QFormLayout,
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QMessageBox,
    QPlainTextEdit,
    QPushButton,
    QSpinBox,
    QTabWidget,
    QVBoxLayout,
    QWidget,
)

sys.path.insert(0, str(Path(__file__).resolve().parent))
import certchain as cc  # noqa: E402  同目录模块
import ui_theme  # noqa: E402  视觉层（Cloudflare 风格），只影响外观

LC_FILTER = "证书链 (*.lc);;所有文件 (*)"
KEY_FILTER = "私钥 (*.key);;所有文件 (*)"

MAX_DEPTH_CHOICES = [
    (None, "不限（可无限往下一级签发）"),
    (1, "1 层"),
    (2, "2 层"),
    (3, "3 层"),
]


def chain_tree_text(certs: list[dict], banned: dict[str, str] | None = None) -> str:
    """根在上、叶在下的树形文本"""
    banned = banned or {}
    lines: list[str] = []
    for depth, cert in enumerate(reversed(certs)):
        p = cert["payload"]
        prefix = "   " * depth if depth == 0 else "   " * (depth - 1) + "└─ "
        mark = ""
        reason = banned.get(cc.b64e(cert["sig"])) or banned.get(p.get("serial"))
        if reason is not None:
            mark = f"   (已拉黑)原因:{reason}"
        lines.append(
            f"{prefix}{p['subject']}  [{cc.level_text(p)}]  "
            f"有效期至 {cc.fmt_time(p.get('exp'))}{mark}"
        )
        pad = "   " * (depth + 1)
        lines.append(
            f"{pad}serial={p['serial']}  授权人={p['issuer']}  "
            f"备注={p.get('note') or '-'}"
        )
    return "\n".join(lines)


def row(edit: QLineEdit, button_text: str, on_click) -> QWidget:
    """输入框 + 浏览按钮，占一行"""
    box = QWidget()
    layout = QHBoxLayout(box)
    layout.setContentsMargins(0, 0, 0, 0)
    layout.setSpacing(8)
    layout.addWidget(edit, 1)
    btn = QPushButton(button_text)
    btn.clicked.connect(on_click)
    layout.addWidget(btn)
    return box


class ChainWindow(QWidget):
    def __init__(self) -> None:
        super().__init__()
        self.setObjectName("root")
        self.setWindowTitle("SimpleLogin 证书链工具")
        self.resize(760, 640)

        root = QVBoxLayout(self)
        root.setContentsMargins(0, 0, 0, 0)
        root.setSpacing(0)
        root.addWidget(self.build_topbar())

        content = QVBoxLayout()
        content.setContentsMargins(24, 20, 24, 20)
        content.setSpacing(14)

        hero = QVBoxLayout()
        hero.setSpacing(5)
        title = QLabel("证书链工具")
        title.setObjectName("heroTitle")
        sub = QLabel("本地签发、校验 SimpleLogin 的证书链。私钥只在这台电脑上生成，不联网、不上传。")
        sub.setObjectName("heroSub")
        sub.setWordWrap(True)
        hero.addWidget(title)
        hero.addWidget(sub)
        content.addLayout(hero)

        tabs = QTabWidget()
        tabs.setDocumentMode(True)
        tabs.addTab(self.build_root_tab(), "生成根证书")
        tabs.addTab(self.build_issue_tab(), "签发下级证书")
        tabs.addTab(self.build_verify_tab(), "查看与校验")
        content.addWidget(tabs, 1)

        root.addLayout(content)

    def build_topbar(self) -> QWidget:
        bar = QFrame()
        bar.setObjectName("topbar")
        line = QHBoxLayout(bar)
        line.setContentsMargins(24, 12, 24, 12)
        line.setSpacing(8)
        line.addWidget(ui_theme.mark_label())
        brand = QLabel("SimpleLogin")
        brand.setObjectName("brand")
        line.addWidget(brand)
        brand_sub = QLabel("证书链工具")
        brand_sub.setObjectName("brandSub")
        line.addWidget(brand_sub)
        line.addStretch(1)
        pill = QLabel("本地运行 · 私钥不出本机")
        pill.setObjectName("pill")
        line.addWidget(pill)
        return bar

    def new_form(self) -> QFormLayout:
        form = QFormLayout()
        form.setContentsMargins(0, 0, 0, 0)
        form.setHorizontalSpacing(16)
        form.setVerticalSpacing(10)
        form.setLabelAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
        form.setFieldGrowthPolicy(QFormLayout.FieldGrowthPolicy.ExpandingFieldsGrow)
        return form

    def hint(self, text: str) -> QLabel:
        lab = QLabel(text)
        lab.setObjectName("hint")
        lab.setWordWrap(True)
        return lab

    # ---------------- 根证书 ----------------

    def build_root_tab(self) -> QWidget:
        page = QWidget()
        layout = QVBoxLayout(page)
        layout.setContentsMargins(0, 16, 0, 0)
        layout.setSpacing(12)

        card = ui_theme.Card("根证书", "一旦生成就是整条链的信任锚，私钥请离线保管。")
        form = self.new_form()

        self.root_subject = QLineEdit("星海")
        self.root_days = QSpinBox()
        self.root_days.setRange(0, 36500)
        self.root_days.setValue(3650)
        self.root_days.setSuffix(" 天（0 = 永久）")
        self.root_note = QLineEdit()

        self.root_depth = QComboBox()
        for value, label in MAX_DEPTH_CHOICES:
            self.root_depth.addItem(label, value)

        self.root_out = QLineEdit(str(Path("keys") / "root.lc"))
        self.root_key = QLineEdit(str(Path("keys") / "root.key"))
        self.root_pub = QLineEdit(str(Path("keys") / "root.pub"))

        form.addRow("根证书主体", self.root_subject)
        form.addRow("有效期", self.root_days)
        form.addRow("备注", self.root_note)
        form.addRow("剩余可签发层数", self.root_depth)
        form.addRow("证书输出", row(self.root_out, "另存为", lambda: self.pick(self.root_out, True, LC_FILTER)))
        form.addRow("私钥输出", row(self.root_key, "另存为", lambda: self.pick(self.root_key, True, KEY_FILTER)))
        form.addRow("公钥输出", row(self.root_pub, "另存为", lambda: self.pick(self.root_pub, True, "公钥 (*.pub)")))
        card.add_layout(form)

        submit = ui_theme.primary(QPushButton("生成根证书"))
        submit.clicked.connect(self.do_root)
        actions = QHBoxLayout()
        actions.addStretch(1)
        actions.addWidget(submit)
        card.body.addLayout(actions)

        layout.addWidget(card)
        layout.addWidget(
            self.hint(
                "公钥文件里的那一行 base64 需要内置到客户端；私钥不要提交、不要走聊天工具。\n"
                "建议有效期 10 年左右，别签永久——到期是最后一道兜底。"
            )
        )
        layout.addStretch(1)
        return page

    def do_root(self) -> None:
        subject = self.root_subject.text().strip()
        if not subject:
            QMessageBox.warning(self, "缺少内容", "根证书主体不能为空")
            return

        class Args:
            pass

        args = Args()
        args.subject = subject
        args.days = self.root_days.value()
        args.note = self.root_note.text().strip()
        args.max_depth = self.root_depth.currentData()
        args.out = self.root_out.text().strip()
        args.key = self.root_key.text().strip()
        args.pub_out = self.root_pub.text().strip()

        try:
            cc.cmd_root(args)
        except (Exception, SystemExit) as exc:  # noqa: BLE001  命令行版用 SystemExit 报错
            QMessageBox.critical(self, "生成失败", str(exc) or "未知错误")
            return
        QMessageBox.information(
            self,
            "已生成",
            f"证书：{args.out}\n私钥：{args.key}\n公钥：{args.pub_out}\n\n"
            "下一步：把这个公钥发给开发者内置到客户端，再用「签发下级证书」签顶级证书。",
        )

    # ---------------- 签发下级 ----------------

    def build_issue_tab(self) -> QWidget:
        page = QWidget()
        layout = QVBoxLayout(page)
        layout.setContentsMargins(0, 16, 0, 0)
        layout.setSpacing(12)

        card = ui_theme.Card(
            "签发下级证书",
            "只能签比自己低一级：顶级→L3/L2.5/L2/L1，L3→L2.5/L2/L1，L2.5→L2/L1，L2→L1。",
        )
        form = self.new_form()

        self.parent_file = QLineEdit()
        self.parent_file.editingFinished.connect(self.reload_parent)
        self.parent_key = QLineEdit()

        self.parent_info = QLabel("尚未选择父证书")
        self.parent_info.setWordWrap(True)

        self.issue_level = QComboBox()
        self.issue_subject = QLineEdit()
        self.issue_subject.setPlaceholderText("被授权人，例如 张三 / Bobo")
        self.issue_note = QLineEdit()
        self.issue_days = QSpinBox()
        self.issue_days.setRange(0, 36500)
        self.issue_days.setValue(365)
        self.issue_days.setSuffix(" 天（0 = 永久）")

        self.issue_out = QLineEdit()
        self.issue_key = QLineEdit()

        form.addRow("父证书链", row(self.parent_file, "浏览", lambda: self.pick_parent()))
        form.addRow("父私钥", row(self.parent_key, "浏览", lambda: self.pick(self.parent_key, False, KEY_FILTER)))
        form.addRow("签发者", self.parent_info)
        form.addRow("授权等级", self.issue_level)
        form.addRow("被授权人", self.issue_subject)
        form.addRow("授权信息", self.issue_note)
        form.addRow("有效期", self.issue_days)
        form.addRow("证书链输出", row(self.issue_out, "另存为", lambda: self.pick(self.issue_out, True, LC_FILTER)))
        form.addRow("私钥输出", row(self.issue_key, "另存为", lambda: self.pick(self.issue_key, True, KEY_FILTER)))
        card.add_layout(form)

        submit = ui_theme.primary(QPushButton("签发"))
        submit.clicked.connect(self.do_issue)
        actions = QHBoxLayout()
        actions.setSpacing(10)
        actions.addStretch(1)
        actions.addWidget(submit)
        card.body.addLayout(actions)

        # 一键复制本机 HWID：L3 签 L2 要求这台电脑在云端白名单里
        self.copy_hwid_button = QPushButton(f"复制 HWID（{cc.local_hwid()}）")
        self.copy_hwid_button.setToolTip(
            "复制本机 HWID 到剪贴板。\n"
            "L3 签发 L2 时，这台电脑的 HWID 必须在云端 cert/hwid.json 白名单里"
            "（L2.5 签 L2 不需要白名单），"
            "否则会提示「请在授权的电脑上签发」。"
        )
        self.copy_hwid_button.clicked.connect(self.do_copy_hwid)

        layout.addWidget(card)
        foot = QHBoxLayout()
        foot.setSpacing(10)
        foot.addWidget(self.copy_hwid_button)
        foot.addWidget(self.hint("L3 签 L2 需要这台电脑在云端白名单里，先复制 HWID 贴给管理员。"), 1)
        layout.addLayout(foot)
        layout.addStretch(1)
        return page

    def do_copy_hwid(self) -> None:
        hwid = cc.local_hwid()
        QApplication.clipboard().setText(hwid)
        original = self.copy_hwid_button.text()
        self.copy_hwid_button.setText(f"已复制 {hwid}")
        self.copy_hwid_button.setEnabled(False)

        def restore() -> None:
            self.copy_hwid_button.setText(original)
            self.copy_hwid_button.setEnabled(True)

        QTimer.singleShot(1500, restore)

    def pick_parent(self) -> None:
        self.pick(self.parent_file, False, LC_FILTER)
        self.reload_parent()

    def reload_parent(self) -> None:
        path = Path(self.parent_file.text().strip())
        if not path.is_file():
            return
        try:
            certs = cc.read_chain(path)
            cc.verify_chain(certs)
        except Exception as exc:  # noqa: BLE001
            self.parent_info.setText(f"父证书有问题：{exc}")
            self.issue_level.clear()
            return

        leaf = certs[0]["payload"]
        self.parent_info.setText(
            f"{leaf['subject']}（{cc.level_text(leaf)}，有效期至 {cc.fmt_time(leaf.get('exp'))}）"
        )

        allowed = cc.CHILDREN.get(leaf["level"], set())
        self.issue_level.clear()
        order = ["TOP", "L3", "L2.5", "L2", "L1"]
        for level in order:
            if level in allowed:
                self.issue_level.addItem(cc.LEVEL_LABEL[level], level)

        # 输出路径默认跟着被授权人和父目录走
        if not self.issue_out.text().strip():
            self.issue_out.setText(str(path.with_name("new.lc")))
        if not self.issue_key.text().strip():
            self.issue_key.setText(str(path.with_name("new.key")))

        if not allowed:
            self.parent_info.setText(self.parent_info.text() + "  ← 本级已不能签发下级")

    def do_issue(self) -> None:
        parent = self.parent_file.text().strip()
        parent_key = self.parent_key.text().strip()
        level = self.issue_level.currentData()
        subject = self.issue_subject.text().strip()
        out = self.issue_out.text().strip()
        key = self.issue_key.text().strip()

        if not parent or not parent_key:
            QMessageBox.warning(self, "缺少内容", "请先选择父证书链和父私钥")
            return
        if not level:
            QMessageBox.warning(self, "缺少内容", "父证书已不能再签发下级")
            return
        if not subject:
            QMessageBox.warning(self, "缺少内容", "被授权人不能为空")
            return
        if not out or not key:
            QMessageBox.warning(self, "缺少内容", "请指定证书链和私钥的输出路径")
            return

        class Args:
            pass

        args = Args()
        args.parent = parent
        args.parent_key = parent_key
        args.level = level
        args.subject = subject
        args.note = self.issue_note.text().strip()
        args.days = self.issue_days.value()
        args.out = out
        args.key = key

        try:
            cc.cmd_issue(args)
        except (Exception, SystemExit) as exc:  # noqa: BLE001  命令行版用 SystemExit 报错
            QMessageBox.critical(self, "签发失败", str(exc) or "未知错误")
            return
        QMessageBox.information(
            self,
            "已签发",
            f"证书链：{out}\n私钥：{key}\n\n私钥只给本级持有者，证书链可以直接发给对方导入。",
        )

    # ---------------- 校验 ----------------

    def build_verify_tab(self) -> QWidget:
        page = QWidget()
        layout = QVBoxLayout(page)
        layout.setContentsMargins(0, 16, 0, 0)
        layout.setSpacing(12)

        card = ui_theme.Card("查看与校验", "读证书链、验签名与防跳级绑定，可选顺带查云端黑名单。")
        self.verify_file = QLineEdit()
        self.verify_ban = QCheckBox("同时检查云端黑名单")
        card.add(row(self.verify_file, "浏览", lambda: self.pick(self.verify_file, False, LC_FILTER)))
        card.add(self.verify_ban)

        button = ui_theme.primary(QPushButton("校验"))
        button.clicked.connect(self.do_verify)
        actions = QHBoxLayout()
        actions.addStretch(1)
        actions.addWidget(button)
        card.body.addLayout(actions)

        self.verify_out = QPlainTextEdit()
        self.verify_out.setReadOnly(True)
        self.verify_out.setPlaceholderText("校验结果会显示在这里：层级树、序列号、授权人、有效期")

        layout.addWidget(card)
        layout.addWidget(self.verify_out, 1)
        return page

    def do_verify(self) -> None:
        path = Path(self.verify_file.text().strip())
        if not path.is_file():
            QMessageBox.warning(self, "缺少内容", "请先选择证书链文件")
            return
        try:
            certs = cc.read_chain(path)
            cc.verify_chain(certs)
            # 客户端现在强制要求这一行：没有它，删掉第一张证书就能冒充上级
            bind = cc.read_bind(path)
            if bind is None:
                raise cc.ChainError(
                    "缺少防跳级绑定行（旧格式），客户端会拒绝导入。\n"
                    "用叶证书私钥补一行：python tools/certchain.py rebind "
                    f"--chain {path} --key <叶私钥>"
                )
            cc.verify_bind(bind, certs)
        except Exception as exc:  # noqa: BLE001
            self.verify_out.setPlainText(f"校验失败：{exc}")
            return

        banned = cc.fetch_ban(cc.BAN_URL) if self.verify_ban.isChecked() else {}
        text = f"校验通过，共 {len(certs)} 级：\n\n" + chain_tree_text(certs, banned)

        leaf = certs[0]
        hit = banned.get(cc.b64e(leaf["sig"])) or banned.get(leaf["payload"].get("serial"))
        if hit:
            text += f"\n\n叶证书已被拉黑（原因：{hit}），客户端会拒绝导入"
        self.verify_out.setPlainText(text)

    # ---------------- 公共 ----------------

    def pick(self, edit: QLineEdit, save: bool, filt: str) -> None:
        current = edit.text().strip()
        if save:
            path, _ = QFileDialog.getSaveFileName(self, "选择输出文件", current, filt)
        else:
            path, _ = QFileDialog.getOpenFileName(self, "选择文件", current, filt)
        if path:
            edit.setText(path)


def main() -> int:
    # 用 pythonw 启动时没有控制台，cmd_root/cmd_issue 里的 print 会炸，先把输出接住
    if sys.stdout is None:
        sys.stdout = io.StringIO()
    if sys.stderr is None:
        sys.stderr = io.StringIO()

    app = QApplication.instance() or QApplication(sys.argv)
    ui_theme.apply(app)
    window = ChainWindow()
    window.show()
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
