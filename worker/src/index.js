/**
 * SimpleLogin 更新代理 + PCL 风格清单
 *
 * GET /last.json        -> 原样代理仓库里的 latest.json
 * GET /simple_login     -> 把 latest.json 翻译成 { code, data } 的 PCL 格式
 * GET /simplelogin.exe  -> 流式代理 GitHub Release 里的 exe（支持 Range / HEAD）
 * GET /cert/ban.json    -> 原样代理仓库里的证书黑名单 cert/ban.json
 * GET /cert/hwid.json   -> 原样代理仓库里的签发白名单 cert/hwid.json
 * GET /notice.json      -> 客户端公告（KV 里后台发布的内容优先，仓库里的 notice/notice.json 兜底）
 * POST /cert/report     -> 客户端检查更新时上报证书公开信息，落 KV
 * GET /cert             -> 证书工具首页：签发证书 + 查验证书，都在浏览器本地做，不用登录
 * GET /cert/admin       -> 证书后台（表格 + 树状图 + 详情抽屉），登录后可见
 * GET /notice/admin     -> 公告后台（可视化编辑公告，发布到 KV），登录后可见
 * GET /notice/admin.json  -> 后台页面读当前公告板 + 历史版本（需同一个登录 Cookie）
 * POST /notice/admin.json -> 保存 / 改回仓库 / 恢复上一版（需同一个登录 Cookie）
 * POST /cert/login      -> 登录（密码 + 24 小时 HttpOnly Cookie，带限速防爆破）
 * GET /cert/logout      -> 退出登录，清 Cookie
 * GET /cert/list.json   -> 同样的数据给机器看，需要同一个登录 Cookie
 * 其他路径              -> 404
 *
 * 注意：签发/查验用的 Ed25519 和证书链规则是整段内嵌到页面里的脚本，
 * 源码在 client_ed25519.js、client_certs.js 里（只作为字符串打包，不在 Worker 里执行），
 * 规则与 tools/certchain.py 逐条对齐，改动要两边一起改。
 */
import { ED25519_SOURCE } from './client_ed25519.js';
import { CERTLIB_SOURCE } from './client_certs.js';
import { CERT_HOME_CSS, CERT_HOME_UI_JS } from './cert_home.js';
import { NOTICE_ADMIN_CSS, NOTICE_ADMIN_UI_JS } from './notice_admin.js';
import { SITE_CSS, siteBody } from './site.js';
import { newRid, reqMeta, maskIp, logInfo, logWarn, logError } from './log.js';

// 清单数据源，默认走 GitHub raw，避免 Worker 反向请求同 zone 域名
const DEFAULT_MANIFEST_URL =
  'https://raw.githubusercontent.com/xinghai-717/simpleLogin/master/latest.json';

// 证书黑名单源，同样走 GitHub raw。改黑名单就改仓库里的 cert/ban.json
const DEFAULT_BAN_URL =
  'https://raw.githubusercontent.com/xinghai-717/simpleLogin/master/cert/ban.json';

// 允许签发 L2 的电脑白名单，改仓库里的 cert/hwid.json
const DEFAULT_HWID_URL =
  'https://raw.githubusercontent.com/xinghai-717/simpleLogin/master/cert/hwid.json';

// 客户端公告源，改公告就改仓库里的 notice/notice.json
const DEFAULT_NOTICE_URL =
  'https://raw.githubusercontent.com/xinghai-717/simpleLogin/master/notice/notice.json';

// 公告在 KV 里的键：后台发布后写这里，/notice.json 优先读它（仓库里的 notice/notice.json 是兜底）
const NOTICE_BACKUP_KEY = 'notice';

// 客户端按这个 key 取包，和 shipup 的 target triple 一致
const TARGET = 'x86_64-pc-windows-msvc';

// 发布所在仓库，以及「latest/download」那种不需要 API 的直链
const RELEASE_REPO = 'xinghai-717/simpleLogin';
const RELEASE_ASSET = 'simplelogin.exe';
const RELEASE_DIRECT_URL =
  `https://github.com/${RELEASE_REPO}/releases/latest/download/${RELEASE_ASSET}`;

export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url);

    if (request.method === 'OPTIONS') {
      return new Response(null, { status: 204, headers: corsHeaders() });
    }

    const rid = newRid();
    const meta = reqMeta(request, url, rid);
    const started = Date.now();

    let res;
    try {
      res = await route(request, env, url, rid);
    } catch (e) {
      // 兜底：handler 自己没接住的异常，响应里带 request_id，方便直接拿它搜日志
      logError('unhandled_exception', e, meta);
      res = json({ code: -1, message: '服务端出错，已记录日志', request_id: rid }, 500);
    }

    const ms = Date.now() - started;
    if (res.status >= 500) {
      logWarn('request_failed', { ...meta, status: res.status, ms });
    } else {
      logInfo('request', { ...meta, status: res.status, ms });
    }

    // 出错的响应额外带上 x-request-id；正常响应不动它，免得包一层影响 exe 的流式下载
    if (res.status >= 400 && !res.headers.has('x-request-id')) {
      const headers = new Headers(res.headers);
      headers.set('x-request-id', rid);
      res = new Response(res.body, { status: res.status, statusText: res.statusText, headers });
    }
    return res;
  }
};

async function route(request, env, url, rid) {
  switch (url.pathname) {
    case '/':
    case '/index.html':
      return sitePage(env, rid);
    case '/last.json':
      return proxyManifest(env, rid);
    case '/simple_login':
      return pclManifest(env, rid);
    case '/simplelogin.exe':
      return proxyExe(request, env, rid);
    case '/cert/ban.json':
      return proxyJsonSource(env, 'BAN_SOURCE_URL', DEFAULT_BAN_URL, '黑名单', rid);
    case '/cert/hwid.json':
      return proxyJsonSource(env, 'HWID_SOURCE_URL', DEFAULT_HWID_URL, '签发白名单', rid);
    case '/notice.json':
      return noticeJson(env, rid);
    case '/notice/admin':
    case '/notice/admin/':
      return noticeAdminPage(env, request, rid);
    case '/notice/admin.json':
      if (request.method === 'POST') return noticeAdminAction(request, env, rid);
      return noticeAdminState(request, env, rid);
    case '/cert/report':
      if (request.method !== 'POST') {
        logWarn('cert_report_wrong_method', { rid, method: request.method });
        return json({ code: -1, message: '请用 POST' }, 405);
      }
      return certReport(request, env, rid);
    case '/cert/login':
      if (request.method !== 'POST') return redirectToCert();
      return certLogin(request, env, rid);
    case '/cert/logout':
      return certLogout(request, rid);
    case '/cert':
    case '/cert/':
      return certHome(env, request, rid);
    case '/cert/admin':
    case '/cert/admin/':
      return certAdminPage(env, request, rid);
    case '/cert/list.json':
      return certListJson(env, request, rid);
    default:
      logInfo('not_found', { rid, path: url.pathname, method: request.method });
      return new Response('Not Found', { status: 404 });
  }
}

// ==========================================
// 0. 官网首页（GET /）
// ==========================================
/**
 * 顺手把最新版本号印在首屏，清单拉不到就只留下载按钮，别为了官网把页面搞成 502。
 */
async function sitePage(env, rid) {
  const meta = {};
  try {
    const { text, error } = await fetchManifestText(env, rid);
    if (!error && text) {
      const manifest = JSON.parse(text);
      meta.version = manifest.version || '';
      // 更新说明是 Markdown，首行常常就是「## SimpleLogin 4.0.0」这种标题，
      // 剥掉 #/*/-> 这些前缀再取第一行，否则首屏会露出一串井号
      meta.notes = String(manifest.notes || '')
        .split('\n')
        .map((line) => line.replace(/^\s*(#{1,6}|[-*+>]+)\s*/, '').trim())
        .find((line) => line.length > 0) || '';
      meta.notes = meta.notes.slice(0, 48);
      const packages = manifest.packages || {};
      const pkg = packages[TARGET] || Object.values(packages)[0];
      meta.sha = pkg && pkg.checksum ? String(pkg.checksum).replace(/^sha256:/i, '') : '';
    }
  } catch (e) {
    logWarn('site_manifest_unavailable', { rid, error: e && e.message });
  }

  const html = `${pageHead('SimpleLogin · 校园网登录助手')}
${siteBody(meta)}
</body>
</html>`;
  return new Response(html, { status: 200, headers: htmlHeaders() });
}

// ==========================================
// 1. 原样代理 latest.json
// ==========================================
async function proxyManifest(env, rid) {
  const { text, error } = await fetchManifestText(env, rid);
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
async function pclManifest(env, rid) {
  const { text, error } = await fetchManifestText(env, rid);
  if (error) return error;

  let manifest;
  try {
    manifest = JSON.parse(text);
  } catch (e) {
    logError('manifest_parse_failed', e, { rid, bytes: text.length, head: clip(text, 200) });
    return json({ code: -1, message: `更新清单不是合法 JSON: ${e.message}` }, 502);
  }

  const packages = manifest.packages || {};
  const pkg = packages[TARGET] || Object.values(packages)[0];
  if (!manifest.version || !pkg || !pkg.url) {
    logError('manifest_incomplete', null, {
      rid,
      has_version: Boolean(manifest.version),
      targets: Object.keys(packages).slice(0, 6),
      picked: pkg ? Object.keys(pkg).slice(0, 8) : null
    });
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
async function fetchManifestText(env, rid) {
  const sourceUrl = env.SOURCE_URL || DEFAULT_MANIFEST_URL;
  const host = safeHost(sourceUrl);
  const t0 = Date.now();

  try {
    const resp = await fetch(sourceUrl, {
      // 不吃 CDN 缓存，跟着发版走
      cf: { cacheTtl: 0, cacheEverything: false },
      headers: { 'cache-control': 'no-cache' }
    });

    if (!resp.ok) {
      logError('manifest_upstream_failed', null, {
        rid,
        host,
        status: resp.status,
        body: clip(await readTextSafe(resp), 300)
      });
      return {
        error: new Response(JSON.stringify({ code: -1, message: `更新清单返回 ${resp.status}` }), {
          status: 502,
          headers: jsonHeaders()
        })
      };
    }

    const text = await resp.text();
    logInfo('manifest_fetched', { rid, host, status: resp.status, bytes: text.length, ms: Date.now() - t0 });
    return { text };
  } catch (e) {
    logError('manifest_fetch_failed', e, { rid, host, ms: Date.now() - t0 });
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
async function proxyJsonSource(env, envKey, defaultUrl, label, rid) {
  const url = env[envKey] || defaultUrl;
  const host = safeHost(url);
  try {
    const resp = await fetch(url, {
      // 这类名单要能及时生效，不吃 CDN 缓存；客户端自己有本地缓存兜底
      cf: { cacheTtl: 0, cacheEverything: false },
      headers: { 'cache-control': 'no-cache' }
    });
    if (!resp.ok) {
      logError('source_upstream_failed', null, {
        rid,
        label,
        host,
        status: resp.status,
        body: clip(await readTextSafe(resp), 300)
      });
      return json({ code: -1, message: `${label}返回 ${resp.status}` }, 502);
    }
    return new Response(await resp.text(), {
      status: 200,
      headers: jsonHeaders()
    });
  } catch (e) {
    logError('source_fetch_failed', e, { rid, label, host });
    return json({ code: -1, message: `读取${label}失败: ${e.message}` }, 502);
  }
}

// ==========================================
// 3.5 公告：GET /notice.json（KV 优先，仓库兜底）
// ==========================================
/**
 * 客户端每次启动都来问一次，所以这里必须「永远返回得出一块公告板」。
 *
 * 读取顺序（后台可视化编辑上线后改的，和最初那版相反）：
 *
 * 1. KV 里的 notice —— 在 /notice/admin 后台发布过的内容，点保存立刻生效；
 * 2. 仓库里的 notice/notice.json —— 后台还没发布过，或者后台点过「改回仓库内容」；
 * 3. 都没有：空公告板，客户端显示「暂时没有公告」，而不是弹一个报错。
 *
 * 传输失败一律 200：客户端不需要为一个公告去处理 5xx。
 */
async function noticeJson(env, rid) {
  const { board, source } = await readNoticeBoard(env, rid);
  logInfo('notice_served', {
    rid,
    source,
    count: Array.isArray(board.notices) ? board.notices.length : 0
  });
  return json(board);
}

/** 把仓库/后台各种写法收敛成 { updated, notices }；结构不对返回 null */
function normalizeBoard(parsed) {
  if (!parsed || typeof parsed !== 'object') return null;
  const noticeList = Array.isArray(parsed)
    ? parsed
    : Array.isArray(parsed.notices)
      ? parsed.notices
      : parsed.data && Array.isArray(parsed.data.notices)
        ? parsed.data.notices
        : null;
  if (!noticeList) return null;
  const board = { updated: parsed.updated || (parsed.data && parsed.data.updated) || null, notices: noticeList };
  if (parsed.admin && typeof parsed.admin === 'object') board.admin = parsed.admin;
  return board;
}

/** KV 里已发布的公告；没有或坏了解析不出来都返回 null */
async function noticeFromKv(env, rid) {
  if (!env.CERTS) return null;
  let raw = '';
  try {
    raw = await env.CERTS.get(NOTICE_BACKUP_KEY);
  } catch (e) {
    logWarn('notice_kv_read_failed', { rid, error: e && e.message });
    return null;
  }
  if (!raw) return null;
  try {
    const board = normalizeBoard(JSON.parse(raw));
    if (!board) logWarn('notice_kv_bad_shape', { rid, body: clip(raw, 160) });
    return board ? { board, raw } : null;
  } catch (e) {
    logError('notice_kv_bad_json', e, { rid, body: clip(raw, 160) });
    return null;
  }
}

/** 仓库里的初始公告；拉不到返回 null */
async function noticeFromRepo(env, rid) {
  const sourceUrl = env.NOTICE_SOURCE_URL || DEFAULT_NOTICE_URL;
  const host = safeHost(sourceUrl);
  // raw.githubusercontent 的 CDN 会缓存几分钟，带个分钟级 buster，改完一分钟内能读到
  const bust = `${sourceUrl}${sourceUrl.includes('?') ? '&' : '?'}v=${Math.floor(Date.now() / 60000)}`;

  let text = '';
  let status = 0;
  try {
    const resp = await fetch(bust, {
      cf: { cacheTtl: 0, cacheEverything: false },
      headers: { 'cache-control': 'no-cache' }
    });
    status = resp.status;
    if (resp.ok) text = await resp.text();
    else logWarn('notice_source_bad_status', { rid, host, status });
  } catch (e) {
    logError('notice_source_fetch_failed', e, { rid, host });
    return null;
  }
  if (!text) return null;

  try {
    const board = normalizeBoard(JSON.parse(text));
    if (!board) {
      logWarn('notice_source_bad_shape', { rid, host, body: clip(text, 160) });
      return null;
    }
    return { board, raw: text, host };
  } catch (e) {
    // JSON 坏了别把坏内容发给客户端
    logError('notice_source_bad_json', e, { rid, host, body: clip(text, 200) });
    return null;
  }
}

/** 按 KV → 仓库 → 空板的顺序取当前生效的公告 */
async function readNoticeBoard(env, rid) {
  const kv = await noticeFromKv(env, rid);
  if (kv) return { board: kv.board, source: 'kv' };
  const repo = await noticeFromRepo(env, rid);
  if (repo) return { board: repo.board, source: 'repo' };
  logWarn('notice_empty_board', { rid });
  return { board: { code: 0, notices: [], message: '暂无公告' }, source: 'empty' };
}

// ==========================================
// 3.6 公告后台：GET /notice/admin、/notice/admin.json
// ==========================================
/**
 * 鉴权直接复用证书后台那一套：同一个 CERT_ADMIN_PASSWORD、同一个 sl_cert_admin
 * 会话 Cookie（24 小时、HttpOnly、SameSite=Strict），登录限速也是同一份计数，
 * 所以证书后台登录过的话这里免登录。
 *
 * 内容写到 KV 的 notice 键，客户端 /notice.json 会优先读它；每次覆盖前把旧值
 * 存一份到 notice:rev:<ts>，只留最近 10 版（60 天过期），可以一键回滚。
 */
const NOTICE_MAX_ITEMS = 50;
const NOTICE_MAX_BODY_CHARS = 12000;
const NOTICE_MAX_BYTES = 256 * 1024;
const NOTICE_REVS_KEY = 'notice:revs';
const NOTICE_REV_PREFIX = 'notice:rev:';
const NOTICE_REV_LIMIT = 10;
const NOTICE_REV_TTL = 60 * 86400;

async function noticeAdminPage(env, request, rid) {
  const ip = clientIp(request);
  if (!env.CERT_ADMIN_PASSWORD) {
    logWarn('notice_admin_not_configured', { rid, ip: maskIp(ip) });
    return new Response(
      renderNotice('公告后台还没配置', [
        'Worker 缺少环境变量 CERT_ADMIN_PASSWORD。',
        '这个后台和证书后台共用同一个密码，先在 Cloudflare 的 Workers 设置里配好它再回来。'
      ]),
      { status: 503, headers: htmlHeaders() }
    );
  }

  const exp = await verifySession(request, env);
  if (!exp) {
    const state = await readLoginState(env, ip);
    const now = Date.now();
    const lockedFor = state.locked_until && state.locked_until > now ? Math.ceil((state.locked_until - now) / 1000) : 0;
    logInfo('notice_admin_need_login', { rid, ip: maskIp(ip), locked: Boolean(lockedFor) });
    return new Response(
      renderLogin({
        next: '/notice/admin',
        scope: 'notice',
        lockedFor,
        attemptsLeft: Math.max(0, LOGIN_MAX_FAILS - (state.fails || 0))
      }),
      { status: 200, headers: htmlHeaders() }
    );
  }

  const data = await noticeAdminData(env, rid);
  const hoursLeft = Math.max(1, Math.round((exp * 1000 - Date.now()) / 3600000));
  logInfo('notice_admin_page', { rid, ip: maskIp(ip), source: data.source, count: data.board.notices.length });
  return new Response(renderNoticeAdmin(data, hoursLeft, maskIp(ip)), { status: 200, headers: htmlHeaders() });
}

/** 后台页面要用的状态：生效来源、当前公告板、上次发布时间、可回滚的历史 */
async function noticeAdminData(env, rid) {
  const kv = await noticeFromKv(env, rid);
  const revisions = await readNoticeRevisions(env, rid);
  let board = { notices: [] };
  let source = 'empty';
  if (kv) {
    board = kv.board;
    source = 'kv';
  } else {
    const repo = await noticeFromRepo(env, rid);
    if (repo) {
      board = repo.board;
      source = 'repo';
    }
  }
  const savedAt = board.admin && typeof board.admin.saved_at === 'number' ? board.admin.saved_at : 0;
  return {
    source,
    board,
    saved_at: savedAt,
    revisions,
    limits: { notices: NOTICE_MAX_ITEMS, body: NOTICE_MAX_BODY_CHARS }
  };
}

async function readNoticeRevisions(env, rid) {
  if (!env.CERTS) return [];
  try {
    const revs = await env.CERTS.get(NOTICE_REVS_KEY, 'json');
    return Array.isArray(revs) ? revs.filter((x) => typeof x === 'number') : [];
  } catch (e) {
    logWarn('notice_revs_read_failed', { rid, error: e && e.message });
    return [];
  }
}

/** 覆盖前把旧内容存一版，只留最近 10 版 */
async function pushNoticeRevision(env, raw, rid) {
  if (!env.CERTS || !raw) return;
  try {
    const ts = Date.now();
    const prev = await readNoticeRevisions(env, rid);
    const all = [ts].concat(prev.filter((x) => x !== ts));
    const keep = all.slice(0, NOTICE_REV_LIMIT);
    await env.CERTS.put(NOTICE_REV_PREFIX + ts, raw, { expirationTtl: NOTICE_REV_TTL });
    for (const old of all.slice(NOTICE_REV_LIMIT)) {
      await env.CERTS.delete(NOTICE_REV_PREFIX + old);
    }
    await env.CERTS.put(NOTICE_REVS_KEY, JSON.stringify(keep));
  } catch (e) {
    // 历史存不下不该挡住发布
    logWarn('notice_rev_push_failed', { rid, error: e && e.message });
  }
}

/** 前台提交的 JSON 校验 + 规整，返回 { ok, board } 或 { ok:false, error } */
function buildNoticeBoard(payload) {
  const rawList = payload && Array.isArray(payload.notices) ? payload.notices : null;
  if (!rawList) return { ok: false, error: '提交的数据里没有 notices 数组' };
  if (!rawList.length) return { ok: false, error: '至少要留一条公告，全删了就直接点「改回仓库内容」' };
  if (rawList.length > NOTICE_MAX_ITEMS) return { ok: false, error: `公告最多 ${NOTICE_MAX_ITEMS} 条` };

  const notices = [];
  const seen = new Set();
  for (let i = 0; i < rawList.length; i++) {
    const item = rawList[i];
    const at = `第 ${i + 1} 条`;
    if (!item || typeof item !== 'object') return { ok: false, error: `${at}格式不对` };

    const title = clip(String(item.title || '').trim(), 120);
    if (!title) return { ok: false, error: `${at}还没写标题` };

    const levelRaw = String(item.level || 'info').toLowerCase();
    if (['info', 'warn', 'critical'].indexOf(levelRaw) < 0) {
      return { ok: false, error: `${at}的等级只能是 info / warn / critical` };
    }

    let id = clip(String(item.id || '').trim(), 64);
    if (id && !/^[A-Za-z0-9._:-]+$/.test(id)) {
      return { ok: false, error: `${at}的 id 只能用字母、数字和 . _ : -` };
    }
    if (!id) id = `auto-${new Date().toISOString().slice(0, 10).replace(/-/g, '')}-${i + 1}`;
    if (seen.has(id)) return { ok: false, error: `${at}的 id 和前面重复了：${id}` };
    seen.add(id);

    let time = String(item.time || '').trim();
    if (time && Number.isNaN(Date.parse(time))) {
      return { ok: false, error: `${at}的时间看不懂，浏览器里的时间控件应该会给出标准格式` };
    }
    if (time) time = new Date(time).toISOString();

    const body = clip(String(item.body || ''), NOTICE_MAX_BODY_CHARS);

    const link = String(item.link || '').trim();
    if (link && !/^https?:\/\/\S+$/i.test(link)) {
      return { ok: false, error: `${at}的链接要 http:// 或 https:// 开头` };
    }

    notices.push({
      id,
      title,
      level: levelRaw,
      time: time || '',
      body,
      link,
      link_text: link ? clip(String(item.link_text || '查看详情').trim() || '查看详情', 40) : '',
      popup: Boolean(item.popup)
    });
  }

  const board = {
    updated: new Date().toISOString(),
    notices,
    admin: { saved_at: Date.now(), count: notices.length, source: 'notice-admin' }
  };
  const size = JSON.stringify(board).length;
  if (size > NOTICE_MAX_BYTES) {
    return { ok: false, error: `总长度 ${Math.round(size / 1024)} KB 超了上限 ${NOTICE_MAX_BYTES / 1024} KB，精简一下正文` };
  }
  return { ok: true, board };
}

/** POST /notice/admin.json：save / reset / restore，都要登录态 */
async function noticeAdminAction(request, env, rid) {
  const exp = await verifySession(request, env);
  if (!exp) {
    logWarn('notice_admin_action_unauthorized', { rid, ip: maskIp(clientIp(request)) });
    return json({ code: -1, message: '登录已过期，刷新页面重新登录' }, 401);
  }
  // 同一站点的表单发不出这个头，等于顺手挡掉跨站伪造请求
  if (request.headers.get('x-fetch') !== '1') {
    logWarn('notice_admin_action_bad_header', { rid });
    return json({ code: -1, message: '缺少 x-fetch 头，请用后台页面操作' }, 403);
  }

  let payload;
  try {
    payload = await request.json();
  } catch (e) {
    logWarn('notice_admin_action_bad_json', { rid, error: e && e.message });
    return json({ code: -1, message: '请求体不是合法 JSON' }, 400);
  }

  const action = String((payload && payload.action) || 'save');

  if (action === 'save') {
    const built = buildNoticeBoard(payload);
    if (!built.ok) {
      logWarn('notice_admin_invalid', { rid, error: built.error });
      return json({ code: -1, message: built.error }, 400);
    }
    const prev = await env.CERTS.get(NOTICE_BACKUP_KEY);
    await env.CERTS.put(NOTICE_BACKUP_KEY, JSON.stringify(built.board));
    if (prev) await pushNoticeRevision(env, prev, rid);
    logInfo('notice_admin_saved', {
      rid,
      count: built.board.notices.length,
      bytes: JSON.stringify(built.board).length,
      ip: maskIp(clientIp(request))
    });
    return json({ code: 0, message: '已发布', data: await noticeAdminData(env, rid) });
  }

  if (action === 'reset') {
    const prev = await env.CERTS.get(NOTICE_BACKUP_KEY);
    await env.CERTS.delete(NOTICE_BACKUP_KEY);
    if (prev) await pushNoticeRevision(env, prev, rid);
    logInfo('notice_admin_reset', { rid, had: Boolean(prev), ip: maskIp(clientIp(request)) });
    const data = await noticeAdminData(env, rid);
    return json({ code: 0, message: '已改回仓库内容', data });
  }

  if (action === 'restore') {
    const ts = Number(payload && payload.ts);
    if (!Number.isFinite(ts) || ts <= 0) {
      logWarn('notice_admin_restore_bad_ts', { rid, ts: payload && payload.ts });
      return json({ code: -1, message: '没指定要恢复哪一版' }, 400);
    }
    const raw = await env.CERTS.get(NOTICE_REV_PREFIX + ts);
    if (!raw) {
      logWarn('notice_admin_restore_missing', { rid, ts });
      return json({ code: -1, message: '那一版找不到了，历史只留最近 10 版（60 天过期）' }, 404);
    }
    const board = normalizeBoard(JSON.parse(raw));
    if (!board) {
      logError('notice_admin_restore_bad_shape', new Error('历史版本结构不对'), { rid, ts });
      return json({ code: -1, message: '那一版的内容已经坏了，恢复不了' }, 422);
    }
    const prev = await env.CERTS.get(NOTICE_BACKUP_KEY);
    await env.CERTS.put(NOTICE_BACKUP_KEY, raw);
    if (prev && prev !== raw) await pushNoticeRevision(env, prev, rid);
    logInfo('notice_admin_restore', { rid, ts, count: board.notices.length, ip: maskIp(clientIp(request)) });
    return json({ code: 0, message: '已恢复', data: await noticeAdminData(env, rid) });
  }

  logWarn('notice_admin_unknown_action', { rid, action });
  return json({ code: -1, message: `不认识的操作：${clip(action, 32)}` }, 400);
}

/** GET /notice/admin.json：后台页面刷新时用，和 POST 同一套登录态 */
async function noticeAdminState(request, env, rid) {
  const exp = await verifySession(request, env);
  if (!exp) return json({ code: -1, message: '登录已过期' }, 401);
  const data = await noticeAdminData(env, rid);
  return json({ code: 0, data: { ...data, hours_left: Math.max(1, Math.round((exp * 1000 - Date.now()) / 3600000)) } });
}

/** 后台页面骨架：数据走 window.__NOTICE__，前端逻辑在 notice_admin.js 里 */
function renderNoticeAdmin(data, hoursLeft, ipText) {
  const payload = JSON.stringify({
    source: data.source,
    board: data.board,
    saved_at: data.saved_at,
    revisions: data.revisions,
    limits: data.limits
  }).replace(/</g, '\\u003c');
  const savedHint = data.saved_at
    ? `上次发布 <b>${esc(formatTime(new Date(data.saved_at).toISOString()))} UTC</b>，当前 ${data.board.notices.length} 条`
    : '';
  const sourceTagText = data.source === 'kv' ? 'KV 已接管' : data.source === 'repo' ? '仓库文件' : '空公告板';
  const sourceTagClass = data.source === 'kv' ? 'badge l3' : 'badge l1';

  return `${pageHead('公告后台 · SimpleLogin')}
<header>
  <div class="bar notice-bar">
    <span class="mark">SL</span>
    <span class="brand">SimpleLogin<span>公告后台</span></span>
    <div class="bar-right">
      <span class="session">会话剩 ${hoursLeft} 小时${ipText ? ` · ${esc(ipText)}` : ''}</span>
      <a class="ghost-btn" href="/notice.json" target="_blank" rel="noreferrer">客户端看到的</a>
      <a class="ghost-btn" href="/cert/admin">证书后台</a>
      <a class="ghost-btn" href="/cert/logout" title="退出后证书后台也会一起退出">退出登录</a>
    </div>
  </div>
</header>
<main class="wrap" id="notice-main">
  <h1>公告后台 <span id="n-source-tag" class="${sourceTagClass}">${esc(sourceTagText)}</span></h1>
  <p class="sub">
    改完点「保存并发布」，内容写进 Workers KV，客户端下次启动自动拉到新的；
    不发布就点「改回仓库内容」，客户端立刻读回仓库里的 notice/notice.json。
    发布时间、等级、正文都按客户端的渲染规则来预览。
  </p>
  <p class="saved-hint" id="n-savedat">${savedHint}</p>
  <div id="n-banner"></div>
  <div class="toolbar">
    <button class="tbtn primary" id="n-save" type="button">保存并发布</button>
    <button class="tbtn" id="n-add" type="button">＋ 新增公告</button>
    <span class="state" id="n-state"><span class="pip"></span>读取中…</span>
    <span class="spacer"></span>
    <button class="tbtn" id="n-rev" type="button">恢复上一版</button>
    <button class="tbtn" id="n-reset" type="button">改回仓库内容</button>
    <button class="tbtn" id="n-export" type="button">导出 JSON</button>
    <button class="tbtn" id="n-import-btn" type="button">导入 JSON</button>
    <input class="file-pick" id="n-import-file" type="file" accept="application/json,.json">
  </div>
  <div id="n-list"></div>
  <div id="n-toast" class="toast"></div>
</main>
<script>window.__NOTICE__ = ${payload};</script>
<script>${NOTICE_ADMIN_UI_JS}</script>
</body>
</html>`;
}

// ==========================================
// 4. 流式代理 simplelogin.exe
// ==========================================
async function proxyExe(request, env, rid) {
  const cache = caches.default;
  // 不能拿原请求构造：Cache API 只认 GET，HEAD 请求传给 cache.match/put 会直接抛异常
  const cacheKey = new Request('https://simplelogin.wrh6.qzz.io/__release-lookup');

  const fwd = new Headers();
  for (const h of ['range', 'if-range', 'if-none-match', 'if-modified-since']) {
    const v = request.headers.get(h);
    if (v) fwd.set(h, v);
  }

  // 先打直链：公开仓库的 releases/latest/download/<asset> 不需要 token，
  // 也不吃 API 速率限制。之前只走 API，token 一过期整条下载链就 401 挂掉。
  let assetUrl = RELEASE_DIRECT_URL;
  let file = await fetch(assetUrl, { headers: fwd, redirect: 'follow' });
  if (!file.ok && file.status !== 206) {
    logWarn('release_direct_failed', {
      rid,
      status: file.status,
      host: safeHost(assetUrl),
      fallback: 'github_api'
    });
    assetUrl = '';
  }

  // 直链不通（私有仓库/资产改名）再回落到 API 解析真实地址，结果缓存一分钟
  if (!assetUrl) {
    let cached = await cache.match(cacheKey);
    if (cached) {
      assetUrl = await cached.text();
    } else {
      const resp = await fetch(`https://api.github.com/repos/${RELEASE_REPO}/releases/latest`, {
        headers: {
          'User-Agent': 'Cloudflare-Worker-Update-Proxy',
          'Accept': 'application/vnd.github.v3+json',
          'Authorization': `Bearer ${env.GITHUB_TOKEN}`
        }
      });
      if (!resp.ok) {
        const body = await readTextSafe(resp);
        logError('release_api_failed', null, {
          rid,
          status: resp.status,
          has_token: Boolean(env.GITHUB_TOKEN),
          body: clip(body, 300)
        });
        return new Response(`GitHub API Error: ${resp.status} - ${body}`, { status: 502 });
      }
      const data = await resp.json();
      const asset = (data.assets || []).find((a) => a.name === RELEASE_ASSET);
      if (!asset) {
        logError('release_asset_missing', null, {
          rid,
          tag: data.tag_name,
          assets: (data.assets || []).map((a) => a.name).slice(0, 8)
        });
        return new Response('Release 里没有 simplelogin.exe', { status: 502 });
      }
      assetUrl = asset.browser_download_url;
      await cache.put(
        cacheKey,
        new Response(assetUrl, {
          headers: { 'Cache-Control': 'max-age=60' }
        })
      );
    }
  }

  file = await fetch(assetUrl, { headers: fwd, redirect: 'follow' });
  if (!file.ok && file.status !== 206) {
    logError('release_download_failed', null, {
      rid,
      status: file.status,
      host: safeHost(assetUrl),
      range: request.headers.get('range'),
      if_range: request.headers.get('if-range')
    });
    return new Response('File not found on GitHub', { status: file.status });
  }
  logInfo('release_stream', {
    rid,
    status: file.status,
    bytes: file.headers.get('content-length'),
    range: request.headers.get('range'),
    method: request.method
  });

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
async function certReport(request, env, rid) {
  if (!env.CERTS) {
    logError('cert_report_no_kv', null, { rid, bindings: Object.keys(env || {}) });
    return json({ code: -1, message: 'KV 命名空间 CERTS 未绑定' }, 503);
  }

  let body;
  try {
    body = await request.json();
  } catch (e) {
    logWarn('cert_report_bad_json', {
      rid,
      content_type: request.headers.get('content-type'),
      length: request.headers.get('content-length'),
      ua: clip(request.headers.get('user-agent'), 80),
      error: e.message
    });
    return json({ code: -1, message: '请求体不是合法 JSON' }, 400);
  }

  const certs = Array.isArray(body.certs) ? body.certs.slice(0, MAX_CERTS_PER_REPORT) : [];
  if (certs.length === 0) {
    logWarn('cert_report_empty', {
      rid,
      body_keys: Object.keys(body || {}).slice(0, 8),
      certs_type: typeof body.certs
    });
    return json({ code: -1, message: '没有可上报的证书' }, 400);
  }

  const now = new Date().toISOString();
  const country = (request.cf && request.cf.country) || '';
  const ua = clip(request.headers.get('user-agent'), 120);
  const app = clip(body.app, 32);
  const os = clip(body.os, 16);

  let saved = 0;
  let failed = 0;
  for (const raw of certs) {
    const serial = clip(raw && raw.serial, 64);
    if (!serial) {
      logWarn('cert_report_skip_no_serial', { rid, keys: raw ? Object.keys(raw).slice(0, 8) : null });
      continue;
    }

    const key = CERT_PREFIX + serial;
    let old = null;
    try {
      old = await env.CERTS.get(key, 'json');
    } catch (e) {
      // 读旧记录失败不影响这次写入，但要让日志能看出是 KV 的问题
      logWarn('cert_kv_get_failed', { rid, key, error: e && e.message });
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

    try {
      await env.CERTS.put(key, JSON.stringify(record));
      saved++;
    } catch (e) {
      failed++;
      logError('cert_kv_put_failed', e, {
        rid,
        key,
        serial,
        level: record.level,
        seen_count: record.seen_count,
        bytes: JSON.stringify(record).length
      });
    }
  }

  if (saved === 0 && failed > 0) {
    logError('cert_report_all_failed', null, { rid, failed, app, os });
    return json({ code: -1, message: '写入 KV 全部失败，详情见 Worker 日志', saved: 0, failed }, 500);
  }

  logInfo('cert_report_done', { rid, saved, failed, app, os, country, total: certs.length });
  return json({ code: 0, data: { saved, failed } });
}

/** 把 KV 里登记的证书全读出来，最近上报的排前面 */
async function readAllCerts(env, rid) {
  const items = [];
  let cursor;
  let failed = 0;
  do {
    const page = await env.CERTS.list({ prefix: CERT_PREFIX, cursor, limit: 1000 });
    const values = await Promise.all(
      page.keys.map((k) =>
        env.CERTS.get(k.name, 'json').catch((e) => {
          failed++;
          logWarn('cert_kv_get_failed', { rid, key: k.name, error: e && e.message });
          return null;
        })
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

  if (failed > 0) logWarn('cert_list_partial', { rid, failed, total: items.length });
  items.sort((a, b) => String(b.last_seen || '').localeCompare(String(a.last_seen || '')));
  return items;
}

// ==========================================
// 5.1 登记页登录：密码 + 24 小时 HttpOnly Cookie + 限速防爆破
// ==========================================
const SESSION_COOKIE = 'sl_cert_admin';
const SESSION_TTL = 24 * 60 * 60; // 秒，会话最长 24 小时，过期必须重新登录
const LOGIN_MAX_FAILS = 5; // 窗口内允许的失败次数
const LOGIN_WINDOW = 10 * 60 * 1000; // 失败计数窗口 10 分钟
const LOGIN_LOCK_STEPS = [60, 300, 900, 3600]; // 触发后锁定时长阶梯（秒）
const LOGIN_PREFIX = 'rl:login:';

async function certListJson(env, request, rid) {
  if (!env.CERTS) {
    logError('cert_list_no_kv', null, { rid });
    return json({ code: -1, message: 'KV 命名空间 CERTS 未绑定' }, 503);
  }
  const session = await verifySession(request, env);
  if (!session) {
    logWarn('cert_list_unauthorized', { rid, has_cookie: Boolean(readCookie(request, SESSION_COOKIE)) });
    return json({ code: -1, message: '登录后才能读取，请先访问 /cert/admin' }, 401);
  }
  const items = await readAllCerts(env, rid);
  return json({ code: 0, data: { total: items.length, certs: items } });
}

async function certHome(env, request, rid) {
  const session = await verifySession(request, env);
  const hoursLeft = session ? Math.max(0, Math.round((session * 1000 - Date.now()) / 3600000)) : 0;
  const adminReady = Boolean(env.CERTS && env.CERT_ADMIN_PASSWORD);
  return new Response(renderCertHome({ session: Boolean(session), hoursLeft, adminReady }), {
    status: 200,
    headers: htmlHeaders()
  });
}

async function certAdminPage(env, request, rid) {
  const headers = htmlHeaders();

  if (!env.CERTS) {
    logError('cert_admin_no_kv', null, { rid });
    return new Response(
      renderNotice(
        '存储还没就绪',
        [
          'Worker 没拿到 KV 绑定，上报和登记都不可用。',
          '到 Cloudflare 面板 Storage & Databases → KV 建一个命名空间，把 ID 填进 worker/wrangler.toml 的 [[kv_namespaces]]，推一次 master 就会自动部署。'
        ]
      ),
      { status: 503, headers }
    );
  }

  if (!env.CERT_ADMIN_PASSWORD) {
    logError('cert_admin_no_password', null, { rid });
    return new Response(
      renderNotice(
        '还没设置访问密码',
        [
          '登记页现在要求登录才显示数据，但 Worker 还没有密码。',
          '到 Cloudflare 面板 Workers → simplelogin → Settings → Variables and Secrets，新增一个 Secret：名称 CERT_ADMIN_PASSWORD，值就是你想用的登录密码（另可选 CERT_ADMIN_USER，默认 admin）。',
          '保存后立刻生效，不用重新部署。'
        ]
      ),
      { status: 503, headers }
    );
  }

  const session = await verifySession(request, env);
  if (!session) {
    return new Response(
      renderLogin({ error: null, lockedFor: 0, attemptsLeft: LOGIN_MAX_FAILS, next: '/cert/admin' }),
      { status: 200, headers }
    );
  }

  let items = [];
  let warn = null;
  try {
    items = await readAllCerts(env, rid);
  } catch (e) {
    // 页面照常渲染，只是顶部挂一条提示，具体原因进日志
    logError('cert_page_read_failed', e, { rid });
    warn = `读取 KV 失败：${e.message}`;
  }

  const hoursLeft = Math.max(0, Math.round((session * 1000 - Date.now()) / 3600000));
  return new Response(renderPage(items, { warn, hoursLeft }), { status: 200, headers });
}

async function certLogin(request, env, rid) {
  const headers = htmlHeaders();

  if (!env.CERT_ADMIN_PASSWORD) {
    logError('login_not_configured', null, { rid });
    return new Response(renderNotice('还没设置访问密码', ['CERT_ADMIN_PASSWORD 未配置，先加这个 Secret。']), {
      status: 503,
      headers
    });
  }

  const ip = clientIp(request);
  const now = Date.now();
  const state = await readLoginState(env, ip);
  const form = await readLoginBody(request);
  const target = safeNext(form.next || '/cert/admin');

  if (state.locked_until > now) {
    const lockedFor = Math.ceil((state.locked_until - now) / 1000);
    logWarn('login_locked', {
      rid,
      ip: maskIp(ip),
      locked_for: lockedFor,
      lock_level: state.lock_level
    });
    return new Response(renderLogin({ error: '尝试次数过多，暂时锁定', lockedFor, attemptsLeft: 0, next: target }), {
      status: 429,
      headers: { ...headers, 'Retry-After': String(lockedFor) }
    });
  }

  const expectedUser = String(env.CERT_ADMIN_USER || 'admin').trim();
  const userOk = timingSafeEqual(
    await hmacHex('simplelogin|cert-user', String(form.user || '').trim().toLowerCase()),
    await hmacHex('simplelogin|cert-user', expectedUser.toLowerCase())
  );
  const passOk = timingSafeEqual(
    await hmacHex('simplelogin|cert-pass', String(form.password || '')),
    await hmacHex('simplelogin|cert-pass', env.CERT_ADMIN_PASSWORD)
  );

  if (!(userOk && passOk)) {
    // 失败也拖一下：爆破脚本的成本直接翻倍
    await sleep(260);
    const next = nextLockState(state, now);
    await writeLoginState(env, ip, next);
    const lockedFor = next.locked_until > Date.now() ? Math.ceil((next.locked_until - Date.now()) / 1000) : 0;
    logWarn('login_failed', {
      rid,
      ip: maskIp(ip),
      user: clip(form.user, 32),
      user_ok: userOk,
      pass_ok: passOk,
      has_password_field: Boolean(form.password),
      fails: next.fails,
      locked_for: lockedFor,
      ajax: Boolean(form.ajax)
    });
    if (form.ajax) {
      return json(
        { code: -1, message: lockedFor ? '尝试次数过多，暂时锁定' : '账号或密码不对', locked_for: lockedFor },
        lockedFor ? 429 : 401
      );
    }
    return new Response(
      renderLogin({
        error: lockedFor ? '尝试次数过多，暂时锁定' : '账号或密码不对',
        lockedFor,
        attemptsLeft: Math.max(0, LOGIN_MAX_FAILS - (next.fails || 0)),
        next: target
      }),
      { status: lockedFor ? 429 : 401, headers }
    );
  }

  await writeLoginState(env, ip, { fails: 0, first_at: now, lock_level: 0, locked_until: 0 });
  const token = await issueSession(env);
  logInfo('login_ok', { rid, ip: maskIp(ip), user: clip(form.user, 32), next: target });

  if (form.ajax) {
    return new Response(JSON.stringify({ code: 0, data: { expires_in: SESSION_TTL, next: target } }), {
      status: 200,
      headers: { ...jsonHeaders(), 'Set-Cookie': sessionCookie(token) }
    });
  }
  return new Response(null, {
    status: 303,
    headers: { Location: target, 'Set-Cookie': sessionCookie(token), 'Cache-Control': 'no-store' }
  });
}

function certLogout(request, rid) {
  logInfo('logout', {
    rid,
    ip: maskIp(request.headers.get('cf-connecting-ip') || request.headers.get('x-forwarded-for'))
  });
  return new Response(null, {
    status: 303,
    headers: {
      Location: '/cert',
      'Set-Cookie': `${SESSION_COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0`,
      'Cache-Control': 'no-store'
    }
  });
}

function sessionCookie(token) {
  return `${SESSION_COOKIE}=${token}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=${SESSION_TTL}`;
}

function sessionKey(env) {
  return `simplelogin|cert-session|v1|${env.CERT_ADMIN_PASSWORD}`;
}

/** 签发 24 小时会话令牌：<过期秒>.<HMAC 十六进制> */
async function issueSession(env) {
  const exp = Math.floor(Date.now() / 1000) + SESSION_TTL;
  const sig = await hmacHex(sessionKey(env), `v1:${exp}`);
  return `${exp}.${sig}`;
}

/** 校验 Cookie，返回过期时间（秒），无效返回 null */
async function verifySession(request, env) {
  if (!env.CERT_ADMIN_PASSWORD) return null;
  const token = readCookie(request, SESSION_COOKIE);
  if (!token) return null;
  const dot = token.indexOf('.');
  if (dot <= 0) return null;
  const exp = Number(token.slice(0, dot));
  const sig = token.slice(dot + 1);
  if (!Number.isFinite(exp) || exp * 1000 <= Date.now()) return null;
  const want = await hmacHex(sessionKey(env), `v1:${exp}`);
  return timingSafeEqual(want, sig) ? exp : null;
}

function readCookie(request, name) {
  const raw = request.headers.get('cookie') || '';
  for (const part of raw.split(';')) {
    const eq = part.indexOf('=');
    if (eq < 0) continue;
    if (part.slice(0, eq).trim() === name) return decodeURIComponent(part.slice(eq + 1).trim());
  }
  return null;
}

/** 定长比较，避免按字符提前返回泄露前缀信息 */
function timingSafeEqual(a, b) {
  if (typeof a !== 'string' || typeof b !== 'string' || a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return diff === 0;
}

async function hmacHex(keyText, message) {
  const enc = new TextEncoder();
  const key = await crypto.subtle.importKey(
    'raw',
    enc.encode(keyText),
    { name: 'HMAC', hash: 'SHA-256' },
    false,
    ['sign']
  );
  const sig = await crypto.subtle.sign('HMAC', key, enc.encode(message));
  return Array.from(new Uint8Array(sig))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');
}

function clientIp(request) {
  return (
    request.headers.get('cf-connecting-ip') ||
    request.headers.get('x-forwarded-for') ||
    '0.0.0.0'
  ).split(',')[0].trim();
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function readLoginState(env, ip) {
  const empty = { fails: 0, first_at: 0, lock_level: 0, locked_until: 0 };
  if (!env.CERTS || !ip) return empty;
  try {
    const v = await env.CERTS.get(LOGIN_PREFIX + ip, 'json');
    return v && typeof v === 'object' ? { ...empty, ...v } : empty;
  } catch {
    return empty;
  }
}

async function writeLoginState(env, ip, state) {
  if (!env.CERTS || !ip) return;
  try {
    await env.CERTS.put(LOGIN_PREFIX + ip, JSON.stringify(state), { expirationTtl: 86400 });
  } catch {
    /* 写失败不阻断登录流程 */
  }
}

/** 失败计数推进 + 阶梯锁定 */
function nextLockState(state, now) {
  let { fails, first_at, lock_level } = state;
  if (!first_at || now - first_at > LOGIN_WINDOW) {
    first_at = now;
    fails = 0;
  }
  fails += 1;
  let locked_until = 0;
  if (fails > LOGIN_MAX_FAILS) {
    const step = LOGIN_LOCK_STEPS[Math.min(lock_level, LOGIN_LOCK_STEPS.length - 1)];
    locked_until = now + step * 1000;
    lock_level = Math.min(lock_level + 1, LOGIN_LOCK_STEPS.length);
    fails = 0;
    first_at = now;
  }
  return { fails, first_at, lock_level, locked_until };
}

async function readLoginBody(request) {
  const type = (request.headers.get('content-type') || '').toLowerCase();
  const ajax = type.includes('application/json') || request.headers.get('x-fetch') === '1';
  if (type.includes('application/json')) {
    try {
      const body = await request.json();
      return { user: body.user, password: body.password, next: body.next, ajax: true };
    } catch {
      return { ajax: true };
    }
  }
  try {
    const form = await request.formData();
    return { user: form.get('user'), password: form.get('password'), next: form.get('next'), ajax };
  } catch {
    return { ajax };
  }
}

/** 登录后只允许跳回本站路径，避免被拿来做开放重定向 */
function safeNext(next) {
  const raw = String(next || '').trim();
  if (!raw.startsWith('/') || raw.startsWith('//') || raw.includes('\\')) return '/cert/admin';
  return raw;
}

function htmlHeaders() {
  return {
    'Content-Type': 'text/html;charset=UTF-8',
    'Cache-Control': 'no-store',
    // 登记页只该被自己嵌，顺便挡掉 Referer 外泄
    'X-Frame-Options': 'DENY',
    'X-Content-Type-Options': 'nosniff',
    'Referrer-Policy': 'no-referrer'
  };
}

function redirectToCert() {
  return new Response(null, { status: 303, headers: { Location: '/cert/admin', 'Cache-Control': 'no-store' } });
}

// ==========================================
// 5.2 页面骨架与样式（Cloudflare 风格，登录页和登记页共用）
// ==========================================
function pageCss() {
  return `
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
    --danger: #cf222e;
    --danger-wash: #fdecea;
    --badge-l2: #0b5fc4;
    --badge-l2-wash: #eaf2ff;
    --badge-l1: #5a6570;
    --badge-l1-wash: #f0f2f4;
    --ease: cubic-bezier(.16, 1, .3, 1);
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
      --danger: #ff7b72;
      --danger-wash: #2a1414;
      --badge-l2: #7db3ff;
      --badge-l2-wash: #101d2e;
      --badge-l1: #a8b2bb;
      --badge-l1-wash: #1a1d20;
    }
  }
  * { box-sizing: border-box; }
  /* 固定预留滚动条槽位：抽屉锁滚动时页面不会左右跳一下 */
  html { scrollbar-gutter: stable; }
  body.drawer-open { overflow: hidden; }
  body {
    margin: 0;
    background: var(--canvas);
    color: var(--body);
    font: 15px/1.55 -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC",
          "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
    -webkit-font-smoothing: antialiased;
  }
  a { color: var(--link); text-decoration: none; }
  .wrap { max-width: 1180px; margin: 0 auto; padding: 0 24px 64px; }
  header { border-bottom: 1px solid var(--hairline); background: var(--canvas); }
  .bar {
    max-width: 1180px; margin: 0 auto; padding: 14px 24px;
    display: flex; align-items: center; gap: 10px; flex-wrap: nowrap;
    min-width: 0;
  }
  .mark {
    width: 22px; height: 22px; border-radius: 6px;
    background: var(--primary);
    display: inline-flex; align-items: center; justify-content: center;
    color: #fff; font-weight: 600; font-size: 12px;
  }
  .brand { color: var(--ink); font-weight: 600; letter-spacing: .01em; }
  .brand span { color: var(--muted); font-weight: 400; margin-left: 6px; }
  .bar-right { margin-left: auto; display: flex; align-items: center; gap: 14px; flex: 0 0 auto; }
  .session { color: var(--muted); font-size: 13px; white-space: nowrap; }
  .brand { white-space: nowrap; }
  .ghost-btn {
    border: 1px solid var(--hairline); background: var(--canvas); color: var(--body);
    border-radius: 6px; padding: 6px 12px; font: inherit; font-size: 13px; cursor: pointer;
    white-space: nowrap;
    transition: border-color .16s ease, color .16s ease, background .16s ease;
  }
  .ghost-btn:hover { border-color: var(--primary); color: var(--ink); }
  h1 { color: var(--ink); font-size: 30px; line-height: 1.2; margin: 40px 0 8px; font-weight: 600; }
  .sub { color: var(--muted); margin: 0 0 28px; max-width: 860px; }
  .sub a { color: var(--link); }
  .muted { color: var(--muted); }
  .mono { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 12.5px; }
  .num { font-variant-numeric: tabular-nums; }
  .badge {
    display: inline-block; padding: 2px 8px; border-radius: 999px;
    font-size: 12px; font-weight: 600; letter-spacing: .02em;
  }
  .badge.l3 { background: var(--primary-wash); color: var(--primary-deep); }
  .badge.l2 { background: var(--badge-l2-wash); color: var(--badge-l2); }
  .badge.l1 { background: var(--badge-l1-wash); color: var(--badge-l1); }
  .badge-expired { color: var(--danger) !important; }
  .notice {
    border: 1px solid var(--hairline); border-left: 3px solid var(--primary);
    border-radius: 6px; padding: 14px 16px; background: var(--soft); color: var(--body);
  }
  .notice p { margin: 0 0 8px; }
  .notice p:last-child { margin-bottom: 0; }
  .empty { border: 1px dashed var(--hairline); border-radius: 8px; padding: 40px; text-align: center; }
  .empty-title { color: var(--ink); font-weight: 600; margin: 0 0 6px; }
  footer { margin-top: 32px; color: var(--muted); font-size: 13px; }

  /* ---- 登录页 ---- */
  .login-main {
    min-height: calc(100vh - 52px);
    display: flex; align-items: center; justify-content: center; padding: 48px 20px 80px;
  }
  .login-card {
    width: 100%; max-width: 388px;
    border: 1px solid var(--hairline); border-radius: 10px; background: var(--canvas);
    padding: 30px 28px 26px;
    opacity: 0; transform: translateY(10px);
    animation: card-in .5s var(--ease) forwards;
  }
  @keyframes card-in { to { opacity: 1; transform: none; } }
  .login-card h2 { margin: 18px 0 6px; color: var(--ink); font-size: 22px; font-weight: 600; }
  .login-card .hint { margin: 0 0 22px; color: var(--muted); font-size: 13.5px; }
  .field { margin-bottom: 16px; }
  .field label {
    display: block; margin-bottom: 6px; color: var(--ink);
    font-size: 13px; font-weight: 500;
  }
  .field .box {
    display: flex; align-items: center;
    border: 1px solid var(--hairline); border-radius: 6px; background: var(--canvas);
    transition: border-color .18s ease, box-shadow .18s ease;
  }
  .field .box:focus-within {
    border-color: var(--primary);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--primary) 18%, transparent);
  }
  .field input {
    flex: 1 1 auto; min-width: 0; border: 0; outline: none; background: transparent;
    padding: 10px 12px; font: inherit; color: var(--ink);
  }
  .field input::placeholder { color: var(--muted); }
  .eye {
    border: 0; background: transparent; color: var(--muted); cursor: pointer;
    padding: 0 12px; font-size: 13px; transition: color .16s ease;
  }
  .eye:hover { color: var(--ink); }
  .submit {
    width: 100%; margin-top: 6px; border: 0; border-radius: 6px; cursor: pointer;
    background: var(--primary); color: #fff; font: inherit; font-weight: 600;
    padding: 11px 14px; letter-spacing: .01em;
    display: inline-flex; align-items: center; justify-content: center; gap: 8px;
    transition: background .16s ease, transform .12s ease, opacity .16s ease;
  }
  .submit:hover { background: var(--primary-deep); }
  .submit:active { transform: scale(.995); }
  .submit[disabled] { opacity: .6; cursor: not-allowed; }
  .spin {
    width: 14px; height: 14px; border-radius: 50%;
    border: 2px solid rgba(255,255,255,.45); border-top-color: #fff;
    animation: spin .7s linear infinite; display: none;
  }
  .submit.loading .spin { display: inline-block; }
  @keyframes spin { to { transform: rotate(360deg); } }
  .err {
    margin: 0 0 16px; padding: 10px 12px; border-radius: 6px;
    background: var(--danger-wash); color: var(--danger); font-size: 13.5px;
    border: 1px solid color-mix(in srgb, var(--danger) 24%, transparent);
    animation: shake .38s var(--ease);
  }
  @keyframes shake {
    0%, 100% { transform: translateX(0); }
    20% { transform: translateX(-5px); }
    40% { transform: translateX(5px); }
    60% { transform: translateX(-3px); }
    80% { transform: translateX(3px); }
  }
  .login-foot {
    margin-top: 20px; padding-top: 16px; border-top: 1px solid var(--hairline-soft);
    color: var(--muted); font-size: 12.5px; display: flex; align-items: center; gap: 6px;
  }
  .dot { width: 6px; height: 6px; border-radius: 50%; background: var(--primary); flex: 0 0 auto; }

  /* ---- 统计卡 ---- */
  .stats { display: grid; grid-template-columns: repeat(5, minmax(0, 1fr)); gap: 12px; margin-bottom: 24px; }
  .stat {
    border: 1px solid var(--hairline); border-radius: 8px; padding: 14px 16px;
    background: var(--soft); transition: border-color .18s ease;
  }
  .stat:hover { border-color: var(--hairline); }
  .stat .k { color: var(--muted); font-size: 12px; letter-spacing: .04em; text-transform: uppercase; }
  .stat .v { color: var(--ink); font-size: 24px; font-weight: 600; margin-top: 4px; font-variant-numeric: tabular-nums; }

  /* ---- 工具条 ---- */
  .toolbar { display: flex; align-items: center; gap: 12px; margin-bottom: 12px; flex-wrap: wrap; }
  input[type="search"] {
    flex: 0 0 320px; padding: 9px 12px; font: inherit; color: var(--ink);
    background: var(--canvas); border: 1px solid var(--hairline); border-radius: 6px; outline: none;
    transition: border-color .18s ease, box-shadow .18s ease;
  }
  input[type="search"]:focus {
    border-color: var(--primary);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--primary) 16%, transparent);
  }
  .seg {
    position: relative; margin-left: auto; display: inline-flex;
    border: 1px solid var(--hairline); border-radius: 7px; background: var(--soft); padding: 2px;
  }
  .seg button {
    position: relative; z-index: 1; border: 0; background: transparent; cursor: pointer;
    font: inherit; font-size: 13px; color: var(--muted); padding: 6px 14px; border-radius: 5px;
    transition: color .2s ease;
  }
  .seg button[aria-selected="true"] { color: var(--ink); font-weight: 600; }
  .seg-pill {
    position: absolute; top: 2px; bottom: 2px; border-radius: 5px; background: var(--canvas);
    border: 1px solid var(--hairline);
    transition: transform .32s var(--ease), width .32s var(--ease);
  }

  /* ---- 表格 ---- */
  .table-wrap { border: 1px solid var(--hairline); border-radius: 8px; overflow: hidden; }
  table { width: 100%; border-collapse: collapse; font-size: 14px; }
  thead th {
    text-align: left; padding: 11px 14px; background: var(--soft);
    color: var(--muted); font-weight: 500; font-size: 12px; letter-spacing: .03em;
    text-transform: uppercase; border-bottom: 1px solid var(--hairline); white-space: nowrap;
  }
  tbody td { padding: 11px 14px; border-bottom: 1px solid var(--hairline-soft); color: var(--body); }
  tbody tr:last-child td { border-bottom: none; }
  tbody tr { transition: background .14s ease; }
  tbody tr:hover td { background: var(--soft); }
  tbody tr.dim { opacity: .3; }

  /* ---- 树状图 ---- */
  .tree-viewport {
    position: relative; height: 62vh; min-height: 420px;
    border: 1px solid var(--hairline); border-radius: 8px; background: var(--canvas);
    overflow: hidden; cursor: grab; touch-action: none;
    background-image:
      radial-gradient(circle at 1px 1px, var(--hairline-soft) 1px, transparent 0);
    background-size: 22px 22px;
  }
  .tree-viewport.dragging { cursor: grabbing; }
  .tree-stage { position: absolute; top: 0; left: 0; transform-origin: 0 0; will-change: transform; }
  .tree-stage svg { position: absolute; top: 0; left: 0; overflow: visible; pointer-events: none; }
  .edge {
    fill: none; stroke: var(--hairline); stroke-width: 1.3; stroke-linecap: round;
    stroke-dasharray: var(--len); stroke-dashoffset: var(--len);
    animation: draw .7s var(--ease) forwards;
    transition: stroke .2s ease, stroke-width .2s ease;
  }
  @keyframes draw { to { stroke-dashoffset: 0; } }
  .edge.hl-edge { stroke: var(--primary); stroke-width: 1.9; }
  .node {
    position: absolute; width: 218px; height: 92px; padding: 13px 13px 12px;
    border: 1px solid var(--hairline); border-radius: 8px; background: var(--canvas);
    cursor: pointer;
    opacity: 0;
    transform: translateY(calc(var(--lift, 0px) + 6px)) scale(.97);
    transition:
      opacity .34s ease var(--delay, 0s),
      transform .34s var(--ease) var(--delay, 0s),
      border-color .18s ease, background .18s ease;
  }
  .node.in { opacity: 1; transform: translateY(var(--lift, 0px)) scale(1); }
  .node:hover {
    --lift: -2px;
    border-color: var(--primary);
    background: color-mix(in srgb, var(--primary) 4%, var(--canvas));
  }
  .node.dim { opacity: .22; }
  .node.hl { border-color: var(--primary); }
  .node-head { display: flex; align-items: center; gap: 7px; }
  .node-subject {
    color: var(--ink); font-weight: 600; font-size: 13.5px;
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
  }
  .node-serial {
    margin-top: 7px; color: var(--muted); font-size: 11.5px;
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
  }
  .node-meta { margin-top: 4px; color: var(--muted); font-size: 11.5px; font-variant-numeric: tabular-nums; }
  .tree-hint {
    position: absolute; left: 14px; bottom: 12px; color: var(--muted); font-size: 12px;
    background: color-mix(in srgb, var(--canvas) 86%, transparent);
    border: 1px solid var(--hairline); border-radius: 999px; padding: 4px 10px;
    backdrop-filter: blur(4px); pointer-events: none;
  }
  .tree-tools { position: absolute; right: 12px; top: 12px; display: flex; gap: 8px; }

  /* ---- 详情抽屉 ---- */
  .scrim {
    position: fixed; inset: 0; background: rgba(12,12,12,.34);
    opacity: 0; pointer-events: none; transition: opacity .28s ease; z-index: 39;
  }
  .scrim.open { opacity: 1; pointer-events: auto; }
  .drawer {
    position: fixed; top: 0; right: 0; height: 100%; width: 396px; max-width: 94vw;
    background: var(--canvas); border-left: 1px solid var(--hairline);
    transform: translateX(100%); transition: transform .34s var(--ease);
    z-index: 40; display: flex; flex-direction: column;
  }
  .drawer.open { transform: none; }
  .drawer-head {
    padding: 18px 20px 14px; border-bottom: 1px solid var(--hairline);
    display: flex; align-items: flex-start; gap: 10px;
  }
  .drawer-head h3 { margin: 0; color: var(--ink); font-size: 17px; font-weight: 600; }
  .drawer-close {
    margin-left: auto; border: 0; background: transparent; color: var(--muted);
    font-size: 20px; line-height: 1; cursor: pointer; padding: 2px 4px; border-radius: 4px;
    transition: color .16s ease, background .16s ease;
  }
  .drawer-close:hover { color: var(--ink); background: var(--soft); }
  .drawer-body {
    padding: 16px 20px 28px; overflow: auto; overscroll-behavior: contain;
    scrollbar-width: thin; scrollbar-color: var(--hairline) transparent;
  }
  .drawer-body::-webkit-scrollbar { width: 10px; }
  .drawer-body::-webkit-scrollbar-track { background: transparent; }
  .drawer-body::-webkit-scrollbar-thumb {
    background: var(--hairline); border-radius: 999px;
    border: 3px solid var(--canvas);
  }
  .drawer-body::-webkit-scrollbar-thumb:hover { background: var(--muted); }
  .kv { display: grid; grid-template-columns: 96px 1fr; gap: 8px 12px; margin: 0 0 18px; font-size: 13px; }
  .kv dt { color: var(--muted); }
  .kv dd { margin: 0; color: var(--body); word-break: break-all; }
  .kv dd.mono { font-size: 12px; }
  .drawer-body h4 {
    margin: 20px 0 10px; color: var(--ink); font-size: 13px; font-weight: 600;
    letter-spacing: .02em; text-transform: uppercase;
  }
  .chain-path { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; margin-bottom: 6px; }
  .chain-chip {
    border: 1px solid var(--hairline); border-radius: 999px; padding: 3px 10px;
    font-size: 12px; color: var(--body); background: var(--soft);
  }
  .chain-chip.self { border-color: var(--primary); color: var(--primary-deep); background: var(--primary-wash); }
  .arrow { color: var(--muted); font-size: 12px; }

  [hidden] { display: none !important; }
  @media (max-width: 860px) {
    .stats { grid-template-columns: repeat(2, minmax(0, 1fr)); }
    input[type="search"] { flex: 1 1 auto; }
    .table-wrap { overflow-x: auto; }
    .seg { margin-left: 0; }
  }
  @media (max-width: 600px) {
    .brand span { display: none; }
    .session { display: none; }
    .bar { padding: 12px 16px; }
    .wrap { padding: 0 16px 48px; }
    h1 { font-size: 24px; margin-top: 26px; }
    .sub { font-size: 14px; }
    .login-card { padding: 24px 20px 22px; }
    .tree-viewport { height: 56vh; }
  }
  @media (prefers-reduced-motion: reduce) {
    * { animation: none !important; transition: none !important; }
    .node { opacity: 1; transform: none; }
  }
  ${CERT_HOME_CSS}
  ${SITE_CSS}
  ${NOTICE_ADMIN_CSS}
  `;
}

function pageHead(title) {
  return `<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(title)}</title>
<style>${pageCss()}</style>
</head>
<body>`;
}

function brandBar(right, label) {
  return `<header>
  <div class="bar">
    <span class="mark">SL</span>
    <span class="brand">SimpleLogin<span>${esc(label || '证书工具')}</span></span>
    ${right ? `<div class="bar-right">${right}</div>` : ''}
  </div>
</header>`;
}

function renderNotice(title, lines) {
  return `${pageHead(`${title} · SimpleLogin`)}
${brandBar('')}
<main class="wrap">
  <h1>${esc(title)}</h1>
  <div class="notice" style="margin-top:24px">
    ${lines.map((l) => `<p>${esc(l)}</p>`).join('')}
  </div>
</main>
</body>
</html>`;
}

// ==========================================
// 5.3 登录页
// ==========================================
function renderLogin({ error, lockedFor, attemptsLeft, next, scope }) {
  const locked = lockedFor > 0;
  const target = safeNext(next);
  const isNotice = scope === 'notice';
  const cardTitle = isNotice ? '登录公告后台' : '登录证书后台';
  const cardHint = isNotice
    ? '公告内容只对管理员可见，登录状态保留 24 小时，和证书后台共用一个密码。'
    : '上报记录只对管理员可见，登录状态保留 24 小时。';
  const attemptsTip =
    !error && attemptsLeft < LOGIN_MAX_FAILS
      ? `<p class="hint">还能再试 ${attemptsLeft} 次，超过会被临时锁定。</p>`
      : '';
  return `${pageHead(`登录 · ${isNotice ? '公告后台' : '证书后台'}`)}
${brandBar('', isNotice ? '公告后台' : '证书工具')}
<main class="login-main">
  <form class="login-card" id="login" method="post" action="/cert/login" novalidate>
    <span class="mark" style="width:30px;height:30px;border-radius:8px;font-size:14px">SL</span>
    <h2>${cardTitle}</h2>
    <p class="hint">${cardHint}</p>
    <input type="hidden" name="next" value="${esc(target)}">
    ${error ? `<p class="err" role="alert">${esc(error)}${locked ? ` · <span id="cd">${lockedFor}</span> 秒后可再试` : ''}</p>` : ''}
    <div class="field">
      <label for="user">账号</label>
      <div class="box">
        <input id="user" name="user" type="text" value="admin" autocomplete="username" spellcheck="false">
      </div>
    </div>
    <div class="field">
      <label for="password">密码</label>
      <div class="box">
        <input id="password" name="password" type="password" placeholder="访问密码"
               autocomplete="current-password" ${locked ? 'disabled' : 'autofocus'} required>
        <button class="eye" type="button" id="eye" aria-label="显示密码">显示</button>
      </div>
    </div>
    ${attemptsTip}
    <button class="submit" id="go" type="submit" ${locked ? 'disabled' : ''}>
      <span class="spin"></span><span id="gotxt">${locked ? '已锁定' : '登录'}</span>
    </button>
    <div class="login-foot"><span class="dot"></span>会话仅在本浏览器有效，24 小时后自动失效</div>
  </form>
</main>
<script>
(function () {
  var form = document.getElementById('login');
  var user = document.getElementById('user');
  var pass = document.getElementById('password');
  var go = document.getElementById('go');
  var gotxt = document.getElementById('gotxt');
  var eye = document.getElementById('eye');
  var cd = document.getElementById('cd');

  eye.addEventListener('click', function () {
    var show = pass.type === 'password';
    pass.type = show ? 'text' : 'password';
    eye.textContent = show ? '隐藏' : '显示';
    eye.setAttribute('aria-label', show ? '隐藏密码' : '显示密码');
  });

  var left = ${locked ? lockedFor : 0};
  if (left > 0) {
    var timer = setInterval(function () {
      left--;
      if (cd) cd.textContent = String(left);
      if (left <= 0) {
        clearInterval(timer);
        location.reload();
      }
    }, 1000);
  }

  form.addEventListener('submit', function (e) {
    e.preventDefault();
    if (!pass.value) {
      pass.focus();
      return;
    }
    go.disabled = true;
    go.classList.add('loading');
    gotxt.textContent = '验证中';
    fetch('/cert/login', {
      method: 'POST',
      headers: { 'content-type': 'application/json', 'x-fetch': '1' },
      body: JSON.stringify({ user: user.value, password: pass.value, next: ${JSON.stringify(target)} })
    })
      .then(function (r) { return r.json(); })
      .then(function (res) {
        if (res && res.code === 0) {
          gotxt.textContent = '进入';
          location.replace(${JSON.stringify(target)});
          return;
        }
        throw res || {};
      })
      .catch(function (res) {
        go.disabled = false;
        go.classList.remove('loading');
        gotxt.textContent = '登录';
        var msg = (res && res.message) || '登录失败';
        if (res && res.locked_for) msg += ' · ' + res.locked_for + ' 秒后可再试';
        var box = document.querySelector('.err');
        if (!box) {
          box = document.createElement('p');
          box.className = 'err';
          box.setAttribute('role', 'alert');
          form.insertBefore(box, form.querySelector('.field'));
        }
        box.textContent = msg;
        pass.value = '';
        pass.focus();
      });
  });
})();
</script>
</body>
</html>`;
}

// ==========================================
// 5.4 证书工具首页（签发 + 查验，都能在浏览器本地做完）
// ==========================================
/**
 * 页面本身是公开的：签发用的父私钥只进浏览器内存，签名在本地算，
 * 服务器一行证书和私钥都收不到，所以这两个功能不需要登录。
 * 只有「证书后台」看的是 KV 里的上报记录，必须登录。
 */
function renderCertHome(meta) {
  const right = meta.session
    ? `<span class="session">会话剩余约 ${meta.hoursLeft} 小时</span>
       <a class="ghost-btn" href="/cert/logout">退出登录</a>`
    : '';
  const adminTip = meta.adminReady
    ? ''
    : `<p class="hint" style="margin:-8px 0 20px">证书后台还没配置好：需要在 Cloudflare 里加上 CERT_ADMIN_PASSWORD（Secret）和 KV 绑定 CERTS，配好才能登录。</p>`;

  return `${pageHead('证书工具 · SimpleLogin')}
${brandBar(right)}
<main class="wrap">
  <h1>证书工具</h1>
  <p class="sub">签发和查验都在你的浏览器里算完，父私钥和新生私钥都不经过服务器。只有「证书后台」要登录。</p>

  <nav class="tabs" role="tablist" aria-label="证书工具">
    <button type="button" role="tab" data-panel="issue" aria-selected="true">签发证书</button>
    <button type="button" role="tab" data-panel="verify" aria-selected="false">查验证书</button>
    <a role="tab" href="/cert/admin">证书后台</a>
  </nav>
  ${adminTip}

  <section id="panel-issue" role="tabpanel" aria-label="签发证书">
    <div class="grid2">
      <div class="card">
        <h2>父证书链</h2>
        <p class="hint">把上级给你的 .lc 文件内容整段粘进来，或者直接选文件。</p>
        <textarea id="parent-chain" rows="7" spellcheck="false" placeholder="第一行是绑定行（SimpleLogin-Bind…），后面是证书行，叶在前根在后"></textarea>
        <div class="row">
          <button type="button" class="ghost-btn" id="pick-parent">选择 .lc 文件</button>
          <span class="session" id="parent-status">尚未加载父证书</span>
        </div>
      </div>
      <div class="card">
        <h2>父私钥</h2>
        <p class="hint">.key 文件里那一行 base64。它只在当前页面内存里用来签名，刷新即消失，不会被上传或记录。</p>
        <textarea id="parent-key" rows="3" spellcheck="false" placeholder="32 字节种子的 base64"></textarea>
        <div class="row">
          <button type="button" class="ghost-btn" id="pick-key">选择 .key 文件</button>
        </div>
      </div>
    </div>

    <div class="card" style="margin-top:16px">
      <h2>签发信息</h2>
      <p class="hint">等级只能往下签：根证书签顶级证书，顶级签 L3 / L2 / L1，L3 签 L2 / L1，L2 签 L1。</p>
      <div class="form-grid">
        <div class="form-cell">
          <label for="issue-subject">被授权人</label>
          <input id="issue-subject" type="text" placeholder="显示在客户端里的名字" spellcheck="false">
        </div>
        <div class="form-cell">
          <label for="issue-level">授权等级</label>
          <select id="issue-level"></select>
          <span class="sub" id="level-hint">先加载父证书链，这里才会列出可签的等级</span>
        </div>
        <div class="form-cell">
          <label for="issue-note">备注</label>
          <input id="issue-note" type="text" placeholder="可留空，会写进证书里" spellcheck="false">
        </div>
        <div class="form-cell">
          <label for="issue-days">有效期（天）</label>
          <input id="issue-days" type="number" min="0" step="1" value="365">
          <span class="sub">0 表示不设过期；超过父证书剩余有效期会自动收紧到父证书的到期时间</span>
        </div>
      </div>
      <div class="actions">
        <button type="button" class="btn-primary" id="do-issue">签发证书</button>
      </div>
    </div>

    <div id="issue-result" hidden></div>
  </section>

  <section id="panel-verify" role="tabpanel" aria-label="查验证书" hidden>
    <div class="card">
      <h2>要查验的证书链</h2>
      <p class="hint">整段粘进来或选文件：会检查签名链、层级关系、有效期、防跳级绑定行，全部在浏览器里算。</p>
      <textarea id="verify-chain" rows="8" spellcheck="false" placeholder="第一行是绑定行，后面是证书行"></textarea>
      <div class="row">
        <button type="button" class="ghost-btn" id="pick-verify">选择 .lc 文件</button>
        <label class="check"><input type="checkbox" id="check-ban"> 同时查云端黑名单</label>
      </div>
      <div class="actions">
        <button type="button" class="btn-primary" id="do-verify">校验</button>
      </div>
    </div>
    <div id="verify-result"></div>
  </section>
</main>
<script>${ED25519_SOURCE}</script>
<script>${CERTLIB_SOURCE}</script>
<script>${CERT_HOME_UI_JS}</script>
</body>
</html>`;
}

// ==========================================
// 5.5 登记页（表格 + 树状图 + 详情抽屉）
// ==========================================
/**
 * 视觉按 Cloudflare 的路子：橙色主色、近黑正文、白底 + 极细描边、
 * 容器 8px 圆角、不用投影，层次全靠 1px 线。
 */
function renderPage(items, meta) {
  const total = items.length;
  const count = (prefix) =>
    items.filter((c) => String(c.level || '').toUpperCase().startsWith(prefix)).length;
  const l3 = count('L3');
  const l2 = count('L2');
  const l1 = count('L1');
  // Worker 运行在 UTC，服务端只出兜底文本（明确标 UTC），
  // 真正展示的本地时间由页面脚本按浏览器时区换算。
  const latest = items[0] ? `${formatTime(items[0].last_seen)} UTC` : '—';
  const latestIso = items[0] ? items[0].last_seen || '' : '';

  const enriched = items.map((c) => ({
    ...c,
    t_first: `${formatTime(c.first_seen)} UTC`,
    t_last: `${formatTime(c.last_seen)} UTC`,
    t_iat: c.iat ? `${formatTime(new Date(c.iat * 1000).toISOString())} UTC` : '—',
    t_exp: c.exp ? `${formatTime(new Date(c.exp * 1000).toISOString())} UTC` : '永久',
    exp_iso: c.exp ? new Date(c.exp * 1000).toISOString() : '',
    expired: Boolean(c.exp && c.exp * 1000 < Date.now())
  }));

  const rows = enriched
    .map((c) => {
      const level = String(c.level || '—');
      const up = level.toUpperCase();
      const cls = up.startsWith('L3') ? 'badge l3' : up.startsWith('L2') ? 'badge l2' : 'badge l1';
      const expiredCls = c.expired ? ' badge-expired' : '';
      return `<tr data-serial="${esc(c.serial)}">
        <td class="mono">${esc(c.serial)}</td>
        <td><span class="${cls}">${esc(level)}</span></td>
        <td>${esc(c.subject || '—')}</td>
        <td class="muted">${esc(c.issuer || '—')}</td>
        <td class="muted mono">${esc((c.versions || []).join(', ') || '—')}</td>
        <td class="muted" data-ts="${esc(c.first_seen || '')}">${esc(c.t_first)}</td>
        <td data-ts="${esc(c.last_seen || '')}">${esc(c.t_last)}</td>
        <td class="num">${esc(String(c.seen_count || 0))}</td>
        <td class="muted${expiredCls}"${c.exp_iso ? ` data-ts="${esc(c.exp_iso)}"` : ''}>${esc(c.t_exp)}</td>
      </tr>`;
    })
    .join('');

  const dataJson = JSON.stringify(enriched).replace(/</g, '\\u003c');
  const warn = meta && meta.warn ? `<div class="notice" style="margin-bottom:20px">${esc(meta.warn)}</div>` : '';
  const hoursLeft = meta && typeof meta.hoursLeft === 'number' ? meta.hoursLeft : SESSION_TTL / 3600;

  const body =
    total === 0
      ? `<div class="empty">
           <p class="empty-title">还没有任何上报</p>
           <p class="muted">客户端每次检查更新时会自动上报一次，导入证书后等下一次检查即可。</p>
         </div>`
      : `<div class="toolbar">
           <input id="q" type="search" placeholder="搜索序列号 / 主体 / 签发者" autocomplete="off">
           <span class="muted" id="count">${total} 张</span>
           <div class="seg" id="seg" role="tablist" aria-label="视图切换">
             <span class="seg-pill" id="pill"></span>
             <button type="button" role="tab" data-view="tree" aria-selected="true">树状图</button>
             <button type="button" role="tab" data-view="table" aria-selected="false">表格</button>
           </div>
         </div>

         <div id="pane-tree">
           <div class="tree-viewport" id="viewport">
             <div class="tree-stage" id="stage">
               <svg id="edges"></svg>
             </div>
             <div class="tree-tools">
               <button class="ghost-btn" type="button" id="fit">适应画布</button>
             </div>
             <div class="tree-hint">滚轮缩放 · 拖动平移 · 点节点看详情</div>
           </div>
         </div>

         <div id="pane-table" hidden>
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
           </div>
         </div>`;

  const script =
    total === 0
      ? ''
      : `<script>
window.__CERT_DATA__ = ${dataJson};
</script>
<script>
(function () {
  var DATA = window.__CERT_DATA__ || [];

  // 服务端跑在 UTC，这里统一按访问者浏览器时区显示
  function pad2(n) { return String(n).length < 2 ? '0' + n : String(n); }
  function fmtLocal(value) {
    if (value === null || value === undefined || value === '') return '\u2014';
    var d = new Date(typeof value === 'number' ? value : String(value));
    if (isNaN(d.getTime())) return '\u2014';
    return d.getFullYear() + '-' + pad2(d.getMonth() + 1) + '-' + pad2(d.getDate()) +
      ' ' + pad2(d.getHours()) + ':' + pad2(d.getMinutes());
  }

  var NODE_W = 218, NODE_H = 92, GAP_X = 28, GAP_Y = 104;
  var body = document.body;
  var stage = document.getElementById('stage');
  var edges = document.getElementById('edges');
  var viewport = document.getElementById('viewport');
  var pill = document.getElementById('pill');
  var seg = document.getElementById('seg');
  var btnTree = seg.querySelector('[data-view="tree"]');
  var btnTable = seg.querySelector('[data-view="table"]');
  var paneTree = document.getElementById('pane-tree');
  var paneTable = document.getElementById('pane-table');
  var q = document.getElementById('q');
  var countEl = document.getElementById('count');
  var tblRows = Array.prototype.slice.call(document.querySelectorAll('#tbl tbody tr'));

  var bySerial = {};
  DATA.forEach(function (c) { bySerial[c.serial] = c; });

  // ---------- 视图切换（带滑动指示块） ----------
  function placePill(btn) {
    pill.style.width = btn.offsetWidth + 'px';
    pill.style.transform = 'translateX(' + btn.offsetLeft + 'px)';
  }

  function setView(view, animate) {
    body.setAttribute('data-view', view);
    var tree = view === 'tree';
    btnTree.setAttribute('aria-selected', String(tree));
    btnTable.setAttribute('aria-selected', String(!tree));
    placePill(tree ? btnTree : btnTable);
    if (tree) {
      paneTable.hidden = true;
      paneTree.hidden = false;
      if (animate) {
        paneTree.style.opacity = '0';
        paneTree.style.transform = 'translateY(6px)';
        requestAnimationFrame(function () {
          paneTree.style.transition = 'opacity .26s ease, transform .26s cubic-bezier(.16,1,.3,1)';
          paneTree.style.opacity = '1';
          paneTree.style.transform = 'none';
        });
      }
      fit();
    } else {
      paneTree.hidden = true;
      paneTable.hidden = false;
      if (animate) {
        paneTable.style.opacity = '0';
        paneTable.style.transform = 'translateY(6px)';
        requestAnimationFrame(function () {
          paneTable.style.transition = 'opacity .26s ease, transform .26s cubic-bezier(.16,1,.3,1)';
          paneTable.style.opacity = '1';
          paneTable.style.transform = 'none';
        });
      }
    }
    try { localStorage.setItem('cert-view', view); } catch (e) {}
  }

  btnTree.addEventListener('click', function () { setView('tree', true); });
  btnTable.addEventListener('click', function () { setView('table', true); });

  // ---------- 建树：issuer_serial 指向父证书 ----------
  var children = {};
  var roots = [];
  DATA.forEach(function (c) {
    var p = c.issuer_serial;
    if (p && bySerial[p] && p !== c.serial) {
      (children[p] = children[p] || []).push(c);
    } else {
      roots.push(c);
    }
  });

  // 深度：从根往下 BFS；深一点的同一个节点可能被多条链引用，取最短层
  var depth = {};
  var queue = roots.slice();
  roots.forEach(function (c) { depth[c.serial] = 0; });
  while (queue.length) {
    var cur = queue.shift();
    (children[cur.serial] || []).forEach(function (kid) {
      var want = depth[cur.serial] + 1;
      if (depth[kid.serial] === undefined || depth[kid.serial] > want) {
        depth[kid.serial] = want;
        queue.push(kid);
      }
    });
  }
  DATA.forEach(function (c) {
    if (depth[c.serial] === undefined) depth[c.serial] = 0;
  });

  var levels = [];
  DATA.forEach(function (c) {
    var d = depth[c.serial];
    (levels[d] = levels[d] || []).push(c);
  });

  var widest = 0;
  levels.forEach(function (row) { if (row) widest = Math.max(widest, row.length); });
  var canvasW = Math.max(360, widest * NODE_W + Math.max(0, widest - 1) * GAP_X);
  var canvasH = Math.max(180, levels.length * NODE_H + Math.max(0, levels.length - 1) * GAP_Y);
  stage.style.width = canvasW + 'px';
  stage.style.height = canvasH + 'px';
  edges.setAttribute('width', canvasW);
  edges.setAttribute('height', canvasH);
  edges.setAttribute('viewBox', '0 0 ' + canvasW + ' ' + canvasH);

  var pos = {};
  levels.forEach(function (row, d) {
    if (!row) return;
    var rowW = row.length * NODE_W + (row.length - 1) * GAP_X;
    var startX = (canvasW - rowW) / 2;
    row.forEach(function (c, i) {
      var x = startX + i * (NODE_W + GAP_X);
      var y = d * (NODE_H + GAP_Y);
      pos[c.serial] = { x: x, y: y };
    });
  });

  // ---------- 画连线 ----------
  var SVG_NS = 'http://www.w3.org/2000/svg';
  var edgeEls = {};
  DATA.forEach(function (c) {
    var p = c.issuer_serial;
    if (!p || !bySerial[p] || p === c.serial || !pos[p] || !pos[c.serial]) return;
    var a = pos[p], b = pos[c.serial];
    var x1 = a.x + NODE_W / 2, y1 = a.y + NODE_H;
    var x2 = b.x + NODE_W / 2, y2 = b.y;
    var midY = (y1 + y2) / 2;
    var d = 'M ' + x1 + ' ' + y1 + ' C ' + x1 + ' ' + midY + ', ' + x2 + ' ' + midY + ', ' + x2 + ' ' + y2;
    var path = document.createElementNS(SVG_NS, 'path');
    path.setAttribute('d', d);
    path.setAttribute('class', 'edge');
    path.dataset.parent = p;
    path.dataset.child = c.serial;
    path.style.setProperty('--len', '400');
    path.style.animationDelay = (0.12 + depth[c.serial] * 0.08) + 's';
    edges.appendChild(path);
    edgeEls[c.serial] = path;
  });

  // ---------- 画节点 ----------
  var nodeEls = {};
  DATA.forEach(function (c) {
    var level = String(c.level || '—');
    var up = level.toUpperCase();
    var badgeCls = up.indexOf('L3') === 0 ? 'badge l3' : up.indexOf('L2') === 0 ? 'badge l2' : 'badge l1';
    var el = document.createElement('div');
    el.className = 'node';
    el.style.left = pos[c.serial].x + 'px';
    el.style.top = pos[c.serial].y + 'px';
    el.style.setProperty('--delay', (depth[c.serial] * 0.07 + 0.05) + 's');
    el.dataset.serial = c.serial;

    var head = document.createElement('div');
    head.className = 'node-head';
    var badge = document.createElement('span');
    badge.className = badgeCls;
    badge.textContent = level;
    head.appendChild(badge);
    var subject = document.createElement('span');
    subject.className = 'node-subject';
    subject.textContent = c.subject || '（无主体）';
    head.appendChild(subject);
    el.appendChild(head);

    var serial = document.createElement('div');
    serial.className = 'node-serial mono';
    serial.textContent = c.serial;
    el.appendChild(serial);

    var meta = document.createElement('div');
    meta.className = 'node-meta';
    meta.textContent = (c.seen_count || 0) + ' 次 · ' + fmtLocal(c.last_seen);
    el.appendChild(meta);

    stage.appendChild(el);
    nodeEls[c.serial] = el;
    requestAnimationFrame(function () { el.classList.add('in'); });
  });

  function ancestorsOf(serial) {
    var out = [];
    var cur = bySerial[serial];
    var guard = 0;
    while (cur && guard++ < 24) {
      var p = cur.issuer_serial;
      if (!p || !bySerial[p] || p === cur.serial) break;
      out.push(p);
      cur = bySerial[p];
    }
    return out;
  }

  function highlight(serial) {
    clearHighlight();
    if (!serial) return;
    var chain = ancestorsOf(serial);
    chain.forEach(function (s) {
      if (nodeEls[s]) nodeEls[s].classList.add('hl');
    });
    var cur = serial;
    var guard = 0;
    while (cur && guard++ < 24) {
      if (edgeEls[cur]) edgeEls[cur].classList.add('hl-edge');
      var c = bySerial[cur];
      cur = c && c.issuer_serial && bySerial[c.issuer_serial] ? c.issuer_serial : null;
    }
  }

  function clearHighlight() {
    Object.keys(nodeEls).forEach(function (s) { nodeEls[s].classList.remove('hl'); });
    Object.keys(edgeEls).forEach(function (s) { edgeEls[s].classList.remove('hl-edge'); });
  }

  // ---------- 详情抽屉 ----------
  var drawer = document.getElementById('drawer');
  var scrim = document.getElementById('scrim');

  function openDrawer(serial) {
    var c = bySerial[serial];
    if (!c || !drawer) return;
    var chain = ancestorsOf(serial).reverse().concat([serial]);
    var chips = chain.map(function (s, i) {
      var item = bySerial[s] || { serial: s, subject: '' };
      var isSelf = s === serial;
      var text = (item.subject || '（无主体）') + ' · ' + (item.level || '—');
      return '<span class="chain-chip' + (isSelf ? ' self' : '') + '">' + escHtml(text) + '</span>' +
        (i < chain.length - 1 ? '<span class="arrow">›</span>' : '');
    }).join('');

    drawer.querySelector('.drawer-title').textContent = c.subject || '（无主体）';
    drawer.querySelector('.drawer-body').innerHTML =
      '<dl class="kv">' +
      kvRow('序列号', c.serial, true) +
      kvRow('等级', c.level || '—') +
      kvRow('签发者', c.issuer || '—') +
      kvRow('签发者序列号', c.issuer_serial || '—', true) +
      kvRow('客户端', (c.versions || []).join(', ') || '—') +
      kvRow('平台', (c.platforms || []).join(', ') || '—') +
      kvRow('上报次数', String(c.seen_count || 0)) +
      kvRow('首次上报', fmtLocal(c.first_seen)) +
      kvRow('最近上报', fmtLocal(c.last_seen)) +
      kvRow('签发时间', c.iat ? fmtLocal(c.iat * 1000) : '\u2014') +
      kvRow('到期', c.exp ? fmtLocal(c.exp_iso) : '永久', false, c.expired) +
      kvRow('最大深度', c.max_depth == null ? '—' : String(c.max_depth)) +
      '</dl>' +
      '<h4>信任链</h4><div class="chain-path">' + chips + '</div>' +
      '<h4>公钥</h4><dl class="kv"><dd class="mono" style="grid-column:1/-1">' + escHtml(c.pubkey || '—') + '</dd></dl>' +
      '<h4>签名</h4><dl class="kv"><dd class="mono" style="grid-column:1/-1">' + escHtml(c.sig || '—') + '</dd></dl>' +
      (c.kid ? '<h4>密钥 ID</h4><dl class="kv"><dd class="mono" style="grid-column:1/-1">' + escHtml(c.kid) + '</dd></dl>' : '') +
      (c.ua ? '<h4>上报 UA</h4><p class="muted mono" style="word-break:break-all">' + escHtml(c.ua) + '</p>' : '');

    drawer.classList.add('open');
    scrim.classList.add('open');
    drawer.setAttribute('aria-hidden', 'false');
    document.body.classList.add('drawer-open');
    drawer.querySelector('.drawer-body').scrollTop = 0;
  }

  function closeDrawer() {
    if (!drawer) return;
    drawer.classList.remove('open');
    scrim.classList.remove('open');
    drawer.setAttribute('aria-hidden', 'true');
    document.body.classList.remove('drawer-open');
  }

  function kvRow(k, v, mono, danger) {
    return '<dt>' + escHtml(k) + '</dt><dd class="' + (mono ? 'mono' : '') + (danger ? ' badge-expired' : '') + '">' + escHtml(v) + '</dd>';
  }

  function escHtml(s) {
    return String(s == null ? '' : s)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  if (scrim) scrim.addEventListener('click', function () {
    closeDrawer();
    markSelected(null);
  });
  if (drawer) drawer.querySelector('.drawer-close').addEventListener('click', function () {
    closeDrawer();
    markSelected(null);
  });
  document.addEventListener('keydown', function (e) {
    if (e.key === 'Escape') { closeDrawer(); markSelected(null); }
  });

  function markSelected(serial) {
    Object.keys(nodeEls).forEach(function (s) {
      nodeEls[s].classList.toggle('dim', Boolean(serial) && s !== serial && ancestorsOf(serial).indexOf(s) < 0);
    });
  }

  Object.keys(nodeEls).forEach(function (s) {
    var el = nodeEls[s];
    el.addEventListener('mouseenter', function () { highlight(s); });
    el.addEventListener('mouseleave', function () { clearHighlight(); });
    el.addEventListener('click', function (e) {
      e.stopPropagation();
      openDrawer(s);
      markSelected(s);
    });
  });

  // ---------- 平移缩放 ----------
  var view = { k: 1, x: 0, y: 0 };
  var target = { k: 1, x: 0, y: 0 };
  var raf = null;
  var dragging = false;
  var dragStart = null;

  function apply() {
    stage.style.transform = 'translate(' + view.x + 'px,' + view.y + 'px) scale(' + view.k + ')';
  }

  function tick() {
    var done = true;
    ['k', 'x', 'y'].forEach(function (key) {
      var diff = target[key] - view[key];
      if (Math.abs(diff) > 0.001) {
        view[key] += diff * 0.22;
        done = false;
      } else {
        view[key] = target[key];
      }
    });
    apply();
    raf = done ? null : requestAnimationFrame(tick);
  }

  function kick() {
    if (!raf) raf = requestAnimationFrame(tick);
  }

  function fit() {
    if (!viewport) return;
    var vw = viewport.clientWidth - 32;
    var vh = viewport.clientHeight - 32;
    var k = Math.min(1, Math.min(vw / canvasW, vh / canvasH));
    target.k = k > 0 ? k : 1;
    target.x = Math.max(16, (viewport.clientWidth - canvasW * target.k) / 2);
    target.y = Math.max(16, (viewport.clientHeight - canvasH * target.k) / 2);
    kick();
  }

  function zoomAt(factor, cx, cy) {
    var k2 = Math.min(2, Math.max(0.35, target.k * factor));
    var ratio = k2 / target.k;
    target.x = cx - (cx - target.x) * ratio;
    target.y = cy - (cy - target.y) * ratio;
    target.k = k2;
    kick();
  }

  if (viewport) {
    viewport.addEventListener('wheel', function (e) {
      e.preventDefault();
      var rect = viewport.getBoundingClientRect();
      zoomAt(e.deltaY < 0 ? 1.12 : 1 / 1.12, e.clientX - rect.left, e.clientY - rect.top);
    }, { passive: false });

    viewport.addEventListener('pointerdown', function (e) {
      if (e.target.closest('.node') || e.target.closest('button')) return;
      dragging = true;
      dragStart = { x: e.clientX, y: e.clientY, vx: target.x, vy: target.y };
      viewport.classList.add('dragging');
      viewport.setPointerCapture(e.pointerId);
    });

    viewport.addEventListener('pointermove', function (e) {
      if (!dragging || !dragStart) return;
      target.x = dragStart.vx + (e.clientX - dragStart.x);
      target.y = dragStart.vy + (e.clientY - dragStart.y);
      view.x = target.x;
      view.y = target.y;
      apply();
    });

    function endDrag(e) {
      if (!dragging) return;
      dragging = false;
      dragStart = null;
      viewport.classList.remove('dragging');
      try { viewport.releasePointerCapture(e.pointerId); } catch (err) {}
    }

    viewport.addEventListener('pointerup', endDrag);
    viewport.addEventListener('pointercancel', endDrag);

    document.getElementById('fit').addEventListener('click', function (e) {
      e.stopPropagation();
      fit();
    });
  }

  // ---------- 搜索（两个视图同时过滤） ----------
  function matches(c, needle) {
    if (!needle) return true;
    return [c.serial, c.subject, c.issuer, c.issuer_serial, (c.versions || []).join(' ')]
      .join(' ')
      .toLowerCase()
      .indexOf(needle) >= 0;
  }

  if (q) {
    q.addEventListener('input', function () {
      var needle = q.value.trim().toLowerCase();
      var shown = 0;
      DATA.forEach(function (c) {
        var hit = matches(c, needle);
        if (hit) shown++;
        if (nodeEls[c.serial]) nodeEls[c.serial].classList.toggle('dim', !hit);
      });
      tblRows.forEach(function (row) {
        var hit = !needle || row.textContent.toLowerCase().indexOf(needle) >= 0;
        row.classList.toggle('dim', !hit);
        row.style.display = hit ? '' : 'none';
      });
      if (countEl) countEl.textContent = shown + ' / ' + DATA.length + ' 张';
    });
  }

  // ---------- 时间换算：把服务端渲染的 UTC 兜底文本改成访问者本地时间 ----------
  Array.prototype.forEach.call(document.querySelectorAll('[data-ts]'), function (el) {
    var iso = el.getAttribute('data-ts');
    if (iso) el.textContent = fmtLocal(iso);
  });

  // ---------- 初始化 ----------
  var saved = 'tree';
  try { saved = localStorage.getItem('cert-view') || 'tree'; } catch (e) {}
  setView(saved === 'table' ? 'table' : 'tree', false);
  requestAnimationFrame(function () { placePill(saved === 'table' ? btnTable : btnTree); });
  window.addEventListener('resize', function () {
    placePill(document.body.getAttribute('data-view') === 'table' ? btnTable : btnTree);
  });
})();
</script>`;

  const rightBar = `<a class="ghost-btn" href="/cert">返回证书工具</a>
      <span class="session">会话剩余约 ${esc(String(hoursLeft))} 小时</span>
      <a class="ghost-btn" href="/cert/logout">退出登录</a>`;

  return `${pageHead('证书登记 · SimpleLogin')}
${brandBar(rightBar)}
<main class="wrap">
  <h1>证书登记</h1>
  <p class="sub">客户端每次检查更新时上报一次证书公开信息；这里只存序列号、主体、签发者、等级、公钥和签名，私钥始终留在本机。</p>

  <div class="stats">
    <div class="stat"><div class="k">证书总数</div><div class="v">${total}</div></div>
    <div class="stat"><div class="k">L3</div><div class="v">${l3}</div></div>
    <div class="stat"><div class="k">L2</div><div class="v">${l2}</div></div>
    <div class="stat"><div class="k">L1</div><div class="v">${l1}</div></div>
    <div class="stat"><div class="k">最近上报</div><div class="v" style="font-size:15px;padding-top:8px" data-ts="${esc(latestIso)}">${esc(latest)}</div></div>
  </div>

  ${warn}
  ${body}

  <footer>
    数据源：Workers KV（前缀 <code class="mono">cert:</code>）· 机器可读版本见
    <a href="/cert/list.json">/cert/list.json</a>（需要同一个登录 Cookie）
  </footer>
</main>

<noscript>
  <style>
    #pane-table { display: block !important; }
    #pane-tree, .seg { display: none !important; }
  </style>
</noscript>

<div class="scrim" id="scrim"></div>
<aside class="drawer" id="drawer" aria-hidden="true">
  <div class="drawer-head">
    <h3 class="drawer-title">证书详情</h3>
    <button class="drawer-close" type="button" aria-label="关闭">×</button>
  </div>
  <div class="drawer-body"></div>
</aside>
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

/** 只留 host，日志里不写完整 URL（query 里可能有敏感参数） */
function safeHost(rawUrl) {
  try {
    return new URL(rawUrl).host;
  } catch {
    return 'invalid-url';
  }
}

/** 读上游错误响应体，读不出来也不能让日志把主流程带崩 */
async function readTextSafe(resp) {
  try {
    return await resp.text();
  } catch (e) {
    return `（读响应体失败：${e && e.message}）`;
  }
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
