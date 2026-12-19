#!/usr/bin/env python3
"""GitHub Actions 状态查看器（GUI + CLI）。

打开窗口就自动取「最新一次」运行的状态，精确到当前正在跑哪个 step，顺手把
构建产物、运行日志、Release 资产的下载地址列出来，一键推给本地下载器的
aria2 兼容接口（默认 127.0.0.1:16800，Ghost Downloader 3 默认就听这儿）。

    python tools\\gh_actions.py            # 开窗口
    python tools\\gh_actions.py --cli      # 终端版（原来的交互菜单）
    python tools\\gh_actions.py --list     # 终端里列最近运行

Token 取用顺序：--token > GITHUB_TOKEN > GH_TOKEN > ~/.git-credentials > gh auth token。
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from datetime import datetime, timezone
from pathlib import Path

API = "https://api.github.com"
DEFAULT_REPO = "xinghai-717/simpleLogin"
DEFAULT_ARIA2 = "http://127.0.0.1:16800/jsonrpc"

for _stream in (sys.stdout, sys.stderr):
    try:
        _stream.reconfigure(encoding="utf-8", errors="replace")
    except Exception:
        pass


# ==========================================================================
# 基础工具
# ==========================================================================
def parse_time(text: str | None) -> datetime | None:
    if not text:
        return None
    try:
        return datetime.fromisoformat(text.replace("Z", "+00:00"))
    except ValueError:
        return None


def local_time(dt: datetime | None) -> str:
    return dt.astimezone().strftime("%Y-%m-%d %H:%M:%S") if dt else "-"


def clock(dt: datetime | None) -> str:
    return dt.astimezone().strftime("%H:%M:%S") if dt else "-"


def ago(dt: datetime | None) -> str:
    if not dt:
        return ""
    sec = (datetime.now(timezone.utc) - dt).total_seconds()
    if sec < 60:
        return f"{int(sec)} 秒前"
    if sec < 3600:
        return f"{int(sec // 60)} 分钟前"
    if sec < 86400:
        return f"{sec / 3600:.1f} 小时前"
    return f"{int(sec // 86400)} 天前"


def human_dur(seconds: float | None) -> str:
    if seconds is None:
        return "-"
    seconds = max(0.0, seconds)
    if seconds < 60:
        return f"{int(seconds)}s"
    minutes, sec = divmod(int(seconds), 60)
    if minutes < 60:
        return f"{minutes}m {sec:02d}s"
    hours, minutes = divmod(minutes, 60)
    return f"{hours}h {minutes:02d}m"


def human_size(n: int | None) -> str:
    if not n:
        return "-"
    size = float(n)
    for unit in ("B", "KB", "MB", "GB"):
        if size < 1024 or unit == "GB":
            return f"{int(size)} B" if unit == "B" else f"{size:.1f} {unit}"
        size /= 1024
    return f"{n} B"


RUN_STATE = {
    "queued": "排队中",
    "in_progress": "运行中",
    "waiting": "等待中",
    "completed": "已结束",
    "requested": "已触发",
    "pending": "等待中",
}

CONCLUSION = {
    "success": "成功",
    "failure": "失败",
    "cancelled": "已取消",
    "skipped": "跳过",
    "timed_out": "超时",
    "action_required": "需要处理",
    "stale": "已过期",
}


# ==========================================================================
# GitHub API
# ==========================================================================
class ApiError(RuntimeError):
    def __init__(self, code: int, body: str):
        self.code = code
        try:
            self.message = json.loads(body).get("message", "") or body[:120]
        except Exception:
            self.message = body[:120]
        super().__init__(f"HTTP {code} {self.message}")

    def hint(self) -> str:
        if self.code == 401:
            return "token 无效或过期"
        if self.code == 403:
            return "token 权限不够（需要 Actions 读权限）"
        if self.code == 404:
            return "仓库或运行 ID 不对，或者 token 看不到这个仓库"
        return "接口异常，稍后再试"


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """不自动跟 302，好把 GitHub 的临时签名直链捞出来交给下载器。"""

    def redirect_request(self, req, fp, code, msg, headers, newurl):  # noqa: D102
        return None


def _headers(token: str | None) -> dict[str, str]:
    h = {
        "Accept": "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28",
        "User-Agent": "simplelogin-gh-actions",
    }
    if token:
        h["Authorization"] = f"token {token}"
    return h


def api(path: str, token: str | None, timeout: int = 25):
    url = path if path.startswith("http") else API + path
    req = urllib.request.Request(url, headers=_headers(token))
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            body = resp.read()
            return json.loads(body) if body else None
    except urllib.error.HTTPError as e:
        raise ApiError(e.code, e.read().decode("utf-8", "replace")) from None
    except urllib.error.URLError as e:
        raise RuntimeError(f"连不上 GitHub：{getattr(e, 'reason', e)}") from None


def find_token(explicit: str | None = None) -> str | None:
    if explicit:
        return explicit.strip()
    for name in ("GITHUB_TOKEN", "GH_TOKEN"):
        val = os.environ.get(name)
        if val and val.strip():
            return val.strip()
    cred = Path.home() / ".git-credentials"
    if cred.exists():
        for line in cred.read_text(encoding="utf-8", errors="replace").splitlines():
            m = re.search(r"https?://[^:/@]+:([^@]+)@github\.com", line)
            if m:
                return urllib.parse.unquote(m.group(1)).strip()
    try:
        out = subprocess.run(["gh", "auth", "token"], capture_output=True,
                             text=True, timeout=8)
        if out.returncode == 0 and out.stdout.strip():
            return out.stdout.strip()
    except Exception:
        pass
    return None


def signed_direct_url(url: str, token: str | None) -> str:
    """把需要认证的 API 地址换成 GitHub 的临时签名直链（下载器免头可用）。"""
    req = urllib.request.Request(url, headers=_headers(token))
    opener = urllib.request.build_opener(_NoRedirect)
    try:
        with opener.open(req, timeout=30):
            return url
    except urllib.error.HTTPError as e:
        if e.code in (301, 302, 303, 307, 308):
            loc = e.headers.get("Location")
            if loc:
                return loc
        raise ApiError(e.code, e.read().decode("utf-8", "replace")) from None


# ==========================================================================
# aria2 兼容 RPC
# ==========================================================================
class Aria2:
    def __init__(self, endpoint: str = DEFAULT_ARIA2, secret: str | None = None):
        self.endpoint = endpoint
        self.secret = secret

    def call(self, method: str, params: list | None = None):
        args: list = [f"token:{self.secret}"] if self.secret else []
        args += list(params or [])
        payload = json.dumps(
            {"jsonrpc": "2.0", "id": "sl-actions", "method": method, "params": args}
        ).encode()
        req = urllib.request.Request(self.endpoint, data=payload,
                                     headers={"Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=10) as resp:
                raw = resp.read()
        except urllib.error.HTTPError as e:
            # Ghost Downloader 出错也回 JSON，只是状态码 400
            raw = e.read()
        except urllib.error.URLError as e:
            raise RuntimeError(
                f"连不上 {self.endpoint}：{getattr(e, 'reason', e)}"
            ) from None
        try:
            data = json.loads(raw)
        except Exception:
            raise RuntimeError(f"{self.endpoint} 返回了不认识的内容") from None
        if "error" in data:
            err = data["error"]
            msg = err.get("message") or ""
            if err.get("code") == 1 and "secret" in msg.lower():
                raise RuntimeError("要 RPC secret：填在设置里或设 ARIA2_SECRET")
            raise RuntimeError(f"RPC 报错：{msg}")
        return data["result"]

    def version(self) -> str:
        try:
            return self.call("aria2.getVersion").get("version", "?")
        except RuntimeError:
            return "?"

    def dir(self) -> str | None:
        try:
            return self.call("aria2.getGlobalOption").get("dir")
        except RuntimeError:
            return None

    def push(self, url: str, out: str | None = None, directory: str | None = None,
             split: int = 16) -> str:
        opts = {
            "split": str(split),
            "max-connection-per-server": str(split),
            "min-split-size": "1M",
            "continue": "true",
        }
        if out:
            opts["out"] = out
        if directory:
            opts["dir"] = directory
        return self.call("aria2.addUri", [[url], opts])


# ==========================================================================
# 会话：一次运行的全部数据
# ==========================================================================
class Session:
    def __init__(self, repo: str = DEFAULT_REPO, token: str | None = None,
                 aria2: Aria2 | None = None, aria2_dir: str | None = None):
        self.repo = repo
        self.token = token
        self.aria2 = aria2
        self.aria2_dir = aria2_dir
        self.run: dict | None = None
        self.jobs: list[dict] = []
        self.artifacts: list[dict] = []
        self.release: dict | None = None

    # -- 取数 ------------------------------------------------------------
    def recent_runs(self, limit: int = 12) -> list[dict]:
        data = api(f"/repos/{self.repo}/actions/runs?per_page={limit}", self.token)
        return data.get("workflow_runs", [])

    def load_latest(self, workflow: str | None = None) -> None:
        runs = self.recent_runs(20)
        if workflow:
            runs = [r for r in runs if workflow.lower() in (r.get("name") or "").lower()]
        if not runs:
            raise RuntimeError("仓库里没有匹配的 Actions 运行记录")
        self.load(runs[0])

    def load(self, run: dict) -> None:
        self.run = run
        rid = run["id"]
        self.jobs = api(f"/repos/{self.repo}/actions/runs/{rid}/jobs", self.token).get(
            "jobs", []
        ) or []
        self.artifacts = api(
            f"/repos/{self.repo}/actions/runs/{rid}/artifacts", self.token
        ).get("artifacts", []) or []
        try:
            self.release = api(f"/repos/{self.repo}/releases/latest", self.token)
        except ApiError:
            self.release = None

    def refresh(self) -> None:
        if not self.run:
            return
        self.load(api(f"/repos/{self.repo}/actions/runs/{self.run['id']}", self.token))

    # -- 派生信息 --------------------------------------------------------
    @property
    def state(self) -> str:
        if not self.run:
            return "未知"
        return RUN_STATE.get(self.run.get("status"), self.run.get("status") or "未知")

    @property
    def conclusion(self) -> str:
        if not self.run:
            return ""
        return CONCLUSION.get(self.run.get("conclusion") or "",
                              self.run.get("conclusion") or "")

    @property
    def finished(self) -> bool:
        return bool(self.run and self.run.get("status") == "completed")

    def elapsed(self) -> str:
        if not self.run:
            return "-"
        start = parse_time(self.run.get("run_started_at") or self.run.get("created_at"))
        if not start:
            return "-"
        end = parse_time(self.run.get("updated_at")) if self.finished else datetime.now(timezone.utc)
        if not end:
            end = datetime.now(timezone.utc)
        return human_dur((end - start).total_seconds())

    def current_step(self) -> tuple[dict, dict, int, int] | None:
        """返回 (job, step, 序号, 总数)，没有正在跑的 step 就返回 None。"""
        for job in self.jobs:
            steps = job.get("steps") or []
            for idx, step in enumerate(steps, 1):
                if step.get("status") == "in_progress":
                    return job, step, idx, len(steps)
        return None

    # -- 推送 ------------------------------------------------------------
    def push_artifacts(self) -> list[tuple[bool, str]]:
        if not self.aria2:
            return [(False, "没配 aria2")]
        out: list[tuple[bool, str]] = []
        alive = [a for a in self.artifacts if not a.get("expired")]
        if not alive:
            return [(False, "没有可下载的产物（可能已过期）")]
        for art in alive:
            name = f"{art['name']}.zip"
            try:
                direct = signed_direct_url(art["archive_download_url"], self.token)
                gid = self.aria2.push(direct, out=name, directory=self.aria2_dir)
                out.append((True, f"{name} 已推送（{gid}）"))
            except Exception as e:  # noqa: BLE001
                out.append((False, f"{name} 推送失败：{e}"))
        return out

    def artifact_page(self, art: dict) -> str:
        """artifact 的网页地址。新版 API 不再返回 html_url，得自己拼。"""
        run_id = (art.get("workflow_run") or {}).get("id") or (self.run or {}).get("id") or 0
        return art.get("html_url") or (
            f"https://github.com/{self.repo}/actions/runs/{run_id}"
            f"/artifacts/{art.get('id')}"
        )

    def artifact_digest(self, art: dict) -> str:
        """新版 artifact 带 digest（sha256:...），拿来做校验值展示。"""
        digest = art.get("digest") or ""
        return digest.replace("sha256:", "")[:16] if digest else ""

    def download_artifact(self, art: dict, folder: Path) -> tuple[Path, list[Path]]:
        """下载 artifact 的 zip 并解开，返回 (zip 路径, 解出来的文件列表)。

        upload-artifact@v4 之后一个 artifact 常常装着好几个文件
        （比如 exe + SHA256.txt），只把 zip 丢给下载器的话还得自己解一遍。
        这里按 zip 逐个文件落地，顺手挡掉 ../ 这种越界路径。
        """
        if art.get("expired"):
            raise RuntimeError("这个产物已经过期，GitHub 上删掉了")
        name = art.get("name") or f"artifact-{art.get('id')}"
        direct = signed_direct_url(art["archive_download_url"], self.token)
        req = urllib.request.Request(
            direct, headers={"User-Agent": "simplelogin-gh-actions"}
        )
        with urllib.request.urlopen(req, timeout=600) as resp:
            blob = resp.read()

        folder.mkdir(parents=True, exist_ok=True)
        zip_path = folder / f"{name}.zip"
        zip_path.write_bytes(blob)

        out_dir = (folder / name).resolve()
        out_dir.mkdir(parents=True, exist_ok=True)
        files: list[Path] = []
        with zipfile.ZipFile(zip_path) as zf:
            for member in zf.infolist():
                if member.is_dir():
                    continue
                target = (out_dir / member.filename).resolve()
                # zip 里的相对路径是平的，但还是兜一层，别让恶意包写到别的目录
                if out_dir != target and out_dir not in target.parents:
                    continue
                target.parent.mkdir(parents=True, exist_ok=True)
                with zf.open(member) as src, open(target, "wb") as dst:
                    dst.write(src.read())
                files.append(target)
        return zip_path, files

    def logs_api_url(self) -> str:
        assert self.run
        return f"{API}/repos/{self.repo}/actions/runs/{self.run['id']}/logs"

    def push_logs(self) -> list[tuple[bool, str]]:
        if not self.aria2:
            return [(False, "没配 aria2")]
        if not self.finished:
            return [(False, "这次还没跑完，日志 zip 还没生成")]
        assert self.run
        name = f"run-{self.run['id']}-logs.zip"
        try:
            direct = signed_direct_url(self.logs_api_url(), self.token)
            gid = self.aria2.push(direct, out=name, directory=self.aria2_dir)
            return [(True, f"{name} 已推送（{gid}）")]
        except Exception as e:  # noqa: BLE001
            return [(False, f"{name} 推送失败：{e}")]

    def push_release(self) -> list[tuple[bool, str]]:
        if not self.aria2:
            return [(False, "没配 aria2")]
        assets = (self.release or {}).get("assets") or []
        if not assets:
            return [(False, "Release 里没有资产")]
        out: list[tuple[bool, str]] = []
        for a in assets:
            try:
                # release 资产是匿名可下的 GitHub 地址，直接交给下载器
                gid = self.aria2.push(a["browser_download_url"], out=a["name"],
                                      directory=self.aria2_dir)
                out.append((True, f"{a['name']} 已推送（{gid}）"))
            except Exception as e:  # noqa: BLE001
                out.append((False, f"{a['name']} 推送失败：{e}"))
        return out

    def save_logs(self, dest: Path) -> str:
        if not self.finished:
            return "这次还没跑完，日志 zip 还没生成"
        req = urllib.request.Request(self.logs_api_url(), headers=_headers(self.token))
        try:
            with urllib.request.urlopen(req, timeout=60) as resp:
                blob = resp.read()
        except urllib.error.HTTPError as e:
            return f"下载失败 HTTP {e.code}"
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(blob)
        try:
            with zipfile.ZipFile(dest) as zf:
                count = len(zf.namelist())
        except zipfile.BadZipFile:
            count = 0
        return f"已保存 {human_size(len(blob))} → {dest}（{count} 个文件）"


# ==========================================================================
# GUI
# ==========================================================================
GUI_ACCENT = "#3b6ef6"
GUI_INK = "#101828"
GUI_MUTED = "#667085"
GUI_LINE = "#e6e8ee"
GUI_OK = "#067647"
GUI_ERR = "#b42318"
GUI_WARN = "#b54708"
GUI_INFO = "#175cd3"


def _run_gui(argv: list[str], defaults: argparse.Namespace) -> int:
    from PySide6.QtCore import QThread, QTimer, Qt, Signal
    from PySide6.QtGui import (QColor, QDesktopServices, QFont, QIcon, QPainter,
                               QPainterPath, QPixmap, QPolygonF)
    from PySide6.QtWidgets import (
        QApplication, QCheckBox, QComboBox, QFileDialog, QFrame, QHBoxLayout,
        QHeaderView, QLabel, QMessageBox, QPushButton, QSizePolicy, QSpinBox,
        QTreeWidget, QTreeWidgetItem, QVBoxLayout, QWidget,
    )
    from PySide6.QtCore import QUrl, QPointF

    # ---------------------------------------------------------------- 图标
    def draw_logo(size: int = 128) -> QPixmap:
        pm = QPixmap(size, size)
        pm.fill(Qt.transparent)
        p = QPainter(pm)
        p.setRenderHint(QPainter.Antialiasing)
        path = QPainterPath()
        path.addRoundedRect(0, 0, size, size, size * 0.24, size * 0.24)
        p.fillPath(path, QColor(GUI_ACCENT))
        font = QFont("Arial")
        font.setPixelSize(int(size * 0.58))
        font.setBold(True)
        p.setFont(font)
        p.setPen(QColor("#ffffff"))
        p.drawText(pm.rect(), Qt.AlignCenter, "A")
        p.end()
        return pm

    def make_assets() -> dict[str, str]:
        """下拉箭头画成 png，样式表里才引得到。"""
        folder = Path(os.environ.get("TEMP", str(Path.home()))) / "simplelogin_actions_gui"
        folder.mkdir(parents=True, exist_ok=True)
        pm = QPixmap(32, 32)
        pm.fill(Qt.transparent)
        p = QPainter(pm)
        p.setRenderHint(QPainter.Antialiasing)
        pen = p.pen()
        pen.setColor(QColor(GUI_MUTED))
        pen.setWidthF(3.2)
        pen.setCapStyle(Qt.RoundCap)
        pen.setJoinStyle(Qt.RoundJoin)
        p.setPen(pen)
        p.drawPolyline(QPolygonF([QPointF(9, 13), QPointF(16, 20), QPointF(23, 13)]))
        p.end()
        path = folder / "chevron.png"
        pm.save(str(path))
        return {"chevron": str(path).replace("\\", "/")}

    def stylesheet(assets: dict[str, str]) -> str:
        return f"""
        QWidget#root {{ background: #f4f6f9; }}
        QFrame#card {{ background: #ffffff; border: 1px solid {GUI_LINE};
                       border-radius: 14px; }}
        QFrame#row {{ background: #fbfcfd; border: 1px solid #eceff4; border-radius: 10px; }}
        QFrame#row:hover {{ border-color: #dfe4ec; }}
        QLabel {{ color: {GUI_INK}; background: transparent; }}
        QLabel#title {{ font-size: 20px; font-weight: 600; }}
        QLabel#subtitle {{ font-size: 12px; color: {GUI_MUTED}; }}
        QLabel#section {{ font-size: 12px; color: {GUI_MUTED}; font-weight: 600; }}
        QLabel#hint {{ font-size: 11px; color: #98a2b3; }}
        QLabel#rowTitle {{ font-size: 13px; font-weight: 600; }}
        QLabel#rowMeta {{ font-size: 11px; color: {GUI_MUTED}; }}
        QLabel#chip {{ font-size: 11px; color: #175cd3; background: #eef3fe;
                       border-radius: 9px; padding: 3px 9px; }}
        QLabel#chipBad {{ font-size: 11px; color: {GUI_ERR}; background: #fee4e2;
                          border-radius: 9px; padding: 3px 9px; }}
        QLabel#badge {{ font-size: 12px; font-weight: 600; border-radius: 9px;
                        padding: 4px 10px; }}

        QComboBox, QSpinBox {{
            background: #ffffff; border: 1px solid #dfe3ea; border-radius: 8px;
            padding: 6px 10px; font-size: 13px; color: {GUI_INK};
        }}
        QComboBox:hover, QSpinBox:hover {{ border-color: #c9d1dd; }}
        QComboBox::drop-down {{ border: none; width: 26px; }}
        QComboBox::down-arrow {{ image: url("{assets['chevron']}"); width: 12px; height: 12px; }}
        QSpinBox::up-button, QSpinBox::down-button {{ width: 0; border: none; }}
        QComboBox QAbstractItemView {{ border: 1px solid {GUI_LINE}; background: #ffffff;
            selection-background-color: #eef3fe; selection-color: {GUI_INK}; outline: none; }}

        QCheckBox {{ font-size: 13px; color: #344054; spacing: 7px; }}
        QCheckBox::indicator {{ width: 15px; height: 15px; border: 1px solid #cfd6e0;
                                border-radius: 5px; background: #ffffff; }}
        QCheckBox::indicator:checked {{ background: {GUI_ACCENT}; border-color: {GUI_ACCENT}; }}

        QPushButton#primary {{ background: {GUI_ACCENT}; color: #ffffff; border: none;
            border-radius: 9px; padding: 8px 20px; font-size: 13px; font-weight: 600; }}
        QPushButton#primary:hover {{ background: #2f5be0; }}
        QPushButton#primary:disabled {{ background: #c6d4f8; }}
        QPushButton#ghost {{ background: #ffffff; color: #344054; border: 1px solid #d8dde6;
            border-radius: 9px; padding: 8px 16px; font-size: 13px; }}
        QPushButton#ghost:hover {{ background: #f7f8fa; border-color: #c5ccd8; }}
        QPushButton#ghost:disabled {{ color: #a9b1bd; border-color: #eaecf0; background: #fbfcfd; }}
        QPushButton#mini {{ background: #ffffff; color: #475467; border: 1px solid #dfe3ea;
            border-radius: 7px; padding: 4px 12px; font-size: 11px; }}
        QPushButton#mini:hover {{ background: #f4f6f9; border-color: #c5ccd8; }}
        QPushButton#miniAccent {{ background: #eef3fe; color: #1d4ed8; border: 1px solid #d3dffc;
            border-radius: 7px; padding: 4px 12px; font-size: 11px; }}
        QPushButton#miniAccent:hover {{ background: #e3ecfd; }}

        QTreeWidget {{ background: transparent; border: none; outline: none;
                       font-size: 12px; color: #344054; }}
        QTreeWidget::item {{ height: 24px; border-radius: 6px; }}
        QTreeWidget::item:selected {{ background: #eef3fe; color: {GUI_INK}; }}
        QScrollBar:vertical {{ background: transparent; width: 10px; margin: 2px; }}
        QScrollBar::handle:vertical {{ background: #d3d9e2; border-radius: 5px; min-height: 30px; }}
        QScrollBar::handle:vertical:hover {{ background: #bcc5d2; }}
        QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical {{ height: 0; }}
        """

    # ---------------------------------------------------------------- 线程
    class FetchThread(QThread):
        ok = Signal(object)
        fail = Signal(str)

        def __init__(self, session: Session, run_id: int | None, want_runs: bool):
            super().__init__()
            self.session = session
            self.run_id = run_id
            self.want_runs = want_runs

        def run(self) -> None:
            try:
                # 一次取 runs，既给下拉框用，也顺手拿到「最新一次」，少一次请求
                runs = self.session.recent_runs(20)
                if self.run_id:
                    run = api(f"/repos/{self.session.repo}/actions/runs/{self.run_id}",
                              self.session.token)
                else:
                    if not runs:
                        raise RuntimeError("仓库里还没有 Actions 运行记录")
                    run = runs[0]
                self.session.load(run)
                self.ok.emit({"session": self.session, "runs": runs[:12]})
            except ApiError as e:
                self.fail.emit(f"{e}（{e.hint()}）")
            except Exception as e:  # noqa: BLE001
                self.fail.emit(str(e))

    class WorkThread(QThread):
        """推送 / 保存这类会阻塞的操作。"""

        done = Signal(object)

        def __init__(self, fn):
            super().__init__()
            self.fn = fn

        def run(self) -> None:
            try:
                self.done.emit(self.fn())
            except Exception as e:  # noqa: BLE001
                self.done.emit([(False, str(e))] if not isinstance(e, str) else [(False, e)])

    class ProbeThread(QThread):
        done = Signal(str, str)  # 名字, 描述

        def __init__(self, aria2: Aria2 | None):
            super().__init__()
            self.aria2 = aria2

        def run(self) -> None:
            if not self.aria2:
                self.done.emit("", "")
                return
            ver = self.aria2.version()
            if ver == "?":
                self.done.emit("err", "下载器未连接")
            else:
                self.done.emit("ok", f"下载器 {ver}")

    # ---------------------------------------------------------------- 行
    def link_row(title: str, meta: str, *, page: str | None, copy_text: str,
                 on_push=None, push_text: str = "推 aria2",
                 on_extra=None, extra_text: str = "下载并解压") -> QWidget:
        wrap = QFrame()
        wrap.setObjectName("row")
        lay = QHBoxLayout(wrap)
        lay.setContentsMargins(12, 9, 12, 9)
        lay.setSpacing(10)

        col = QVBoxLayout()
        col.setSpacing(2)
        name = QLabel(title)
        name.setObjectName("rowTitle")
        sub = QLabel(meta)
        sub.setObjectName("rowMeta")
        sub.setToolTip(copy_text)
        col.addWidget(name)
        col.addWidget(sub)
        lay.addLayout(col, 1)

        def copy() -> None:
            QApplication.clipboard().setText(copy_text)

        btn_copy = QPushButton("复制地址")
        btn_copy.setObjectName("mini")
        btn_copy.setCursor(Qt.PointingHandCursor)
        btn_copy.clicked.connect(copy)
        lay.addWidget(btn_copy)

        if page:
            btn_open = QPushButton("打开")
            btn_open.setObjectName("mini")
            btn_open.setCursor(Qt.PointingHandCursor)
            btn_open.clicked.connect(lambda: QDesktopServices.openUrl(QUrl(page)))
            lay.addWidget(btn_open)

        if on_push:
            btn_push = QPushButton(push_text)
            btn_push.setObjectName("miniAccent")
            btn_push.setCursor(Qt.PointingHandCursor)
            btn_push.clicked.connect(lambda: on_push())
            lay.addWidget(btn_push)

        if on_extra:
            btn_extra = QPushButton(extra_text)
            btn_extra.setObjectName("mini")
            btn_extra.setCursor(Qt.PointingHandCursor)
            btn_extra.clicked.connect(lambda: on_extra())
            lay.addWidget(btn_extra)

        return wrap

    # ---------------------------------------------------------------- 窗口
    class ActionsWindow(QWidget):
        def __init__(self, session: Session):
            super().__init__()
            self.session = session
            self.setObjectName("root")
            self.setWindowTitle(f"SimpleLogin · Actions 状态 · {session.repo}")
            self.setWindowIcon(QIcon(draw_logo(256)))
            self.resize(1000, 860)
            self.setMinimumSize(880, 720)

            self._busy = False
            self._threads: list[QThread] = []
            self._loaded_runs = False
            self._selected_run: int | None = None

            self._build()
            self._probe_aria2()

            self.timer = QTimer(self)
            self.timer.setInterval(6000)
            self.timer.timeout.connect(lambda: self.refresh(auto=True))
            self.chk_auto.setChecked(True)
            self.timer.start()
            self.refresh()

        # -- 布局 --------------------------------------------------------
        def _build(self) -> None:
            outer = QVBoxLayout(self)
            outer.setContentsMargins(24, 20, 24, 14)
            outer.setSpacing(12)
            outer.addLayout(self._build_header())
            outer.addLayout(self._build_toolbar())
            outer.addWidget(self._build_run_card())
            outer.addWidget(self._build_steps_card(), 4)
            outer.addWidget(self._build_download_card(), 3)
            outer.addLayout(self._build_footer())

        def _build_header(self):
            row = QHBoxLayout()
            row.setSpacing(12)
            logo = QLabel()
            logo.setPixmap(draw_logo(44))
            logo.setFixedSize(44, 44)
            row.addWidget(logo, 0, Qt.AlignVCenter)

            col = QVBoxLayout()
            col.setSpacing(2)
            title = QLabel("Actions 运行状态")
            title.setObjectName("title")
            sub = QLabel("自动跟随最新一次构建 · 产物与日志一键交给下载器")
            sub.setObjectName("subtitle")
            col.addWidget(title)
            col.addWidget(sub)
            row.addLayout(col)
            row.addStretch(1)

            self.chip_token = QLabel("token ?")
            self.chip_token.setObjectName("chip")
            self.chip_aria = QLabel("下载器 ?")
            self.chip_aria.setObjectName("chip")
            row.addWidget(self.chip_token, 0, Qt.AlignVCenter)
            row.addWidget(self.chip_aria, 0, Qt.AlignVCenter)

            if self.session.token:
                self.chip_token.setText("token 已就绪")
                self.chip_token.setToolTip("来自环境变量 / .git-credentials / gh auth")
            else:
                self.chip_token.setText("没有 token")
                self.chip_token.setObjectName("chipBad")
                self.chip_token.setToolTip("日志和产物下载会 401")
            return row

        def _build_toolbar(self):
            row = QHBoxLayout()
            row.setSpacing(8)
            self.combo = QComboBox()
            self.combo.setMinimumHeight(34)
            self.combo.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Fixed)
            self.combo.addItem("最新一次（自动跟随）", None)
            self.combo.currentIndexChanged.connect(self._on_combo)
            row.addWidget(self.combo, 1)

            self.btn_refresh = QPushButton("刷新")
            self.btn_refresh.setObjectName("primary")
            self.btn_refresh.setMinimumHeight(34)
            self.btn_refresh.setCursor(Qt.PointingHandCursor)
            self.btn_refresh.clicked.connect(lambda: self.refresh(force=True))
            row.addWidget(self.btn_refresh)

            self.chk_auto = QCheckBox("自动刷新")
            self.chk_auto.stateChanged.connect(self._on_auto)
            row.addWidget(self.chk_auto)

            self.spin = QSpinBox()
            self.spin.setRange(3, 120)
            self.spin.setValue(6)
            self.spin.setSuffix(" 秒")
            self.spin.setFixedWidth(82)
            self.spin.valueChanged.connect(lambda v: self.timer.setInterval(v * 1000))
            row.addWidget(self.spin)

            self.btn_page = QPushButton("打开运行页")
            self.btn_page.setObjectName("ghost")
            self.btn_page.setMinimumHeight(34)
            self.btn_page.setCursor(Qt.PointingHandCursor)
            self.btn_page.clicked.connect(self._open_run_page)
            row.addWidget(self.btn_page)
            return row

        def _build_run_card(self) -> QWidget:
            card = QFrame()
            card.setObjectName("card")
            lay = QVBoxLayout(card)
            lay.setContentsMargins(20, 16, 20, 16)
            lay.setSpacing(8)

            top = QHBoxLayout()
            top.setSpacing(10)
            self.badge = QLabel("等待数据")
            self.badge.setObjectName("badge")
            self.badge.setStyleSheet(
                f"background:#f2f4f7; color:{GUI_MUTED}; font-size:12px;"
                "font-weight:600; border-radius:9px; padding:4px 10px;"
            )
            top.addWidget(self.badge)

            self.run_title = QLabel("—")
            font = QFont()
            font.setPointSize(11)
            font.setBold(True)
            self.run_title.setFont(font)
            top.addWidget(self.run_title)
            top.addStretch(1)

            self.run_time = QLabel("")
            self.run_time.setObjectName("hint")
            top.addWidget(self.run_time)
            lay.addLayout(top)

            self.run_commit = QLabel("")
            self.run_commit.setObjectName("rowMeta")
            lay.addWidget(self.run_commit)

            self.run_meta = QLabel("")
            self.run_meta.setObjectName("hint")
            lay.addWidget(self.run_meta)

            self.step_now = QLabel("")
            self.step_now.setStyleSheet(f"font-size:12px; color:{GUI_INFO};")
            lay.addWidget(self.step_now)
            return card

        def _build_steps_card(self) -> QWidget:
            card = QFrame()
            card.setObjectName("card")
            lay = QVBoxLayout(card)
            lay.setContentsMargins(20, 14, 20, 14)
            lay.setSpacing(8)

            head = QLabel("步骤")
            head.setObjectName("section")
            lay.addWidget(head)

            self.tree = QTreeWidget()
            self.tree.setHeaderHidden(True)
            self.tree.setColumnCount(2)
            self.tree.setRootIsDecorated(True)
            self.tree.setIndentation(14)
            self.tree.setUniformRowHeights(True)
            self.tree.setSelectionMode(QTreeWidget.NoSelection)
            self.tree.header().setSectionResizeMode(0, QHeaderView.Stretch)
            self.tree.header().setSectionResizeMode(1, QHeaderView.Fixed)
            self.tree.setColumnWidth(1, 62)
            self.tree.setMinimumHeight(212)
            lay.addWidget(self.tree, 1)
            return card

        def _build_download_card(self) -> QWidget:
            card = QFrame()
            card.setObjectName("card")
            lay = QVBoxLayout(card)
            lay.setContentsMargins(20, 14, 20, 16)
            lay.setSpacing(8)

            head = QHBoxLayout()
            label = QLabel("下载")
            label.setObjectName("section")
            head.addWidget(label)
            head.addStretch(1)
            self.btn_logs_save = QPushButton("保存日志 zip")
            self.btn_logs_save.setObjectName("mini")
            self.btn_logs_save.setCursor(Qt.PointingHandCursor)
            self.btn_logs_save.clicked.connect(self._save_logs)
            head.addWidget(self.btn_logs_save)
            lay.addLayout(head)

            self.art_box = QVBoxLayout()
            self.art_box.setSpacing(6)
            lay.addLayout(self.art_box)

            self.log_box = QVBoxLayout()
            self.log_box.setSpacing(6)
            lay.addLayout(self.log_box)

            self.rel_box = QVBoxLayout()
            self.rel_box.setSpacing(6)
            lay.addLayout(self.rel_box)

            lay.addStretch(1)
            return card

        def _build_footer(self):
            row = QHBoxLayout()
            self.status = QLabel("准备中…")
            self.status.setObjectName("hint")
            row.addWidget(self.status, 1)
            tip = QLabel("产物/日志需 token；推给下载器时自动换临时直链")
            tip.setObjectName("hint")
            row.addWidget(tip)
            return row

        # -- 状态 --------------------------------------------------------
        def _set_badge(self, state: str, conclusion: str) -> None:
            if conclusion == "成功":
                bg, fg = "#e7f6ec", GUI_OK
            elif conclusion in ("失败", "超时"):
                bg, fg = "#fee4e2", GUI_ERR
            elif conclusion == "已取消":
                bg, fg = "#fef0c7", GUI_WARN
            elif state == "运行中":
                bg, fg = "#e8f0fe", GUI_INFO
            else:
                bg, fg = "#f2f4f7", GUI_MUTED
            text = conclusion or state
            self.badge.setText(text)
            self.badge.setStyleSheet(
                f"background:{bg}; color:{fg}; font-size:12px; font-weight:600;"
                "border-radius:9px; padding:4px 10px;"
            )

        def _set_status(self, text: str, color: str = GUI_MUTED) -> None:
            self.status.setText(text)
            self.status.setStyleSheet(f"font-size:11px; color:{color};")

        def _clear_layout(self, layout) -> None:
            while layout.count():
                item = layout.takeAt(0)
                widget = item.widget()
                if widget:
                    widget.deleteLater()

        # -- 数据 --------------------------------------------------------
        def _on_auto(self, state: int) -> None:
            if state:
                self.spin.setEnabled(True)
                self.timer.start(self.spin.value() * 1000)
                self.refresh(force=True)
            else:
                self.spin.setEnabled(False)
                self.timer.stop()

        def _on_combo(self, _idx: int) -> None:
            self._selected_run = self.combo.currentData()
            self._loaded_runs = True
            if self.chk_auto.isChecked() and self._selected_run is None:
                self.timer.start(self.spin.value() * 1000)
            else:
                self.timer.stop()
            self.refresh(force=True)

        def refresh(self, auto: bool = False, force: bool = False) -> None:
            if self._busy:
                return
            if auto and self.session.finished and self._selected_run is not None:
                return
            self._busy = True
            self.btn_refresh.setEnabled(False)
            if not auto:
                self._set_status("正在获取…")
            thread = FetchThread(
                self.session, self._selected_run, want_runs=not self._loaded_runs
            )
            thread.ok.connect(self._on_fetched)
            thread.fail.connect(self._on_failed)
            self._keep(thread)
            thread.start()

        def _keep(self, thread: QThread) -> None:
            """留住线程引用，跑完再从列表里摘掉（parent 给窗口，避免被 GC）。"""
            thread.setParent(self)
            self._threads.append(thread)
            thread.finished.connect(lambda: self._release(thread))

        def _release(self, thread: QThread) -> None:
            if thread in self._threads:
                self._threads.remove(thread)

        def _on_failed(self, message: str) -> None:
            self._busy = False
            self.btn_refresh.setEnabled(True)
            self._set_status(message, GUI_ERR)

        def _on_fetched(self, payload: dict) -> None:
            self._busy = False
            self.btn_refresh.setEnabled(True)
            runs = payload.get("runs")
            if runs:
                self._fill_combo(runs)
                self._loaded_runs = True
            self._render()
            stamp = datetime.now().strftime("%H:%M:%S")
            if self.session.finished:
                self.timer.stop()
                self.chk_auto.setChecked(False)
                self._set_status(f"{stamp} 已结束 · {self.session.conclusion}", GUI_OK
                                 if self.session.conclusion == "成功" else GUI_ERR)
            else:
                self._set_status(f"{stamp} 已刷新 · 仍在{self.session.state}", GUI_INFO)

        def _fill_combo(self, runs: list[dict]) -> None:
            current = self._selected_run
            self.combo.blockSignals(True)
            self.combo.clear()
            self.combo.addItem("最新一次（自动跟随）", None)
            for r in runs:
                state = RUN_STATE.get(r.get("status"), r.get("status") or "")
                concl = CONCLUSION.get(r.get("conclusion") or "", "")
                label = (
                    f"#{r.get('run_number')}  {r.get('name')}  ·  "
                    f"{concl or state}  ·  {(r.get('head_sha') or '')[:7]}"
                )
                self.combo.addItem(label, r["id"])
            if current:
                idx = self.combo.findData(current)
                self.combo.setCurrentIndex(idx if idx >= 0 else 0)
            self.combo.blockSignals(False)

        # -- 绘制 --------------------------------------------------------
        def _render(self) -> None:
            s = self.session
            run = s.run
            if not run:
                return
            self._set_badge(s.state, s.conclusion)
            self.run_title.setText(f"#{run.get('run_number')}  {run.get('name')}")
            self.run_time.setText(f"用时 {s.elapsed()}")

            commit = run.get("head_commit") or {}
            msg = (commit.get("message") or "").splitlines()
            title = msg[0][:88] if msg else "—"
            self.run_commit.setText(f"{(run.get('head_sha') or '')[:7]}  {title}")

            started = parse_time(run.get("run_started_at") or run.get("created_at"))
            self.run_meta.setText(
                f"{run.get('event')} → {run.get('head_branch')}"
                f"   ·   {(run.get('actor') or {}).get('login', '-')}"
                f"   ·   开始 {local_time(started)}（{ago(started)}）"
            )

            now = s.current_step()
            if now:
                job, step, idx, total = now
                self.step_now.setText(
                    f"正在执行  {idx}/{total}  «{step.get('name')}»   （{job.get('name')}）"
                )
            elif s.finished:
                self.step_now.setText("这次运行已经结束")
            else:
                self.step_now.setText("等待某个 step 开始…")

            self._render_steps()
            self._render_downloads()

        def _render_steps(self) -> None:
            self.tree.clear()
            current_blue = QColor("#1d4ed8")
            for job in self.session.jobs:
                steps = job.get("steps") or []
                jstart = parse_time(job.get("started_at"))
                jend = parse_time(job.get("completed_at"))
                if jstart and jend:
                    jdur = human_dur((jend - jstart).total_seconds())
                elif jstart:
                    jdur = human_dur((datetime.now(timezone.utc) - jstart).total_seconds())
                else:
                    jdur = "-"

                state = RUN_STATE.get(job.get("status"), job.get("status") or "")
                concl = CONCLUSION.get(job.get("conclusion") or "",
                                       job.get("conclusion") or "")
                top = QTreeWidgetItem([f"{job.get('name')}    {concl or state}", jdur])
                bold = QFont()
                bold.setBold(True)
                top.setFont(0, bold)
                top.setForeground(0, QColor(GUI_INK))
                top.setForeground(1, QColor("#98a2b3"))
                self.tree.addTopLevelItem(top)

                for idx, step in enumerate(steps, 1):
                    status = step.get("status")
                    conclusion = step.get("conclusion")
                    if status == "completed" and conclusion == "success":
                        icon, color = "✓", GUI_OK
                    elif status == "completed" and conclusion == "failure":
                        icon, color = "✗", GUI_ERR
                    elif status == "completed" and conclusion == "cancelled":
                        icon, color = "⊘", GUI_WARN
                    elif status == "completed":
                        icon, color = "-", "#98a2b3"
                    elif status == "in_progress":
                        icon, color = "▶", GUI_INFO
                    else:
                        icon, color = "○", "#98a2b3"

                    s_start = parse_time(step.get("started_at"))
                    s_end = parse_time(step.get("completed_at"))
                    if s_start and s_end:
                        dur = human_dur((s_end - s_start).total_seconds())
                    elif s_start:
                        dur = human_dur((datetime.now(timezone.utc) - s_start).total_seconds())
                    else:
                        dur = ""

                    item = QTreeWidgetItem(
                        [f"{icon}  {idx}/{len(steps)}  {step.get('name')}", dur]
                    )
                    item.setForeground(0, QColor(color) if status == "in_progress"
                                       else QColor("#344054"))
                    item.setForeground(1, QColor("#98a2b3"))
                    if status == "in_progress":
                        font = QFont()
                        font.setBold(True)
                        item.setFont(0, font)
                        item.setForeground(0, current_blue)
                    top.addChild(item)
                top.setExpanded(True)

        def _render_downloads(self) -> None:
            s = self.session
            self._clear_layout(self.art_box)
            self._clear_layout(self.log_box)
            self._clear_layout(self.rel_box)

            arts = s.artifacts
            if not arts:
                hint = QLabel("这次运行还没产出 artifact")
                hint.setObjectName("hint")
                self.art_box.addWidget(hint)
            for art in arts:
                expired = art.get("expired")
                meta = "已过期" if expired else human_size(art.get("size_in_bytes"))
                digest = s.artifact_digest(art)
                if digest:
                    # 新版 artifact 才带 digest，顺手把校验值摆出来
                    meta += f" · sha256:{digest}…"
                wrap = link_row(
                    art.get("name") or "artifact",
                    f"构建产物 · {meta}",
                    page=s.artifact_page(art),
                    copy_text=art.get("archive_download_url") or "",
                    on_push=None if expired else self._push_artifacts,
                    on_extra=None if expired else (
                        lambda a=art: self._download_artifact(a)
                    ),
                )
                self.art_box.addWidget(wrap)

            if s.run:
                logs_page = s.run.get("html_url") or (
                    f"https://github.com/{s.repo}/actions/runs/{s.run['id']}"
                )
                self.log_box.addWidget(link_row(
                    f"run-{s.run['id']}-logs.zip",
                    "运行日志 · " + ("可下载" if s.finished else "跑完才生成"),
                    page=logs_page,
                    copy_text=s.logs_api_url(),
                    on_push=self._push_logs if s.finished else None,
                    push_text="推 aria2",
                ))

            rel = s.release or {}
            for asset in rel.get("assets") or []:
                self.rel_box.addWidget(link_row(
                    asset.get("name") or "asset",
                    f"Release {rel.get('tag_name')} · {human_size(asset.get('size'))}"
                    f" · {asset.get('download_count', 0)} 次下载",
                    page=rel.get("html_url"),
                    copy_text=asset.get("browser_download_url") or "",
                    on_push=lambda a=asset: self._push_release(a),
                ))

        # -- 操作 --------------------------------------------------------
        def _run_work(self, fn, done_text: str = "") -> None:
            self._set_status(done_text or "处理中…", GUI_INFO)
            thread = WorkThread(fn)
            thread.done.connect(self._on_work_done)
            self._keep(thread)
            thread.start()

        def _on_work_done(self, results) -> None:
            if isinstance(results, str):
                self._set_status(results, GUI_OK)
                return
            if not results:
                self._set_status("没有可推的东西", GUI_WARN)
                return
            ok = sum(1 for flag, _ in results if flag)
            first_bad = next((msg for flag, msg in results if not flag), None)
            if first_bad and ok == 0:
                self._set_status(first_bad, GUI_ERR)
                return
            text = f"已推送 {ok} 项"
            if first_bad:
                text += f"；{first_bad}"
            self._set_status(text, GUI_OK if not first_bad else GUI_WARN)

        def _push_artifacts(self) -> None:
            self._run_work(self.session.push_artifacts, "正在把产物交给下载器…")

        def _push_logs(self) -> None:
            self._run_work(self.session.push_logs, "正在把日志交给下载器…")

        def _push_release(self, asset: dict) -> None:
            aria2 = self.session.aria2
            if not aria2:
                self._set_status("没配 aria2", GUI_ERR)
                return

            def job():
                try:
                    gid = aria2.push(asset["browser_download_url"], out=asset["name"],
                                     directory=self.session.aria2_dir)
                    return [(True, f"{asset['name']} 已推送（{gid}）")]
                except Exception as e:  # noqa: BLE001
                    return [(False, f"{asset['name']} 推送失败：{e}")]

            self._run_work(job, "正在推送 Release 资产…")

        def _save_logs(self) -> None:
            default = str(Path.home() / "Downloads" / f"run-{self.session.run['id']}-logs.zip") \
                if self.session.run else str(Path.home() / "Downloads" / "logs.zip")
            path, _ = QFileDialog.getSaveFileName(self, "保存日志 zip", default,
                                                  "Zip (*.zip)")
            if not path:
                return
            dest = Path(path)
            self._run_work(lambda: self.session.save_logs(dest), "正在下载日志…")

        def _download_artifact(self, art: dict) -> None:
            """artifact 里可能是好几个文件，单独开个入口：下 zip 再逐个解开。"""
            start = str(Path.home() / "Downloads" / "simplelogin-actions")
            folder = QFileDialog.getExistingDirectory(self, "产物解压到哪里", start)
            if not folder:
                return

            def job():
                zip_path, files = self.session.download_artifact(art, Path(folder))
                names = "、".join(f.name for f in files[:4])
                more = f" 等 {len(files)} 个文件" if len(files) > 4 else ""
                return f"已解开 {zip_path.name} → {names}{more}"

            self._run_work(job, "正在下载产物…")

        def _open_run_page(self) -> None:
            if not self.session.run:
                return
            url = self.session.run.get("html_url") or (
                f"https://github.com/{self.session.repo}/actions/runs/{self.session.run['id']}"
            )
            QDesktopServices.openUrl(QUrl(url))

        def _probe_aria2(self) -> None:
            thread = ProbeThread(self.session.aria2)
            thread.done.connect(self._on_probe)
            self._keep(thread)
            thread.start()

        def closeEvent(self, event) -> None:
            """关窗口前把还在跑的请求收掉，否则 QThread 被销毁会直接把进程带走。"""
            self.timer.stop()
            for thread in list(self._threads):
                if thread.isRunning():
                    thread.wait(6000)
                    if thread.isRunning():
                        thread.terminate()
                        thread.wait(500)
            super().closeEvent(event)

        def _on_probe(self, kind: str, text: str) -> None:
            if kind == "ok":
                self.chip_aria.setText(text)
                self.chip_aria.setToolTip(f"{self.session.aria2.endpoint}")
                save_dir = self.session.aria2.dir() if self.session.aria2 else None
                if save_dir:
                    self.chip_aria.setToolTip(f"{self.session.aria2.endpoint} · 存到 {save_dir}")
            elif kind == "err":
                self.chip_aria.setText("下载器未连接")
                self.chip_aria.setObjectName("chipBad")
                self.chip_aria.setStyleSheet(
                    f"font-size:11px; color:{GUI_ERR}; background:#fee4e2;"
                    "border-radius:9px; padding:3px 9px;"
                )
                self.chip_aria.setToolTip(
                    f"连不上 {self.session.aria2.endpoint}；确认下载器已开着 aria2 兼容接口"
                )

    # ---------------------------------------------------------------- 启动
    app = QApplication.instance() or QApplication(argv)
    app.setStyle("Fusion")
    app.setApplicationName("SimpleLogin Actions")
    font = app.font()
    font.setFamily("Microsoft YaHei UI")
    font.setPointSize(10)
    app.setFont(font)
    app.setStyleSheet(stylesheet(make_assets()))

    aria2 = Aria2(defaults.aria2_rpc, defaults.aria2_secret)
    session = Session(defaults.repo, find_token(defaults.token), aria2,
                      defaults.aria2_dir)
    window = ActionsWindow(session)
    window.show()

    if defaults.shot:
        def snap() -> None:
            window.grab().save(defaults.shot)
            window.close()
            app.quit()

        QTimer.singleShot(14000, snap)

    return app.exec()


# ==========================================================================
# CLI
# ==========================================================================
class Tone:
    on = sys.stdout.isatty() and not os.environ.get("NO_COLOR")
    GRAY = "\033[90m" if on else ""
    RED = "\033[31m" if on else ""
    GREEN = "\033[32m" if on else ""
    YELLOW = "\033[33m" if on else ""
    BLUE = "\033[36m" if on else ""
    BOLD = "\033[1m" if on else ""
    OFF = "\033[0m" if on else ""


def _say(text: str = "") -> None:
    print(text, flush=True)


def format_icon(step: dict) -> str:
    status, conclusion = step.get("status"), step.get("conclusion")
    if status == "completed":
        return {"success": f"{Tone.GREEN}✓{Tone.OFF}",
                "failure": f"{Tone.RED}✗{Tone.OFF}",
                "cancelled": f"{Tone.YELLOW}⊘{Tone.OFF}"}.get(conclusion, f"{Tone.GRAY}-{Tone.OFF}")
    return f"{Tone.BLUE}▶{Tone.OFF}" if status == "in_progress" else f"{Tone.GRAY}○{Tone.OFF}"


def print_session(s: Session) -> None:
    run = s.run
    if not run:
        return
    commit = run.get("head_commit") or {}
    msg = (commit.get("message") or "").splitlines()
    started = parse_time(run.get("run_started_at") or run.get("created_at"))

    _say()
    _say(f"{Tone.BOLD}{s.repo} · #{run.get('run_number')} {run.get('name')}{Tone.OFF}")
    _say(f"  {s.state} / {s.conclusion or '未结束'}  ·  用时 {s.elapsed()}")
    _say(f"  {run.get('event')} → {run.get('head_branch')}  ·  "
         f"{Tone.BOLD}{(run.get('head_sha') or '')[:7]}{Tone.OFF} "
         f"{msg[0][:80] if msg else '-'}")
    _say(f"{Tone.GRAY}  发起人 {(run.get('actor') or {}).get('login', '-')}"
         f"  ·  开始 {local_time(started)}（{ago(started)}）  ·  ID {run['id']}{Tone.OFF}")

    for job in s.jobs:
        steps = job.get("steps") or []
        done = sum(1 for x in steps if x.get("status") == "completed")
        _say()
        _say(f"{Tone.BOLD}任务 {job.get('name')}{Tone.OFF}")
        _say(f"  {RUN_STATE.get(job.get('status'), job.get('status'))} "
             f"{CONCLUSION.get(job.get('conclusion') or '', '')}  ·  {done}/{len(steps)} 步")
        for idx, step in enumerate(steps, 1):
            s_start = parse_time(step.get("started_at"))
            s_end = parse_time(step.get("completed_at"))
            if s_start and s_end:
                dur = human_dur((s_end - s_start).total_seconds())
            elif s_start:
                dur = human_dur((datetime.now(timezone.utc) - s_start).total_seconds())
            else:
                dur = ""
            mark = ""
            if step.get("status") == "in_progress":
                mark = f"  {Tone.BLUE}← 当前{Tone.OFF}"
            _say(f"  {format_icon(step)} {idx}/{len(steps)} {step.get('name')}   "
                 f"{Tone.GRAY}{dur}{Tone.OFF}{mark}")

    _say()
    _say(f"{Tone.BOLD}构建产物{Tone.OFF}")
    if not s.artifacts:
        _say(f"{Tone.GRAY}  这次运行还没产出 artifact{Tone.OFF}")
    for art in s.artifacts:
        state = "已过期" if art.get("expired") else human_size(art.get("size_in_bytes"))
        _say(f"  {Tone.BOLD}{art.get('name')}{Tone.OFF}  {state}")
        _say(f"    页面  {s.artifact_page(art)}")
        _say(f"    直链  {art.get('archive_download_url')}   （需 token，zip 里可能有多个文件）")
        digest = s.artifact_digest(art)
        if digest:
            _say(f"    sha256  {digest}…")
        _say(f"{Tone.GRAY}    命令  gh run download {run['id']} -n {art.get('name')}{Tone.OFF}")

    _say()
    _say(f"{Tone.BOLD}日志{Tone.OFF}")
    _say(f"  页面  {run.get('html_url')}")
    _say(f"  ZIP   {s.logs_api_url()}   （需 token）")

    rel = s.release or {}
    if rel.get("assets"):
        _say()
        _say(f"{Tone.BOLD}Release {rel.get('tag_name')}{Tone.OFF}")
        for asset in rel["assets"]:
            _say(f"  {asset.get('name')}  {human_size(asset.get('size'))}")
            _say(f"    下载  {asset.get('browser_download_url')}   （匿名可下）")


def pick_run(s: Session, limit: int = 10) -> dict:
    runs = s.recent_runs(limit)
    if not runs:
        raise RuntimeError("没有运行记录")
    _say()
    _say(f"{Tone.BOLD}最近的运行{Tone.OFF}")
    for i, r in enumerate(runs, 1):
        state = RUN_STATE.get(r.get("status"), r.get("status"))
        concl = CONCLUSION.get(r.get("conclusion") or "", "")
        _say(f"  {i:>2}. #{r.get('run_number'):<4} {r.get('name', ''):<12} {state} {concl}"
             f"  {(r.get('head_sha') or '')[:7]}  {Tone.GRAY}{local_time(parse_time(r.get('created_at')))}{Tone.OFF}")
    raw = input(f"选第几个（1-{len(runs)}，回车用最新）: ").strip()
    idx = int(raw) - 1 if raw.isdigit() and 1 <= int(raw) <= len(runs) else 0
    return runs[idx]


def download_artifacts_cli(s: Session) -> None:
    """把 artifact 下下来解开：v4 之后一个 artifact 里常有几个文件，只拿 zip 还得自己解。"""
    alive = [a for a in s.artifacts if not a.get("expired")]
    if not alive:
        _say(f"{Tone.YELLOW}  没有可下载的产物（可能已过期）{Tone.OFF}")
        return
    if len(alive) == 1:
        art = alive[0]
    else:
        for i, a in enumerate(alive, 1):
            _say(f"  {i}. {a.get('name')}  {human_size(a.get('size_in_bytes'))}")
        raw = input(f"选哪个（1-{len(alive)}，回车用第一个）: ").strip()
        idx = int(raw) - 1 if raw.isdigit() and 1 <= int(raw) <= len(alive) else 0
        art = alive[idx]

    dest = Path.cwd() / f"artifacts-{s.run['id']}" if s.run else Path.cwd() / "artifacts"
    try:
        zip_path, files = s.download_artifact(art, dest)
    except Exception as e:  # noqa: BLE001
        _say(f"{Tone.RED}  下载失败：{e}{Tone.OFF}")
        return
    _say(f"{Tone.GREEN}  已保存 {zip_path}{Tone.OFF}")
    for f in files:
        try:
            shown = f.relative_to(dest)
        except ValueError:
            shown = f
        _say(f"    {shown}  {human_size(f.stat().st_size)}")


CLI_MENU = """
操作
  1  推送构建产物到 aria2
  2  推送本次运行日志到 aria2
  3  推送 Release 资产到 aria2
  4  把日志 zip 存到本地
  5  列出最近运行并切换
  6  下载产物 zip 并解压（一个产物里可能是多个文件）
  r  刷新   w  持续监视到结束   q  退出
"""


def _report(results: list[tuple[bool, str]]) -> None:
    for ok, msg in results:
        color = Tone.GREEN if ok else Tone.RED
        _say(f"  {color}{msg}{Tone.OFF}")


def cli_interactive(s: Session) -> None:
    while True:
        print_session(s)
        _say(CLI_MENU)
        try:
            cmd = input("> ").strip().lower()
        except (EOFError, KeyboardInterrupt):
            _say()
            return
        if cmd == "q":
            return
        if cmd == "r":
            s.refresh()
        elif cmd == "w":
            try:
                while True:
                    s.refresh()
                    print_session(s)
                    if s.finished:
                        break
                    time.sleep(6)
            except KeyboardInterrupt:
                pass
        elif cmd == "1":
            _report(s.push_artifacts())
        elif cmd == "2":
            _report(s.push_logs())
        elif cmd == "3":
            _report(s.push_release())
        elif cmd == "4":
            _say(s.save_logs(Path.cwd() / f"run-{s.run['id']}-logs.zip"))
        elif cmd == "5":
            s.load(pick_run(s))
        elif cmd == "6":
            download_artifacts_cli(s)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="GitHub Actions 状态查看器（GUI + CLI）")
    ap.add_argument("--cli", action="store_true", help="用终端版交互界面")
    ap.add_argument("--repo", default=DEFAULT_REPO)
    ap.add_argument("--run", type=int, help="指定运行 ID")
    ap.add_argument("--list", action="store_true", help="列最近运行后退出")
    ap.add_argument("--aria2-rpc", default=os.environ.get("ARIA2_RPC", DEFAULT_ARIA2))
    ap.add_argument("--aria2-secret", default=os.environ.get("ARIA2_SECRET"))
    ap.add_argument("--aria2-dir", default=os.environ.get("ARIA2_DIR"))
    ap.add_argument("--token", help="GitHub token，默认自动找")
    ap.add_argument("--no-color", action="store_true")
    ap.add_argument("--shot", help=argparse.SUPPRESS)  # 自测截图用
    args = ap.parse_args(argv)

    if args.no_color:
        for name in ("GRAY", "RED", "GREEN", "YELLOW", "BLUE", "BOLD", "OFF"):
            setattr(Tone, name, "")

    # 任何终端专用参数都走 CLI，其余情况直接开窗口
    if args.cli or args.list or args.run:
        token = find_token(args.token)
        aria2 = None
        try:
            aria2 = Aria2(args.aria2_rpc, args.aria2_secret)
            aria2.version()
        except Exception:  # noqa: BLE001
            aria2 = None
        s = Session(args.repo, token, aria2, args.aria2_dir)
        try:
            if args.list:
                for r in s.recent_runs(12):
                    state = RUN_STATE.get(r.get("status"), r.get("status"))
                    concl = CONCLUSION.get(r.get("conclusion") or "", "")
                    _say(f"#{r.get('run_number'):<4} {r.get('name', ''):<14} {state} {concl}"
                         f"  {(r.get('head_sha') or '')[:7]}  "
                         f"{Tone.GRAY}{local_time(parse_time(r.get('created_at')))}{Tone.OFF}")
                return 0
            if args.run:
                s.load(api(f"/repos/{s.repo}/actions/runs/{args.run}", token))
                print_session(s)
                return 0
            s.load_latest()
            cli_interactive(s)
            return 0
        except ApiError as e:
            _say(f"{Tone.RED}GitHub 出错了：{e}{Tone.OFF} — {e.hint()}")
            return 2
        except (RuntimeError, KeyboardInterrupt) as e:
            if isinstance(e, KeyboardInterrupt):
                _say("\n已中断")
                return 130
            _say(f"{Tone.RED}{e}{Tone.OFF}")
            return 1

    try:
        return _run_gui([sys.argv[0]], args)
    except ImportError:
        _say("没装 PySide6，用 --cli 走终端版吧")
        return 1


if __name__ == "__main__":
    sys.exit(main())