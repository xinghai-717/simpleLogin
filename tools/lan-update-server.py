#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""SimpleLogin 局域网更新镜像（桌面小程序）

做的事：
  1. 每小时（可调）拉一次云端清单，比对版本号，发现新版就多线程分段下载到本地；
  2. 下载完校验 sha256，替换掉旧的 exe，清单也存一份；
  3. 在局域网里起一个多线程 HTTP 服务，给别的机器更新用：
        GET /latest.json       原样清单，包地址已改写成本机局域网地址
        GET /simple_login      PCL 风格的 {"code":0,"data":{...}}
        GET /simplelogin.exe   程序本体，支持 Range / HEAD
  4. 一个简单的 tkinter 窗口 + 托盘图标，窗口关掉是缩进托盘；
  5. 勾一下就能写开机自启动（Windows 注册表 / Linux autostart）。

依赖：只用标准库（tkinter 随 Python 自带）；托盘要 pystray + pillow，
      没装也能跑，只是没有托盘图标、关窗口就直接退出。

    pip install pystray pillow

用法：
    python lan-update-server.py                   # 正常开窗口
    python lan-update-server.py --tray            # 启动直接缩到托盘（自启动用这个）
    python lan-update-server.py --port 8080 --interval 3600
    python lan-update-server.py --public-host 192.168.1.10   # 手动指定对外地址
    python lan-update-server.py --manifest-url https://example.com/last.json
"""

from __future__ import annotations

import argparse
import hashlib
import html
import json
import logging
import os
import socket
import sys
import threading
import time
import queue
import urllib.error
import urllib.parse
import urllib.request
from collections import deque
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

# ---------------------------------------------------------------- 常量

APP_NAME = "SimpleLoginLANMirror"
DEFAULT_MANIFEST = "https://simplelogin.wrh6.qzz.io/last.json"
TARGET = "x86_64-pc-windows-msvc"
USER_AGENT = "SimpleLogin-LAN-Mirror/1.0"
CHECK_INTERVAL = 3600          # 秒
DOWNLOAD_THREADS = 4           # 分段下载线程数
READ_CHUNK = 128 * 1024
RUN_KEY = r"Software\Microsoft\Windows\CurrentVersion\Run"

logging.getLogger().setLevel(logging.INFO)
log = logging.getLogger(APP_NAME)

# GUI 日志窗口的桥：后台线程只管往里塞，界面在 _tick 里取
gui_log_queue: "queue.Queue[str]" = queue.Queue()
_recent_log: deque[str] = deque(maxlen=300)


class GuiLogHandler(logging.Handler):
    """把日志同时塞进队列，给界面那个小日志框用"""

    def emit(self, record: logging.LogRecord) -> None:
        try:
            line = f"{time.strftime('%H:%M:%S', time.localtime(record.created))}  {record.getMessage()}"
            _recent_log.append(line)
            gui_log_queue.put_nowait(line)
        except Exception:  # noqa: BLE001 日志本身不能把程序搞崩
            pass


def configure_logging(log_path: Path) -> None:
    """stderr 可能不存在（pythonw 下就是 None），所以日志主要写文件"""
    root = logging.getLogger()
    for handler in list(root.handlers):
        root.removeHandler(handler)
    fmt = logging.Formatter("%(asctime)s %(levelname)s %(message)s", "%H:%M:%S")

    if sys.stderr is not None:
        stream = logging.StreamHandler(sys.stderr)
        stream.setFormatter(fmt)
        root.addHandler(stream)

    try:
        log_path.parent.mkdir(parents=True, exist_ok=True)
        file_handler = logging.FileHandler(log_path, encoding="utf-8")
        file_handler.setFormatter(fmt)
        root.addHandler(file_handler)
    except OSError:
        pass

    gui = GuiLogHandler()
    gui.setFormatter(fmt)
    root.addHandler(gui)
    root.setLevel(logging.INFO)


def default_data_dir() -> Path:
    """本地缓存目录：Windows 放 LOCALAPPDATA，其他系统放 XDG data 目录"""
    if os.name == "nt":
        base = os.environ.get("LOCALAPPDATA") or str(Path.home())
        return Path(base) / APP_NAME
    base = os.environ.get("XDG_DATA_HOME") or str(Path.home() / ".local" / "share")
    return Path(base) / APP_NAME


def detect_lan_ip() -> str:
    """问一下系统走默认路由会用哪张网卡，不真的发包"""
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.connect(("8.8.8.8", 80))
            return s.getsockname()[0]
    except OSError:
        return "127.0.0.1"


def sha256_of(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


# ---------------------------------------------------------------- HTTP 拉取

def _open(url: str, headers: dict | None = None, method: str | None = None, timeout: float = 30):
    req = urllib.request.Request(
        url,
        headers={"User-Agent": USER_AGENT, **(headers or {})},
        method=method,
    )
    return urllib.request.urlopen(req, timeout=timeout)


def fetch_text(url: str, timeout: float = 30) -> str:
    with _open(url, timeout=timeout) as resp:
        return resp.read().decode("utf-8", "replace")


def pick_package(manifest: dict) -> dict:
    packages = manifest.get("packages") or {}
    if not isinstance(packages, dict):
        return {}
    pkg = packages.get(TARGET)
    if isinstance(pkg, dict):
        return pkg
    for value in packages.values():
        if isinstance(value, dict):
            return value
    return {}


def download(url: str, dst: Path, threads: int = DOWNLOAD_THREADS, progress=None) -> None:
    """多线程分段下载。服务器不支持 Range 就退回单线程流式。

    progress(done, total) 会被多个线程同时调用，调用方自己负责加锁。
    """
    total = 0
    supports_range = False
    try:
        with _open(url, method="HEAD", timeout=20) as head:
            total = int(head.headers.get("Content-Length") or 0)
            supports_range = (head.headers.get("Accept-Ranges") or "").lower() == "bytes"
    except (urllib.error.URLError, OSError, ValueError) as e:
        log.warning("HEAD 探测失败（%s），退回单线程下载", e)

    # 太小或者不支持分段就别折腾并发
    if not supports_range or total <= 0 or total < 1024 * 1024 or threads <= 1:
        done = 0
        with _open(url) as resp, dst.open("wb") as f:
            if not total:
                total = int(resp.headers.get("Content-Length") or 0)
            while True:
                chunk = resp.read(READ_CHUNK)
                if not chunk:
                    break
                f.write(chunk)
                done += len(chunk)
                if progress:
                    progress(done, total)
        return

    parts = max(1, min(threads, total // (512 * 1024)))
    step = total // parts
    spans = []
    for i in range(parts):
        start = i * step
        end = total - 1 if i == parts - 1 else start + step - 1
        spans.append((start, end))

    dst.parent.mkdir(parents=True, exist_ok=True)
    with dst.open("wb") as f:
        f.truncate(total)

    lock = threading.Lock()
    state = {"done": 0, "error": None}

    def worker(start: int, end: int) -> None:
        try:
            with _open(url, {"Range": f"bytes={start}-{end}"}) as resp, dst.open("r+b") as fp:
                if resp.status not in (200, 206):
                    raise RuntimeError(f"分段请求返回 {resp.status}")
                fp.seek(start)
                while True:
                    chunk = resp.read(READ_CHUNK)
                    if not chunk:
                        break
                    fp.write(chunk)
                    with lock:
                        state["done"] += len(chunk)
                        if progress:
                            progress(state["done"], total)
        except Exception as e:  # noqa: BLE001 线程里出错要带回主线程
            with lock:
                state["error"] = e

    workers = [threading.Thread(target=worker, args=span, daemon=True) for span in spans]
    for t in workers:
        t.start()
    for t in workers:
        t.join()

    if state["error"]:
        raise RuntimeError(f"下载失败: {state['error']}")
    if dst.stat().st_size != total:
        raise RuntimeError("下载长度对不上，文件可能不完整")


# ---------------------------------------------------------------- 镜像核心

class Mirror:
    """负责「拉清单 → 比版本 → 下载 → 落地」，并给 HTTP 服务提供现成数据"""

    def __init__(self, data_dir: Path, manifest_url: str = DEFAULT_MANIFEST,
                 threads: int = DOWNLOAD_THREADS):
        self.dir = Path(data_dir)
        self.dir.mkdir(parents=True, exist_ok=True)
        self.manifest_url = manifest_url
        self.threads = threads
        self.exe_path = self.dir / "simplelogin.exe"
        self.manifest_path = self.dir / "latest.json"

        self._lock = threading.Lock()
        self._syncing = False
        self._trigger = threading.Event()
        self._stop = threading.Event()

        self.version = ""
        self.manifest: dict | None = None
        self.status = "等待检查"
        self.detail = ""
        self.progress = 0.0
        self.last_check = 0.0
        self.last_error = ""
        self.last_success = 0.0
        self._load_local()

    # ---- 本地已有数据的恢复

    def _load_local(self) -> None:
        try:
            if self.manifest_path.exists():
                self.manifest = json.loads(self.manifest_path.read_text(encoding="utf-8"))
                self.version = str(self.manifest.get("version") or "")
                self.last_success = self.manifest_path.stat().st_mtime
                log.info("本地已有清单，版本 %s", self.version or "未知")
        except (OSError, ValueError) as e:
            log.warning("读取本地清单失败: %s", e)

    # ---- 给界面 / HTTP 用

    def snapshot(self) -> dict:
        return {
            "version": self.version,
            "status": self.status,
            "detail": self.detail,
            "progress": self.progress,
            "last_check": self.last_check,
            "last_success": self.last_success,
            "last_error": self.last_error,
            "exe_ready": self.exe_path.exists(),
            "syncing": self._syncing,
        }

    def manifest_for_client(self, exe_url: str) -> dict | None:
        """把包地址改写成局域网地址，其余字段一个字不动"""
        if not self.manifest:
            return None
        data = json.loads(json.dumps(self.manifest))
        for pkg in (data.get("packages") or {}).values():
            if isinstance(pkg, dict):
                pkg["url"] = exe_url
        return data

    def pcl_for_client(self, exe_url: str) -> dict:
        """PCL 风格清单，和云端 Worker 的 /simple_login 保持一致"""
        manifest = self.manifest or {}
        pkg = pick_package(manifest)
        if not manifest.get("version") or not pkg:
            return {"code": -1, "message": "本地还没有更新清单，请稍后再试"}
        checksum = str(pkg.get("checksum") or "")
        if checksum.lower().startswith("sha256:"):
            checksum = checksum[7:]
        data = {
            "version_name": "Releases",
            "version": str(manifest.get("version")),
            "sha256": checksum,
            "release_note": manifest.get("notes") or "",
            "url": exe_url,
            "force_update": bool(manifest.get("force_update")),
        }
        # 签名、有效期、序号照原样带上：只改 url 不改这些，
        # 客户端验签不看 url（sha256 已经锁死包内容）
        if manifest.get("sig"):
            data["sig"] = str(manifest["sig"])
        if manifest.get("expires_at"):
            data["expires_at"] = str(manifest["expires_at"])
        if manifest.get("version_seq") is not None:
            data["version_seq"] = int(manifest["version_seq"])
        # 包体大小也要下发：客户端靠它切 Range 做分片并发下载，
        # 缺了这个字段下载会退回单流，局域网里也快不起来
        try:
            pkg_size = int(pkg.get("size") or 0)
        except (TypeError, ValueError):
            pkg_size = 0
        if pkg_size <= 0 and self.exe_path.exists():
            # 清单没写 size 就用手上这份包的实际大小兜底
            pkg_size = self.exe_path.stat().st_size
        if pkg_size > 0:
            data["size"] = pkg_size
        return {"code": 0, "data": data}

    # ---- 同步流程

    def trigger(self) -> None:
        self._trigger.set()

    def stop(self) -> None:
        self._stop.set()
        self._trigger.set()

    def run_forever(self, interval: int) -> None:
        while not self._stop.is_set():
            self.sync_once()
            # 睡到下一次，但「立即检查」按钮能把它提前叫醒
            self._trigger.wait(timeout=max(60, interval))
            self._trigger.clear()

    def sync_once(self) -> None:
        if not self._lock.acquire(blocking=False):
            return
        try:
            if self._syncing:
                return
            self._syncing = True
            self.status = "检查中"
            self.detail = ""
            self.progress = 0.0
            self.last_check = time.time()

            try:
                text = fetch_text(self.manifest_url)
                manifest = json.loads(text)
            except (urllib.error.URLError, OSError, ValueError) as e:
                self._fail(f"拉取清单失败: {e}")
                return

            version = str(manifest.get("version") or "").strip()
            pkg = pick_package(manifest)
            if not version or not pkg.get("url"):
                self._fail("清单里没有版本号或下载地址")
                return

            checksum = str(pkg.get("checksum") or "")
            if checksum.lower().startswith("sha256:"):
                checksum = checksum[7:]

            need_download = True
            if self.exe_path.exists() and self.version == version:
                if not checksum or sha256_of(self.exe_path).lower() == checksum.lower():
                    need_download = False

            if need_download:
                try:
                    self._download_new(version, str(pkg["url"]), checksum)
                except Exception:  # noqa: BLE001 失败原因 _fail 里已经记了
                    # 下载没成就别动本地清单，否则客户端会拿到「新版本号 + 旧包」
                    return

            # 清单无论下没下载都存一份，客户端拿到的版本号才是最新的
            self.manifest_path.write_text(text, encoding="utf-8")
            self.manifest = manifest
            self.version = version
            self.last_success = time.time()
            self.last_error = ""
            self.status = "已是最新" if not need_download else "更新完成"
            self.detail = f"版本 {version}"
            if need_download:
                log.info("已同步到版本 %s", version)
            else:
                log.info("版本 %s 已是最新", version)
        finally:
            self._syncing = False
            self.progress = 0.0
            self._lock.release()

    def _download_new(self, version: str, url: str, checksum: str) -> None:
        self.status = "下载中"
        self.detail = f"版本 {version}"
        tmp = self.exe_path.with_suffix(".part")
        log.info("开始下载 %s（%s 线程）", url, self.threads)

        def on_progress(done: int, total: int) -> None:
            if total > 0:
                self.progress = min(1.0, done / total)

        try:
            download(url, tmp, self.threads, on_progress)
            if checksum:
                actual = sha256_of(tmp)
                if actual.lower() != checksum.lower():
                    raise RuntimeError("sha256 校验不通过，包可能被篡改或没下完")
            tmp.replace(self.exe_path)
            log.info("下载完成，已替换本地包")
        except Exception as e:  # noqa: BLE001 下载失败不能把旧包弄丢
            self._fail(str(e))
            try:
                tmp.unlink(missing_ok=True)
            except OSError:
                pass
            raise

    def _fail(self, message: str) -> None:
        self.status = "出错"
        self.last_error = message
        log.error("%s", message)


# ---------------------------------------------------------------- HTTP 服务

class MirrorHandler(BaseHTTPRequestHandler):
    server_version = "SimpleLoginLANMirror/1.0"
    protocol_version = "HTTP/1.1"
    _last_tls_warn = 0.0

    # 请求日志太吵，走我们自己的 log
    def log_message(self, fmt: str, *args) -> None:
        log.debug("%s - %s", self.address_string(), fmt % args)

    def handle_one_request(self) -> None:
        """识别「用 https 访问明文端口」的情况。

        浏览器开了「仅 HTTPS 模式」时会自动把 http:// 升级成 https://，
        发过来的就是 TLS 握手（首字节 0x16）。我们对它回明文，客户端解析失败，
        报的就是那句「SSL 接收到一个超出最大准许长度的记录」。这里提前认出并记日志。
        """
        try:
            first = self.rfile.peek(1)[:1]
        except (AttributeError, OSError):
            first = b""
        if first == b"\x16":
            now = time.time()
            if now - MirrorHandler._last_tls_warn > 10:
                MirrorHandler._last_tls_warn = now
                log.warning(
                    "有客户端用 HTTPS 访问明文端口（来自 %s），请改成 http:// —— "
                    "浏览器「仅 HTTPS 模式」要把这个地址加进例外",
                    self.client_address[0],
                )
            try:
                self.wfile.write(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
            except OSError:
                pass
            self.close_connection = True
            return
        super().handle_one_request()

    @property
    def mirror(self) -> Mirror:
        return self.server.mirror  # type: ignore[attr-defined]

    @property
    def exe_url(self) -> str:
        return self.server.exe_url  # type: ignore[attr-defined]

    def do_GET(self) -> None:
        self._handle(head=False)

    def do_HEAD(self) -> None:
        self._handle(head=True)

    def _handle(self, head: bool) -> None:
        path = urllib.parse.urlparse(self.path).path
        if path == "/latest.json":
            data = self.mirror.manifest_for_client(self.exe_url)
            if data is None:
                self._json({"code": -1, "message": "还没有拉到更新清单"}, 503, head)
                return
            self._json(data, 200, head)
        elif path == "/simple_login":
            self._json(self.mirror.pcl_for_client(self.exe_url), 200, head)
        elif path == "/simplelogin.exe":
            self._send_exe(head)
        elif path in ("/", "/index.html"):
            if "text/html" in (self.headers.get("Accept") or ""):
                self._html(self._index_html(), 200, head)
            else:
                self._json({"service": APP_NAME, "version": self.mirror.version,
                            "endpoints": ["/latest.json", "/simple_login", "/simplelogin.exe"]},
                           200, head)
        else:
            self.send_error(404, "Not Found")

    def _json(self, payload: dict, status: int, head: bool) -> None:
        body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json;charset=UTF-8")
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if not head:
            self.wfile.write(body)

    def _index_html(self) -> str:
        """给浏览器看的自检页：地址对了没有、有没有下到包，一眼能看出"""
        snap = self.mirror.snapshot()
        size = "还没下载"
        if self.mirror.exe_path.exists():
            size = f"{self.mirror.exe_path.stat().st_size / 1048576:.1f} MB"
        version = html.escape(str(snap["version"] or "未知"))
        status = html.escape(str(snap["status"]))
        return f"""<!doctype html>
<html lang="zh-CN"><meta charset="utf-8">
<title>SimpleLogin 局域网更新镜像</title>
<body style="font:14px/1.7 system-ui,-apple-system,'Microsoft YaHei';max-width:660px;margin:40px auto;padding:0 16px;color:#222">
<h2 style="margin-bottom:4px">SimpleLogin 局域网更新镜像</h2>
<p style="margin-top:0;color:#666">版本 <b>{version}</b> · 状态：{status} · 安装包：{size}</p>
<p style="background:#fff4f4;border-left:3px solid #d33;padding:10px 12px">
本服务只提供 <b>http://</b>，不要用 https://。浏览器的「仅 HTTPS 模式」会自动升级协议，
需要把这个地址加进例外（Firefox：设置 → 隐私与安全 → 仅 HTTPS 模式 → 管理例外）。</p>
<ul style="padding-left:20px">
<li><a href="/simple_login">/simple_login</a> — PCL 风格清单</li>
<li><a href="/latest.json">/latest.json</a> — 客户端更新清单</li>
<li><a href="/simplelogin.exe">/simplelogin.exe</a> — 安装包（支持 Range 分段下载）</li>
</ul>
</body></html>"""

    def _html(self, body: str, status: int, head: bool) -> None:
        raw = body.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "text/html;charset=UTF-8")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        if not head:
            self.wfile.write(raw)

    def _send_exe(self, head: bool) -> None:
        path = self.mirror.exe_path
        if not path.exists():
            self.send_error(503, "本地还没有程序包，等它下载完再来")
            return
        size = path.stat().st_size
        start, end = 0, size - 1
        status = 200

        range_header = self.headers.get("Range")
        if range_header and range_header.startswith("bytes="):
            spec = range_header[6:].split(",")[0].strip()
            first, _, last = spec.partition("-")
            try:
                if first:
                    start = int(first)
                    if last:
                        end = min(int(last), size - 1)
                elif last:  # bytes=-N 取最后 N 字节
                    start = max(0, size - int(last))
                if start > end or start >= size:
                    self.send_response(416)
                    self.send_header("Content-Range", f"bytes */{size}")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                status = 206
            except ValueError:
                start, end, status = 0, size - 1, 200

        length = end - start + 1
        self.send_response(status)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Disposition", 'attachment; filename="simplelogin.exe"')
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(length))
        if status == 206:
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        self.end_headers()
        if head:
            return
        with path.open("rb") as f:
            f.seek(start)
            remaining = length
            while remaining > 0:
                chunk = f.read(min(READ_CHUNK, remaining))
                if not chunk:
                    break
                try:
                    self.wfile.write(chunk)
                except (BrokenPipeError, ConnectionResetError):
                    return
                remaining -= len(chunk)

    def do_OPTIONS(self) -> None:
        self.send_response(204)
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "*")
        self.send_header("Content-Length", "0")
        self.end_headers()


class MirrorServer(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, addr, handler, mirror: Mirror, exe_url: str):
        super().__init__(addr, handler)
        self.mirror = mirror
        self.exe_url = exe_url


# ---------------------------------------------------------------- 开机自启动

def _pythonw() -> Path:
    exe = Path(sys.executable)
    if os.name == "nt" and exe.name.lower() == "python.exe":
        candidate = exe.with_name("pythonw.exe")
        if candidate.exists():
            return candidate
    return exe


def autostart_command() -> str:
    script = Path(__file__).resolve()
    return f'"{_pythonw()}" "{script}" --tray'


def _linux_desktop() -> Path:
    base = os.environ.get("XDG_CONFIG_HOME") or str(Path.home() / ".config")
    return Path(base) / "autostart" / f"{APP_NAME}.desktop"


def autostart_enabled() -> bool:
    if os.name == "nt":
        import winreg

        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_KEY) as key:
                winreg.QueryValueEx(key, APP_NAME)
                return True
        except OSError:
            return False
    return _linux_desktop().exists()


def set_autostart(enabled: bool) -> None:
    if os.name == "nt":
        import winreg

        with winreg.CreateKeyEx(
            winreg.HKEY_CURRENT_USER, RUN_KEY, 0, winreg.KEY_SET_VALUE
        ) as key:
            if enabled:
                winreg.SetValueEx(key, APP_NAME, 0, winreg.REG_SZ, autostart_command())
            else:
                try:
                    winreg.DeleteValue(key, APP_NAME)
                except OSError:
                    pass
        return

    path = _linux_desktop()
    if enabled:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(
            "[Desktop Entry]\n"
            "Type=Application\n"
            f"Name={APP_NAME}\n"
            f"Exec={autostart_command()}\n"
            "X-GNOME-Autostart-enabled=true\n",
            encoding="utf-8",
        )
    else:
        path.unlink(missing_ok=True)


# ---------------------------------------------------------------- 托盘

try:  # 没装 pystray 就只当没有托盘，但 PIL 还能用来做窗口图标
    import pystray
except ImportError:  # pragma: no cover
    pystray = None

try:
    from PIL import Image, ImageDraw, ImageTk
except ImportError:  # pragma: no cover
    Image = None
    ImageDraw = None
    ImageTk = None


def build_default_icon(size: int = 64):
    """没有图标文件时自己画一个：蓝色圆角块 + 白色下载箭头（不依赖字体）"""
    if Image is None or ImageDraw is None:
        return None
    image = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    draw = ImageDraw.Draw(image)
    draw.rounded_rectangle([1, 1, size - 2, size - 2], radius=int(size * 0.22),
                           fill=(0, 122, 204, 255))
    cx = size / 2
    draw.line([(cx, size * 0.24), (cx, size * 0.56)], fill=(255, 255, 255, 255),
              width=max(2, size // 12))
    draw.polygon([(cx - size * 0.15, size * 0.50), (cx + size * 0.15, size * 0.50),
                  (cx, size * 0.70)], fill=(255, 255, 255, 255))
    draw.rounded_rectangle([size * 0.26, size * 0.76, size * 0.74, size * 0.85],
                           radius=max(1, size // 40), fill=(255, 255, 255, 255))
    return image


def load_tray_image(icon_path: str | None = None):
    """图标优先级：--icon 指定 > 仓库 assets > 现场画一个，保证托盘点开有东西"""
    if Image is None:
        return None
    candidates: list[Path] = []
    if icon_path:
        candidates.append(Path(icon_path).expanduser())
    here = Path(__file__).resolve().parent
    for base in (here, here.parent, Path.cwd()):
        for name in ("assets/app.png", "assets/app.ico", "app.png", "app.ico"):
            candidates.append(base / name)
    for path in candidates:
        try:
            if path.is_file():
                return Image.open(path).convert("RGBA")
        except (OSError, ValueError):
            continue
    return build_default_icon()


# ---------------------------------------------------------------- GUI

class App:
    def __init__(self, mirror: Mirror, port: int, public_host: str, interval: int,
                 start_hidden: bool, icon_path: str | None = None):
        import tkinter as tk
        from tkinter import ttk

        self.tk = tk
        self.mirror = mirror
        self.port = port
        self.public_host = public_host
        self.interval = interval
        self.icon = None
        self.icon_path = icon_path
        self._tray_started = 0.0
        self._tray_checked = False
        self._tk_icon = None
        self._exiting = False

        self.root = tk.Tk()
        self.root.title("SimpleLogin 局域网更新镜像")
        self.root.geometry("560x420")
        self._apply_window_icon()
        self.root.minsize(520, 380)

        font = ("Microsoft YaHei UI", 10) if os.name == "nt" else ("Noto Sans SC", 10)
        style = ttk.Style(self.root)
        style.configure(".", font=font)

        outer = ttk.Frame(self.root, padding=12)
        outer.pack(fill="both", expand=True)

        self.lbl_version = ttk.Label(outer, text="本地版本：—", font=(font[0], 12, "bold"))
        self.lbl_version.pack(anchor="w")

        self.lbl_status = ttk.Label(outer, text="状态：等待检查")
        self.lbl_status.pack(anchor="w", pady=(6, 0))

        self.lbl_checked = ttk.Label(outer, text="上次检查：—")
        self.lbl_checked.pack(anchor="w", pady=(2, 0))

        addr_row = ttk.Frame(outer)
        addr_row.pack(fill="x", pady=(8, 0))
        ttk.Label(addr_row, text="局域网地址：").pack(side="left")
        self.var_addr = tk.StringVar(value=self._urls()[0])
        entry = ttk.Entry(addr_row, textvariable=self.var_addr, state="readonly")
        entry.pack(side="left", fill="x", expand=True)
        ttk.Button(addr_row, text="复制", width=6, command=self._copy_addr).pack(side="left", padx=(6, 0))

        self.bar = ttk.Progressbar(outer, mode="determinate", maximum=1.0)
        self.bar.pack(fill="x", pady=(10, 0))

        btns = ttk.Frame(outer)
        btns.pack(fill="x", pady=(10, 0))
        ttk.Button(btns, text="立即检查", command=self.mirror.trigger).pack(side="left")
        ttk.Button(btns, text="打开目录", command=self._open_dir).pack(side="left", padx=(6, 0))

        self.var_autostart = tk.BooleanVar(value=autostart_enabled())
        ttk.Checkbutton(
            btns, text="开机自启动", variable=self.var_autostart, command=self._toggle_autostart
        ).pack(side="left", padx=(12, 0))
        ttk.Button(btns, text="隐藏到托盘", command=self.hide).pack(side="right")

        ttk.Label(outer, text="日志").pack(anchor="w", pady=(10, 2))
        self.log_text = tk.Text(outer, height=8, wrap="none", state="disabled")
        self.log_text.pack(fill="both", expand=True)

        self.root.protocol("WM_DELETE_WINDOW", self.on_close)
        self._setup_tray()

        if start_hidden:
            self.hide()

        self.root.after(400, self._tick)

    # ---- 小工具

    def _urls(self) -> list[str]:
        host = self.public_host or detect_lan_ip()
        return [
            f"http://{host}:{self.port}/simple_login",
            f"http://{host}:{self.port}/latest.json",
        ]

    def _copy_addr(self) -> None:
        self.root.clipboard_clear()
        self.root.clipboard_append("\n".join(self._urls()))
        self._append_log("已复制局域网地址")

    def _open_dir(self) -> None:
        path = str(self.mirror.dir)
        try:
            if os.name == "nt":
                os.startfile(path)  # type: ignore[attr-defined]
            elif sys.platform == "darwin":
                os.system(f'open "{path}"')
            else:
                os.system(f'xdg-open "{path}" >/dev/null 2>&1 &')
        except OSError as e:
            self._append_log(f"打开目录失败: {e}")

    def _toggle_autostart(self) -> None:
        want = bool(self.var_autostart.get())
        try:
            set_autostart(want)
            self._append_log("已开启开机自启动" if want else "已关闭开机自启动")
        except OSError as e:
            self.var_autostart.set(not want)
            self._append_log(f"设置自启动失败: {e}")

    def _append_log(self, line: str, stamp: bool = True) -> None:
        if stamp:
            line = f"{time.strftime('%H:%M:%S')}  {line}"
        self.log_text.configure(state="normal")
        self.log_text.insert("end", line + "\n")
        # 只留最近 300 行，别让 Text 越滚越慢
        lines = int(self.log_text.index("end-1c").split(".")[0])
        if lines > 300:
            self.log_text.delete("1.0", f"{lines - 300}.0")
        self.log_text.see("end")
        self.log_text.configure(state="disabled")

    # ---- 托盘

    def _apply_window_icon(self) -> None:
        """窗口左上角也用同一张图标，别是 tk 默认的羽毛"""
        if Image is None or ImageTk is None:
            return
        try:
            image = load_tray_image(self.icon_path)
            if image is None:
                return
            self._tk_icon = ImageTk.PhotoImage(image)
            self.root.iconphoto(True, self._tk_icon)
        except Exception:  # noqa: BLE001 窗口图标失败无所谓
            pass

    def _setup_tray(self) -> None:
        if pystray is None:
            self._append_log("没装 pystray/pillow，托盘不可用：pip install pystray pillow")
            self._append_log("（没有托盘时，关窗口＝直接退出）")
            return
        image = load_tray_image(self.icon_path)
        if image is None:
            self._append_log("图标加载失败（缺 pillow？），托盘不可用：pip install pystray pillow")
            return
        menu = pystray.Menu(
            pystray.MenuItem("显示窗口", lambda *_: self.root.after(0, self.show), default=True),
            pystray.MenuItem("立即检查", lambda *_: self.root.after(0, self.mirror.trigger)),
            pystray.Menu.SEPARATOR,
            pystray.MenuItem("退出", lambda *_: self.root.after(0, self.quit)),
        )
        self.icon = pystray.Icon(APP_NAME, image, "SimpleLogin 局域网镜像", menu)
        self._tray_started = time.time()

        def runner() -> None:
            # 托盘跑后台线程，挂了也不能把整个程序带走
            try:
                self.icon.run()
            except Exception as exc:  # noqa: BLE001
                log.error("托盘线程异常退出：%s", exc)
                try:
                    self.root.after(0, self._on_tray_dead, str(exc))
                except Exception:  # noqa: BLE001 主窗口已销毁就只记日志
                    pass

        threading.Thread(target=runner, daemon=True, name="tray").start()

    def _on_tray_dead(self, reason: str) -> None:
        self.icon = None
        self._append_log(f"托盘没起来（{reason}），已改成关窗口直接退出")

    def hide(self) -> None:
        if self.icon is None:
            self._append_log("托盘不可用，窗口保持显示")
            return
        self.root.withdraw()

    def show(self) -> None:
        self.root.deiconify()
        self.root.lift()
        self.root.focus_force()

    # ---- 关闭 / 退出

    def on_close(self) -> None:
        # 有托盘就缩进去，没有就直接退出，别留个看不见的进程
        if self.icon is not None:
            self.hide()
        else:
            self.quit()

    def quit(self) -> None:
        if self._exiting:
            return
        self._exiting = True
        self.mirror.stop()
        if self.icon is not None:
            try:
                self.icon.stop()
            except Exception:  # noqa: BLE001 注销托盘失败不影响退出
                pass
        self.root.after(80, self.root.destroy)

    # ---- 定时刷新界面

    def _tick(self) -> None:
        snap = self.mirror.snapshot()
        self.lbl_version.configure(text=f"本地版本：{snap['version'] or '—'}")
        status = f"状态：{snap['status']}"
        if snap["detail"]:
            status += f"（{snap['detail']}）"
        self.lbl_status.configure(text=status)

        if snap["last_check"]:
            self.lbl_checked.configure(
                text="上次检查：" + time.strftime("%H:%M:%S", time.localtime(snap["last_check"]))
            )
        if snap["syncing"]:
            self.bar.configure(mode="determinate", value=snap["progress"])
        else:
            self.bar.configure(value=0)

        if snap["last_error"]:
            self.lbl_status.configure(text=f"状态：出错（{snap['last_error']}）")

        # 托盘启动 1.5 秒后确认图标真的进了系统托盘；
        # 没出现就把窗口留在屏幕上，免得缩进去以后再也找不到
        if (self.icon is not None and self._tray_started and not self._tray_checked
                and time.time() - self._tray_started > 1.5):
            self._tray_checked = True
            if getattr(self.icon, "visible", True) is False:
                log.error("托盘图标没有出现在系统托盘区域，改用无托盘模式")
                self._append_log("托盘图标没出现，已改成关窗口直接退出")
                try:
                    self.icon.stop()
                except Exception:  # noqa: BLE001
                    pass
                self.icon = None

        # 把后台线程写进来的日志刷到窗口里（行里已经带时间戳了）
        while True:
            try:
                line = gui_log_queue.get_nowait()
            except queue.Empty:
                break
            self._append_log(line, stamp=False)

        if not self._exiting:
            self.root.after(500, self._tick)

    def run(self) -> None:
        self.root.mainloop()


# ---------------------------------------------------------------- 入口

def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="SimpleLogin 局域网更新镜像")
    parser.add_argument("--port", type=int, default=8080, help="HTTP 服务端口（默认 8080）")
    parser.add_argument("--manifest-url", default=DEFAULT_MANIFEST, help="云端清单地址")
    parser.add_argument("--interval", type=int, default=CHECK_INTERVAL, help="检查间隔秒数，默认 3600")
    parser.add_argument("--threads", type=int, default=DOWNLOAD_THREADS, help="下载线程数，默认 4")
    parser.add_argument("--data-dir", default=None, help="本地缓存目录，默认在用户数据目录下")
    parser.add_argument("--public-host", default=None, help="对外地址里用的 IP，默认自动探测局域网 IP")
    parser.add_argument("--tray", action="store_true", help="启动后直接缩到托盘（自启动用）")
    parser.add_argument("--icon", default=None, help="托盘图标 png/ico 路径，默认找仓库 assets，再不行内置绘制")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    data_dir = Path(args.data_dir) if args.data_dir else default_data_dir()
    data_dir.mkdir(parents=True, exist_ok=True)
    configure_logging(data_dir / "mirror.log")
    log.info("启动 %s，缓存目录 %s", APP_NAME, data_dir)
    mirror = Mirror(data_dir, args.manifest_url, args.threads)

    host = args.public_host or detect_lan_ip()
    exe_url = f"http://{host}:{args.port}/simplelogin.exe"

    try:
        server = MirrorServer(("0.0.0.0", args.port), MirrorHandler, mirror, exe_url)
    except OSError as e:
        log.error("端口 %s 起不来：%s", args.port, e)
        print(f"端口 {args.port} 起不来：{e}", file=sys.stderr)
        return 1

    threading.Thread(target=server.serve_forever, name="http", daemon=True).start()
    log.info("局域网服务已启动：http://%s:%s/simple_login", host, args.port)
    log.info("缓存目录：%s", data_dir)

    threading.Thread(
        target=mirror.run_forever, args=(args.interval,), name="scheduler", daemon=True
    ).start()

    app = App(mirror, args.port, args.public_host, args.interval, args.tray, args.icon)
    try:
        app.run()
    finally:
        mirror.stop()
        server.shutdown()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
