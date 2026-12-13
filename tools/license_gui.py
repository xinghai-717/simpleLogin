#!/usr/bin/env python3
"""SimpleLogin 调试授权签发工具（Qt 图形界面）

签名逻辑和命令行版 `tools/license_gen.py` 共用，产出的授权文件完全通用。

    python tools\\license_gui.py

依赖：PySide6。私钥默认读 `keys\\license.key`。
"""

from __future__ import annotations

import base64
import sys
import time
from pathlib import Path

from PySide6.QtCore import QPointF, QRectF, Qt
from PySide6.QtGui import (
    QColor,
    QFontDatabase,
    QIcon,
    QKeySequence,
    QLinearGradient,
    QPainter,
    QPainterPath,
    QPen,
    QPixmap,
    QPolygonF,
    QShortcut,
)
from PySide6.QtWidgets import (
    QApplication,
    QButtonGroup,
    QCheckBox,
    QComboBox,
    QFileDialog,
    QFrame,
    QGraphicsDropShadowEffect,
    QGridLayout,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QMessageBox,
    QPlainTextEdit,
    QPushButton,
    QSizePolicy,
    QSpinBox,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

sys.path.insert(0, str(Path(__file__).resolve().parent))

from license_gen import (  # noqa: E402  同目录模块
    BUILTIN_PUBLIC_KEYS,
    KEY_ID,
    LEVEL_DESC,
    build_claims,
    encode_license,
    format_time,
    load_seed,
    public_key_from_seed,
    verify_license,
)

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_KEY = ROOT / "keys" / "license.key"
ASSET_DIR = Path.home() / "AppData" / "Local" / "Temp" / "simplelogin_license_gui"

ACCENT = "#3b6ef6"
INK = "#101828"
MUTED = "#667085"
LINE = "#e6e8ee"
OK = "#12805c"
ERR = "#b42318"

LEVEL_ITEMS = [
    ("L3", "L3-Owner", LEVEL_DESC["L3-Owner"], "#b54708", "#fef0c7"),
    ("L2", "L2-Admin", LEVEL_DESC["L2-Admin"], "#175cd3", "#e8f0fe"),
    ("L1", "L1-User", LEVEL_DESC["L1-User"], "#067647", "#e7f6ec"),
]


# --------------------------------------------------------------------- 图标
def draw_logo(size: int = 160) -> QPixmap:
    pm = QPixmap(size, size)
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.Antialiasing)

    grad = QLinearGradient(0, 0, size, size)
    grad.setColorAt(0.0, QColor("#5b8bfb"))
    grad.setColorAt(1.0, QColor("#2f55d4"))
    block = QPainterPath()
    block.addRoundedRect(QRectF(0, 0, size, size), size * 0.27, size * 0.27)
    p.fillPath(block, grad)

    pen = QPen(QColor(255, 255, 255, 240))
    pen.setWidthF(size * 0.072)
    pen.setCapStyle(Qt.RoundCap)
    p.setPen(pen)
    p.setBrush(Qt.NoBrush)
    head = QRectF(size * 0.27, size * 0.27, size * 0.28, size * 0.28)
    p.drawEllipse(head)
    p.drawLine(
        QPointF(head.center().x() + head.width() * 0.35, head.center().y() + head.height() * 0.35),
        QPointF(size * 0.73, size * 0.73),
    )
    p.drawLine(QPointF(size * 0.73, size * 0.73), QPointF(size * 0.73, size * 0.84))
    p.drawLine(QPointF(size * 0.81, size * 0.65), QPointF(size * 0.81, size * 0.76))
    p.end()
    return pm


def make_assets() -> dict[str, str]:
    """勾选符号、下拉箭头画成 png，供样式表引用"""
    ASSET_DIR.mkdir(parents=True, exist_ok=True)
    paths: dict[str, str] = {}

    pm = QPixmap(32, 32)
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.Antialiasing)
    p.setPen(QPen(QColor("#ffffff"), 3.4, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
    p.drawPolyline(QPolygonF([QPointF(7, 17), QPointF(13, 23), QPointF(25, 10)]))
    p.end()
    paths["check"] = str(ASSET_DIR / "check.png").replace("\\", "/")
    pm.save(paths["check"])

    pm = QPixmap(32, 32)
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.Antialiasing)
    p.setPen(QPen(QColor(MUTED), 3.2, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
    p.drawPolyline(QPolygonF([QPointF(9, 13), QPointF(16, 20), QPointF(23, 13)]))
    p.end()
    paths["chevron"] = str(ASSET_DIR / "chevron.png").replace("\\", "/")
    pm.save(paths["chevron"])

    return paths


def stylesheet(assets: dict[str, str]) -> str:
    return f"""
    QWidget#root {{ background: #f4f6f9; }}
    QFrame#card {{
        background: #ffffff;
        border: 1px solid {LINE};
        border-radius: 14px;
    }}
    QLabel {{ color: {INK}; background: transparent; }}
    QLabel#title {{ font-size: 20px; font-weight: 600; }}
    QLabel#subtitle {{ font-size: 12px; color: {MUTED}; }}
    QLabel#fieldLabel {{ font-size: 13px; color: #475467; }}
    QLabel#hint {{ font-size: 12px; color: #98a2b3; }}
    QLabel#sectionTitle {{ font-size: 12px; color: {MUTED}; font-weight: 600; }}

    QLineEdit, QPlainTextEdit, QSpinBox {{
        background: #ffffff;
        border: 1px solid #dfe3ea;
        border-radius: 8px;
        padding: 6px 10px;
        font-size: 13px;
        color: {INK};
        selection-background-color: #ccdafc;
        selection-color: {INK};
    }}
    QLineEdit:hover, QPlainTextEdit:hover, QSpinBox:hover {{ border-color: #c9d1dd; }}
    QLineEdit:focus, QPlainTextEdit:focus, QSpinBox:focus {{ border-color: {ACCENT}; }}
    QLineEdit:disabled, QSpinBox:disabled {{
        background: #f4f5f7; color: #98a2b3; border-color: #e8eaef;
    }}
    QPlainTextEdit#output {{
        background: #fbfcfd;
        border: 1px solid #e8eaef;
        border-radius: 10px;
        padding: 10px;
        color: #334155;
    }}

    QComboBox {{
        background: #ffffff;
        border: 1px solid #dfe3ea;
        border-radius: 8px;
        padding: 6px 10px;
        font-size: 13px;
        color: {INK};
    }}
    QComboBox:hover {{ border-color: #c9d1dd; }}
    QComboBox:focus {{ border-color: {ACCENT}; }}
    QComboBox::drop-down {{ border: none; width: 28px; }}
    QComboBox::down-arrow {{ image: url("{assets['chevron']}"); width: 12px; height: 12px; }}
    QComboBox QAbstractItemView {{
        border: 1px solid {LINE};
        border-radius: 8px;
        background: #ffffff;
        selection-background-color: #eef3fe;
        selection-color: {INK};
        outline: none;
        padding: 4px;
    }}

    QSpinBox::up-button, QSpinBox::down-button {{ width: 0; border: none; }}

    QCheckBox {{ font-size: 13px; color: #344054; spacing: 7px; }}
    QCheckBox::indicator {{
        width: 16px; height: 16px;
        border: 1px solid #cfd6e0;
        border-radius: 5px;
        background: #ffffff;
    }}
    QCheckBox::indicator:hover {{ border-color: #b3bccb; }}
    QCheckBox::indicator:checked {{
        background: {ACCENT};
        border-color: {ACCENT};
        image: url("{assets['check']}");
    }}

    QPushButton#primary {{
        background: {ACCENT};
        color: #ffffff;
        border: none;
        border-radius: 9px;
        padding: 9px 22px;
        font-size: 13px;
        font-weight: 600;
    }}
    QPushButton#primary:hover {{ background: #2f5be0; }}
    QPushButton#primary:pressed {{ background: #264bbd; }}
    QPushButton#primary:disabled {{ background: #c6d4f8; color: #ffffff; }}

    QPushButton#ghost {{
        background: #ffffff;
        color: #344054;
        border: 1px solid #d8dde6;
        border-radius: 9px;
        padding: 8px 16px;
        font-size: 13px;
    }}
    QPushButton#ghost:hover {{ background: #f7f8fa; border-color: #c5ccd8; }}
    QPushButton#ghost:pressed {{ background: #eef0f4; }}
    QPushButton#ghost:disabled {{ color: #a9b1bd; border-color: #eaecf0; background: #fbfcfd; }}

    QPushButton#tab {{
        background: transparent;
        border: none;
        border-radius: 8px;
        padding: 7px 22px;
        font-size: 13px;
        color: {MUTED};
    }}
    QPushButton#tab:hover {{ color: #344054; }}
    QPushButton#tab:checked {{
        background: #ffffff;
        color: {INK};
        font-weight: 600;
    }}
    QWidget#segment {{ background: #e9ecf1; border-radius: 10px; }}

    QPlainTextEdit QScrollBar:vertical {{ background: transparent; width: 10px; margin: 2px; }}
    QPlainTextEdit QScrollBar::handle:vertical {{
        background: #d3d9e2; border-radius: 5px; min-height: 30px;
    }}
    QPlainTextEdit QScrollBar::handle:vertical:hover {{ background: #bcc5d2; }}
    QPlainTextEdit QScrollBar::add-line:vertical,
    QPlainTextEdit QScrollBar::sub-line:vertical {{ height: 0; }}
    """


# --------------------------------------------------------------------- 组件
def shadow(widget: QWidget, blur: int = 26, alpha: int = 24, dy: int = 3) -> None:
    effect = QGraphicsDropShadowEffect(widget)
    effect.setBlurRadius(blur)
    effect.setOffset(0, dy)
    effect.setColor(QColor(16, 24, 40, alpha))
    widget.setGraphicsEffect(effect)


def field_label(text: str) -> QLabel:
    label = QLabel(text)
    label.setObjectName("fieldLabel")
    label.setFixedWidth(72)
    return label


class Card(QFrame):
    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setObjectName("card")
        self._layout = QVBoxLayout(self)
        self._layout.setContentsMargins(22, 20, 22, 20)
        self._layout.setSpacing(13)
        self._layout.setSizeConstraint(QVBoxLayout.SetDefaultConstraint)

    def body(self) -> QVBoxLayout:
        return self._layout


class LicenseWindow(QWidget):
    def __init__(self) -> None:
        super().__init__()
        self.setObjectName("root")
        self.setWindowTitle("SimpleLogin 调试授权签发")
        self.setWindowIcon(QIcon(draw_logo(256)))
        self.resize(920, 740)
        self.setMinimumSize(860, 700)

        self.assets = make_assets()
        self.token = ""

        self._build()
        self._bind_shortcuts()
        self.check_key()

    # ------------------------------------------------------------- 布局
    def _build(self) -> None:
        outer = QVBoxLayout(self)
        outer.setContentsMargins(26, 22, 26, 14)
        outer.setSpacing(14)

        outer.addLayout(self._build_header())
        outer.addWidget(self._build_tabs())

        self.stack = QStackedWidget()
        self.stack.addWidget(self._build_issue_page())
        self.stack.addWidget(self._build_verify_page())
        outer.addWidget(self.stack, 1)

        outer.addLayout(self._build_status())

    def _build_header(self) -> QHBoxLayout:
        row = QHBoxLayout()
        row.setSpacing(14)

        logo = QLabel()
        logo.setPixmap(draw_logo(48))
        logo.setFixedSize(48, 48)
        row.addWidget(logo, 0, Qt.AlignVCenter)

        text = QVBoxLayout()
        text.setSpacing(3)
        title = QLabel("调试授权签发")
        title.setObjectName("title")
        subtitle = QLabel("Ed25519 签名 · 产出的 .key 与 Rust 版 license-gen 通用")
        subtitle.setObjectName("subtitle")
        text.addWidget(title)
        text.addWidget(subtitle)
        row.addLayout(text, 0)
        row.addStretch(1)
        return row

    def _build_tabs(self) -> QWidget:
        wrap = QWidget()
        wrap.setObjectName("segment")
        wrap.setFixedHeight(42)
        wrap.setSizePolicy(QSizePolicy.Maximum, QSizePolicy.Fixed)

        layout = QHBoxLayout(wrap)
        layout.setContentsMargins(4, 4, 4, 4)
        layout.setSpacing(2)

        self.tab_group = QButtonGroup(self)
        self.tab_group.setExclusive(True)
        for idx, text in enumerate(["签发授权", "校验授权"]):
            btn = QPushButton(text)
            btn.setObjectName("tab")
            btn.setCheckable(True)
            btn.setCursor(Qt.PointingHandCursor)
            btn.setChecked(idx == 0)
            self.tab_group.addButton(btn, idx)
            layout.addWidget(btn)
        self.tab_group.idClicked.connect(lambda i: self.stack.setCurrentIndex(i))
        return wrap

    def _build_issue_page(self) -> QWidget:
        page = QWidget()
        layout = QVBoxLayout(page)
        layout.setContentsMargins(0, 0, 0, 0)

        card = Card()
        shadow(card)
        body = card.body()

        key_row = QHBoxLayout()
        key_row.setSpacing(8)
        self.key_edit = QLineEdit(str(DEFAULT_KEY))
        self.key_edit.setMinimumHeight(34)
        browse = QPushButton("浏览")
        browse.setObjectName("ghost")
        browse.setCursor(Qt.PointingHandCursor)
        browse.clicked.connect(self.browse_key)
        key_row.addWidget(self.key_edit, 1)
        key_row.addWidget(browse)

        key_col = QVBoxLayout()
        key_col.setSpacing(6)
        key_col.addLayout(key_row)
        self.key_state = QLabel("")
        self.key_state.setObjectName("hint")
        key_col.addWidget(self.key_state)
        body.addLayout(self._row("私钥", key_col))

        self.licensee_edit = QLineEdit()
        self.licensee_edit.setPlaceholderText("使用者的姓名或机器名，会显示在「设置 → 高级」")
        self.licensee_edit.setMinimumHeight(34)
        body.addLayout(self._row("被授权人", self.licensee_edit))

        self.issuer_edit = QLineEdit("星海")
        self.issuer_edit.setMinimumHeight(34)
        body.addLayout(self._row("授权人", self.issuer_edit))

        self.level_box = QComboBox()
        self.level_box.setMinimumHeight(34)
        self.level_box.setCursor(Qt.PointingHandCursor)
        for _, code, desc, _, _ in LEVEL_ITEMS:
            self.level_box.addItem(f"{code}　·　{desc}", code)
        body.addLayout(self._row("授权等级", self.level_box))

        self.note_edit = QLineEdit()
        self.note_edit.setPlaceholderText("可选，比如「联调期临时开放」")
        self.note_edit.setMinimumHeight(34)
        body.addLayout(self._row("授权信息", self.note_edit))

        exp_row = QHBoxLayout()
        exp_row.setSpacing(10)
        self.permanent_check = QCheckBox("永久有效")
        self.permanent_check.setChecked(True)
        self.permanent_check.toggled.connect(self._toggle_days)
        self.days_spin = QSpinBox()
        self.days_spin.setRange(1, 3650)
        self.days_spin.setValue(90)
        self.days_spin.setFixedWidth(92)
        self.days_spin.setMinimumHeight(34)
        self.days_spin.setEnabled(False)
        days_unit = QLabel("天")
        days_unit.setObjectName("hint")
        exp_row.addWidget(self.permanent_check)
        exp_row.addSpacing(6)
        exp_row.addWidget(self.days_spin)
        exp_row.addWidget(days_unit)
        exp_row.addStretch(1)
        body.addLayout(self._row("有效期", exp_row))

        actions = QHBoxLayout()
        actions.setSpacing(9)
        generate = QPushButton("生成授权")
        generate.setObjectName("primary")
        generate.setCursor(Qt.PointingHandCursor)
        generate.clicked.connect(self.generate)
        reset = QPushButton("清空")
        reset.setObjectName("ghost")
        reset.setCursor(Qt.PointingHandCursor)
        reset.clicked.connect(self.reset_form)
        actions.addWidget(generate)
        actions.addWidget(reset)
        actions.addStretch(1)
        body.addLayout(actions)

        head = QHBoxLayout()
        head.setSpacing(8)
        section = QLabel("授权串")
        section.setObjectName("sectionTitle")
        self.out_badge = QLabel("等待生成")
        self.out_badge.setStyleSheet(
            f"background:#f2f4f7; color:{MUTED}; font-size:11px; padding:3px 9px; border-radius:9px;"
        )
        self.copy_btn = QPushButton("复制")
        self.copy_btn.setObjectName("ghost")
        self.copy_btn.setCursor(Qt.PointingHandCursor)
        self.copy_btn.setEnabled(False)
        self.copy_btn.clicked.connect(self.copy_token)
        self.save_btn = QPushButton("保存为文件")
        self.save_btn.setObjectName("ghost")
        self.save_btn.setCursor(Qt.PointingHandCursor)
        self.save_btn.setEnabled(False)
        self.save_btn.clicked.connect(self.save_token)

        head.addWidget(section)
        head.addWidget(self.out_badge)
        head.addStretch(1)
        head.addWidget(self.copy_btn)
        head.addWidget(self.save_btn)
        body.addLayout(head)

        self.output = QPlainTextEdit()
        self.output.setObjectName("output")
        self.output.setReadOnly(True)
        self.output.setMinimumHeight(130)
        self.output.setLineWrapMode(QPlainTextEdit.WidgetWidth)
        self.output.setPlaceholderText("生成的授权串会出现在这里，复制后粘到「设置 → 高级」的导入框")
        mono = QFontDatabase.systemFont(QFontDatabase.FixedFont)
        mono.setPointSize(9)
        self.output.setFont(mono)
        body.addWidget(self.output, 1)

        layout.addWidget(card)
        return page

    def _build_verify_page(self) -> QWidget:
        page = QWidget()
        layout = QVBoxLayout(page)
        layout.setContentsMargins(0, 0, 0, 0)

        card = Card()
        shadow(card)
        body = card.body()

        hint = QLabel("把授权串贴进来，或者从文件读取")
        hint.setObjectName("hint")
        body.addWidget(hint)

        self.verify_input = QPlainTextEdit()
        self.verify_input.setObjectName("output")
        self.verify_input.setMinimumHeight(88)
        self.verify_input.setMaximumHeight(120)
        self.verify_input.setLineWrapMode(QPlainTextEdit.WidgetWidth)
        self.verify_input.setPlaceholderText("把授权串粘贴到这里，或点下面的「从文件读取」")
        mono = QFontDatabase.systemFont(QFontDatabase.FixedFont)
        mono.setPointSize(9)
        self.verify_input.setFont(mono)
        body.addWidget(self.verify_input)

        btns = QHBoxLayout()
        btns.setSpacing(8)
        run = QPushButton("校验")
        run.setObjectName("primary")
        run.setCursor(Qt.PointingHandCursor)
        run.clicked.connect(self.verify)
        load = QPushButton("从文件读取")
        load.setObjectName("ghost")
        load.setCursor(Qt.PointingHandCursor)
        load.clicked.connect(self.load_verify_file)
        clear = QPushButton("清空")
        clear.setObjectName("ghost")
        clear.setCursor(Qt.PointingHandCursor)
        clear.clicked.connect(lambda: self.verify_input.clear())
        btns.addWidget(run)
        btns.addWidget(load)
        btns.addWidget(clear)
        btns.addStretch(1)
        body.addLayout(btns)

        self.verify_headline = QLabel("等待校验")
        self.verify_headline.setStyleSheet(f"font-size:14px; font-weight:600; color:{MUTED};")
        body.addWidget(self.verify_headline)

        grid = QGridLayout()
        grid.setHorizontalSpacing(18)
        grid.setVerticalSpacing(9)
        grid.setColumnMinimumWidth(0, 72)
        self.verify_rows: dict[str, QLabel] = {}
        for row, name in enumerate(["授权人", "被授权人", "授权等级", "授权信息", "有效期", "状态"]):
            key = QLabel(name)
            key.setObjectName("hint")
            value = QLabel("—")
            value.setStyleSheet(f"font-size:13px; color:{INK};")
            grid.addWidget(key, row, 0)
            grid.addWidget(value, row, 1)
            self.verify_rows[name] = value
        grid.setColumnStretch(1, 1)
        body.addLayout(grid)
        body.addStretch(1)

        layout.addWidget(card)
        return page

    def _build_status(self) -> QHBoxLayout:
        row = QHBoxLayout()
        row.setContentsMargins(4, 0, 4, 0)
        self.status_dot = QLabel("●")
        self.status_dot.setStyleSheet(f"color:{MUTED}; font-size:10px;")
        self.status_text = QLabel("就绪")
        self.status_text.setStyleSheet(f"font-size:12px; color:{MUTED};")
        row.addWidget(self.status_dot)
        row.addWidget(self.status_text)
        row.addStretch(1)
        return row

    def _row(self, label: str, widget) -> QHBoxLayout:
        row = QHBoxLayout()
        row.setSpacing(8)
        row.addWidget(field_label(label), 0, Qt.AlignVCenter)
        if isinstance(widget, (QHBoxLayout, QVBoxLayout)):
            row.addLayout(widget, 1)
        else:
            row.addWidget(widget, 1)
        return row

    def _bind_shortcuts(self) -> None:
        QShortcut(QKeySequence("Ctrl+Return"), self, activated=self.generate)

    # ------------------------------------------------------------- 逻辑
    def set_status(self, text: str, color: str = MUTED) -> None:
        self.status_dot.setStyleSheet(f"color:{color}; font-size:10px;")
        self.status_text.setStyleSheet(f"font-size:12px; color:{color};")
        self.status_text.setText(text)

    def _toggle_days(self, permanent: bool) -> None:
        self.days_spin.setEnabled(not permanent)

    def current_seed(self) -> bytes | None:
        try:
            return load_seed(Path(self.key_edit.text().strip()))
        except SystemExit as exc:
            QMessageBox.critical(self, "私钥读取失败", str(exc))
            return None

    def check_key(self) -> None:
        try:
            seed = load_seed(Path(self.key_edit.text().strip()))
        except SystemExit as exc:
            self.key_state.setText(str(exc))
            self.key_state.setStyleSheet(f"font-size:12px; color:{ERR};")
            return

        pub = base64.b64encode(public_key_from_seed(seed)).decode("ascii")
        if pub == BUILTIN_PUBLIC_KEYS[KEY_ID]:
            self.key_state.setText("✓  私钥正常，公钥与程序内置公钥一致")
            self.key_state.setStyleSheet(f"font-size:12px; color:{OK};")
        else:
            self.key_state.setText(f"✗  公钥不匹配，签出的授权软件不认：{pub}")
            self.key_state.setStyleSheet(f"font-size:12px; color:{ERR};")

    def browse_key(self) -> None:
        start = DEFAULT_KEY.parent if DEFAULT_KEY.parent.exists() else ROOT
        chosen, _ = QFileDialog.getOpenFileName(
            self, "选择私钥文件", str(start), "授权私钥 (*.key);;全部文件 (*)"
        )
        if chosen:
            self.key_edit.setText(chosen)
            self.check_key()
            self.set_status("已切换私钥")

    def reset_form(self) -> None:
        self.licensee_edit.clear()
        self.note_edit.clear()
        self.level_box.setCurrentIndex(0)
        self.permanent_check.setChecked(True)
        self.days_spin.setValue(90)
        self.token = ""
        self.output.clear()
        self.copy_btn.setEnabled(False)
        self.save_btn.setEnabled(False)
        self.out_badge.setText("等待生成")
        self.out_badge.setStyleSheet(
            f"background:#f2f4f7; color:{MUTED}; font-size:11px; padding:3px 9px; border-radius:9px;"
        )
        self.set_status("已清空")
        self.licensee_edit.setFocus()

    def generate(self) -> None:
        licensee = self.licensee_edit.text().strip()
        if not licensee:
            QMessageBox.warning(self, "缺少被授权人", "被授权人不能为空。")
            self.licensee_edit.setFocus()
            return

        seed = self.current_seed()
        if seed is None:
            return

        pub = base64.b64encode(public_key_from_seed(seed)).decode("ascii")
        if pub != BUILTIN_PUBLIC_KEYS[KEY_ID]:
            QMessageBox.critical(
                self,
                "私钥不匹配",
                "这把私钥推导出的公钥和程序内置公钥不一致，签出来的授权无法通过验签。",
            )
            return

        days: int | None = None
        if not self.permanent_check.isChecked():
            days = self.days_spin.value()
            if days <= 0:
                QMessageBox.warning(self, "天数不对", "有效天数需要是正整数。")
                return

        level = self.level_box.currentData()
        claims = build_claims(
            self.issuer_edit.text().strip() or "星海",
            licensee,
            level,
            self.note_edit.text().strip(),
            days,
        )

        try:
            token = encode_license(claims, seed)
            verify_license(token)  # 先自验一遍，别把签坏的授权发出去
        except SystemExit as exc:
            QMessageBox.critical(self, "签发失败", str(exc))
            return

        self.token = token
        self.output.setPlainText(token)
        self.copy_btn.setEnabled(True)
        self.save_btn.setEnabled(True)

        exp_text = "永久" if days is None else f"{days} 天 · 至 {format_time(claims['exp'])}"
        self.out_badge.setText(f"{claims['level']} · {exp_text}")
        fg, bg = next((f, b) for _, code, _, f, b in LEVEL_ITEMS if code == claims["level"])
        self.out_badge.setStyleSheet(
            f"background:{bg}; color:{fg}; font-size:11px; padding:3px 9px; border-radius:9px;"
        )
        self.set_status(f"已签发 · {licensee}（{claims['level']}）", OK)

    def copy_token(self) -> None:
        if not self.token:
            return
        QApplication.clipboard().setText(self.token)
        self.set_status("授权串已复制到剪贴板", OK)

    def save_token(self) -> None:
        if not self.token:
            return
        name = self.licensee_edit.text().strip() or "license"
        chosen, _ = QFileDialog.getSaveFileName(
            self, "保存授权文件", f"{name}.key", "授权文件 (*.key);;全部文件 (*)"
        )
        if not chosen:
            return
        Path(chosen).write_text(self.token, encoding="utf-8")
        self.set_status(f"已保存到 {chosen}", OK)

    def load_verify_file(self) -> None:
        chosen, _ = QFileDialog.getOpenFileName(
            self, "选择授权文件", str(ROOT), "授权文件 (*.key);;全部文件 (*)"
        )
        if not chosen:
            return
        self.verify_input.setPlainText(
            Path(chosen).read_text(encoding="utf-8", errors="replace").strip()
        )
        self.set_status(f"已读入 {Path(chosen).name}")

    def verify(self) -> None:
        text = self.verify_input.toPlainText().strip()
        if not text:
            QMessageBox.warning(self, "没有内容", "先把授权串贴进来。")
            return

        try:
            claims = verify_license(text)
        except SystemExit as exc:
            self._verify_failed(str(exc))
            return
        except Exception as exc:  # noqa: BLE001 - 脏输入
            self._verify_failed(str(exc))
            return

        exp = claims.get("exp")
        now = int(time.time())
        level = claims.get("level", "L3-Owner")
        if exp is None:
            exp_text = "永久"
            state, color = "有效", OK
        else:
            left = max(0, (exp - now + 86399) // 86400)
            exp_text = f"至 {format_time(exp)}"
            if now > exp:
                state, color = "已过期，调试模式不会生效", ERR
            else:
                state, color = f"有效，还剩 {left} 天", OK

        self.verify_headline.setText("✓  签名验证通过")
        self.verify_headline.setStyleSheet(f"font-size:14px; font-weight:600; color:{OK};")
        values = {
            "授权人": claims.get("issuer") or "—",
            "被授权人": claims.get("licensee") or "—",
            "授权等级": f"{level}（{LEVEL_DESC.get(level, '未识别')}）",
            "授权信息": claims.get("note") or "—",
            "有效期": exp_text,
            "状态": state,
        }
        for name, label in self.verify_rows.items():
            label.setText(values[name])
            label.setStyleSheet(f"font-size:13px; color:{color if name == '状态' else INK};")
        self.set_status("校验通过", OK)

    def _verify_failed(self, message: str) -> None:
        self.verify_headline.setText(f"✗  校验失败：{message}")
        self.verify_headline.setStyleSheet(f"font-size:14px; font-weight:600; color:{ERR};")
        for label in self.verify_rows.values():
            label.setText("—")
            label.setStyleSheet(f"font-size:13px; color:{INK};")
        self.set_status("校验失败", ERR)


def build_app() -> QApplication:
    app = QApplication.instance() or QApplication(sys.argv)
    app.setStyle("Fusion")
    app.setApplicationName("SimpleLogin License")
    font = app.font()
    font.setFamily("Microsoft YaHei UI")
    font.setPointSize(10)
    app.setFont(font)
    app.setStyleSheet(stylesheet(make_assets()))
    return app


def main() -> int:
    app = build_app()
    window = LicenseWindow()
    window.show()
    return app.exec()


if __name__ == "__main__":
    sys.exit(main())

