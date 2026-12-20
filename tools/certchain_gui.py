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
    QGroupBox,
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
    layout.addWidget(edit, 1)
    btn = QPushButton(button_text)
    btn.clicked.connect(on_click)
    layout.addWidget(btn)
    return box


class ChainWindow(QWidget):
    def __init__(self) -> None:
        super().__init__()
        self.setWindowTitle("SimpleLogin 证书链工具")
        self.resize(720, 560)

        tabs = QTabWidget()
        tabs.addTab(self.build_root_tab(), "生成根证书")
        tabs.addTab(self.build_issue_tab(), "签发下级证书")
        tabs.addTab(self.build_verify_tab(), "查看与校验")

        layout = QVBoxLayout(self)
        layout.addWidget(tabs)

    # ---------------- 根证书 ----------------

    def build_root_tab(self) -> QWidget:
        page = QWidget()
        form = QFormLayout()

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

        form.addRow("根证书主体:", self.root_subject)
        form.addRow("有效期:", self.root_days)
        form.addRow("备注:", self.root_note)
        form.addRow("剩余可签发层数:", self.root_depth)
        form.addRow("证书输出:", row(self.root_out, "另存为", lambda: self.pick(self.root_out, True, LC_FILTER)))
        form.addRow("私钥输出:", row(self.root_key, "另存为", lambda: self.pick(self.root_key, True, KEY_FILTER)))
        form.addRow("公钥输出:", row(self.root_pub, "另存为", lambda: self.pick(self.root_pub, True, "公钥 (*.pub)")))

        group = QGroupBox("根证书一旦生成就是整条链的信任锚，私钥请离线保管")
        group.setLayout(form)

        tip = QLabel(
            "公钥文件里的那一行 base64 需要内置到客户端；私钥不要提交、不要走聊天工具。\n"
            "建议有效期 10 年左右，别签永久——到期是最后一道兜底。"
        )
        tip.setWordWrap(True)

        submit = QPushButton("生成根证书")
        submit.clicked.connect(self.do_root)

        layout = QVBoxLayout(page)
        layout.addWidget(group)
        layout.addWidget(tip)
        layout.addWidget(submit)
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
        form = QFormLayout()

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

        form.addRow("父证书链:", row(self.parent_file, "浏览", lambda: self.pick_parent()))
        form.addRow("父私钥:", row(self.parent_key, "浏览", lambda: self.pick(self.parent_key, False, KEY_FILTER)))
        form.addRow("签发者:", self.parent_info)
        form.addRow("授权等级:", self.issue_level)
        form.addRow("被授权人:", self.issue_subject)
        form.addRow("授权信息:", self.issue_note)
        form.addRow("有效期:", self.issue_days)
        form.addRow("证书链输出:", row(self.issue_out, "另存为", lambda: self.pick(self.issue_out, True, LC_FILTER)))
        form.addRow("私钥输出:", row(self.issue_key, "另存为", lambda: self.pick(self.issue_key, True, KEY_FILTER)))

        group = QGroupBox("只能签比自己低一级的证书：顶级→L3/L2/L1，L3→L2/L1，L2→L1")
        group.setLayout(form)

        submit = QPushButton("签发")
        submit.clicked.connect(self.do_issue)

        # 左下角：一键复制本机 HWID。L3 签发 L2 要求这台电脑在云端白名单里，
        # 直接把值贴给管理员（或者自己写进 cert/hwid.json）最省事
        self.copy_hwid_button = QPushButton(f"复制 HWID（{cc.local_hwid()}）")
        self.copy_hwid_button.setToolTip(
            "复制本机 HWID 到剪贴板。\n"
            "L3 签发 L2 时，这台电脑的 HWID 必须在云端 cert/hwid.json 白名单里，"
            "否则会提示「请在授权的电脑上签发」。"
        )
        self.copy_hwid_button.clicked.connect(self.do_copy_hwid)

        actions = QHBoxLayout()
        actions.addWidget(self.copy_hwid_button)
        actions.addStretch(1)

        layout = QVBoxLayout(page)
        layout.addWidget(group)
        layout.addWidget(submit)
        layout.addLayout(actions)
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
        order = ["TOP", "L3", "L2", "L1"]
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
        self.verify_file = QLineEdit()
        self.verify_ban = QCheckBox("同时检查云端黑名单")
        self.verify_out = QPlainTextEdit()
        self.verify_out.setReadOnly(True)

        button = QPushButton("校验")
        button.clicked.connect(self.do_verify)

        layout = QVBoxLayout(page)
        layout.addWidget(row(self.verify_file, "浏览", lambda: self.pick(self.verify_file, False, LC_FILTER)))
        layout.addWidget(self.verify_ban)
        layout.addWidget(button)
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
    window = ChainWindow()
    window.show()
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
