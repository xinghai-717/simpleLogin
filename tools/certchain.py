#!/usr/bin/env python3
"""证书链签发与校验（v2 证书）

取代原来的单密钥授权：每张证书自己带一对公钥/私钥，签名用「上一级证书的公钥」
验证，于是整条链可以离线溯源到根证书。四级签发关系：

    根证书(ROOT) ──> 顶级证书(TOP) ──> L3/L2/L1
                     L3 ──> L2 ──> L1

同一级、以及「往上一级」签发一律拒绝。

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

私钥文件是 base64 的 32 字节种子，别提交、别走聊天工具；`keys/*.key` 已被
.gitignore 忽略。
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import sys
import time
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import license_gen as lg  # noqa: E402  Ed25519 实现复用老工具，纯 Python 无依赖

# 新根密钥的编号。客户端按这个编号挑内置的根公钥
KEY_ID = "2026b"

# 云端黑名单：code=2 的那种 JSON
BAN_URL = "https://simplelogin.wrh6.qzz.io/cert/ban.json"

LEVEL_LABEL = {
    "ROOT": "根证书",
    "TOP": "顶级证书",
    "L3": "L3-Owner",
    "L2": "L2-Admin",
    "L1": "L1-User",
}

# 某一级允许签发哪些下级
CHILDREN = {
    "ROOT": {"TOP"},
    "TOP": {"L3", "L2", "L1"},
    "L3": {"L2"},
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
    raise SystemExit(f"--level 只认 root / top / l3 / l2 / l1，收到 {text}")


def base_payload(level: str, subject: str, issuer: str, pubkey: str,
                 issuer_serial: str | None, days: int | None, note: str,
                 max_depth: int | None) -> dict:
    now = int(time.time())
    payload = {
        "v": 2,
        "kid": KEY_ID,
        "serial": new_serial(),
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
    seed = os.urandom(32)
    pubkey = lg.public_key_from_seed(seed)
    payload = base_payload(
        "ROOT", args.subject, args.subject, b64e(pubkey),
        issuer_serial=None, days=args.days, note=args.note,
        max_depth=args.max_depth,
    )
    cert = seal(payload, seed)

    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(cert + "\n", encoding="utf-8")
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

    child_seed = os.urandom(32)
    child_pub = lg.public_key_from_seed(child_seed)

    # 剩余层数递减；父证书不限就不限
    max_depth = None if parent.get("max_depth") is None else parent["max_depth"] - 1

    payload = base_payload(
        level, args.subject, parent["subject"], b64e(child_pub),
        issuer_serial=parent["serial"], days=args.days, note=args.note,
        max_depth=max_depth,
    )
    if parent.get("exp") is not None:
        if payload.get("exp") is None or payload["exp"] > parent["exp"]:
            payload["exp"] = parent["exp"]
            print(f"[提示] 有效期已收紧到上级的到期时间 {fmt_time(parent['exp'])}")

    # 用父私钥签子证书；child_seed 只留给子证书自己以后签下一级
    cert = seal(payload, seed)
    write_key(Path(args.key), child_seed)

    # 子链 = 新证书 + 父链原有内容（叶在前、根在后）
    lines = [cert] + [c["text"] for c in parent_chain]
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text("\n".join(lines) + "\n", encoding="utf-8")

    # 签完再自检一遍，别把坏链发出去
    verify_chain(read_chain(out))

    print(f"已签发 {level} 证书")
    print(f"  证书链: {out}（{len(lines)} 级）")
    print(f"  私钥:   {args.key}   <- 只有本级持有者能拿到")
    print(f"  serial: {payload['serial']}")
    print(f"  有效期至: {fmt_time(payload.get('exp'))}")
    return 0


def cmd_verify(args) -> int:
    certs = read_chain(Path(args.chain))
    verify_chain(certs)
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
    p_root.set_defaults(func=cmd_root)

    p_issue = sub.add_parser("issue", help="用现有证书签发下一级")
    p_issue.add_argument("--parent", required=True, help="签发者自己的证书链文件")
    p_issue.add_argument("--parent-key", required=True, help="与父证书匹配的私钥")
    p_issue.add_argument("--level", required=True, help="top / l3 / l2 / l1")
    p_issue.add_argument("--subject", required=True, help="被授权人")
    p_issue.add_argument("--days", type=int, default=None, help="有效期天数，省略为永久")
    p_issue.add_argument("--note", default="", help="授权信息")
    p_issue.add_argument("--out", required=True, help="子证书链输出路径")
    p_issue.add_argument("--key", required=True, help="子证书私钥输出路径")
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
