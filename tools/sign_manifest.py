#!/usr/bin/env python3
"""给更新清单签名（离线私钥，绝不放 CI）

为什么要有这个脚本：GitHub token 一旦泄露，别人就能往仓库发 Release。
如果「能不能发版」只由仓库权限决定，他们发个恶意包，自动更新就会替他们装到所有人机器上。
所以客户端内置一把公钥，清单必须带匹配的 Ed25519 签名才认——
私钥只在你本机（`keys/ed25519.key`），仓库和 GitHub Actions 都拿不到。
这样即使仓库被攻破、CI 被改，产出的包也过不了验签。

签名载荷（Rust 端 `src/update_provider.rs` 里是同一份，改一处必须同时改另一边）：

    SimpleLogin-Update:v1
    version:<版本号，去掉 v 前缀>
    sha256:<exe 的 sha256，小写十六进制>
    force:<0|1>
    expires:<清单失效时间 RFC3339；不限就写 ->
    seq:<序号，只增不减>

刻意不含 `url`：局域网镜像会把包地址改写成内网地址，而 sha256 已经锁死包内容。

典型用法：

    # 1. 第一次生成发布密钥（一生一次，私钥立刻备份到离线介质）
    python tools/sign_manifest.py init

    # 2. 发版后，用刚构建出来的 exe 生成并签名清单
    python tools/sign_manifest.py sign --version 4.0.1 \\
        --exe dist/simplelogin.exe \\
        --url https://simplelogin.wrh6.qzz.io/simplelogin.exe \\
        --notes-file tools/release-notes/4.0.1.md \\
        --days 365

    # 3. 只看签名对不对
    python tools/sign_manifest.py verify

    # 4. 查看本机公钥（要跟 keys/ed25519.pub 一致）
    python tools/sign_manifest.py pubkey
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import secrets
import sys
import time
from datetime import datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ed25519_ref as lg  # noqa: E402  Ed25519 纯 Python 实现，无第三方依赖

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_KEY = ROOT / "keys" / "ed25519.key"
DEFAULT_PUB = ROOT / "keys" / "ed25519.pub"
DEFAULT_MANIFEST = ROOT / "latest.json"
DEFAULT_TARGET = "x86_64-pc-windows-msvc"
# 直连下载地址按这个仓库名拼（GitHub Release 的原始链接）
REPO_SLUG = "xinghai-717/simpleLogin"

SIG_PREFIX = "SimpleLogin-Update:v1"


# ---------- 基础编解码 ----------

def b64e(data: bytes) -> str:
    return base64.b64encode(data).decode("ascii")


def b64d(text: str) -> bytes:
    return base64.b64decode(text.strip(), validate=True)


def load_seed(path: Path) -> bytes:
    if not path.exists():
        raise SystemExit(
            f"找不到私钥 {path}\n"
            "  发布密钥只在你本机，CI 和仓库里都没有。\n"
            "  第一次用请先跑：python tools/sign_manifest.py init"
        )
    seed = b64d(path.read_text(encoding="utf-8").strip())
    if len(seed) != 32:
        raise SystemExit(f"私钥长度应为 32 字节，实际 {len(seed)}")
    return seed


def write_seed(path: Path, seed: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(b64e(seed) + "\n", encoding="utf-8")
    try:
        path.chmod(0o600)
    except OSError:
        pass


def public_key_of(seed: bytes) -> bytes:
    return lg.public_key_from_seed(seed)


# ---------- 签名载荷 ----------

def normalize_version(text: str) -> str:
    return str(text).strip().lstrip("vV")


def normalize_sha256(text: str) -> str:
    value = str(text).strip().lower()
    if value.startswith("sha256:"):
        value = value[7:]
    return value


def build_payload(version: str, sha256: str, force: bool, expires: str, seq: int) -> bytes:
    exp = expires.strip() or "-"
    text = (
        f"{SIG_PREFIX}\n"
        f"version:{normalize_version(version)}\n"
        f"sha256:{normalize_sha256(sha256)}\n"
        f"force:{1 if force else 0}\n"
        f"expires:{exp}\n"
        f"seq:{int(seq)}"
    )
    return text.encode("utf-8")


def sha256_of(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


# ---------- 子命令 ----------

def cmd_init(args) -> int:
    key_path = Path(args.key)
    pub_path = Path(args.pub)
    if key_path.exists() and not args.force:
        seed = load_seed(key_path)
        pub = public_key_of(seed)
        print(f"私钥已存在：{key_path}")
        print(f"  对应公钥: {b64e(pub)}")
        if pub_path.exists() and pub_path.read_text(encoding="utf-8").strip() != b64e(pub):
            print("  [警告] keys/ed25519.pub 跟这把私钥不匹配，客户端会验不过！")
        return 0

    seed = secrets.token_bytes(32)
    pub = public_key_of(seed)
    write_seed(key_path, seed)
    pub_path.parent.mkdir(parents=True, exist_ok=True)
    pub_path.write_text(b64e(pub) + "\n", encoding="utf-8")
    print("已生成发布密钥：")
    print(f"  私钥: {key_path}  <- 立刻备份到离线介质，不要提交、不要发聊天工具")
    print(f"  公钥: {pub_path}  <- 这个要提交进仓库，客户端内置它")
    print(f"  公钥内容: {b64e(pub)}")
    print()
    print("下一步：重新构建客户端，让新公钥进到 exe 里，再用 sign 子命令签清单。")
    return 0


def cmd_pubkey(args) -> int:
    seed = load_seed(Path(args.key))
    pub = b64e(public_key_of(seed))
    print(f"私钥对应公钥: {pub}")
    pub_path = Path(args.pub)
    if pub_path.exists():
        repo_pub = pub_path.read_text(encoding="utf-8").strip()
        print(f"仓库内置公钥: {repo_pub}")
        print("  一致" if repo_pub == pub else "  [警告] 不一致，客户端会拒绝所有清单")
    return 0


def read_notes(path_text: str, version: str) -> str:
    if not path_text:
        return f"SimpleLogin {version}"
    path = Path(path_text)
    if not path.is_absolute():
        path = ROOT / path
    if not path.exists():
        print(f"[警告] 找不到更新说明 {path}，用默认文案")
        return f"SimpleLogin {version}"
    text = path.read_text(encoding="utf-8").strip()
    text = text.replace("\r\n", "\n").replace("\r", "")
    print(f"更新说明: {path}（{len(text)} 字）")
    return text


def cmd_sign(args) -> int:
    seed = load_seed(Path(args.key))
    version = normalize_version(args.version)
    if not version:
        raise SystemExit("--version 不能为空")

    size = None
    if args.sha256:
        sha256 = normalize_sha256(args.sha256)
    elif args.exe:
        exe = Path(args.exe)
        if not exe.is_absolute():
            exe = ROOT / exe
        if not exe.exists():
            raise SystemExit(f"找不到安装包 {exe}")
        sha256 = sha256_of(exe)
        size = exe.stat().st_size
        print(f"安装包: {exe}（{size} 字节）")
    else:
        raise SystemExit("需要 --exe 或 --sha256 其中之一")
    print(f"sha256: {sha256}")

    manifest_path = Path(args.out)
    if not manifest_path.is_absolute():
        manifest_path = ROOT / manifest_path

    # 序号默认接着上一份清单 +1，防止有人拿旧清单重放
    seq = args.seq
    if seq is None:
        seq = 1
        if manifest_path.exists():
            try:
                old = json.loads(manifest_path.read_text(encoding="utf-8"))
                seq = int(old.get("version_seq") or 0) + 1
            except Exception:  # noqa: BLE001
                seq = 1
        if seq < 1:
            seq = 1

    if args.days and args.days > 0:
        expires = (datetime.now(timezone.utc) + timedelta(days=args.days)).strftime("%Y-%m-%dT%H:%M:%SZ")
    else:
        expires = ""

    notes = read_notes(args.notes_file, version)

    payload = build_payload(version, sha256, args.force, expires, seq)
    sig = b64e(lg.sign(seed, payload))

    package = {
        "url": args.url,
        "checksum": f"sha256:{sha256}",
        "package_type": "binary",
    }
    # 包体大小：客户端分片并发下载靠它切 Range，缺了就只能单流
    if size:
        package["size"] = int(size)
    # 直连地址：客户端优先走 GitHub，直连失败再退回上面那个云端地址
    github_url = args.github_url
    if github_url == "auto":
        github_url = (
            f"https://github.com/{REPO_SLUG}/releases/download/v{version}/simplelogin.exe"
        )
    github_url = (github_url or "").strip()
    if github_url:
        package["url_github"] = github_url

    manifest = {
        "version": version,
        "force_update": bool(args.force),
        "pub_date": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "notes": notes,
        "packages": {args.target: package},
        "sig": sig,
        "expires_at": expires,
        "version_seq": seq,
    }

    manifest_path.parent.mkdir(parents=True, exist_ok=True)
    manifest_path.write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )

    print()
    print(f"已写入 {manifest_path}")
    print(f"  版本: {version}  序号: {seq}  失效: {expires or '不限'}  强制更新: {'是' if args.force else '否'}")
    print(f"  签名: {sig[:24]}…")
    if package.get("url_github"):
        print(f"  直连: {package['url_github']}")
    print()
    print("接下来：git add latest.json && git commit -S && git push")
    return 0


def cmd_verify(args) -> int:
    manifest_path = Path(args.manifest)
    if not manifest_path.is_absolute():
        manifest_path = ROOT / manifest_path
    if not manifest_path.exists():
        raise SystemExit(f"找不到清单 {manifest_path}")

    data = json.loads(manifest_path.read_text(encoding="utf-8"))
    packages = data.get("packages") or {}
    pkg = packages.get(args.target) or (list(packages.values())[0] if packages else None)
    if not pkg:
        raise SystemExit("清单里没有 packages")

    version = normalize_version(data.get("version") or "")
    sha256 = normalize_sha256(pkg.get("checksum") or "")
    force = bool(data.get("force_update"))
    expires = str(data.get("expires_at") or "")
    seq = int(data.get("version_seq") or 0)
    sig = str(data.get("sig") or "")

    if not sig:
        raise SystemExit("清单没有签名（sig），客户端会直接拒绝")

    pub_path = Path(args.pub)
    if not pub_path.is_absolute():
        pub_path = ROOT / pub_path
    pub = b64d(pub_path.read_text(encoding="utf-8").strip())

    payload = build_payload(version, sha256, force, expires, seq)
    ok = lg.verify(pub, payload, b64d(sig))
    print(f"版本 {version}  序号 {seq}  失效 {expires or '不限'}")
    print("签名校验: " + ("通过" if ok else "失败"))
    if not ok:
        print("  签名跟内置公钥对不上，客户端会拒绝这次更新")
        return 1

    if expires:
        try:
            expire_ts = datetime.strptime(expires, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc).timestamp()
            if time.time() > expire_ts:
                print("  [警告] 清单已经过期，客户端会判定失效")
                return 1
        except ValueError:
            print("  [警告] expires_at 不是 YYYY-MM-DDTHH:MM:SSZ 格式")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description="给 SimpleLogin 更新清单做离线签名（私钥不进 CI）",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog="签名载荷：SimpleLogin-Update:v1 / version / sha256 / force / expires / seq",
    )
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_init = sub.add_parser("init", help="生成发布密钥对")
    p_init.add_argument("--key", default=str(DEFAULT_KEY), help="私钥路径（默认 keys/ed25519.key）")
    p_init.add_argument("--pub", default=str(DEFAULT_PUB), help="公钥路径（默认 keys/ed25519.pub）")
    p_init.add_argument("--force", action="store_true", help="覆盖已有私钥（会让老客户端全部拒收！）")
    p_init.set_defaults(func=cmd_init)

    p_pub = sub.add_parser("pubkey", help="查看本机公钥并与仓库内置公钥比对")
    p_pub.add_argument("--key", default=str(DEFAULT_KEY))
    p_pub.add_argument("--pub", default=str(DEFAULT_PUB))
    p_pub.set_defaults(func=cmd_pubkey)

    p_sign = sub.add_parser("sign", help="生成并签名 latest.json")
    p_sign.add_argument("--version", required=True, help="版本号，如 4.0.1")
    p_sign.add_argument("--exe", help="安装包路径，用来算 sha256")
    p_sign.add_argument("--sha256", help="直接指定 sha256（不给 --exe 时用）")
    p_sign.add_argument("--url", required=True, help="安装包下载地址（云端 Worker）")
    p_sign.add_argument(
        "--github-url",
        default="auto",
        help="直连下载地址（GitHub Release）；默认按版本号自动推出来，传空串表示不写",
    )
    p_sign.add_argument("--notes-file", default="", help="更新说明 Markdown 路径")
    p_sign.add_argument("--target", default=DEFAULT_TARGET)
    p_sign.add_argument("--seq", type=int, default=None, help="清单序号（默认上一份 +1）")
    p_sign.add_argument("--days", type=int, default=365, help="清单有效天数，0 表示不限")
    p_sign.add_argument("--force", action="store_true", help="标记为强制更新")
    p_sign.add_argument("--key", default=str(DEFAULT_KEY))
    p_sign.add_argument("--out", default="latest.json", help="输出清单路径")
    p_sign.set_defaults(func=cmd_sign)

    p_verify = sub.add_parser("verify", help="校验清单签名")
    p_verify.add_argument("--manifest", default=str(DEFAULT_MANIFEST))
    p_verify.add_argument("--pub", default=str(DEFAULT_PUB))
    p_verify.add_argument("--target", default=DEFAULT_TARGET)
    p_verify.set_defaults(func=cmd_verify)

    args = parser.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
