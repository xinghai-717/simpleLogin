/**
 * 浏览器端脚本源码，原样塞进 /cert 页面的 <script> 里。
 * 单独成文件只是为了让 index.js 保持可读：这里只有字符串，不在 Worker 运行时执行。
 * 用 String.raw 是为了让正则里的 \\s、\\n 这些原样保留，不要改成普通模板字符串。
 */
export const CERTLIB_SOURCE = String.raw`/**
 * 证书链（v2）的浏览器端实现，和 tools/certchain.py 规则逐条对齐：
 * 载荷的确定性序列化（键排序 + 紧凑分隔符 + UTF-8）、Ed25519 签验、
 * 防跳级绑定行、层级/有效期/剩余层数的校验。
 *
 * 依赖同页面的 SLEd25519。私钥只在这个页面的内存里用，不会发到服务器。
 */
(function (root) {
  'use strict';

  var KEY_ID = '2026b';
  var BIND_PREFIX = 'SimpleLogin-Bind:v2:';

  var LEVEL_LABEL = {
    ROOT: '根证书',
    TOP: '顶级证书',
    L3: 'L3-Owner',
    L2: 'L2-Admin',
    L1: 'L1-User'
  };

  var CHILDREN = {
    ROOT: ['TOP'],
    TOP: ['L3', 'L2', 'L1'],
    L3: ['L2', 'L1'],
    L2: ['L1'],
    L1: []
  };

  function b64encode(bytes) {
    var bin = '';
    for (var i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
    return btoa(bin);
  }

  function b64decode(text) {
    var clean = String(text).trim().replace(/\s+/g, '');
    if (!clean) throw new Error('base64 是空的');
    var bin;
    try {
      bin = atob(clean);
    } catch (e) {
      throw new Error('base64 解不开：' + e.message);
    }
    var out = new Uint8Array(bin.length);
    for (var i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }

  var encoder = new TextEncoder();

  function utf8(text) {
    return encoder.encode(text);
  }

  /** 确定性序列化：键排序、无空格，等价于 Python 的 sort_keys + 紧凑分隔符 */
  function canonical(value) {
    if (value === null || typeof value !== 'object') return JSON.stringify(value);
    if (Array.isArray(value)) {
      return '[' + value.map(canonical).join(',') + ']';
    }
    var keys = Object.keys(value).sort();
    var parts = [];
    for (var i = 0; i < keys.length; i++) {
      var key = keys[i];
      var v = value[key];
      if (v === undefined) continue;
      parts.push(JSON.stringify(key) + ':' + canonical(v));
    }
    return '{' + parts.join(',') + '}';
  }

  function seal(payload, seed) {
    var body = utf8(canonical(payload));
    return root.SLEd25519.sign(seed, body).then(function (sig) {
      return { text: b64encode(body) + '.' + b64encode(sig), body: body, sig: sig };
    });
  }

  function bindMessage(kid, leaf, serials) {
    return BIND_PREFIX + kid + ':' + leaf + ':' + serials;
  }

  function makeBind(seed, kid, leaf, serials) {
    var payload = {
      v: 2,
      type: 'bind',
      kid: kid,
      iat: Math.floor(Date.now() / 1000),
      leaf: leaf,
      serials: serials
    };
    var body = utf8(canonical(payload));
    var msg = utf8(bindMessage(kid, leaf, serials));
    return root.SLEd25519.sign(seed, msg).then(function (sig) {
      return b64encode(body) + '.' + b64encode(sig);
    });
  }

  function splitLines(text) {
    return String(text || '')
      .split(/\r?\n/)
      .map(function (l) { return l.trim(); })
      .filter(function (l) { return l && l.charAt(0) !== '#'; });
  }

  function parseBindLine(line) {
    try {
      var parts = String(line).split('.');
      if (parts.length !== 2) return null;
      var payload = JSON.parse(new TextDecoder().decode(b64decode(parts[0])));
      if (!payload || payload.type !== 'bind') return null;
      return { payload: payload, body: b64decode(parts[0]), sig: b64decode(parts[1]) };
    } catch (e) {
      return null;
    }
  }

  function parseCert(line) {
    var text = String(line).trim();
    if (!text) throw new Error('空行');
    var idx = text.indexOf('.');
    if (idx <= 0) throw new Error('格式不对，应为 <载荷>.<签名>');
    var body = b64decode(text.slice(0, idx));
    var sig = b64decode(text.slice(idx + 1));
    var payload;
    try {
      payload = JSON.parse(new TextDecoder().decode(body));
    } catch (e) {
      throw new Error('载荷不是合法 JSON：' + e.message);
    }
    if (payload.v !== 2) throw new Error('这是 v1 单密钥授权，不是证书链');
    return { payload: payload, body: body, sig: sig, text: text };
  }

  /** 拆整段文本：返回 { bind, certs }，certs 叶在前、根在后 */
  function readChain(text) {
    var lines = splitLines(text);
    var bind = null;
    var certLines = [];
    for (var i = 0; i < lines.length; i++) {
      var maybeBind = parseBindLine(lines[i]);
      if (maybeBind && !bind) {
        bind = maybeBind;
      } else {
        certLines.push(lines[i]);
      }
    }
    if (!certLines.length) throw new Error('没有找到证书行');
    var certs = certLines.map(parseCert);
    return { bind: bind, certs: certs };
  }

  function subjectOf(cert) {
    return (cert.payload && cert.payload.subject) || '（无主体）';
  }

  function chainSerials(certs) {
    return certs.map(function (c) { return c.payload.serial; }).join(',');
  }

  async function verifyBind(bind, certs) {
    if (!bind) throw new Error('缺少防跳级绑定行（第一行），客户端会拒绝导入');
    var payload = bind.payload;
    if (payload.kid !== KEY_ID) {
      throw new Error('绑定行的证书编号是 ' + payload.kid + '，只认 ' + KEY_ID);
    }
    var leaf = certs[0].payload;
    if (payload.leaf !== leaf.serial) {
      throw new Error('绑定行声明的叶证书是 ' + payload.leaf + '，实际第一张是 ' + leaf.serial);
    }
    var want = chainSerials(certs);
    if (payload.serials !== want) {
      throw new Error('绑定行的链顺序对不上，可能被裁剪或调换过层级');
    }
    var ok = await root.SLEd25519.verify(
      b64decode(leaf.pubkey),
      utf8(bindMessage(payload.kid, payload.leaf, payload.serials)),
      bind.sig
    );
    if (!ok) throw new Error('绑定行签名校验失败');
  }

  /**
   * 校验整条链。返回逐级结果数组，抛错表示链不合法。
   * 每级结果给页面直接用：{ cert, ok, note }
   */
  async function verifyChain(certs, options) {
    var opts = options || {};
    var now = opts.now || Math.floor(Date.now() / 1000);
    var rows = [];
    if (!certs.length) throw new Error('证书链是空的');

    var last = certs[certs.length - 1];
    if (last.payload.level !== 'ROOT') throw new Error('链的最后一张必须是根证书');
    if (last.payload.kid !== KEY_ID) {
      throw new Error('根证书编号是 ' + last.payload.kid + '，只认 ' + KEY_ID);
    }
    var rootOk = await root.SLEd25519.verify(
      b64decode(last.payload.pubkey),
      last.body,
      last.sig
    );
    if (!rootOk) throw new Error('根证书自签名校验失败');

    for (var i = 0; i < certs.length; i++) {
      var p = certs[i].payload;
      if (!LEVEL_LABEL[p.level]) throw new Error('未知等级 ' + p.level);
      if (p.exp !== null && p.exp !== undefined && p.exp <= now) {
        throw new Error(p.subject + ' 的证书已于 ' + fmtTime(p.exp) + ' 过期');
      }
    }

    for (var j = certs.length - 1; j > 0; j--) {
      var child = certs[j - 1];
      var parent = certs[j];
      var cp = child.payload;
      var pp = parent.payload;

      if (cp.issuer_serial !== pp.serial) {
        throw new Error(
          cp.subject + ' 的上级编号对不上：载荷写的是 ' + cp.issuer_serial +
          '，父证书是 ' + pp.serial
        );
      }
      var sigOk = await root.SLEd25519.verify(b64decode(pp.pubkey), child.body, child.sig);
      if (!sigOk) {
        throw new Error(cp.subject + ' 的签名无法用 ' + pp.subject + ' 的公钥验证');
      }
      var allowed = CHILDREN[pp.level] || [];
      if (allowed.indexOf(cp.level) < 0) {
        throw new Error(
          pp.level + ' 不能签发 ' + cp.level +
          '（允许签发：' + (allowed.join('、') || '无') + '）'
        );
      }
      if (pp.exp !== null && pp.exp !== undefined) {
        if (cp.exp === null || cp.exp === undefined || cp.exp > pp.exp) {
          throw new Error(
            cp.subject + ' 的有效期超过上级 ' + pp.subject +
            '，最长只能到 ' + fmtTime(pp.exp)
          );
        }
      }
      var pdepth = pp.max_depth;
      var cdepth = cp.max_depth;
      if (pdepth !== null && pdepth !== undefined) {
        if (pdepth <= 0) throw new Error(pp.subject + ' 已用尽签发层数，不能再签下级');
        if (cdepth !== null && cdepth !== undefined && cdepth > pdepth - 1) {
          throw new Error(cp.subject + ' 的 max_depth 超过了上级剩余额度');
        }
      }
    }

    certs.forEach(function (c, index) {
      rows.push({
        cert: c,
        depth: certs.length - 1 - index,
        ok: true
      });
    });
    return rows;
  }

  function fmtTime(ts) {
    if (ts === null || ts === undefined) return '永久';
    var d = new Date(ts * 1000);
    var p = function (n) { return String(n).length < 2 ? '0' + n : String(n); };
    return d.getFullYear() + '-' + p(d.getMonth() + 1) + '-' + p(d.getDate()) +
      ' ' + p(d.getHours()) + ':' + p(d.getMinutes());
  }

  function newSerial() {
    var bytes = new Uint8Array(8);
    crypto.getRandomValues(bytes);
    return Array.prototype.map
      .call(bytes, function (b) { return b.toString(16).padStart(2, '0'); })
      .join('');
  }

  function levelText(level) {
    return LEVEL_LABEL[level] || level;
  }

  /**
   * 用父证书私钥签一张子证书，返回可直接下载的文本。
   * 返回 { chainText, keyText, pubText, payload, bind }
   */
  async function issue(options) {
    var parentChain = options.parentChain;
    var parentSeed = options.parentSeed;
    var level = options.level;
    var subject = String(options.subject || '').trim();
    var note = String(options.note || '').trim();
    var days = Number(options.days || 0);

    if (!subject) throw new Error('被授权人不能为空');

    var parsed = readChain(parentChain);
    await verifyChain(parsed.certs);
    if (parsed.bind) await verifyBind(parsed.bind, parsed.certs);

    var parent = parsed.certs[0].payload;

    if (!parentSeed || parentSeed.length !== 32) throw new Error('父私钥必须是 32 字节的 base64 种子');
    var parentPub = await root.SLEd25519.publicKey(parentSeed);
    if (b64encode(parentPub) !== parent.pubkey) {
      throw new Error('父私钥和父证书里的公钥不匹配，选错私钥了');
    }

    if ((CHILDREN[parent.level] || []).indexOf(level) < 0) {
      var allowed = (CHILDREN[parent.level] || []).join('、') || '无';
      throw new Error(parent.level + ' 不能签发 ' + level + '（允许：' + allowed + '）');
    }
    if (parent.level === 'L3' && level === 'L2') {
      throw new Error('L3 签 L2 要把签发权往下传，必须先报本机 HWID 过云端白名单，请在本地证书链工具里做');
    }

    var keypair = await root.SLEd25519.keypair();
    var childSeed = keypair.seed;
    var childPub = keypair.publicKey;

    var maxDepth = parent.max_depth === null || parent.max_depth === undefined
      ? null
      : parent.max_depth - 1;

    var now = Math.floor(Date.now() / 1000);
    var payload = {
      v: 2,
      kid: KEY_ID,
      serial: newSerial(),
      subject: subject,
      issuer: parent.subject,
      issuer_serial: parent.serial,
      pubkey: b64encode(childPub),
      level: level,
      note: note,
      iat: now,
      max_depth: maxDepth
    };
    if (days > 0) payload.exp = now + days * 86400;
    if (parent.exp !== null && parent.exp !== undefined) {
      if (payload.exp === undefined || payload.exp > parent.exp) {
        payload.exp = parent.exp;
      }
    }

    var sealed = await seal(payload, parentSeed);
    var lines = [sealed.text].concat(parsed.certs.map(function (c) { return c.text; }));
    var serials = [payload.serial].concat(parsed.certs.map(function (c) { return c.payload.serial; })).join(',');
    var bind = await makeBind(childSeed, KEY_ID, payload.serial, serials);

    var text = [bind].concat(lines).join('\n') + '\n';

    // 签完自检：自己签的链自己得能验过
    var check = readChain(text);
    await verifyChain(check.certs);
    await verifyBind(check.bind, check.certs);

    return {
      chainText: text,
      keyText: b64encode(childSeed) + '\n',
      pubText: b64encode(childPub) + '\n',
      payload: payload,
      levels: check.certs.length
    };
  }

  root.SLCert = {
    KEY_ID: KEY_ID,
    LEVEL_LABEL: LEVEL_LABEL,
    CHILDREN: CHILDREN,
    b64encode: b64encode,
    b64decode: b64decode,
    canonical: canonical,
    readChain: readChain,
    parseCert: parseCert,
    parseBindLine: parseBindLine,
    verifyChain: verifyChain,
    verifyBind: verifyBind,
    issue: issue,
    fmtTime: fmtTime,
    levelText: levelText,
    subjectOf: subjectOf
  };
})(typeof window !== 'undefined' ? window : globalThis);
`;
