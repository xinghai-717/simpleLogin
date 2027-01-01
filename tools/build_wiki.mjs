/**
 * 把 docs/wiki/*.md 渲染成静态 HTML，发到 SourceForge 的项目网页空间
 * （https://simplelogin.sourceforge.io/wiki/）。
 *
 * 为什么不直接写 SourceForge 的 wiki 工具：它只有 REST API 一条自动化路子，
 * 而 sourceforge.net 前面挂着 Cloudflare 的 JS 挑战，CI 里 curl 一律 403
 * （实测过 /rest/p/simplelogin/wiki/），所以改成往网页空间丢静态页。
 *
 * 不引依赖：这里用的 Markdown 语法就那几个（标题、列表、表格、引用、代码块、
 * 粗体、行内代码、链接），自己写一个够用的渲染器，省得每次构建都要 npm。
 */
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const SRC = join(ROOT, 'docs/wiki');
const OUT = join(ROOT, 'dist-wiki');

const SITE = 'SimpleLogin 使用手册';
const OFFICIAL = 'https://simplelogin.wrh6.qzz.io';
const REPO = 'https://github.com/xinghai-717/simpleLogin';

const esc = (s) =>
  String(s)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');

/** 行内：行内代码 → 粗体 → 链接。先转义，代码用占位符躲过后续替换 */
function inline(text) {
  const codes = [];
  let s = String(text).replace(/`([^`]+)`/g, (_, code) => {
    codes.push(code);
    return `\u0000${codes.length - 1}\u0000`;
  });
  s = esc(s);
  s = s.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
  s = s.replace(/\[([^\]]+)\]\(([^)]+)\)/g, (_, label, href) => {
    const external = /^https?:/i.test(href);
    const attrs = external ? ' target="_blank" rel="noreferrer"' : '';
    // .md/.lc 这类不以扩展名结尾的站内页，统一补成 .html
    const target = /^[A-Za-z0-9_-]+$/.test(href) ? `${href.toLowerCase()}.html` : href;
    return `<a href="${esc(target)}"${attrs}>${label}</a>`;
  });
  s = s.replace(/&lt;(https?:\/\/[^\s&]+)&gt;/g, '<a href="$1" target="_blank" rel="noreferrer">$1</a>');
  // 尖括号包起来的邮箱也变成 mailto，和 GitHub 的渲染保持一致
  s = s.replace(/&lt;([^\s&<>]+@[^\s&<>]+)&gt;/g, '<a href="mailto:$1">$1</a>');
  s = s.replace(/\u0000(\d+)\u0000/g, (_, i) => `<code>${esc(codes[Number(i)])}</code>`);
  return s;
}

function renderMarkdown(md) {
  const lines = md.replace(/\r\n/g, '\n').split('\n');
  const out = [];
  let i = 0;
  let para = [];
  const flushPara = () => {
    if (para.length) {
      out.push(`<p>${inline(para.join(' '))}</p>`);
      para = [];
    }
  };

  while (i < lines.length) {
    const line = lines[i];

    // 围栏代码块
    if (/^```/.test(line)) {
      flushPara();
      const body = [];
      i += 1;
      while (i < lines.length && !/^```/.test(lines[i])) body.push(lines[i++]);
      i += 1;
      out.push(`<pre><code>${esc(body.join('\n'))}</code></pre>`);
      continue;
    }

    // 表格：表头 + 分隔行
    if (/^\|/.test(line) && /^\|[\s:|-]+\|$/.test(lines[i + 1] || '')) {
      flushPara();
      const split = (row) => row.trim().replace(/^\||\|$/g, '').split('|').map((c) => c.trim());
      const head = split(line);
      i += 2;
      const rows = [];
      while (i < lines.length && /^\|/.test(lines[i])) rows.push(split(lines[i++]));
      out.push(
        `<div class="table-wrap"><table><thead><tr>${head.map((c) => `<th>${inline(c)}</th>`).join('')}</tr></thead><tbody>` +
          rows.map((r) => `<tr>${r.map((c) => `<td>${inline(c)}</td>`).join('')}</tr>`).join('') +
          '</tbody></table></div>'
      );
      continue;
    }

    // 标题
    const h = /^(#{1,4})\s+(.*)$/.exec(line);
    if (h) {
      flushPara();
      const level = h[1].length;
      out.push(`<h${level}>${inline(h[2])}</h${level}>`);
      i += 1;
      continue;
    }

    // 水平线
    if (/^---+$/.test(line.trim())) {
      flushPara();
      out.push('<hr>');
      i += 1;
      continue;
    }

    // 引用
    if (/^>\s?/.test(line)) {
      flushPara();
      const body = [];
      while (i < lines.length && /^>\s?/.test(lines[i])) body.push(lines[i++].replace(/^>\s?/, ''));
      out.push(`<blockquote>${inline(body.join(' '))}</blockquote>`);
      continue;
    }

    // 无序 / 有序列表（只支持一层，够这份手册用）
    if (/^(\s*)([-*]|\d+\.)\s+/.test(line)) {
      flushPara();
      const ordered = /^\s*\d+\.\s+/.test(line);
      const items = [];
      while (i < lines.length && /^(\s*)([-*]|\d+\.)\s+/.test(lines[i])) {
        items.push(lines[i++].replace(/^(\s*)([-*]|\d+\.)\s+/, ''));
      }
      const tag = ordered ? 'ol' : 'ul';
      out.push(`<${tag}>${items.map((t) => `<li>${inline(t)}</li>`).join('')}</${tag}>`);
      continue;
    }

    if (!line.trim()) {
      flushPara();
      i += 1;
      continue;
    }

    para.push(line.trim());
    i += 1;
  }
  flushPara();
  return out.join('\n');
}

/** 从 _Sidebar.md 里抠出导航链接，保持一份清单不两处维护 */
function navItems() {
  const md = readFileSync(join(SRC, '_Sidebar.md'), 'utf8');
  const items = [];
  for (const m of md.matchAll(/\[([^\]]+)\]\(([^)]+)\)/g)) {
    const [, label, href] = m;
    if (/^https?:/i.test(href)) continue;
    items.push({ label, href: `${href.toLowerCase()}.html`, key: href });
  }
  return items;
}

const PAGE_TITLES = {
  Home: '总览',
  Download: '下载与安装',
  Login: '首次登录与自动登录',
  Tray: '托盘、自启与状态守护',
  License: '授权与证书',
  FAQ: '常见问题与反馈'
};

const CSS = `
:root {
  --canvas: #ffffff; --soft: #f7f7f5; --ink: #1b1b19; --body: #43433f;
  --muted: #77776f; --hairline: #e6e5e0; --accent: #0a72c4; --accent-soft: #eaf3fb;
  --code-bg: #f4f4f2;
}
@media (prefers-color-scheme: dark) {
  :root {
    --canvas: #16161a; --soft: #1d1d22; --ink: #f2f2ef; --body: #c9c9c4;
    --muted: #8d8d86; --hairline: #2c2c33; --accent: #5aa9f0; --accent-soft: #1c2a38;
    --code-bg: #23232a;
  }
}
* { box-sizing: border-box; }
body {
  margin: 0; background: var(--canvas); color: var(--body);
  font: 15px/1.75 -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC",
        "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
  -webkit-font-smoothing: antialiased;
}
a { color: var(--accent); text-decoration: none; }
a:hover { text-decoration: underline; }
.layout { display: flex; max-width: 1180px; margin: 0 auto; gap: 40px; padding: 0 24px; }
nav.side {
  width: 208px; flex: 0 0 208px; padding: 28px 0 60px; position: sticky; top: 0;
  height: 100vh; overflow: auto;
}
nav.side .mark {
  display: flex; align-items: center; gap: 9px; margin-bottom: 18px;
}
nav.side .mark .dot {
  width: 26px; height: 26px; border-radius: 7px; background: var(--accent);
  color: #fff; font-weight: 700; font-size: 13px; display: grid; place-items: center;
}
nav.side .mark b { color: var(--ink); font-size: 14px; }
nav.side ul { list-style: none; margin: 0; padding: 0; }
nav.side li { margin: 1px 0; }
nav.side a {
  display: block; padding: 6px 10px; border-radius: 7px; color: var(--body);
  font-size: 13.5px;
}
nav.side a:hover { background: var(--soft); text-decoration: none; }
nav.side a.on { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
nav.side .sep { margin: 14px 10px; border-top: 1px solid var(--hairline); }
nav.side .ext { color: var(--muted); }
main { flex: 1 1 auto; min-width: 0; padding: 34px 0 90px; }
h1 { font-size: 27px; line-height: 1.35; margin: 0 0 18px; color: var(--ink); letter-spacing: -.01em; }
h2 { font-size: 19px; margin: 34px 0 12px; color: var(--ink); }
h3 { font-size: 16px; margin: 26px 0 10px; color: var(--ink); }
p { margin: 10px 0; }
ul, ol { margin: 10px 0; padding-left: 22px; }
li { margin: 5px 0; }
li > code, p > code { background: var(--code-bg); border-radius: 4px; padding: 1px 5px; font-size: 13px; }
pre {
  background: var(--code-bg); border: 1px solid var(--hairline); border-radius: 8px;
  padding: 12px 14px; overflow: auto; font-size: 13px; line-height: 1.6;
}
pre code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
blockquote {
  margin: 14px 0; padding: 10px 14px; border-left: 3px solid var(--accent);
  background: var(--soft); border-radius: 0 8px 8px 0; color: var(--body);
}
hr { border: 0; border-top: 1px solid var(--hairline); margin: 30px 0; }
.table-wrap { overflow-x: auto; margin: 14px 0; }
table { border-collapse: collapse; width: 100%; font-size: 13.5px; }
th, td { border: 1px solid var(--hairline); padding: 7px 10px; text-align: left; vertical-align: top; }
th { background: var(--soft); color: var(--ink); font-weight: 600; white-space: nowrap; }
footer {
  max-width: 1180px; margin: 0 auto; padding: 18px 24px 40px; color: var(--muted);
  font-size: 12.5px; border-top: 1px solid var(--hairline);
}
@media (max-width: 760px) {
  .layout { display: block; padding: 0 16px; }
  nav.side { position: static; width: auto; flex: none; height: auto; padding: 18px 0 6px; }
  nav.side ul { display: flex; flex-wrap: wrap; gap: 6px; }
  nav.side a { padding: 5px 9px; border: 1px solid var(--hairline); }
  main { padding-top: 12px; }
  h1 { font-size: 23px; }
}
`;

function layout({ title, body, active }) {
  const nav = navItems()
    .map((n) => `<li><a href="${n.href}"${n.key === active ? ' class="on"' : ''}>${esc(n.label)}</a></li>`)
    .join('');
  return `<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(title)}</title>
<meta name="description" content="SimpleLogin 校园网认证客户端使用手册：下载、登录、托盘自启、授权与常见问题。">
<link rel="stylesheet" href="style.css">
</head>
<body>
<div class="layout">
  <nav class="side">
    <div class="mark"><span class="dot">SL</span><b>SimpleLogin</b></div>
    <ul>${nav}</ul>
    <div class="sep"></div>
    <ul>
      <li><a class="ext" href="${REPO}" target="_blank" rel="noreferrer">GitHub 仓库</a></li>
      <li><a class="ext" href="${OFFICIAL}" target="_blank" rel="noreferrer">官方站点</a></li>
      <li><a class="ext" href="${REPO}/issues" target="_blank" rel="noreferrer">提交 issue</a></li>
    </ul>
  </nav>
  <main>
${body}
  </main>
</div>
<footer>SimpleLogin 使用手册 · 内容随仓库 <code>docs/wiki/</code> 更新 · 官方站点 ${OFFICIAL}</footer>
</body>
</html>
`;
}

function build() {
  const files = readdirSync(SRC).filter((f) => f.endsWith('.md'));
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, 'style.css'), CSS.trimStart(), 'utf8');

  let count = 0;
  for (const file of files) {
    const key = file.replace(/\.md$/, '');
    if (key === '_Sidebar') continue;
    const md = readFileSync(join(SRC, file), 'utf8');
    const html = renderMarkdown(md);
    const pageTitle = `${PAGE_TITLES[key] || key} · ${SITE}`;
    // Home 同时输出成 index.html，免得上层路径 404
    const names = key === 'Home' ? ['index.html', 'home.html'] : [`${key.toLowerCase()}.html`];
    for (const name of names) {
      writeFileSync(join(OUT, name), layout({ title: pageTitle, body: html, active: key }), 'utf8');
      count += 1;
    }
    console.log(`${file} -> ${names.join(', ')} (${html.length} 字节正文)`);
  }
  writeFileSync(join(OUT, '.nojekyll'), '', 'utf8');
  console.log(`共写出 ${count} 个页面到 dist-wiki/`);
}

build();
