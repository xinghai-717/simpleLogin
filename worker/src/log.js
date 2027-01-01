/**
 * 结构化日志：一行一个 JSON，方便在 Cloudflare 面板的 Logs / `wrangler tail` 里
 * 按 event 名字过滤、按 rid 串起同一次请求。
 *
 * 约定：
 * - event 用「名词_动词过去式」的短横线小写，比如 `manifest_upstream_failed`
 * - 错误一定要走 logError，它会带上 name / message / stack，光有 message 排查不动
 * - 别把密码、Cookie、私钥、完整 IP 写进日志：ip 会被 maskIp 掐掉后两段
 */

/** 每次请求一个短 id，方便和响应头 x-request-id、页面上的报错对起来 */
export function newRid() {
  return crypto.randomUUID().replace(/-/g, '').slice(0, 8);
}

/** 只保留 IPv4 前两段 / IPv6 前两组，够定位问题又不留完整地址 */
export function maskIp(ip) {
  const raw = String(ip || '').trim();
  if (!raw) return '';
  if (raw.includes(':')) {
    const parts = raw.split(':').filter(Boolean);
    return parts.slice(0, 2).join(':') + '::';
  }
  const parts = raw.split('.');
  return parts.length === 4 ? `${parts[0]}.${parts[1]}.x.x` : raw;
}

/** 请求级公共字段：同一次请求的日志都带同一套 rid / 路径 / 地区 */
export function reqMeta(request, url, rid) {
  const cf = request.cf || {};
  return {
    rid,
    method: request.method,
    path: url.pathname,
    query: url.search ? url.search.slice(0, 200) : undefined,
    colo: cf.colo,
    country: cf.country,
    city: cf.city,
    asn: cf.asn,
    ray: request.headers.get('cf-ray') || undefined,
    ip: maskIp(request.headers.get('cf-connecting-ip') || request.headers.get('x-forwarded-for'))
  };
}

export function logInfo(event, fields = {}) {
  emit('info', event, fields);
}

export function logWarn(event, fields = {}) {
  emit('warn', event, fields);
}

export function logError(event, err, fields = {}) {
  // 没有异常对象时（比如上游返回了 503）就别塞一个「未知错误」占位，字段本身已经说清原因
  if (!err) {
    emit('error', event, fields);
    return;
  }
  emit('error', event, { ...fields, error: describeError(err) });
}

function describeError(err) {
  if (err instanceof Error) {
    return {
      name: err.name,
      message: err.message,
      stack: (err.stack || '').split('\n').slice(0, 6).join('\n')
    };
  }
  return { message: String(err) };
}

function emit(level, event, fields) {
  const payload = { level, event, ts: new Date().toISOString() };
  for (const [key, value] of Object.entries(fields)) {
    if (value === undefined) continue;
    payload[key] = value;
  }
  let line;
  try {
    line = JSON.stringify(payload);
  } catch {
    // 字段里有循环引用之类，退化成不丢事件
    line = JSON.stringify({ level, event, ts: payload.ts, note: '字段序列化失败' });
  }
  if (level === 'error') console.error(line);
  else if (level === 'warn') console.warn(line);
  else console.log(line);
}
