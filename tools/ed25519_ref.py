"""Ed25519（RFC 8032）纯 Python 实现

签发工具只签几百字节的证书，性能无所谓，所以不引第三方依赖。
原来这份实现放在老的单证书工具 tools/license_gen.py 里，4.0.0 废除老证书后
那个工具删掉了，实现抽到这里给 certchain.py / certchain_gui.py 复用。
"""

import hashlib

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
