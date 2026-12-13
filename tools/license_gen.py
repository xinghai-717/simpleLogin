#!/usr/bin/env python3
"""SimpleLogin 调试授权签发工具（纯标准库）

授权格式和 Rust 端 `src/license.rs` 完全一致：

    <base64(JSON 载荷)>.<base64(Ed25519 签名)>

签名覆盖前半段 JSON 的原始字节，所以只要签的是自己输出的那段字节就行。
不依赖 cryptography / pynacl，Ed25519 是内置的纯 Python 实现（RFC 8032）。

用法：

    # 签发一份永久授权，默认 L3-Owner
    python tools/license_gen.py --licensee "张三"

    # 给学生发 30 天的 L1，并写点备注
    python tools/license_gen.py --licensee "李四" --level L1 --days 30 --note "联调期"

    # 存成文件
    python tools/license_gen.py --licensee "张三" --out license.key

    # 校验一份授权（人给的、或者文件里的）
    python tools/license_gen.py --verify license.key
    python tools/license_gen.py --verify "eyJ2Ijox...

    # 自检：跑一遍 RFC 8032 测试向量
    python tools/license_gen.py --selftest

私钥默认读 `keys/license.key`（base64 的 32 字节 Ed25519 种子），
这个文件不进仓库，只在你本机。
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import sys
import time
from pathlib import Path

# ---------------------------------------------------------------------------
# Ed25519（RFC 8032）- 纯 Python，只为签一份几百字节的授权，性能无所谓
# ---------------------------------------------------------------------------

_P = 2**255 - 19
_L = 2**252 + 27742317777372353535851937790883648493
_D = (-121665 * pow(121666, _P - 2, _P)) % _P
_I = pow(2, (_P - 1) // 4, _P)


def _sha512(data: bytes) -> bytes:
    return hashlib.sha512(data).digest()


def _inv(x: int) -> int:
    return pow(x, _P - 2, _P)


def _add(P, Q):
    """扩展坐标下的点加法"""
    A = (P[1] - P[0]) * (Q[1] - Q[0]) % _P
    B = (P[1] + P[0]) * (Q[1] + Q[0]) % _P
    C = 2 * P[3] * Q[3] * _D % _P
    D = 2 * P[2] * Q[2] % _P
    E, F, G, H = B - A, D - C, D + C, B + A
    return (E * F % _P, G * H % _P, F * G % _P, E * H % _P)


def _mul(P, e: int):
    """标量乘法（双倍-加）"""
    Q = (0, 1, 1, 0)
    while e > 0:
        if e & 1:
            Q = _add(Q, P)
        P = _add(P, P)
        e >>= 1
    return Q


def _compress(P) -> bytes:
    zinv = _inv(P[2])
    x = P[0] * zinv % _P
    y = P[1] * zinv % _P
    return int.to_bytes(y | ((x & 1) << 255), 32, "little")


def _decompress(s: bytes):
    y = int.from_bytes(s, "little")
    sign = y >> 255
    y &= (1 << 255) - 1
    x2 = (y * y - 1) * _inv(_D * y * y + 1) % _P
    x = pow(x2, (_P + 3) // 8, _P)
    if (x * x - x2) % _P != 0:
        x = x * _I % _P
    if (x * x - x2) % _P != 0:
        return None
    if (x & 1) != sign:
        x = _P - x
    return (x, y, 1, x * y % _P)


_GY = 4 * _inv(5) % _P
_GX = pow((_GY * _GY - 1) * _inv(_D * _GY * _GY + 1) % _P, (_P + 3) // 8, _P)
if (_GX * _GX - (_GY * _GY - 1) * _inv(_D * _GY * _GY + 1)) % _P != 0:
    _GX = _GX * _I % _P
if _GX & 1:
    _GX = _P - _GX
_G = (_GX, _GY, 1, _GX * _GY % _P)


def _expand_seed(seed: bytes):
    if len(seed) != 32:
        raise ValueError(f"私钥种子必须是 32 字节，收到 {len(seed)} 字节")
    h = _sha512(seed)
    a = int.from_bytes(h[:32], "little")
    # RFC 8032 的 clamp：清低 3 位、清最高位、置位 254
    a &= ~7
    a &= (1 << 255) - 1
    a |= 1 << 254
    return a, h[32:]


def public_key_from_seed(seed: bytes) -> bytes:
    a, _ = _expand_seed(seed)
    return _compress(_mul(_G, a))


def sign(seed: bytes, message: bytes) -> bytes:
    a, prefix = _expand_seed(seed)
    A = _compress(_mul(_G, a))
    r = int.from_bytes(_sha512(prefix + message), "little") % _L
    R = _compress(_mul(_G, r))
    k = int.from_bytes(_sha512(R + A + message), "little") % _L
    S = (r + k * a) % _L
    return R + int.to_bytes(S, 32, "little")


def verify(public_key: bytes, message: bytes, signature: bytes) -> bool:
    if len(signature) != 64 or len(public_key) != 32:
        return False
    A = _decompress(public_key)
    if A is None:
        return False
    R = _decompress(signature[:32])
    if R is None:
        return False
    S = int.from_bytes(signature[32:], "little")
    if S >= _L:
        return False
    k = int.from_bytes(_sha512(signature[:32] + public_key + message), "little") % _L
    return _compress(_mul(_G, S)) == _compress(_add(R, _mul(A, k)))


# ---------------------------------------------------------------------------
# 授权载荷
# ---------------------------------------------------------------------------

# 和 src/license.rs 里的 PUBLIC_KEYS 保持一致：key id -> base64 公钥
BUILTIN_PUBLIC_KEYS = {
    "2026a": "L/dUhnWhdUaHkpRPRfpYbFwSPKBYte6gfAeeWGbxsg0=",
}
KEY_ID = "2026a"
FEATURE_DEBUG = "debug"

LEVELS = {
    "L1": "L1-User",
    "L2": "L2-Admin",
    "L3": "L3-Owner",
}
LEVEL_DESC = {
    "L1-User": "学生",
    "L2-Admin": "老师或其他高级人员",
    "L3-Owner": "仅维护者",
}


def parse_level(text: str) -> str:
    key = text.strip().upper().replace("_", "-").split("-")[0]
    if key not in LEVELS:
        raise SystemExit(f"--level 只认 L1 / L2 / L3（也可写 L1-User 这种），收到 {text}")
    return LEVELS[key]


def now_unix() -> int:
    return int(time.time())


def build_claims(issuer: str, licensee: str, level: str, note: str, days: int | None) -> dict:
    now = now_unix()
    claims = {
        "v": 1,
        "kid": KEY_ID,
        "feature": FEATURE_DEBUG,
        "issuer": issuer,
        "licensee": licensee,
        "level": level,
        "note": note,
        "iat": now,
    }
    if days is not None:
        claims["exp"] = now + max(1, days) * 86400
    return claims


def encode_license(claims: dict, seed: bytes) -> str:
    payload = json.dumps(claims, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    signature = sign(seed, payload)
    return (
        base64.b64encode(payload).decode("ascii")
        + "."
        + base64.b64encode(signature).decode("ascii")
    )


def decode_license(text: str) -> tuple[dict, bytes]:
    text = text.strip()
    if "." not in text:
        raise SystemExit("授权格式不对，应为 <载荷>.<签名>")
    payload_b64, sig_b64 = text.split(".", 1)
    payload = base64.b64decode(payload_b64)
    signature = base64.b64decode(sig_b64)
    claims = json.loads(payload.decode("utf-8"))
    return claims, signature


def verify_license(text: str) -> dict:
    claims, signature = decode_license(text)
    kid = claims.get("kid", "")
    pub_b64 = BUILTIN_PUBLIC_KEYS.get(kid)
    if pub_b64 is None:
        raise SystemExit(f"未知的密钥编号 {kid}")
    payload_b64 = text.strip().split(".", 1)[0]
    payload = base64.b64decode(payload_b64)
    if not verify(base64.b64decode(pub_b64), payload, signature):
        raise SystemExit("签名验证失败，授权文件可能被改过")
    return claims


# ---------------------------------------------------------------------------
# 读写
# ---------------------------------------------------------------------------

DEFAULT_KEY_PATH = Path("keys") / "license.key"


def load_seed(path: Path) -> bytes:
    if not path.exists():
        raise SystemExit(f"找不到私钥 {path}，先确认这个文件在仓库根目录下")
    try:
        seed = base64.b64decode(path.read_text(encoding="utf-8").strip(), validate=True)
    except Exception as exc:  # noqa: BLE001 - 只为了给一句人话
        raise SystemExit(f"私钥不是合法的 base64：{exc}") from exc
    if len(seed) != 32:
        raise SystemExit(f"私钥长度不对，应为 32 字节，实际 {len(seed)} 字节")
    return seed


def format_time(ts: int | None) -> str:
    if ts is None:
        return "永久"
    return time.strftime("%Y-%m-%d %H:%M", time.localtime(ts))


def cmd_selftest() -> int:
    """RFC 8032 测试向量，验证签名实现没错"""
    seed = bytes.fromhex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
    want_pub = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
    want_sig = (
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155"
        "5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
    )
    pub = public_key_from_seed(seed).hex()
    sig = sign(seed, b"").hex()
    ok_pub = pub == want_pub
    ok_sig = sig == want_sig
    ok_verify = verify(bytes.fromhex(want_pub), b"", bytes.fromhex(want_sig))
    print(f"公钥推导: {'OK' if ok_pub else 'FAIL ' + pub}")
    print(f"签名结果: {'OK' if ok_sig else 'FAIL ' + sig}")
    print(f"验签自洽: {'OK' if ok_verify else 'FAIL'}")
    return 0 if (ok_pub and ok_sig and ok_verify) else 1


def cmd_generate(args) -> int:
    seed = load_seed(Path(args.key))
    pub_b64 = base64.b64encode(public_key_from_seed(seed)).decode("ascii")
    expected = BUILTIN_PUBLIC_KEYS[KEY_ID]
    if pub_b64 != expected:
        print(
            "警告：私钥推导出的公钥和程序内置公钥不一致，签出来的授权软件不会认\n"
            f"  推导: {pub_b64}\n"
            f"  内置: {expected}",
            file=sys.stderr,
        )

    level = parse_level(args.level)
    claims = build_claims(args.issuer, args.licensee, level, args.note, args.days)
    token = encode_license(claims, seed)

    # 自己先验一遍，别把签坏的授权发出去
    verify_license(token)

    print(f"授权人  : {claims['issuer']}", file=sys.stderr)
    print(f"被授权人: {claims['licensee']}", file=sys.stderr)
    print(f"授权等级: {claims['level']}（{LEVEL_DESC[claims['level']]}）", file=sys.stderr)
    print(f"功能    : {claims['feature']}（调试模式）", file=sys.stderr)
    if claims["note"]:
        print(f"授权信息: {claims['note']}", file=sys.stderr)
    print(f"有效期  : {format_time(claims.get('exp'))}", file=sys.stderr)

    if args.out:
        Path(args.out).write_text(token, encoding="utf-8")
        print(f"已写入 {args.out}", file=sys.stderr)
    else:
        print(token)
    return 0


def cmd_verify(target: str) -> int:
    path = Path(target)
    text = path.read_text(encoding="utf-8") if path.exists() else target
    claims = verify_license(text)

    exp = claims.get("exp")
    left = None
    if exp is not None:
        left = max(0, (exp - now_unix() + 86399) // 86400)
    expired = exp is not None and now_unix() > exp

    print("签名验证通过")
    print(f"  授权人  : {claims.get('issuer')}")
    print(f"  被授权人: {claims.get('licensee')}")
    level = claims.get("level", "L3-Owner")
    print(f"  授权等级: {level}（{LEVEL_DESC.get(level, '未识别')}）")
    print(f"  功能    : {claims.get('feature')}")
    if claims.get("note"):
        print(f"  授权信息: {claims['note']}")
    if exp is None:
        print("  有效期  : 永久")
    else:
        print(f"  有效期  : 至 {format_time(exp)}（还剩 {left} 天）")
    if expired:
        print("  状态    : 已过期，调试模式不会生效")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description="签发 / 校验 SimpleLogin 调试授权",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=__doc__.split("用法：", 1)[1] if "用法：" in __doc__ else None,
    )
    parser.add_argument("-l", "--licensee", help="被授权人，比如姓名或机器名")
    parser.add_argument("-i", "--issuer", default="星海", help="授权人，默认 星海")
    parser.add_argument(
        "-L",
        "--level",
        default="L3",
        help="授权等级 L1 / L2 / L3，默认 L3-Owner",
    )
    parser.add_argument("-n", "--note", default="", help="备注，会显示在「授权信息」里")
    parser.add_argument("-d", "--days", type=int, help="有效天数，不写就是永久")
    parser.add_argument("-k", "--key", default=str(DEFAULT_KEY_PATH), help="私钥路径")
    parser.add_argument("-o", "--out", help="写入文件，不写就打印到标准输出")
    parser.add_argument("--verify", metavar="授权或文件", help="校验一份授权")
    parser.add_argument("--selftest", action="store_true", help="跑 Ed25519 测试向量")
    args = parser.parse_args()

    if args.selftest:
        return cmd_selftest()
    if args.verify:
        return cmd_verify(args.verify)
    if not args.licensee:
        parser.error("缺少 --licensee，不知道该授权给谁")
    if args.days is not None and args.days <= 0:
        parser.error("--days 需要正整数")
    return cmd_generate(args)


if __name__ == "__main__":
    sys.exit(main())