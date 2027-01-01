/**
 * SimpleLogin 更新代理 + PCL 风格清单
 *
 * GET /last.json        -> 原样代理仓库里的 latest.json
 * GET /simple_login     -> 把 latest.json 翻译成 { code, data } 的 PCL 格式
 * GET /simplelogin.exe  -> 流式代理 GitHub Release 里的 exe（支持 Range / HEAD）
 * GET /cert/ban.json    -> 原样代理仓库里的证书黑名单 cert/ban.json
 * GET /cert/hwid.json   -> 原样代理仓库里的签发白名单 cert/hwid.json
 * POST /cert/report     -> 客户端检查更新时上报证书公开信息，落 KV
 * GET /cert             -> 证书登记网页（Cloudflare 风格），看所有上报过的证书
 * GET /cert/list.json   -> 同样的数据给机器看
 * 其他路径              -> 404
 */

// 清单数据源，默认走 GitHub raw，避免 Worker 反向请求同 zone 域名
const DEFAULT_MANIFEST_URL =
  'https://raw.githubusercontent.com/xinghai-717/simpleLogin/master/latest.json';

// 证书黑名单源，同样走 GitHub raw。改黑名单就改仓库里的 cert/ban.json
const DEFAULT_BAN_URL =
  'https://raw.githubusercontent.com/xinghai-717/simpleLogin/master/cert/ban.json';

// 允许签发 L2 的电脑白名单，改仓库里的 cert/hwid.json
const DEFAULT_HWID_URL =
  'https://raw.githubusercontent.com/xinghai-717/simpleLogin/master/cert/hwid.json';

// 客户端按这个 key 取包，和 shipup 的 target triple 一致
const TARGET = 'x86_64-pc-windows-msvc';

export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url);

    if (request.method === 'OPTIONS') {
      return new Response(null, { status: 204, headers: corsHeaders() });
    }

    switch (url.pathname) {
      case '/last.json':
        return proxyManifest(env);
      case '/simple_login':
        return pclManifest(env);
      case '/simplelogin.exe':
        return proxyExe(request, env);
      case '/cert/ban.json':
        return proxyJsonSource(env, 'BAN_SOURCE_URL', DEFAULT_BAN_URL, '黑名单');
      case '/cert/hwid.json':
        return proxyJsonSource(env, 'HWID_SOURCE_URL', DEFAULT_HWID_URL, '签发白名单');
      case '/cert/report':
        if (request.method !== 'POST') return json({ code: -1, message: '请用 POST' }, 405);
        return certReport(request, env);
      case '/cert':
      case '/cert/':
        return certPage(env);
      case '/cert/list.json':
        return certListJson(env);
      default:
        return new Response('Not Found', { status: 404 });
    }
  }
};

// ==========================================
// 1. 原样代理 latest.json
// ==========================================
async function proxyManifest(env) {
  const { text, error } = await fetchManifestText(env);
  if (error) return error;

  return new Response(text, {
    status: 200,
    headers: {
      'Content-Type': 'application/json;charset=UTF-8',
      'Access-Control-Allow-Origin': '*',
      'Cache-Control': 'no-cache'
    }
  });
}

// ==========================================
// 2. 翻译成 PCL 风格清单
// ==========================================
async function pclManifest(env) {
  const { text, error } = await fetchManifestText(env);
  if (error) return error;

  let manifest;
  try {
    manifest = JSON.parse(text);
  } catch (e) {
    return json({ code: -1, message: `更新清单不是合法 JSON: ${e.message}` }, 502);
  }

  const packages = manifest.packages || {};
  const pkg = packages[TARGET] || Object.values(packages)[0];
  if (!manifest.version || !pkg || !pkg.url) {
    return json({ code: -1, message: '更新清单缺少 version 或 packages' }, 502);
  }

  const data = {
    version_name: 'Releases',
    version: String(manifest.version),
    sha256: String(pkg.checksum || '').replace(/^sha256:/i, ''),
    release_note: manifest.notes || '',
    url: pkg.url,
    force_update: Boolean(manifest.force_update)
  };

  // 签名、有效期、序号必须原样透传：客户端要靠它们判断这份清单可不可信
  if (manifest.sig) data.sig = String(manifest.sig);
  if (manifest.expires_at) data.expires_at = String(manifest.expires_at);
  if (manifest.version_seq !== undefined && manifest.version_seq !== null) {
    data.version_seq = Number(manifest.version_seq);
  }

  return json({ code: 0, data });
}

// 拉清单文本，失败直接给好 Response
async function fetchManifestText(env) {
  try {
    const resp = await fetch(env.SOURCE_URL || DEFAULT_MANIFEST_URL, {
      // 不吃 CDN 缓存，跟着发版走
      cf: { cacheTtl: 0, cacheEverything: false },
      headers: { 'cache-control': 'no-cache' }
    });

    if (!resp.ok) {
      return {
        error: new Response(JSON.stringify({ code: -1, message: `更新清单返回 ${resp.status}` }), {
          status: 502,
          headers: jsonHeaders()
        })
      };
    }

    return { text: await resp.text() };
  } catch (e) {
    return {
      error: new Response(JSON.stringify({ code: -1, message: `读取更新清单失败: ${e.message}` }), {
        status: 502,
        headers: jsonHeaders()
      })
    };
  }
}

// ==========================================
// 3. 原样代理证书黑名单
// ==========================================
async function proxyJsonSource(env, envKey, defaultUrl, label) {
  const url = env[envKey] || defaultUrl;
  try {
    const resp = await fetch(url, {
      // 这类名单要能及时生效，不吃 CDN 缓存；客户端自己有本地缓存兜底
      cf: { cacheTtl: 0, cacheEverything: false },
      headers: { 'cache-control': 'no-cache' }
    });
    if (!resp.ok) {
      return json({ code: -1, message: `${label}返回 ${resp.status}` }, 502);
    }
    return new Response(await resp.text(), {
      status: 200,
      headers: jsonHeaders()
    });
  } catch (e) {
    return json({ code: -1, message: `读取${label}失败: ${e.message}` }, 502);
  }
}

// ==========================================
// 4. 流式代理 simplelogin.exe
// ==========================================
async function proxyExe(request, env) {
  const cache = caches.default;
  // 不能拿原请求构造：Cache API 只认 GET，HEAD 请求传给 cache.match/put 会直接抛异常
  const cacheKey = new Request('https://simplelogin.wrh6.qzz.io/__release-lookup');
  let assetUrl = '';

  let cached = await cache.match(cacheKey);
  if (cached) {
    assetUrl = await cached.text();
  } else {
    const resp = await fetch('https://api.github.com/repos/xinghai-717/simpleLogin/releases/latest', {
      headers: {
        'User-Agent': 'Cloudflare-Worker-Update-Proxy',
        'Accept': 'application/vnd.github.v3+json',
        'Authorization': `Bearer ${env.GITHUB_TOKEN}`
      }
    });
    if (!resp.ok) {
      return new Response(`GitHub API Error: ${resp.status} - ${await resp.text()}`, { status: 502 });
    }
    const data = await resp.json();
    const asset = (data.assets || []).find((a) => a.name === 'simplelogin.exe');
    if (!asset) return new Response('Release 里没有 simplelogin.exe', { status: 502 });
    assetUrl = asset.browser_download_url;
    await cache.put(
      cacheKey,
      new Response(assetUrl, {
        headers: { 'Cache-Control': 'max-age=60' }
      })
    );
  }

  const fwd = new Headers();
  for (const h of ['range', 'if-range', 'if-none-match', 'if-modified-since']) {
    const v = request.headers.get(h);
    if (v) fwd.set(h, v);
  }

  const file = await fetch(assetUrl, { headers: fwd, redirect: 'follow' });
  if (!file.ok && file.status !== 206) {
    return new Response('File not found on GitHub', { status: file.status });
  }

  // HEAD 不能照抄上游的整套响应头：GitHub 那边会带 content-encoding 之类的
  // 编码头，配 null body 会被 Workers 判成非法响应，直接 500
  if (request.method === 'HEAD') {
    // 复制而不是逐个头 set：Workers 里 content-length 之类是禁写头，set 会抛异常
    const head = new Headers(file.headers);
    head.delete('content-encoding');
    head.delete('transfer-encoding');
    head.set('Access-Control-Allow-Origin', '*');
    head.set('Content-Disposition', 'attachment; filename="simplelogin.exe"');
    return new Response(null, {
      status: file.status,
      statusText: file.statusText,
      headers: head
    });
  }

  const outHeaders = new Headers(file.headers);
  outHeaders.set('Access-Control-Allow-Origin', '*');
  outHeaders.set('Content-Disposition', 'attachment; filename="simplelogin.exe"');

  return new Response(file.body, {
    status: file.status,
    statusText: file.statusText,
    headers: outHeaders
  });
}


// ==========================================
// 5. 证书上报（POST /cert/report）与登记页（GET /cert）
// ==========================================
const CERT_PREFIX = 'cert:';
const MAX_CERTS_PER_REPORT = 8;

/**
 * 客户端检查更新时上报一次，落进 KV。
 * 只收公开字段（序列号/主体/签发者/等级/公钥/签名/时间），私钥永远不上来。
 */
async function certReport(request, env) {
  if (!env.CERTS) return json({ code: -1, message: 'KV 命名空间 CERTS 未绑定' }, 503);

  let body;
  try {
    body = await request.json();
  } catch {
    return json({ code: -1, message: '请求体不是合法 JSON' }, 400);
  }

  const certs = Array.isArray(body.certs) ? body.certs.slice(0, MAX_CERTS_PER_REPORT) : [];
  if (certs.length === 0) return json({ code: -1, message: '没有可上报的证书' }, 400);

  const now = new Date().toISOString();
  const country = (request.cf && request.cf.country) || '';
  const ua = clip(request.headers.get('user-agent'), 120);
  const app = clip(body.app, 32);
  const os = clip(body.os, 16);

  let saved = 0;
  for (const raw of certs) {
    const serial = clip(raw && raw.serial, 64);
    if (!serial) continue;

    const key = CERT_PREFIX + serial;
    let old = null;
    try {
      old = await env.CERTS.get(key, 'json');
    } catch {
      old = null;
    }

    const record = {
      serial,
      subject: clip(raw.subject, 120),
      issuer: clip(raw.issuer, 120),
      issuer_serial: clip(raw.issuer_serial, 64),
      level: normLevel(raw.level),
      kid: clip(raw.kid, 64),
      pubkey: clip(raw.pubkey, 160),
      sig: clip(raw.sig, 256),
      iat: asNumber(raw.iat),
      exp: asNumber(raw.exp),
      max_depth: asNumber(raw.max_depth),
      first_seen: (old && old.first_seen) || now,
      last_seen: now,
      seen_count: ((old && old.seen_count) || 0) + 1,
      versions: uniqPush(old && old.versions, app, 5),
      platforms: uniqPush(old && old.platforms, os, 5),
      countries: uniqPush(old && old.countries, country, 5),
      ua
    };

    await env.CERTS.put(key, JSON.stringify(record));
    saved++;
  }

  return json({ code: 0, data: { saved } });
}

/** 把 KV 里登记的证书全读出来，最近上报的排前面 */
async function readAllCerts(env) {
  const items = [];
  let cursor;
  do {
    const page = await env.CERTS.list({ prefix: CERT_PREFIX, cursor, limit: 1000 });
    const values = await Promise.all(
      page.keys.map((k) =>
        env.CERTS.get(k.name, 'json').catch(() => null)
      )
    );
    for (const v of values) {
      if (!v || !v.serial) continue;
      // 旧记录可能存的是裸数字等级，读出来顺手归一化
      v.level = normLevel(v.level);
      items.push(v);
    }
    cursor = page.list_complete ? undefined : page.cursor;
  } while (cursor);

  items.sort((a, b) => String(b.last_seen || '').localeCompare(String(a.last_seen || '')));
  return items;
}

async function certListJson(env) {
  if (!env.CERTS) return json({ code: -1, message: 'KV 命名空间 CERTS 未绑定' }, 503);
  const items = await readAllCerts(env);
  return json({ code: 0, data: { total: items.length, certs: items } });
}

async function certPage(env) {
  const htmlHeaders = {
    'Content-Type': 'text/html;charset=UTF-8',
    'Cache-Control': 'no-store'
  };

  if (!env.CERTS) {
    return new Response(renderPage([], 'KV 命名空间 CERTS 还没绑定'), {
      status: 503,
      headers: htmlHeaders
    });
  }

  let items = [];
  try {
    items = await readAllCerts(env);
  } catch (e) {
    return new Response(renderPage([], `读取 KV 失败：${e.message}`), {
      status: 500,
      headers: htmlHeaders
    });
  }

  return new Response(renderPage(items, null), { status: 200, headers: htmlHeaders });
}

/**
 * 登记页。视觉按 Cloudflare 的路子：橙色主色、近黑正文、白底 + 极细描边、
 * 容器 8px 圆角、不用投影，层次全靠 1px 线。
 */
function renderPage(items, warn) {
  const total = items.length;
  const count = (prefix) =>
    items.filter((c) => String(c.level || '').toUpperCase().startsWith(prefix)).length;
  const l3 = count('L3');
  const l2 = count('L2');
  const l1 = count('L1');
  const latest = items[0] ? formatTime(items[0].last_seen) : '—';

  const rows = items
    .map((c) => {
      const level = String(c.level || '—');
      const cls = level.toUpperCase().startsWith('L3')
        ? 'badge l3'
        : level.toUpperCase().startsWith('L2')
          ? 'badge l2'
          : 'badge l1';
      const exp = c.exp ? formatTime(new Date(c.exp * 1000).toISOString()) : '永久';
      const expired = c.exp && c.exp * 1000 < Date.now() ? ' badge-expired' : '';
      return `<tr>
        <td class="mono">${esc(c.serial)}</td>
        <td><span class="${cls}">${esc(level)}</span></td>
        <td>${esc(c.subject || '—')}</td>
        <td class="muted">${esc(c.issuer || '—')}</td>
        <td class="muted mono">${esc((c.versions || []).join(', ') || '—')}</td>
        <td class="muted">${esc(formatTime(c.first_seen))}</td>
        <td>${esc(formatTime(c.last_seen))}</td>
        <td class="num">${esc(String(c.seen_count || 0))}</td>
        <td class="muted${expired}">${esc(exp)}</td>
      </tr>`;
    })
    .join('');

  const body = warn
    ? `<div class="notice">${esc(warn)}</div>`
    : total === 0
      ? `<div class="empty">
           <p class="empty-title">还没有任何上报</p>
           <p class="muted">客户端每次检查更新时会自动上报一次，导入证书后等下一次检查即可。</p>
         </div>`
      : `<div class="toolbar">
           <input id="q" type="search" placeholder="搜索序列号 / 主体 / 签发者" autocomplete="off">
           <span class="muted" id="count">${total} 张</span>
         </div>
         <div class="table-wrap">
           <table id="tbl">
             <thead>
               <tr>
                 <th>序列号</th><th>等级</th><th>主体</th><th>签发者</th>
                 <th>客户端</th><th>首次上报</th><th>最近上报</th><th>次数</th><th>到期</th>
               </tr>
             </thead>
             <tbody>${rows}</tbody>
           </table>
         </div>`;

  const script = warn || total === 0 ? '' : `
<script>
  const q = document.getElementById('q');
  const tbl = document.getElementById('tbl');
  const count = document.getElementById('count');
  const rows = Array.from(tbl.tBodies[0].rows);
  q.addEventListener('input', () => {
    const needle = q.value.trim().toLowerCase();
    let shown = 0;
    for (const row of rows) {
      const hit = !needle || row.textContent.toLowerCase().includes(needle);
      row.style.display = hit ? '' : 'none';
      if (hit) shown++;
    }
    count.textContent = shown + ' / ${total} 张';
  });
</script>`;

  return `<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>证书登记 · SimpleLogin</title>
<style>
  :root {
    --canvas: #ffffff;
    --soft: #f7f7f5;
    --ink: #1d1d1d;
    --body: #3d3d3d;
    --muted: #6b6b6b;
    --hairline: #e3e3e0;
    --hairline-soft: #f0f0ed;
    --primary: #f6821f;
    --primary-deep: #e06f0e;
    --primary-wash: #fff3e6;
    --link: #0051c3;
    --badge-l2: #0b5fc4;
    --badge-l2-wash: #eaf2ff;
    --badge-l1: #5a6570;
    --badge-l1-wash: #f0f2f4;
  }
  @media (prefers-color-scheme: dark) {
    :root {
      --canvas: #0c0c0c;
      --soft: #151515;
      --ink: #f2f2f2;
      --body: #c7c7c7;
      --muted: #8d8d8d;
      --hairline: #262626;
      --hairline-soft: #1c1c1c;
      --primary: #ff9f45;
      --primary-deep: #f6821f;
      --primary-wash: #2a1a08;
      --link: #7db3ff;
      --badge-l2: #7db3ff;
      --badge-l2-wash: #101d2e;
      --badge-l1: #a8b2bb;
      --badge-l1-wash: #1a1d20;
    }
  }
  * { box-sizing: border-box; }
  body {
    margin: 0;
    background: var(--canvas);
    color: var(--body);
    font: 15px/1.55 -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC",
          "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
    -webkit-font-smoothing: antialiased;
  }
  .wrap { max-width: 1120px; margin: 0 auto; padding: 0 24px 64px; }
  header {
    border-bottom: 1px solid var(--hairline);
    background: var(--canvas);
  }
  .bar {
    max-width: 1120px; margin: 0 auto; padding: 14px 24px;
    display: flex; align-items: center; gap: 10px;
  }
  .mark {
    width: 22px; height: 22px; border-radius: 6px;
    background: var(--primary);
    display: inline-flex; align-items: center; justify-content: center;
    color: #fff; font-weight: 600; font-size: 12px;
  }
  .brand { color: var(--ink); font-weight: 600; letter-spacing: .01em; }
  .brand span { color: var(--muted); font-weight: 400; margin-left: 6px; }
  h1 { color: var(--ink); font-size: 30px; line-height: 1.2; margin: 40px 0 8px; font-weight: 600; }
  .sub { color: var(--muted); margin: 0 0 28px; }
  .sub a { color: var(--link); text-decoration: none; }
  .stats { display: grid; grid-template-columns: repeat(5, minmax(0, 1fr)); gap: 12px; margin-bottom: 28px; }
  .stat {
    border: 1px solid var(--hairline); border-radius: 8px; padding: 14px 16px;
    background: var(--soft);
  }
  .stat .k { color: var(--muted); font-size: 12px; letter-spacing: .04em; text-transform: uppercase; }
  .stat .v { color: var(--ink); font-size: 24px; font-weight: 600; margin-top: 4px; font-variant-numeric: tabular-nums; }
  .toolbar { display: flex; align-items: center; gap: 12px; margin-bottom: 12px; }
  input[type="search"] {
    flex: 0 0 340px; padding: 9px 12px; font: inherit; color: var(--ink);
    background: var(--canvas); border: 1px solid var(--hairline); border-radius: 6px;
    outline: none;
  }
  input[type="search"]:focus { border-color: var(--primary); }
  .table-wrap { border: 1px solid var(--hairline); border-radius: 8px; overflow: hidden; }
  table { width: 100%; border-collapse: collapse; font-size: 14px; }
  thead th {
    text-align: left; padding: 11px 14px; background: var(--soft);
    color: var(--muted); font-weight: 500; font-size: 12px; letter-spacing: .03em;
    text-transform: uppercase; border-bottom: 1px solid var(--hairline); white-space: nowrap;
  }
  tbody td { padding: 11px 14px; border-bottom: 1px solid var(--hairline-soft); color: var(--body); }
  tbody tr:last-child td { border-bottom: none; }
  tbody tr:hover td { background: var(--soft); }
  .mono { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 12.5px; }
  .muted { color: var(--muted); }
  .num { font-variant-numeric: tabular-nums; }
  .badge {
    display: inline-block; padding: 2px 8px; border-radius: 999px;
    font-size: 12px; font-weight: 600; letter-spacing: .02em;
  }
  .badge.l3 { background: var(--primary-wash); color: var(--primary-deep); }
  .badge.l2 { background: var(--badge-l2-wash); color: var(--badge-l2); }
  .badge.l1 { background: var(--badge-l1-wash); color: var(--badge-l1); }
  .badge-expired { color: #cf222e !important; }
  .notice {
    border: 1px solid var(--hairline); border-left: 3px solid var(--primary);
    border-radius: 6px; padding: 14px 16px; background: var(--soft); color: var(--body);
  }
  .empty { border: 1px dashed var(--hairline); border-radius: 8px; padding: 40px; text-align: center; }
  .empty-title { color: var(--ink); font-weight: 600; margin: 0 0 6px; }
  footer { margin-top: 32px; color: var(--muted); font-size: 13px; }
  @media (max-width: 860px) {
    .stats { grid-template-columns: repeat(2, minmax(0, 1fr)); }
    input[type="search"] { flex: 1 1 auto; }
    .table-wrap { overflow-x: auto; }
  }
</style>
</head>
<body>
<header>
  <div class="bar">
    <span class="mark">SL</span>
    <span class="brand">SimpleLogin<span>证书登记</span></span>
  </div>
</header>
<main class="wrap">
  <h1>证书登记</h1>
  <p class="sub">客户端每次检查更新时上报一次证书公开信息；这里只存序列号、主体、签发者、等级、公钥和签名，私钥始终留在本机。</p>

  <div class="stats">
    <div class="stat"><div class="k">证书总数</div><div class="v">${total}</div></div>
    <div class="stat"><div class="k">L3</div><div class="v">${l3}</div></div>
    <div class="stat"><div class="k">L2</div><div class="v">${l2}</div></div>
    <div class="stat"><div class="k">L1</div><div class="v">${l1}</div></div>
    <div class="stat"><div class="k">最近上报</div><div class="v" style="font-size:15px;padding-top:8px">${esc(latest)}</div></div>
  </div>

  ${body}

  <footer>
    数据源：Workers KV（前缀 <code class="mono">cert:</code>）· 机器可读版本见
    <a href="/cert/list.json">/cert/list.json</a>
  </footer>
</main>
${script}
</body>
</html>`;
}

function esc(value) {
  return String(value == null ? '' : value)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

// 客户端可能传 "L1" / "l1" / 1，统一成 L1 这种带前缀的大写形式。
// 页面统计（L1/L2/L3 计数）和等级标签配色都按前缀匹配，不归一化就会全部落空。
function normLevel(value) {
  if (value === null || value === undefined || value === '') return '\u2014';
  const raw = String(value).trim().toUpperCase();
  if (raw.startsWith('L')) return clip(raw, 24);
  const n = Number(raw);
  return Number.isFinite(n) && n > 0 ? `L${n}` : clip(raw, 24);
}

function clip(value, max) {
  if (value == null) return '';
  return String(value).slice(0, max);
}

function asNumber(value) {
  if (value === null || value === undefined || value === '') return null;
  const n = Number(value);
  return Number.isFinite(n) ? n : null;
}

function uniqPush(list, value, max) {
  const out = Array.isArray(list) ? list.slice() : [];
  if (value && !out.includes(value)) out.push(value);
  return out.slice(-max);
}

function formatTime(iso) {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '—';
  const p = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

// ==========================================
// 小工具
// ==========================================
function corsHeaders() {
  return {
    'Access-Control-Allow-Origin': '*',
    'Access-Control-Allow-Methods': 'GET, HEAD, OPTIONS',
    'Access-Control-Allow-Headers': '*'
  };
}

function jsonHeaders() {
  return {
    'Content-Type': 'application/json;charset=UTF-8',
    'Access-Control-Allow-Origin': '*',
    'Cache-Control': 'no-cache'
  };
}

function json(obj, status = 200) {
  return new Response(JSON.stringify(obj), { status, headers: jsonHeaders() });
}
