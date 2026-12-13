#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""测试锐捷 SMP 门户是否接受「明文 IP」的 encryptIp。

背景：门户登录表单里有 userIp（明文）和 encryptIp（网关侧用私有密钥算出来的十六进制串），
encryptIp 的算法在网关里，客户端拼不出来。所以想知道：干脆把明文 IP 填进 encryptIp，
服务端会不会照样给过。过了就意味着客户端以后不用依赖这个密串。

用法：
    python tools/smp-plain-ip-test.py --user 学号
    python tools/smp-plain-ip-test.py --user 学号 --mode drop
    python tools/smp-plain-ip-test.py --user 学号 --dry-run     # 只抓页面、打印要发的表单，不提交

只依赖标准库，不装任何包。密码走 getpass，不会写进命令行历史。
"""

import argparse
import getpass
import http.cookiejar
import os
import re
import socket
import sys
import urllib.parse
import urllib.request

# 和客户端内置的那条一样，作为最后的兜底
DEFAULT_AUTH_URL = (
    "http://192.168.8.206:80/smp/commonauth"
    "?s=33644168a839cb30a41ee6aea0e737c5"
    "&mac=ae24884a2f9c0dce7f5d08cacda17d45"
    "&vid=cac695760b38e7e3"
    "&port=6920aa7a9d9e1951"
    "&userip=aa9e1ffd17f927d3e327a2c548f1e08b"
    "&id=eb230c54556d8a6cabe805797f5f81c3"
    "&serialno=9644934ca331d98493792d4cda133324"
    "&t="
)

AUTH_PATH = "/smp/commonauth"

# 页面没给、但服务端要的固定项（和客户端里那批默认值一致，只留必要的）
DEFAULTS = {
    "isEnableNickNameAuth": "",
    "urlBeforeLogon": "http://www.msftconnecttest.com/redirect",
    "ssid": "",
    "apmac": "",
    "t": "",
    "enableEsaAuthen": "",
    "enableNormalUserLogin": "true",
    "normalUserNotifyMd5Cookie": "",
    "readPasswordFromCookie": "",
    "passwordInCookie": "",
    "userIdInCookie": "",
    "sccpServerPort": "53",
    "sccpClientPort": "138",
    "enableCookie": "",
    "isSubmit": "",
    "isFromCookie": "false",
    "commonDisclaimerEnable": "false",
    "disclaimerTitle": "",
    "disclaimerLoginBtn": "",
    "loginActionName": "./commonauth",
    "loginUrl": "commonauth",
    "kind": "preLogin",
}

INPUT_RE = re.compile(r"<input\b[^>]*>", re.I)
ATTR_RE = re.compile(r"(\w[\w-]*)\s*=\s*(\"[^\"]*\"|'[^']*'|[^\s>]+)")
JS_LOC_RE = re.compile(r"""(?:self\.)?location(?:\.href)?\s*=\s*['"]([^'"]+)['"]""", re.I)
META_REFRESH_RE = re.compile(
    r"""<meta[^>]+http-equiv\s*=\s*['"]?refresh['"]?[^>]*url=([^'">\s]+)""", re.I
)


def cached_auth_url() -> str:
    """从客户端缓存里捞上次成功登录用的认证入口。"""
    base = os.environ.get("APPDATA") or os.path.expanduser("~")
    path = os.path.join(base, "SimpleLogin", "runtime", "config", "smp.toml")
    try:
        with open(path, "r", encoding="utf-8") as f:
            for line in f:
                m = re.match(r'\s*auth_url\s*=\s*"([^"]+)"', line)
                if m:
                    return m.group(1)
    except OSError:
        pass
    return ""


def local_ip(portal_host: str) -> str:
    """取到门户那一侧出口的网卡地址（UDP 不真正发包）。"""
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        s.connect((portal_host, 80))
        return s.getsockname()[0]
    except OSError:
        return ""
    finally:
        s.close()


def build_opener() -> urllib.request.OpenerDirector:
    # 校园门户是内网地址，必须绕开系统代理，否则会被代理拦成 502
    jar = http.cookiejar.CookieJar()
    opener = urllib.request.build_opener(
        urllib.request.ProxyHandler({}),
        urllib.request.HTTPCookieProcessor(jar),
    )
    opener.addheaders = [("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) SimpleLogin-test")]
    return opener


def fetch(opener, url: str, referer: str = "") -> tuple[str, str]:
    req = urllib.request.Request(url)
    if referer:
        req.add_header("Referer", referer)
    with opener.open(req, timeout=15) as resp:
        raw = resp.read()
        final_url = resp.geturl()
    return decode(raw), final_url


def decode(raw: bytes) -> str:
    for enc in ("utf-8", "gbk"):
        try:
            return raw.decode(enc)
        except UnicodeDecodeError:
            continue
    return raw.decode("utf-8", "replace")


def parse_inputs(page: str) -> dict:
    fields = {}
    for tag in INPUT_RE.findall(page):
        attrs = {}
        for name, value in ATTR_RE.findall(tag):
            value = value.strip()
            if value[:1] in "\"'":
                value = value[1:-1]
            attrs[name.lower()] = value
        name = attrs.get("name")
        if name:
            fields[name] = attrs.get("value", "")
    return fields


def follow_to_form(opener, entry: str) -> tuple[str, str, dict]:
    """跟着跳转走到真正的登录表单页，最多 4 跳。"""
    url = entry
    page = ""
    referer = ""
    for hop in range(4):
        try:
            page, final_url = fetch(opener, url, referer)
        except Exception as e:  # noqa: BLE001
            print(f"[!] 第 {hop + 1} 跳请求失败: {url}")
            print(f"    原因: {e}")
            print("    常见情况：当前不在这个校园网里（比如连的是家里的 192.168.1.x），")
            print("    或者门户地址变了。有线/连上校园 WiFi 后再跑一次。")
            return url, page, {}
        fields = parse_inputs(page)
        print(f"[{hop + 1}] {final_url}  字段 {len(fields)} 个")
        if "module" in fields or "userIp" in fields:
            return final_url, page, fields
        nxt = ""
        m = JS_LOC_RE.search(page) or META_REFRESH_RE.search(page)
        if m:
            nxt = urllib.parse.urljoin(final_url, m.group(1))
        if not nxt:
            return final_url, page, fields
        print(f"    页内再跳一次 -> {nxt}")
        referer, url = final_url, nxt
    return url, page, parse_inputs(page)


def rsa_encrypt(secret: str, e_hex: str, n_hex: str) -> str:
    """复刻前端 Tom Wu RSA：明文按字节反转后做大数幂，再左补零到模数长度。"""
    e = int(e_hex, 16)
    n = int(n_hex, 16)
    m = int.from_bytes(secret.encode("utf-8")[::-1], "big")
    c = pow(m, e, n)
    width = (len(n_hex) + 1) // 2 * 2
    return f"{c:0{width}x}"


def build_body(entry_query, page_fields, args, plain_ip: str) -> dict:
    body = dict(entry_query)
    body.update(page_fields)

    for k, v in DEFAULTS.items():
        body.setdefault(k, v)

    body["userId"] = args.user

    user_ip = page_fields.get("userIp") or body.get("userIp") or plain_ip
    body["userIp"] = user_ip

    # 关键的一步：encryptIp 三种处理方式
    if args.mode == "plain":
        # 把明文 IP 直接塞进本该放密串的位置
        body["encryptIp"] = user_ip or plain_ip
    elif args.mode == "drop":
        body.pop("encryptIp", None)
    # page 模式不动页面给的值

    module = body.get("module", "")
    exponent = body.get("exponent", "10001")
    if args.password is not None and module:
        secret = args.password
        if args.secret_format == "mac":
            secret = f"{secret}>{body.get('mac', '')}"
        elif args.secret_format == "ip":
            secret = f"{secret}>{user_ip}"
        body["password"] = rsa_encrypt(secret, exponent, module)
    else:
        body["password"] = args.password or ""
        if not module:
            print("[!] 页面里没有 module，没法做 RSA 加密")

    return body


def describe(page: str) -> str:
    text = re.sub(r"<script\b.*?</script>", " ", page, flags=re.I | re.S)
    text = re.sub(r"<[^>]+>", " ", text)
    text = re.sub(r"\s+", " ", text).strip()
    return text[:300]


def classify(page: str) -> str:
    if re.search(r"登录成功|认证成功|上网成功|注销|下线", page) and not re.search(
        r"密码错误|认证失败|登录失败", page
    ):
        return "看起来成功了"
    if re.search(r"密码错误|用户名或密码|认证失败|登录失败|访问出错", page):
        return "失败了"
    if re.search(r"验证码|validcode", page, re.I):
        return "要验证码"
    return "看不出来，需要人工看正文"


def self_test() -> int:
    """不需要门户，验证「字节反转 + 大数幂 + 左补零」这条链能原样还原。"""
    p, q, e = 61, 53, 17
    n = p * q
    d = pow(e, -1, (p - 1) * (q - 1))
    n_hex = format(n, "x")
    e_hex = format(e, "x")

    for secret in ("a", "z"):
        out = rsa_encrypt(secret, e_hex, n_hex)
        width = (len(n_hex) + 1) // 2 * 2
        if len(out) != width:
            print(f"[x] 补零长度不对: {out} 应为 {width} 位")
            return 1
        plain = pow(int(out, 16), d, n).to_bytes(2, "big")
        # 加密时字节被反转、再按模数长度做左补零；解回来先反转，补的零就跑到尾部了
        back = plain[::-1].rstrip(b"\x00").decode()
        if back != secret:
            print(f"[x] 还原失败: {secret} -> {back}")
            return 1
        print(f"[ok] {secret!r} 加密再解回来还是 {back!r}")

    # 长度固定：模数多长，密文就该多长
    fake_n = "4a4704e0ddcad488084e84886b83615a9f1551cb6a7c29313f2e7958c84c6bfa"
    fake_n += "596d635be8087d6d626314f0734b58637dc48332bec3288ef7f069b4b87e41af"
    out = rsa_encrypt("test", "10001", fake_n)
    want = (len(fake_n) + 1) // 2 * 2
    if len(out) != want:
        print(f"[x] 长模数补零不对: {len(out)} 应为 {want}")
        return 1
    print(f"[ok] 长模数补零到 {want} 位")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="测试 SMP 门户是否接受明文 IP 的 encryptIp")
    ap.add_argument("--user", default="", help="学号 / 账号")
    ap.add_argument("--password", default=None, help="不填则交互输入")
    ap.add_argument("--auth-url", default="", help="认证入口，默认读客户端缓存")
    ap.add_argument("--self-test", action="store_true", help="只跑 RSA 自检，不连门户")
    ap.add_argument(
        "--mode",
        choices=("plain", "page", "drop"),
        default="plain",
        help="plain=encryptIp 填明文 IP（默认）；page=用页面原值；drop=不带 encryptIp",
    )
    ap.add_argument(
        "--secret-format",
        choices=("pwd", "mac", "ip"),
        default="pwd",
        help="RSA 明文拼接方式，和客户端设置保持一致",
    )
    ap.add_argument("--dry-run", action="store_true", help="只打印要发的表单，不提交")
    ap.add_argument("--save", default="", help="把响应正文存到这个文件")
    args = ap.parse_args()

    if args.self_test:
        return self_test()

    if not args.user:
        print("[!] 缺少 --user")
        return 2

    entry = args.auth_url or cached_auth_url() or DEFAULT_AUTH_URL
    parsed = urllib.parse.urlparse(entry)
    portal_host = parsed.hostname or "192.168.8.206"
    origin = f"{parsed.scheme}://{parsed.netloc}"
    print(f"认证入口: {entry}")
    print(f"门户地址: {origin}  本机 IP: {local_ip(portal_host)}")

    if args.password is None and not args.dry_run:
        args.password = getpass.getpass("密码（不显示）: ")

    opener = build_opener()
    final_url, page, fields = follow_to_form(opener, entry)
    if not fields:
        print("[!] 一个表单字段都没解析到，页面正文:")
        print(describe(page))
        return 1

    shown = {
        k: (v if k != "encryptIp" else (v[:16] + "…" if len(v) > 16 else v))
        for k, v in fields.items()
        if k in ("userIp", "encryptIp", "mac", "vid", "port", "nasIp", "module", "exponent")
    }
    print(f"页面关键字段: {shown}")
    print(f"页面 module 长度: {len(fields.get('module', ''))}")

    body = build_body(urllib.parse.parse_qsl(parsed.query), fields, args, local_ip(portal_host))

    printable = {k: ("***" if k == "password" else v) for k, v in body.items()}
    printable["encryptIp"] = printable.get("encryptIp", "<无>")
    print(f"\n=== 将要 POST 到 {origin}{AUTH_PATH}（mode={args.mode}）===")
    for k in sorted(printable):
        v = printable[k]
        if len(v) > 80:
            v = v[:80] + f"…(共{len(v)}字)"
        print(f"  {k} = {v}")

    if args.dry_run:
        print("\n[dry-run] 没有提交")
        return 0

    data = urllib.parse.urlencode(body).encode("utf-8")
    req = urllib.request.Request(origin + AUTH_PATH, data=data, method="POST")
    req.add_header("Content-Type", "application/x-www-form-urlencoded")
    req.add_header("Referer", entry)
    req.add_header("Origin", origin)
    try:
        with opener.open(req, timeout=20) as resp:
            status = resp.status
            raw = resp.read()
    except urllib.error.HTTPError as e:
        status = e.code
        raw = e.read()
    except Exception as e:  # noqa: BLE001
        print(f"[!] 提交失败: {e}")
        return 1

    text = decode(raw)
    print(f"\n响应 {status}，{len(raw)} 字节")
    print(f"判断: {classify(text)}")
    print(f"正文摘要: {describe(text)}")

    if args.save:
        with open(args.save, "w", encoding="utf-8") as f:
            f.write(text)
        print(f"完整正文已存到 {args.save}")

    return 0


if __name__ == "__main__":
    sys.exit(main())