#!/usr/bin/env python3
"""证书链工具的视觉层：按 Cloudflare 的设计规则整理的一套 Qt 样式。

设计规则（和证书登记网页保持一致）：
- 橙色主色 #f6821f 只用在主操作、焦点态、选中态，其余靠 1px 描边分层
- 画布纯白 / 近黑文字 / 次级文字灰，层级只由留白和细线建立，不用投影
- 容器 8px 圆角，输入控件 6px 圆角，按钮 6px 圆角
- 主按钮实心橙，次要按钮白底细描边，hover 才描边变橙
- 会自动跟随系统深色模式，也能用环境变量 SIMPLELOGIN_UI_DARK=1/0 强制

只做视觉，不改任何业务逻辑。
"""

from __future__ import annotations

import os

from PySide6.QtCore import Qt
from PySide6.QtGui import QColor, QGuiApplication, QPalette
from PySide6.QtWidgets import QFrame, QLabel, QVBoxLayout, QWidget

LIGHT = {
    "canvas": "#ffffff",
    "surface": "#ffffff",
    "field": "#ffffff",
    "soft": "#f7f7f5",
    "ink": "#1d1d1d",
    "body": "#3d3d3d",
    "muted": "#6b6b6b",
    "hairline": "#e3e3e0",
    "hairline_soft": "#f0f0ed",
    "hairline_strong": "#cfcfc9",
    "primary": "#f6821f",
    "primary_deep": "#e06f0e",
    "primary_wash": "#fff3e6",
    "danger": "#cf222e",
    "success": "#17a34a",
}

DARK = {
    "canvas": "#0c0c0c",
    "surface": "#141414",
    "field": "#171717",
    "soft": "#171717",
    "ink": "#f2f2f2",
    "body": "#c7c7c7",
    "muted": "#8d8d8d",
    "hairline": "#262626",
    "hairline_soft": "#1c1c1c",
    "hairline_strong": "#3d3d3d",
    "primary": "#ff9f45",
    "primary_deep": "#f6821f",
    "primary_wash": "#2a1a08",
    "danger": "#ff7b72",
    "success": "#3fb950",
}

SANS = '"Microsoft YaHei UI", "PingFang SC", "Hiragino Sans GB", "Segoe UI", sans-serif'
MONO = 'ui-monospace, "Cascadia Mono", "SFMono-Regular", Consolas, "Menlo", monospace'


def prefer_dark() -> bool:
    """系统深色就深色，环境变量可以强制覆盖。"""
    forced = os.environ.get("SIMPLELOGIN_UI_DARK", "").strip()
    if forced in ("0", "1"):
        return forced == "1"
    hints = QGuiApplication.styleHints()
    scheme = getattr(hints, "colorScheme", None)
    try:
        if scheme is not None and scheme() == Qt.ColorScheme.Dark:
            return True
    except Exception:  # noqa: BLE001  老版本 Qt 没有 colorScheme
        pass
    return False


def tokens(dark: bool | None = None) -> dict[str, str]:
    return dict(DARK if (prefer_dark() if dark is None else dark) else LIGHT)


def qss(t: dict[str, str]) -> str:
    return f"""
* {{
    font-family: {SANS};
    font-size: 13px;
    color: {t['body']};
}}
QWidget#root, QDialog, QMessageBox {{
    background: {t['canvas']};
}}
QFrame#topbar {{
    border: 0;
    border-bottom: 1px solid {t['hairline']};
    background: {t['canvas']};
}}
QLabel#mark {{
    background: {t['primary']};
    color: #ffffff;
    border-radius: 6px;
    font-size: 11px;
    font-weight: 700;
}}
QLabel#brand {{
    color: {t['ink']};
    font-size: 14px;
    font-weight: 600;
}}
QLabel#brandSub, QLabel#pill {{
    color: {t['muted']};
    font-size: 12px;
}}
QLabel#pill {{
    border: 1px solid {t['hairline']};
    border-radius: 10px;
    padding: 3px 10px;
}}
QLabel#heroTitle {{
    color: {t['ink']};
    font-size: 24px;
    font-weight: 600;
}}
QLabel#heroSub, QLabel#hint {{
    color: {t['muted']};
    font-size: 12px;
}}
QFrame#card {{
    background: {t['surface']};
    border: 1px solid {t['hairline']};
    border-radius: 8px;
}}
QLabel#cardTitle {{
    color: {t['ink']};
    font-size: 14px;
    font-weight: 600;
}}
QLabel#cardSub {{
    color: {t['muted']};
    font-size: 12px;
}}
QFrame#card QLabel {{
    background: transparent;
    color: {t['body']};
}}
QLineEdit, QSpinBox, QComboBox {{
    background: {t['field']};
    border: 1px solid {t['hairline']};
    border-radius: 6px;
    padding: 6px 10px;
    min-height: 20px;
    color: {t['ink']};
    selection-background-color: {t['primary_wash']};
    selection-color: {t['ink']};
}}
QLineEdit:hover, QSpinBox:hover, QComboBox:hover {{
    border-color: {t['hairline_strong']};
}}
QLineEdit:focus, QSpinBox:focus, QComboBox:focus {{
    border-color: {t['primary']};
}}
QLineEdit:read-only {{
    background: {t['soft']};
    color: {t['body']};
}}
QComboBox::drop-down {{
    border: 0;
    width: 22px;
}}
QComboBox QAbstractItemView {{
    border: 1px solid {t['hairline']};
    background: {t['field']};
    color: {t['ink']};
    outline: none;
    selection-background-color: {t['primary_wash']};
    selection-color: {t['ink']};
}}
QSpinBox::up-button, QSpinBox::down-button {{
    width: 16px;
    border: 0;
    background: transparent;
}}
QPushButton {{
    background: {t['field']};
    border: 1px solid {t['hairline']};
    border-radius: 6px;
    padding: 6px 14px;
    color: {t['body']};
}}
QPushButton:hover {{
    border-color: {t['primary']};
    color: {t['ink']};
}}
QPushButton:pressed {{
    background: {t['soft']};
}}
QPushButton:disabled {{
    color: {t['muted']};
    background: {t['soft']};
    border-color: {t['hairline']};
}}
QPushButton#primary {{
    background: {t['primary']};
    border: 1px solid {t['primary']};
    color: #ffffff;
    font-weight: 600;
    padding: 8px 20px;
}}
QPushButton#primary:hover {{
    background: {t['primary_deep']};
    border-color: {t['primary_deep']};
    color: #ffffff;
}}
QPushButton#primary:pressed {{
    background: {t['primary_deep']};
    border-color: {t['primary_deep']};
}}
QPushButton#primary:disabled {{
    background: {t['hairline']};
    border-color: {t['hairline']};
    color: {t['muted']};
}}
QTabWidget::pane {{
    border: 0;
    background: {t['canvas']};
}}
QTabBar::tab {{
    background: transparent;
    border: 0;
    border-bottom: 2px solid transparent;
    color: {t['muted']};
    padding: 9px 2px 11px 2px;
    margin-right: 24px;
}}
QTabBar::tab:hover {{
    color: {t['ink']};
}}
QTabBar::tab:selected {{
    color: {t['ink']};
    font-weight: 600;
    border-bottom: 2px solid {t['primary']};
}}
QPlainTextEdit, QTextEdit {{
    background: {t['soft']};
    border: 1px solid {t['hairline']};
    border-radius: 8px;
    padding: 10px 12px;
    color: {t['ink']};
    font-family: {MONO};
    font-size: 12px;
    selection-background-color: {t['primary_wash']};
    selection-color: {t['ink']};
}}
QCheckBox {{
    color: {t['body']};
    spacing: 8px;
}}
QCheckBox::indicator {{
    width: 14px;
    height: 14px;
    border: 1px solid {t['hairline']};
    border-radius: 4px;
    background: {t['canvas']};
}}
QCheckBox::indicator:hover {{
    border-color: {t['primary']};
}}
QCheckBox::indicator:checked {{
    background: {t['primary']};
    border-color: {t['primary']};
}}
QScrollArea {{
    border: 0;
    background: {t['canvas']};
}}
QScrollBar:vertical {{
    background: transparent;
    width: 10px;
    margin: 0;
}}
QScrollBar::handle:vertical {{
    background: {t['hairline']};
    border-radius: 5px;
    min-height: 26px;
}}
QScrollBar::handle:vertical:hover {{
    background: {t['muted']};
}}
QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical {{
    height: 0;
}}
QScrollBar:horizontal {{
    background: transparent;
    height: 10px;
    margin: 0;
}}
QScrollBar::handle:horizontal {{
    background: {t['hairline']};
    border-radius: 5px;
    min-width: 26px;
}}
QScrollBar::add-line:horizontal, QScrollBar::sub-line:horizontal {{
    width: 0;
}}
QToolTip {{
    background: {t['ink']};
    color: {t['canvas']};
    border: 0;
    border-radius: 4px;
    padding: 5px 8px;
}}
"""


def apply(app, dark: bool | None = None) -> dict[str, str]:
    """给整个 QApplication 套上样式，返回用到的色板。"""
    t = tokens(dark)
    app.setStyle("Fusion")

    pal = QPalette()
    pal.setColor(QPalette.ColorRole.Window, QColor(t["canvas"]))
    pal.setColor(QPalette.ColorRole.WindowText, QColor(t["body"]))
    pal.setColor(QPalette.ColorRole.Base, QColor(t["canvas"]))
    pal.setColor(QPalette.ColorRole.AlternateBase, QColor(t["soft"]))
    pal.setColor(QPalette.ColorRole.Text, QColor(t["ink"]))
    pal.setColor(QPalette.ColorRole.Button, QColor(t["canvas"]))
    pal.setColor(QPalette.ColorRole.ButtonText, QColor(t["body"]))
    pal.setColor(QPalette.ColorRole.Highlight, QColor(t["primary"]))
    pal.setColor(QPalette.ColorRole.HighlightedText, QColor("#ffffff"))
    pal.setColor(QPalette.ColorRole.ToolTipBase, QColor(t["ink"]))
    pal.setColor(QPalette.ColorRole.ToolTipText, QColor(t["canvas"]))
    app.setPalette(pal)

    app.setStyleSheet(qss(t))
    return t


class Card(QFrame):
    """细描边卡片：标题 + 副标题 + 内容区，和网页上的 .stat/.table-wrap 一个套路。"""

    def __init__(self, title: str, subtitle: str = "", parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setObjectName("card")
        outer = QVBoxLayout(self)
        outer.setContentsMargins(18, 16, 18, 18)
        outer.setSpacing(2)

        head = QLabel(title)
        head.setObjectName("cardTitle")
        outer.addWidget(head)

        if subtitle:
            sub = QLabel(subtitle)
            sub.setObjectName("cardSub")
            sub.setWordWrap(True)
            outer.addWidget(sub)
            outer.addSpacing(10)
        else:
            outer.addSpacing(8)

        self.body = QVBoxLayout()
        self.body.setSpacing(12)
        outer.addLayout(self.body)

    def add(self, widget: QWidget) -> QWidget:
        self.body.addWidget(widget)
        return widget

    def add_layout(self, layout) -> None:
        self.body.addLayout(layout)

    def add_row(self, *widgets: QWidget, stretch_last: bool = False) -> None:
        from PySide6.QtWidgets import QHBoxLayout

        line = QHBoxLayout()
        line.setSpacing(8)
        for i, w in enumerate(widgets):
            line.addWidget(w, 1 if (stretch_last and i == len(widgets) - 1) else 0)
        self.body.addLayout(line)


def mark_label(size: int = 22) -> QLabel:
    lab = QLabel("SL")
    lab.setObjectName("mark")
    lab.setAlignment(Qt.AlignmentFlag.AlignCenter)
    lab.setFixedSize(size, size)
    return lab


def primary(button):
    """把按钮标成主操作。"""
    button.setObjectName("primary")
    button.setCursor(Qt.CursorShape.PointingHandCursor)
    return button
