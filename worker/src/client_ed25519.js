/**
 * 浏览器端脚本源码，原样塞进 /cert 页面的 <script> 里。
 * 单独成文件只是为了让 index.js 保持可读：这里只有字符串，不在 Worker 运行时执行。
 * 用 String.raw 是为了让正则里的 \\s、\\n 这些原样保留，不要改成普通模板字符串。
 */
export const ED25519_SOURCE = String.raw`/**
 * Ed25519（RFC 8032）精简实现，只用 BigInt + WebCrypto 的 SHA-512。
 *
 * 算法和 tools/ed25519_ref.py 完全一致：同样的 32 字节种子出同样的公钥、
 * 同样的签名（RFC 8032 是确定性的），所以网页签出来的证书本地工具能验，
 * 本地工具签的网页也能验。
 */
(function (root) {
  'use strict';

  var P = (1n << 255n) - 19n;
  var L = (1n << 252n) + 27742317777372353535851937790883648493n;
  var D = null;
  var D2 = null;
  var I = null; // sqrt(-1) mod P

  function mod(a) {
    var r = a % P;
    return r < 0n ? r + P : r;
  }

  function powMod(base, exp) {
    var result = 1n;
    var b = mod(base);
    var e = exp;
    while (e > 0n) {
      if (e & 1n) result = mod(result * b);
      b = mod(b * b);
      e >>= 1n;
    }
    return result;
  }

  function inv(a) {
    return powMod(a, P - 2n);
  }

  function init() {
    if (D !== null) return;
    D = mod(-121665n * inv(121666n));
    D2 = mod(2n * D);
    I = powMod(2n, (P - 1n) / 4n);
  }

  function bytesToBigIntLE(bytes) {
    var n = 0n;
    for (var i = bytes.length - 1; i >= 0; i--) n = (n << 8n) | BigInt(bytes[i]);
    return n;
  }

  function bigIntToBytesLE(n, len) {
    var out = new Uint8Array(len);
    var v = n;
    for (var i = 0; i < len; i++) {
      out[i] = Number(v & 0xffn);
      v >>= 8n;
    }
    return out;
  }

  function concat(parts) {
    var total = 0;
    parts.forEach(function (p) { total += p.length; });
    var out = new Uint8Array(total);
    var offset = 0;
    parts.forEach(function (p) { out.set(p, offset); offset += p.length; });
    return out;
  }

  function sha512(bytes) {
    return crypto.subtle.digest('SHA-512', bytes).then(function (buf) {
      return new Uint8Array(buf);
    });
  }

  function hashToScalar(bytes64) {
    return bytesToBigIntLE(bytes64) % L;
  }

  // 扩展坐标（twist Edwards，a = -1）下的点加，避免中途求逆
  var IDENTITY = { X: 0n, Y: 1n, Z: 1n, T: 0n };

  function pointAdd(p, q) {
    init();
    var a = mod((p.Y - p.X) * (q.Y - q.X));
    var b = mod((p.Y + p.X) * (q.Y + q.X));
    var c = mod(p.T * D2 * q.T);
    var d = mod(p.Z * 2n * q.Z);
    var e = b - a;
    var f = d - c;
    var g = d + c;
    var h = b + a;
    return {
      X: mod(e * f),
      Y: mod(g * h),
      T: mod(e * h),
      Z: mod(f * g)
    };
  }

  function scalarMult(point, scalar) {
    var result = IDENTITY;
    var addend = point;
    var k = scalar % L;
    while (k > 0n) {
      if (k & 1n) result = pointAdd(result, addend);
      addend = pointAdd(addend, addend);
      k >>= 1n;
    }
    return result;
  }

  function encodePoint(point) {
    var zinv = inv(point.Z);
    var x = mod(point.X * zinv);
    var y = mod(point.Y * zinv);
    var bytes = bigIntToBytesLE(y, 32);
    if (x & 1n) bytes[31] |= 0x80;
    return bytes;
  }

  function recoverX(y, signBit) {
    init();
    var y2 = mod(y * y);
    var u = mod(y2 - 1n);
    var v = mod(D * y2 + 1n);
    // x = sqrt(u/v) = u*v^3 * (u*v^7)^((p-5)/8)
    var v3 = mod(v * v * v);
    var v7 = mod(v3 * v3 * v);
    var x = mod(u * v3 * powMod(mod(u * v7), (P - 5n) / 8n));
    if (mod(v * mod(x * x)) !== u) {
      x = mod(x * I);
      if (mod(v * mod(x * x)) !== u) return null;
    }
    if ((x & 1n) !== BigInt(signBit)) x = mod(-x);
    return x;
  }

  function decodePoint(bytes) {
    if (bytes.length !== 32) return null;
    var copy = new Uint8Array(bytes);
    var signBit = (copy[31] & 0x80) ? 1 : 0;
    copy[31] &= 0x7f;
    var y = bytesToBigIntLE(copy);
    if (y >= P) return null;
    var x = recoverX(y, signBit);
    if (x === null) return null;
    init();
    return { X: x, Y: y, Z: 1n, T: mod(x * y) };
  }

  function basePoint() {
    init();
    var y = mod(4n * inv(5n));
    var x = recoverX(y, 0);
    return { X: x, Y: y, Z: 1n, T: mod(x * y) };
  }

  function clamp(h) {
    var a = new Uint8Array(h.slice(0, 32));
    a[0] &= 248;
    a[31] &= 127;
    a[31] |= 64;
    return bytesToBigIntLE(a);
  }

  function publicKey(seed) {
    if (seed.length !== 32) throw new Error('种子必须是 32 字节');
    return sha512(seed).then(function (h) {
      var a = clamp(h);
      return encodePoint(scalarMult(basePoint(), a));
    });
  }

  function sign(seed, message) {
    if (seed.length !== 32) throw new Error('种子必须是 32 字节');
    return sha512(seed).then(function (h) {
      var a = clamp(h);
      var prefix = h.slice(32, 64);
      var A = encodePoint(scalarMult(basePoint(), a));
      return sha512(concat([prefix, message])).then(function (rHash) {
        var r = hashToScalar(rHash);
        var R = encodePoint(scalarMult(basePoint(), r));
        return sha512(concat([R, A, message])).then(function (kHash) {
          var k = hashToScalar(kHash);
          var S = (r + k * a) % L;
          return concat([R, bigIntToBytesLE(S, 32)]);
        });
      });
    });
  }

  function verify(publicKeyBytes, message, signature) {
    if (publicKeyBytes.length !== 32 || signature.length !== 64) {
      return Promise.resolve(false);
    }
    var R = signature.slice(0, 32);
    var S = bytesToBigIntLE(signature.slice(32, 64));
    if (S >= L) return Promise.resolve(false);
    var A = decodePoint(publicKeyBytes);
    var Rp = decodePoint(R);
    if (A === null || Rp === null) return Promise.resolve(false);
    return sha512(concat([R, publicKeyBytes, message])).then(function (kHash) {
      var k = hashToScalar(kHash);
      var left = scalarMult(basePoint(), S);
      var right = pointAdd(Rp, scalarMult(A, k));
      var lb = encodePoint(left);
      var rb = encodePoint(right);
      var diff = 0;
      for (var i = 0; i < 32; i++) diff |= lb[i] ^ rb[i];
      return diff === 0;
    });
  }

  function keypair() {
    var seed = new Uint8Array(32);
    crypto.getRandomValues(seed);
    return publicKey(seed).then(function (pub) {
      return { seed: seed, publicKey: pub };
    });
  }

  root.SLEd25519 = {
    sign: sign,
    verify: verify,
    publicKey: publicKey,
    keypair: keypair
  };
})(typeof window !== 'undefined' ? window : globalThis);
`;
