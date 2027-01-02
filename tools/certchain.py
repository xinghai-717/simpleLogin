#!/usr/bin/env python3
"""证书链签发与校验（v2 证书）

取代原来的单密钥授权：每张证书自己带一对公钥/私钥，签名用「上一级证书的公钥」
验证，于是整条链可以离线溯源到根证书。四级签发关系：

    根证书(ROOT) ──> 顶级证书(TOP) ──> L3/L2.5/L2/L1
                     L3 ──> L2.5/L2/L1
                     L2.5 ──> L2/L1
                     L2 ──> L1

同一级、以及「往上一级」签发一律拒绝。L3 可以把 L1 直接发出去，
也可以照旧逐级 L3 -> L2 -> L1。

证书格式（一行一张，叶证书在前，根证书在最后）：

    <base64(JSON 载荷)>.<base64(Ed25519 签名)>

载荷字段：v=2、kid、serial、subject、issuer、issuer_serial、pubkey、level、
note、iat、exp、max_depth。

典型用法（都在仓库根目录执行）：

    # 1. 生成根证书（一生只做一次，私钥离线保管）
    python tools/certchain.py root --subject 星海 --days 3650 \\
        --out keys/root.lc --key keys/root.key --pub-out keys/root.pub

    # 2. 根签顶级证书
    python tools/certchain.py issue --parent keys/root.lc --parent-key keys/root.key \\
        --level top --subject Wrh_Top --days 1095 \\
        --out keys/top.lc --key keys/top.key

    # 3. 顶级签 L3
    python tools/certchain.py issue --parent keys/top.lc --parent-key keys/top.key \\
        --level l3 --subject Bobo --days 365 --note "维护者" \\
        --out keys/bobo.lc --key keys/bobo.key

    # 4. 检查一条链（可选 --ban 顺带查云端黑名单）
    python tools/certchain.py verify keys/bobo.lc --ban

    # 5. 查本机 HWID（L3 签 L2 前要先把这台机器加进云端白名单）
    python tools/certchain.py hwid

L3 签发 L2 会把签发权往下传，所以这一步必须在被授权的电脑上做：
工具先取本机 HWID，再问云端 `cert/hwid.json`，不在名单里就报
「请在授权的电脑上签发」；白名单拉不到也按未授权处理。
TOP 直签 L2、L2 签 L1 都不走这一步。

误删了某个 .lc 但私钥还在时，可以拿私钥重建那张证书（公钥不变）：

    # 丢的是中间某一级：--reuse-key 用原私钥，--serial 填原编号（见下面说明）
    python tools/certchain.py issue --parent keys/top.lc --parent-key keys/top.key \
        --level l3 --subject 星海 --out keys/bobo.lc --reuse-key keys/bobo.key \
        --serial <原编号>

    # 丢的是根证书：用原 root.key 重建，客户端内置的 root.pub 仍然认
    python tools/certchain.py root --seed-file keys/root.key --out keys/root.lc \
        --key keys/root.key --pub-out keys/root.pub --serial <原编号>

原编号怎么找：任一张下级证书里 `issuer_serial` 就是上级的 serial；
`python tools/certchain.py verify keys/下级.lc` 会把它打印出来。

私钥文件是 base64 的 32 字节种子，别提交、别走聊天工具；`keys/*.key` 已被
.gitignore 忽略。
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import platform
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ed25519_ref as lg  # noqa: E402  Ed25519 纯 Python 实现，无第三方依赖

# 新根密钥的编号。客户端按这个编号挑内置的根公钥
KEY_ID = "2026b"

# 云端黑名单：code=2 的那种 JSON
BAN_URL = "https://simplelogin.wrh6.qzz.io/cert/ban.json"

# 云端「允许签发 L2 的电脑」白名单，同样是 code=2 的 JSON。
# L3 签 L2 属于把签发权往下传，必须限定在管理员授权的机器上，
# 所以签发前先报本机 HWID，云端不在名单里就拒绝。
HWID_URL = "https://simplelogin.wrh6.qzz.io/cert/hwid.json"

LEVEL_LABEL = {
    "ROOT": "根证书",
    "TOP": "顶级证书",
    "L3": "L3-Owner",
    "L2.5": "L2.5-IssueAdmin",
    "L2": "L2-Admin",
    "L1": "L1-User",
}

# 某一级允许签发哪些下级
CHILDREN = {
    "ROOT": {"TOP"},
    "TOP": {"L3", "L2.5", "L2", "L1"},
    # L3 既能逐级发 L2，也能直接给普通用户发 L1
    "L3": {"L2.5", "L2", "L1"},
    # L2.5 = 能签发 L2 的 L2（#39）：签发权按设计下放，所以不查 HWID 白名单
    "L2.5": {"L2", "L1"},
    "L2": {"L1"},
    "L1": set(),
}

LEVEL_ALIASES = {
    "ROOT": "ROOT",
    "根": "ROOT",
    "TOP": "TOP",
    "顶级": "TOP",
    "L3": "L3",
    "L3-OWNER": "L3",
    "L2.5": "L2.5",
    "L2.5-ISSUEADMIN": "L2.5",
    "L25": "L2.5",
    "L2": "L2",
    "L2-ADMIN": "L2",
    "L1": "L1",
    "L1-USER": "L1",
}


class ChainError(Exception):
    """链结构或签名有问题，消息直接给用户看"""


# ---------------------------------------------------------------------------
# 编解码
# ---------------------------------------------------------------------------


def b64e(data: bytes) -> str:
    return base64.b64encode(data).decode("ascii")


def b64d(text: str) -> bytes:
    return base64.b64decode(text, validate=True)


def new_serial() -> str:
    """16 个十六进制字符，够用且方便肉眼比对"""
    return os.urandom(8).hex()


def canonical(payload: dict) -> bytes:
    """载荷的确定性序列化。签名、验签都用这一份字节，避免键顺序变化导致验签失败"""
    return json.dumps(
        payload, ensure_ascii=False, separators=(",", ":"), sort_keys=True
    ).encode("utf-8")


def seal(payload: dict, seed: bytes) -> str:
    body = canonical(payload)
    return f"{b64e(body)}.{b64e(lg.sign(seed, body))}"


BIND_PREFIX = "SimpleLogin-Bind:v2:"


def bind_message(kid: str, leaf: str, serials: str) -> bytes:
    """绑定行签名的原文：证书编号 + 叶证书 serial + 整条链的 serial 顺序"""
    return f"{BIND_PREFIX}{kid}:{leaf}:{serials}".encode()


def make_bind(seed: bytes, kid: str, leaf: str, serials: str) -> str:
    """生成防跳级绑定行，必须用*叶证书*的私钥签"""
    payload = {
        "v": 2,
        "type": "bind",
        "kid": kid,
        "iat": int(time.time()),
        "leaf": leaf,
        "serials": serials,
    }
    body = canonical(payload)
    return f"{b64e(body)}.{b64e(lg.sign(seed, bind_message(kid, leaf, serials)))}"


def parse_bind_line(line: str) -> dict | None:
    """把一行解析成绑定行；不是绑定行（普通证书/垃圾行）就返回 None"""
    text = line.strip()
    if not text or text.startswith("#") or "." not in text:
        return None
    try:
        payload_b64, sig_b64 = text.split(".", 1)
        body = b64d(payload_b64)
        sig = b64d(sig_b64)
        payload = json.loads(body.decode("utf-8"))
    except Exception:  # noqa: BLE001
        return None
    if payload.get("type") != "bind":
        return None
    return {"payload": payload, "body": body, "sig": sig}


def read_bind(path: Path) -> dict | None:
    """读文件第一条有效行，是绑定行就返回它"""
    if not path.exists():
        return None
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.strip() and not line.strip().startswith("#"):
            return parse_bind_line(line)
    return None


def chain_serials(certs: list[dict]) -> str:
    return ",".join(c["payload"]["serial"] for c in certs)


def verify_bind(bind: dict, certs: list[dict]) -> None:
    """绑定行必须：叶编号对得上、整条链的顺序对得上、签名能用叶证书公钥验"""
    payload = bind["payload"]
    leaf = certs[0]["payload"]
    if payload.get("kid") != KEY_ID:
        raise ChainError(f"绑定行的证书编号是 {payload.get('kid')}，本工具只认 {KEY_ID}")
    if payload.get("leaf") != leaf["serial"]:
        raise ChainError(
            f"绑定行声明的叶证书是 {payload.get('leaf')}，"
            f"但文件第一张是 {leaf['serial']}（链被裁剪过？）"
        )
    if payload.get("serials") != chain_serials(certs):
        raise ChainError("绑定行记录的证书顺序与文件内容不一致（链被改过？）")
    msg = bind_message(KEY_ID, leaf["serial"], chain_serials(certs))
    if not lg.verify(b64d(leaf["pubkey"]), msg, bind["sig"]):
        raise ChainError("绑定行签名校验失败：只有叶证书的私钥才能生成这一行")


def parse_cert(line: str) -> dict:
    """拆一行证书，返回 {'payload','sig','body'}"""
    text = line.strip()
    if not text or text.startswith("#"):
        raise ChainError("空行或注释")
    if "." not in text:
        raise ChainError("格式不对，应为 <载荷>.<签名>")
    payload_b64, sig_b64 = text.split(".", 1)
    try:
        body = b64d(payload_b64)
        sig = b64d(sig_b64)
    except Exception as exc:  # noqa: BLE001
        raise ChainError(f"base64 解不开：{exc}") from exc
    try:
        payload = json.loads(body.decode("utf-8"))
    except Exception as exc:  # noqa: BLE001
        raise ChainError(f"载荷不是合法 JSON：{exc}") from exc
    if payload.get("v") != 2:
        raise ChainError(
            "这是 v1 单密钥授权，不是证书链。v2 起只认证书链，请重新签发"
        )
    return {"payload": payload, "sig": sig, "body": body, "text": text}


def read_chain(path: Path) -> list[dict]:
    if not path.exists():
        raise ChainError(f"找不到证书文件 {path}")
    lines = [
        ln.strip()
        for ln in path.read_text(encoding="utf-8").splitlines()
        if ln.strip() and not ln.strip().startswith("#")
    ]
    # 第一行可能是防跳级绑定行，它不是证书
    lines = [ln for ln in lines if parse_bind_line(ln) is None]
    if not lines:
        raise ChainError(f"{path} 里没有证书")
    return [parse_cert(ln) for ln in lines]


# ---------------------------------------------------------------------------
# 校验
# ---------------------------------------------------------------------------


def verify_chain(certs: list[dict], now: int | None = None) -> None:
    """叶→根校验整条链，任何一环不对就抛 ChainError"""
    now = int(time.time()) if now is None else now

    root = certs[-1]["payload"]
    if root.get("level") != "ROOT":
        raise ChainError("链的最后一张必须是根证书")
    if root.get("kid") != KEY_ID:
        raise ChainError(f"根证书编号是 {root.get('kid')}，本工具只认 {KEY_ID}")
    # 根证书自签：用它自己的公钥验自己
    if not lg.verify(b64d(root["pubkey"]), certs[-1]["body"], certs[-1]["sig"]):
        raise ChainError("根证书自签名校验失败")

    for cert in certs:
        p = cert["payload"]
        if p["level"] not in LEVEL_LABEL:
            raise ChainError(f"未知等级 {p['level']}")
        if p.get("exp") is not None and p["exp"] <= now:
            raise ChainError(f"{p['subject']} 的证书已于 {fmt_time(p['exp'])} 过期")

    for idx in range(len(certs) - 1, 0, -1):
        child = certs[idx - 1]
        parent = certs[idx]
        cp, pp = child["payload"], parent["payload"]

        if cp.get("issuer_serial") != pp.get("serial"):
            raise ChainError(
                f"{cp['subject']} 的上级编号对不上：载荷写的是 "
                f"{cp.get('issuer_serial')}，父证书是 {pp.get('serial')}"
            )
        if not lg.verify(b64d(pp["pubkey"]), child["body"], child["sig"]):
            raise ChainError(f"{cp['subject']} 的签名无法用 {pp['subject']} 的公钥验证")

        allowed = CHILDREN.get(pp["level"], set())
        if cp["level"] not in allowed:
            raise ChainError(
                f"{pp['level']} 不能签发 {cp['level']}"
                f"（允许签发：{'、'.join(sorted(allowed)) or '无'}）"
            )

        # 有效期不能超过上级
        if pp.get("exp") is not None:
            if cp.get("exp") is None or cp["exp"] > pp["exp"]:
                raise ChainError(
                    f"{cp['subject']} 的有效期超过上级 {pp['subject']}，"
                    f"最长只能到 {fmt_time(pp['exp'])}"
                )

        # 剩余可签发层数只能递减
        pdepth, cdepth = pp.get("max_depth"), cp.get("max_depth")
        if pdepth is not None:
            if pdepth <= 0:
                raise ChainError(f"{pp['subject']} 已用尽签发层数，不能再签下级")
            if cdepth is not None and cdepth > pdepth - 1:
                raise ChainError(f"{cp['subject']} 的 max_depth 超过了上级剩余额度")


def fmt_time(ts: int | None) -> str:
    if ts is None:
        return "永久"
    return time.strftime("%Y-%m-%d %H:%M", time.localtime(ts))


def level_text(payload: dict) -> str:
    return LEVEL_LABEL.get(payload["level"], payload["level"])


def print_chain(certs: list[dict], banned: dict[str, str] | None = None) -> None:
    """根在顶部往下画，跟 issue 里要求的显示顺序一致"""
    banned = banned or {}
    for depth, cert in enumerate(reversed(certs)):
        p = cert["payload"]
        prefix = "   " * depth if depth == 0 else "   " * (depth - 1) + "└─ "
        mark = ""
        reason = banned.get(b64e(cert["sig"])) or banned.get(p["serial"])
        if reason is not None:
            mark = f"  (已拉黑)原因:{reason}"
        print(
            f"{prefix}{p['subject']}  [{level_text(p)}]  "
            f"有效期至 {fmt_time(p.get('exp'))}{mark}"
        )
        print(
            f"{'   ' * (depth + 1)}serial={p['serial']}  "
            f"授权人={p['issuer']}  备注={p.get('note') or '-'}"
        )


# ---------------------------------------------------------------------------
# 云端黑名单
# ---------------------------------------------------------------------------


def fetch_ban(url: str) -> dict[str, str]:
    """拿云端黑名单；网络不通就返回空表，由调用方决定要不要放行"""
    try:
        req = urllib.request.Request(url, headers={"User-Agent": "certchain/1"})
        with urllib.request.urlopen(req, timeout=6) as resp:
            data = json.loads(resp.read().decode("utf-8"))
    except Exception as exc:  # noqa: BLE001
        print(f"[警告] 黑名单拉取失败（{exc}），本次跳过拉黑检查")
        return {}
    if data.get("code") != 2:
        print(f"[警告] 黑名单返回 code={data.get('code')}，跳过检查")
        return {}
    return {
        item.get("Key", ""): item.get("Reason", "未说明")
        for item in data.get("data", {}).values()
    }


# ---------------------------------------------------------------------------
# 本机 HWID 与签发白名单
# ---------------------------------------------------------------------------


def _windows_machine_guid() -> str | None:
    """Windows 安装时生成、重装系统才变的机器标识"""
    try:
        import winreg  # noqa: PLC0415  只有 Windows 才有
    except ImportError:
        return None
    try:
        with winreg.OpenKey(
            winreg.HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Cryptography",
            0,
            winreg.KEY_READ | getattr(winreg, "KEY_WOW64_64KEY", 0),
        ) as key:
            value, _ = winreg.QueryValueEx(key, "MachineGuid")
            return str(value)
    except OSError:
        return None


def _linux_machine_id() -> str | None:
    for path in ("/etc/machine-id", "/var/lib/dbus/machine-id"):
        try:
            text = Path(path).read_text(encoding="utf-8").strip()
        except OSError:
            continue
        if text:
            return text
    return None


def _mac_platform_uuid() -> str | None:
    try:
        result = subprocess.run(
            ["ioreg", "-rd1", "-c", "IOPlatformExpertDevice"],
            capture_output=True, text=True, timeout=5, check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    for line in result.stdout.splitlines():
        if "IOPlatformUUID" in line:
            return line.split("=")[-1].strip().strip('"')
    return None


def machine_id() -> tuple[str, str]:
    """本机的原始指纹和它的来源，方便排查「为什么换了机器 HWID 变了」"""
    if sys.platform.startswith("win"):
        value = _windows_machine_guid()
        if value:
            return value, "Windows MachineGuid"
    elif sys.platform == "darwin":
        value = _mac_platform_uuid()
        if value:
            return value, "macOS IOPlatformUUID"
    else:
        value = _linux_machine_id()
        if value:
            return value, "machine-id"
    # 全都没拿到就退回主机名：换主机名会变，属于兜底
    return platform.node() or "unknown", "主机名（兜底）"


def local_hwid() -> str:
    """给用户看、也写进云端白名单的机器码。

    原始指纹不直接外传，先加盐哈希再取前 16 位，按 4 位分组便于核对。
    """
    raw, _ = machine_id()
    digest = hashlib.sha256(f"SimpleLogin-HWID:{raw}".encode("utf-8")).hexdigest()
    text = digest[:16].upper()
    return "-".join(text[i:i + 4] for i in range(0, 16, 4))


def _norm_hwid(text: str) -> str:
    return "".join(ch for ch in text.upper() if ch.isalnum())


def _hwid_url(explicit: str | None = None) -> str:
    return explicit or os.environ.get("SIMPLELOGIN_HWID_URL") or HWID_URL


def fetch_hwid_allowlist(url: str | None = None) -> set[str]:
    """读云端白名单，返回归一化后的 HWID 集合；读不到直接抛 ChainError"""
    target = _hwid_url(url)
    try:
        req = urllib.request.Request(target, headers={"User-Agent": "certchain/1"})
        with urllib.request.urlopen(req, timeout=8) as resp:
            data = json.loads(resp.read().decode("utf-8"))
    except Exception as exc:  # noqa: BLE001
        raise ChainError(
            f"无法连接签发验证服务器（{exc}）\n地址：{target}\n"
            "L3 签发 L2 必须在联网环境下完成，请检查网络后重试"
        ) from exc

    if data.get("code") != 2:
        raise ChainError(f"签发验证服务器返回 code={data.get('code')}，无法确认本机是否被授权")

    items = data.get("data") or {}
    values = items.values() if isinstance(items, dict) else items
    allowed: set[str] = set()
    for item in values:
        if isinstance(item, str):
            allowed.add(_norm_hwid(item))
        elif isinstance(item, dict):
            for key in ("HWID", "hwid", "Key", "key"):
                value = item.get(key)
                if isinstance(value, str) and value.strip():
                    allowed.add(_norm_hwid(value))
                    break
    return allowed


def require_authorized_machine(url: str | None = None) -> None:
    """L3 签 L2 之前必须确认本机在签发白名单里，否则退出"""
    mine = local_hwid()
    try:
        allowed = fetch_hwid_allowlist(url)
    except ChainError as exc:
        raise SystemExit(f"签发被拒绝：{exc}") from exc

    if _norm_hwid(mine) in allowed:
        print(f"[校验] 本机 HWID {mine} 在云端签发白名单内")
        return

    raise SystemExit(
        "请在授权的电脑上签发\n"
        f"本机 HWID：{mine}\n"
        f"白名单地址：{_hwid_url(url)}\n"
        "如果这台电脑确实应该能签发 L2，请让软件管理员把这个 HWID 加进 cert/hwid.json"
    )


# ---------------------------------------------------------------------------
# 命令
# ---------------------------------------------------------------------------


def write_key(path: Path, seed: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(b64e(seed) + "\n", encoding="utf-8")
    try:
        path.chmod(0o600)
    except OSError:
        pass


def parse_level_arg(text: str) -> str:
    key = text.strip().upper()
    if key in LEVEL_ALIASES:
        return LEVEL_ALIASES[key]
    head = key.split("-")[0]
    if head in LEVEL_ALIASES:
        return LEVEL_ALIASES[head]
    raise SystemExit(f"--level 只认 root / top / l3 / l2.5 / l2 / l1，收到 {text}")


def base_payload(level: str, subject: str, issuer: str, pubkey: str,
                 issuer_serial: str | None, days: int | None, note: str,
                 max_depth: int | None, serial: str | None = None) -> dict:
    now = int(time.time())
    payload = {
        "v": 2,
        "kid": KEY_ID,
        "serial": serial or new_serial(),
        "subject": subject,
        "issuer": issuer,
        "issuer_serial": issuer_serial,
        "pubkey": pubkey,
        "level": level,
        "note": note,
        "iat": now,
        "max_depth": max_depth,
    }
    if days is not None and days > 0:
        payload["exp"] = now + days * 86400
    return payload


def cmd_root(args) -> int:
    # 误删了 root.lc 又没备份时，用原来的 root.key 重建：公钥不变，
    # 客户端内置的 root.pub 仍然认，整条链还能接上
    if getattr(args, "seed_file", None):
        seed = load_seed_file(Path(args.seed_file))
        print(f"[提示] 复用已有根私钥 {args.seed_file}，公钥保持不变")
    else:
        seed = os.urandom(32)
    pubkey = lg.public_key_from_seed(seed)
    payload = base_payload(
        "ROOT", args.subject, args.subject, b64e(pubkey),
        issuer_serial=None, days=args.days, note=args.note,
        max_depth=args.max_depth, serial=getattr(args, "serial", None),
    )
    cert = seal(payload, seed)

    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    # 根证书自己绑自己：文件被裁剪时（删掉第一行）也能发现
    bind = make_bind(seed, KEY_ID, payload["serial"], payload["serial"])
    out.write_text("\n".join([bind, cert]) + "\n", encoding="utf-8")
    write_key(Path(args.key), seed)
    if args.pub_out:
        pub_path = Path(args.pub_out)
        pub_path.parent.mkdir(parents=True, exist_ok=True)
        pub_path.write_text(b64e(pubkey) + "\n", encoding="utf-8")

    print("根证书已生成（私钥请离线保管，别提交、别发聊天工具）")
    print(f"  证书: {out}")
    print(f"  私钥: {args.key}")
    if args.pub_out:
        print(f"  公钥: {args.pub_out}   <- 需要内置到客户端")
    print(f"  serial: {payload['serial']}")
    print(f"  kid: {KEY_ID}")
    return 0


def load_seed_file(path: Path) -> bytes:
    if not path.exists():
        raise SystemExit(f"找不到私钥 {path}")
    try:
        seed = b64d(path.read_text(encoding="utf-8").strip())
    except Exception as exc:  # noqa: BLE001
        raise SystemExit(f"私钥不是合法的 base64：{exc}") from exc
    if len(seed) != 32:
        raise SystemExit(f"私钥长度应为 32 字节，实际 {len(seed)}")
    return seed


def cmd_issue(args) -> int:
    if not getattr(args, "reuse_key", None) and not args.key:
        raise SystemExit("--key 和 --reuse-key 至少给一个：新签给 --key，重建给 --reuse-key")
    parent_chain = read_chain(Path(args.parent))
    verify_chain(parent_chain)
    parent = parent_chain[0]["payload"]

    seed = load_seed_file(Path(args.parent_key))
    if lg.public_key_from_seed(seed) != b64d(parent["pubkey"]):
        raise SystemExit("--parent-key 与父证书里的公钥不匹配，选错私钥了")

    level = parse_level_arg(args.level)
    if level not in CHILDREN.get(parent["level"], set()):
        allowed = "、".join(sorted(CHILDREN.get(parent["level"], set()))) or "无"
        raise SystemExit(
            f"{parent['level']} 不能签发 {level}（允许：{allowed}）"
        )

    # L3 签 L2 等于把签发权往下传，必须限定在管理员授权的机器上（#21）
    if parent["level"] == "L3" and level == "L2":
        require_authorized_machine(getattr(args, "hwid_url", None))

    reuse_key = getattr(args, "reuse_key", None)
    if reuse_key:
        # 复用本级原私钥：公钥不变，已经发出去的下级证书还能通过验签
        child_seed = load_seed_file(Path(reuse_key))
        print(f"[提示] 复用已有私钥 {reuse_key}，本级公钥保持不变")
    else:
        child_seed = os.urandom(32)
    child_pub = lg.public_key_from_seed(child_seed)

    # 剩余层数递减；父证书不限就不限
    max_depth = None if parent.get("max_depth") is None else parent["max_depth"] - 1

    payload = base_payload(
        level, args.subject, parent["subject"], b64e(child_pub),
        issuer_serial=parent["serial"], days=args.days, note=args.note,
        max_depth=max_depth, serial=getattr(args, "serial", None),
    )
    if parent.get("exp") is not None:
        if payload.get("exp") is None or payload["exp"] > parent["exp"]:
            payload["exp"] = parent["exp"]
            print(f"[提示] 有效期已收紧到上级的到期时间 {fmt_time(parent['exp'])}")

    # 用父私钥签子证书；child_seed 只留给子证书自己以后签下一级
    cert = seal(payload, seed)
    if reuse_key:
        print("[提示] 私钥沿用原文件，未生成新的 --key")
    elif args.key:
        write_key(Path(args.key), child_seed)

    # 子链 = 新证书 + 父链原有内容（叶在前、根在后）
    lines = [cert] + [c["text"] for c in parent_chain]
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    # 第一行是防跳级绑定行：用本级的私钥签「叶编号 + 整条链的编号顺序」，
    # 别人把最上面这张证书删掉，链就变成上级的链，但缺一行签得动的绑定行
    serials = ",".join([payload["serial"]] + [c["payload"]["serial"] for c in parent_chain])
    bind = make_bind(child_seed, KEY_ID, payload["serial"], serials)
    out.write_text("\n".join([bind] + lines) + "\n", encoding="utf-8")

    # 签完再自检一遍，别把坏链发出去
    verify_chain(read_chain(out))

    print(f"已签发 {level} 证书")
    print(f"  证书链: {out}（{len(lines)} 级）")
    if reuse_key:
        print(f"  私钥:   {reuse_key}（沿用）")
    else:
        print(f"  私钥:   {args.key}   <- 只有本级持有者能拿到")
    print(f"  serial: {payload['serial']}")
    print(f"  有效期至: {fmt_time(payload.get('exp'))}")
    return 0


def cmd_rebind(args) -> int:
    """给旧 .lc 补一行防跳级绑定行（要叶证书私钥）"""
    path = Path(args.chain)
    certs = read_chain(path)
    verify_chain(certs)
    seed = load_seed_file(Path(args.key))
    leaf = certs[0]["payload"]
    if lg.public_key_from_seed(seed) != b64d(leaf["pubkey"]):
        raise SystemExit("--key 与文件第一张证书的公钥不匹配，选错私钥了")

    bind = make_bind(seed, leaf["kid"], leaf["serial"], chain_serials(certs))
    path.write_text(
        "\n".join([bind] + [c["text"] for c in certs]) + "\n", encoding="utf-8"
    )
    verify_bind(read_bind(path), read_chain(path))
    print(f"已写入防跳级绑定行：{path}")
    print(f"  叶证书: {leaf['subject']}（{leaf['serial']}）")
    print(f"  链长度: {len(certs)} 级")
    return 0


def cmd_hwid(args) -> int:
    _, source = machine_id()
    mine = local_hwid()
    target = _hwid_url(getattr(args, "hwid_url", None))
    print(f"本机 HWID: {mine}")
    print(f"  指纹来源: {source}")
    print(f"  白名单地址: {target}")
    try:
        allowed = fetch_hwid_allowlist(getattr(args, "hwid_url", None))
    except ChainError as exc:
        print(f"  云端白名单: 读取失败（{exc}）")
        return 0
    if _norm_hwid(mine) in allowed:
        print(f"  云端白名单: {len(allowed)} 台设备，本机在列，可以签发 L2")
    else:
        print(f"  云端白名单: {len(allowed)} 台设备，本机不在列，签发 L2 会被拒绝")
        print("  把这个 HWID 发给软件管理员，或自己写进仓库的 cert/hwid.json")
    return 0


def cmd_verify(args) -> int:
    path = Path(args.chain)
    certs = read_chain(path)
    verify_chain(certs)
    bind = read_bind(path)
    if bind is None:
        raise SystemExit(
            "缺少防跳级绑定行：这份 .lc 是旧格式，把第一行那张证书删掉就能冒充上级。\n"
            f"用叶证书私钥补一行：python tools/certchain.py rebind --chain {path} --key <叶私钥>"
        )
    verify_bind(bind, certs)
    banned = fetch_ban(args.ban_url) if args.ban else {}
    print(f"链校验通过，共 {len(certs)} 级：")
    print_chain(certs, banned)

    if banned:
        leaf = certs[0]
        hit = banned.get(b64e(leaf["sig"])) or banned.get(leaf["payload"]["serial"])
        if hit:
            raise SystemExit(
                f"叶证书已被拉黑（原因：{hit}），客户端会拒绝导入"
            )
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="SimpleLogin 证书链签发工具（v2，纯 Python 无依赖）"
    )
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_root = sub.add_parser("root", help="生成根证书（只做一次）")
    p_root.add_argument("--subject", default="星海", help="根证书主体，默认 星海")
    p_root.add_argument("--days", type=int, default=3650, help="有效期天数，0 表示永久")
    p_root.add_argument("--note", default="", help="备注")
    p_root.add_argument("--max-depth", type=int, default=None, help="剩余可签发层数，默认不限")
    p_root.add_argument("--out", default="keys/root.lc", help="证书输出路径")
    p_root.add_argument("--key", default="keys/root.key", help="私钥输出路径")
    p_root.add_argument("--pub-out", default="keys/root.pub", help="公钥输出路径（内置到客户端）")
    p_root.add_argument(
        "--seed-file", default=None,
        help="用已有的 root.key 重建根证书（公钥不变；误删 root.lc 时用）",
    )
    p_root.add_argument("--serial", default=None, help="手工指定序列号（重建时保持一致）")
    p_root.set_defaults(func=cmd_root)

    p_issue = sub.add_parser("issue", help="用现有证书签发下一级")
    p_issue.add_argument("--parent", required=True, help="签发者自己的证书链文件")
    p_issue.add_argument("--parent-key", required=True, help="与父证书匹配的私钥")
    p_issue.add_argument("--level", required=True, help="top / l3 / l2 / l1")
    p_issue.add_argument("--subject", required=True, help="被授权人")
    p_issue.add_argument("--days", type=int, default=None, help="有效期天数，省略为永久")
    p_issue.add_argument("--note", default="", help="授权信息")
    p_issue.add_argument("--out", required=True, help="子证书链输出路径")
    p_issue.add_argument("--key", default=None, help="子证书私钥输出路径")
    p_issue.add_argument(
        "--reuse-key", default=None,
        help="复用本级原私钥重建证书（公钥不变；误删 .lc 时配合 --serial 使用）",
    )
    p_issue.add_argument(
        "--serial", default=None,
        help="手工指定序列号：填原编号，已发出的下级证书就不用重签",
    )
    p_issue.add_argument(
        "--hwid-url", default=None,
        help="签发白名单地址，默认用环境变量 SIMPLELOGIN_HWID_URL 或内置云端地址",
    )

    p_rebind = sub.add_parser("rebind", help="给旧 .lc 补防跳级绑定行")
    p_rebind.add_argument("--chain", required=True, help="要修的 .lc 文件（原地重写）")
    p_rebind.add_argument("--key", required=True, help="该文件第一张证书对应的私钥")
    p_rebind.set_defaults(func=cmd_rebind)

    p_hwid = sub.add_parser("hwid", help="打印本机 HWID，并检查是否在签发白名单里")
    p_hwid.add_argument("--hwid-url", default=None, help="白名单地址，默认用云端地址")
    p_hwid.set_defaults(func=cmd_hwid)
    p_issue.set_defaults(func=cmd_issue)

    p_verify = sub.add_parser("verify", help="校验一条证书链并打印结构")
    p_verify.add_argument("chain", help="证书链文件")
    p_verify.add_argument("--ban", action="store_true", help="顺带检查云端黑名单")
    p_verify.add_argument("--ban-url", default=BAN_URL, help="黑名单地址")
    p_verify.set_defaults(func=cmd_verify)
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    try:
        return args.func(args)
    except ChainError as exc:
        print(f"[失败] {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
