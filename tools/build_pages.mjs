/**
 * 生成官网的静态镜像，交给 GitHub Pages 托管。
 *
 * GitHub Pages 只能放静态文件，所以这里在构建时把 Worker 里那套首页
 * 直接渲染成 index.html：样式和文案都来自 worker/src（PAGE_BASE_CSS +
 * SITE_CSS + siteBody），不另抄一份，避免配色/文案两边跑偏。
 *
 * 动态能力（下载代理、证书工具、公告、更新清单）仍然是官方域名上的服务，
 * 镜像里这些入口一律指回官方站点，只保证「打不开官方域名时还能看到介绍」。
 */
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { PAGE_BASE_CSS } from '../worker/src/page_base.js';
import { SITE_CSS, siteBody } from '../worker/src/site.js';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const OUT = join(ROOT, 'dist-pages');
const OFFICIAL = 'https://simplelogin.wrh6.qzz.io';
const REPO = 'https://github.com/xinghai-717/simpleLogin';

const esc = (s) =>
  String(s ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');

/** latest.json 里的字段：版本号、更新说明首行、exe 的 sha256 前 12 位 */
function manifestInfo() {
  try {
    const m = JSON.parse(readFileSync(join(ROOT, 'latest.json'), 'utf8'));
    const pkg = (m.packages && m.packages['x86_64-pc-windows-msvc']) || {};
    const notes = String(m.notes || '')
      .split('\n')
      .map((l) => l.replace(/^[#*\s]+/, '').trim())
      .find((l) => l) || '';
    return {
      version: m.version || '',
      notes: notes.slice(0, 90),
      sha: String(pkg.checksum || '').replace(/^sha256:/i, '').slice(0, 12)
    };
  } catch (e) {
    console.warn('读 latest.json 失败，镜像里就不印版本号了：', e.message);
    return {};
  }
}

/** 镜像里所有需要后端的地方都指回官方站点，别让静态页面上出现 404 链接 */
const LINK_MAP = [
  // 下载走 GitHub Release 直链：不依赖自定义域名，也能正确拿到最新包
  ['href="/simplelogin.exe"', `href="${REPO}/releases/latest/download/simplelogin.exe"`],
  ['href="/cert"', `href="${OFFICIAL}/cert"`],
  ['href="/last.json"', `href="${OFFICIAL}/last.json"`]
];

function rewriteLinks(html) {
  let out = html;
  for (const [from, to] of LINK_MAP) {
    if (!out.includes(from)) {
      throw new Error(`首页里找不到 ${from}，site.js 改过就同步改这个替换表`);
    }
    out = out.split(from).join(to);
  }
  return out;
}

const MIRROR_CSS = String.raw`
  .mirror-tip {
    max-width: 1100px; margin: 0 auto; padding: 10px 24px;
    color: var(--body); font-size: 12.5px; line-height: 1.6;
    background: var(--soft); border-bottom: 1px solid var(--hairline);
  }
  .mirror-tip b { color: var(--ink); font-weight: 600; }
  .mirror-tip a { color: var(--link); text-decoration: none; }
  .mirror-tip a:hover { text-decoration: underline; }
  @media (max-width: 620px) { .mirror-tip { padding: 10px 18px; } }
`;

function mirrorTip() {
  return `<div class="mirror-tip">
  <b>这是官网的静态镜像</b>（GitHub Pages）：只放介绍和下载入口，打不开官方域名时也能看。
  证书工具、公告、更新清单这些还在 <a href="${OFFICIAL}">${OFFICIAL.replace('https://', '')}</a>，
  <a href="${OFFICIAL}/cert">证书工具</a> · <a href="${OFFICIAL}/notice.json">客户端公告</a> · <a href="${OFFICIAL}/last.json">更新清单</a>
</div>`;
}

function build() {
  const meta = manifestInfo();
  // siteBody 的「下载」按钮在 Worker 上是 /simplelogin.exe，镜像里换掉
  const body = rewriteLinks(siteBody(meta));
  const html = `<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>SimpleLogin · 校园网登录助手</title>
<meta name="description" content="SimpleLogin：记住校园网账号、开机自动登录、掉线自动重连，托盘常驻。更新带签名校验，授权走分级证书链。">
<style>${PAGE_BASE_CSS}${SITE_CSS}${MIRROR_CSS}</style>
</head>
<body>
${mirrorTip()}
${body}
</body>
</html>
`;

  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, 'index.html'), html, 'utf8');
  // GitHub Pages 默认过 Jekyll，带下划线开头的路径会被吞，关掉省事
  writeFileSync(join(OUT, '.nojekyll'), '', 'utf8');
  console.log(`已生成 ${OUT}/index.html（${html.length} 字节，版本 ${meta.version || '未知'}）`);
}

build();
