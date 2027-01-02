#!/usr/bin/env python3
"""本地更新服务器：给 debug 构建造一个「有新版本」的假清单。

debug 构建的更新地址写死在本机：
  http://localhost:8080/simple_login   （PCL 风格清单，主）
  http://localhost:8080/last.json      （备用，结构一致）

跑起来以后打开软件点「检查更新」，就会拉到这里的版本号和 release_note，
用来观察「更新公告」的 Markdown 渲染（标题、列表、加粗、代码块、引用、表格）。

用法：
    python tools/local-update-server.py                 # 8080，公告取最新的 release-notes
    python tools/local-update-server.py --port 8081
    python tools/local-update-server.py --note-file tools/release-notes/4.0.0.md
    python tools/local-update-server.py --version 9.9.9 --size 3      # 假包 3 MB
    python tools/local-update-server.py --chunk 32 --delay 0.05       # 32 KB 一块，间隔 50 ms
    python tools/local-update-server.py --delay 0                     # 全速下发
    python tools/local-update-server.py --force                       # 清单标强制更新，界面不给取消
    python tools/local-update-server.py --builtin                     # 用内置示例公告

只依赖标准库，Windows / macOS / Linux 都能直接跑。

清单里没有生产密钥的 sig：客户端只在「调试构建 + 回环地址（localhost /
127.0.0.1 / ::1）」这一种组合下放过验签，发布构建和非回环地址仍强制验签，
所以这个服务器只能给本机的调试包用。
"""

import argparse
import hashlib
import json
import os
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

# Windows 控制台默认 GBK，中文日志会炸
try:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")
except Exception:
    pass

HERE = os.path.dirname(os.path.abspath(__file__))
NOTES_DIR = os.path.join(HERE, "release-notes")

BUILTIN_NOTE = """## SimpleLogin 9.9.9（本地渲染测试）

这是一份**内置示例公告**，专门用来检查 Markdown 渲染：

### 新增
- 证书链折叠树
- 更新公告支持 Markdown
- 悬停显示签发者与序列号

### 修复
1. 管理员登录后无法修改自己的密码
2. 授权文件登录退出后仍提示已导入

### 代码与链接
执行 `python tools/local-update-server.py` 即可复现，详见 [仓库](https://github.com/xinghai-717/simpleLogin)。

> 引用：这一段用于检查引用块的缩进与颜色。

| 版本 | 状态 |
| --- | --- |
| 4.0.0 | 开发中 |
| 3.1.0 | 已发布 |

---

*斜体*、**粗体**、`行内代码`。
"""


def latest_note_file():
    """release-notes 里版本号最大的那个 md"""
    if not os.path.isdir(NOTES_DIR):
        return None
    names = [n for n in os.listdir(NOTES_DIR) if n.endswith(".md")]
    if not names:
        return None

    def key(name):
        parts = name[:-3].split(".")
        nums = []
        for p in parts:
            nums.append(int(p) if p.isdigit() else 0)
        return nums

    names.sort(key=key)
    return os.path.join(NOTES_DIR, names[-1])


class Handler(BaseHTTPRequestHandler):
    # 由 main 填好
    version = "9.9.9"
    note = BUILTIN_NOTE
    payload = b""
    sha256 = ""
    # 分块下发：每块字节数 + 块间停顿（秒），0 就是全速
    chunk_size = 64 * 1024
    chunk_delay = 0.02
    # force_update=true 时客户端不给取消按钮
    force = False

    server_version = "SimpleLoginLocalUpdate/1.0"

    # ---------- 路由 ----------
    def do_GET(self):
        path = self.path.split("?")[0].rstrip("/") or "/"
        if path in ("/simple_login", "/last.json"):
            self.send_json(self.manifest())
        elif path == "/fake.bin":
            self.send_payload()
        elif path == "/":
            self.send_html()
        elif path == "/favicon.ico":
            self.send_response(204)
            self.end_headers()
        else:
            self.send_error(404, "not found")

    def do_HEAD(self):
        self.send_response(200)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.end_headers()

    # ---------- 内容 ----------
    def manifest(self):
        host = self.headers.get("Host") or f"localhost:{self.server.server_address[1]}"
        return {
            "code": 0,
            "data": {
                "version_name": "Releases",
                "version": self.version,
                "sha256": self.sha256,
                "url": f"http://{host}/fake.bin",
                "release_note": self.note,
                "force_update": self.force,
            },
        }

    def send_json(self, obj):
        body = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)
        self.log(f"清单 {self.path} -> v{self.version}，公告 {len(self.note)} 字")

    def send_payload(self):
        size = len(self.payload)
        self.send_response(200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(size))
        self.end_headers()
        # 分块慢发，下载进度条才不会一闪而过
        chunk = self.chunk_size
        delay = self.chunk_delay
        sent = 0
        try:
            for i in range(0, size, chunk):
                self.wfile.write(self.payload[i : i + chunk])
                self.wfile.flush()
                sent += min(chunk, size - i)
                if delay > 0:
                    time.sleep(delay)
        except (BrokenPipeError, ConnectionResetError):
            self.log(f"下载被中断（发了 {sent} / {size} 字节）")
            return
        self.log(f"假包发送完成，共 {size} 字节")

    def send_html(self):
        # f-string 里塞带引号的表达式对旧版本 Python 不友好，先拼好
        force_badge = ('，<b style="color:#c0392b">强制更新</b>' if self.force else "")
        html = f"""<!doctype html>
<meta charset="utf-8">
<title>SimpleLogin 本地更新服务器</title>
<style>
 body {{ font: 14px/1.7 system-ui, "Microsoft YaHei", sans-serif; margin: 32px; max-width: 760px; }}
 code {{ background: #f2f3f5; padding: 1px 4px; border-radius: 3px; }}
 table {{ border-collapse: collapse; }} td, th {{ border: 1px solid #ddd; padding: 4px 8px; }}
</style>
<h2>SimpleLogin 本地更新服务器</h2>
<p>当前对外声明版本 <b>v{self.version}</b>{force_badge}，假包 {len(self.payload) // 1024} KB，每块 {self.chunk_size // 1024} KB、间隔 {self.chunk_delay:g} 秒。</p>
<table>
<tr><th>端点</th><th>说明</th></tr>
<tr><td><code>/simple_login</code></td><td>debug 构建的主清单（PCL 风格 JSON）</td></tr>
<tr><td><code>/last.json</code></td><td>备用清单，结构同上</td></tr>
<tr><td><code>/fake.bin</code></td><td>假更新包，分块慢发，用来观察下载进度</td></tr>
</table>
<p>打开 SimpleLogin（debug 构建）→ 关于 → 检查更新，即可看到公告的 Markdown 渲染。</p>
<h3>本次返回的公告原文</h3>
<pre style="white-space:pre-wrap;background:#fafafa;border:1px solid #eee;padding:10px">{self.escape(self.note)}</pre>
"""
        body = html.encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    @staticmethod
    def escape(text):
        return (
            text.replace("&", "&amp;")
            .replace("<", "&lt;")
            .replace(">", "&gt;")
        )

    def log(self, message):
        print(f"[{time.strftime('%H:%M:%S')}] {message}", flush=True)

    def log_message(self, fmt, *args):
        # 默认日志太多，只在有内容时打一行
        pass


def main():
    parser = argparse.ArgumentParser(description="SimpleLogin 本地更新服务器（测 Markdown 公告）")
    parser.add_argument("--port", type=int, default=8080, help="监听端口，默认 8080（debug 构建写死的端口）")
    parser.add_argument("--version", default="9.9.9", help="对外声明的版本号，默认 9.9.9")
    parser.add_argument("--note-file", help="用哪个 md 当公告，默认取 tools/release-notes 里最新的")
    parser.add_argument("--builtin", action="store_true", help="用内置示例公告，不读 release-notes")
    parser.add_argument("--size", type=int, default=8, help="假包大小（MB），默认 8")
    parser.add_argument("--chunk", type=int, default=64, help="每块大小（KB），默认 64")
    parser.add_argument(
        "--delay",
        type=float,
        default=0.02,
        help="块间停顿（秒），默认 0.02；给 0 就是全速下发",
    )
    parser.add_argument("--force", action="store_true", help="清单里标 force_update，客户端这次不给取消")
    args = parser.parse_args()

    if args.builtin:
        note_path = None
    elif args.note_file:
        note_path = args.note_file
    else:
        note_path = latest_note_file()

    if note_path:
        with open(note_path, "r", encoding="utf-8") as f:
            note = f.read()
        print(f"[公告来源] {note_path}（{len(note)} 字）")
    else:
        note = BUILTIN_NOTE
        print("[公告来源] 内置示例")

    payload = os.urandom(max(1, args.size) * 1024 * 1024)
    Handler.version = args.version
    Handler.note = note
    Handler.payload = payload
    Handler.sha256 = hashlib.sha256(payload).hexdigest()
    Handler.chunk_size = max(1, args.chunk) * 1024
    Handler.chunk_delay = max(0.0, args.delay)
    Handler.force = args.force

    addr = ("0.0.0.0", args.port)
    server = ThreadingHTTPServer(addr, Handler)
    print(f"已启动：http://localhost:{args.port}/   清单 /simple_login 与 /last.json")
    print(f"声明版本 v{args.version}，假包 {args.size} MB，sha256={Handler.sha256[:16]}…")
    print(
        f"分块下发：每块 {Handler.chunk_size // 1024} KB，间隔 {Handler.chunk_delay:g} 秒"
        + ("（全速）" if Handler.chunk_delay == 0 else "")
    )
    if Handler.force:
        print("本次为强制更新：客户端不会显示取消按钮")
    print("按 Ctrl+C 结束")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        print("\n已停止")
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
