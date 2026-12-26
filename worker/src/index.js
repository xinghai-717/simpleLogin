/**
 * SimpleLogin 更新代理 + PCL 风格清单
 *
 * GET /last.json        -> 原样代理仓库里的 latest.json
 * GET /simple_login     -> 把 latest.json 翻译成 { code, data } 的 PCL 格式
 * GET /simplelogin.exe  -> 流式代理 GitHub Release 里的 exe（支持 Range / HEAD）
 * GET /cert/ban.json    -> 原样代理仓库里的证书黑名单 cert/ban.json
 * GET /cert/hwid.json   -> 原样代理仓库里的签发白名单 cert/hwid.json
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
