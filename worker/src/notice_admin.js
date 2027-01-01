/**
 * /notice/admin 公告后台的样式与前端逻辑。
 *
 * 和 cert_home.js 一个套路：CSS 与 JS 都只是字符串，由 index.js 原样塞进页面，
 * 真正跑起来是在浏览器里。视觉沿用同一条 Cloudflare 规则（橙色主色、1px 描边、
 * 8px 圆角、不用投影、暗色跟随系统），动画统一走 --ease。
 */

export const NOTICE_ADMIN_CSS = String.raw`
  /* ---- 工具条 ---- */
  .toolbar {
    display: flex; align-items: center; gap: 10px; flex-wrap: wrap;
    margin: 0 0 18px; padding: 12px 14px;
    border: 1px solid var(--hairline); border-radius: 8px; background: var(--soft);
    position: sticky; top: 0; z-index: 20;
    backdrop-filter: blur(8px);
  }
  .toolbar .spacer { margin-left: auto; }
  .toolbar .state { color: var(--muted); font-size: 12.5px; display: inline-flex; align-items: center; gap: 6px; }
  .toolbar .state .pip {
    width: 7px; height: 7px; border-radius: 999px; background: var(--muted);
    transition: background .2s var(--ease);
  }
  .toolbar .state.dirty { color: var(--danger); }
  .toolbar .state.dirty .pip { background: var(--danger); }
  .toolbar .state.saved .pip { background: #17a34a; }

  .tbtn {
    border: 1px solid var(--hairline); background: var(--canvas); color: var(--body);
    border-radius: 6px; padding: 7px 13px; font: inherit; font-size: 13px; cursor: pointer;
    white-space: nowrap; display: inline-flex; align-items: center; gap: 6px;
    transition: border-color .16s ease, color .16s ease, background .16s ease, transform .1s ease;
  }
  .tbtn:hover { border-color: var(--primary); color: var(--ink); }
  .tbtn:active { transform: translateY(1px); }
  .tbtn:disabled { opacity: .5; cursor: not-allowed; transform: none; }
  .tbtn.primary {
    background: var(--primary); border-color: var(--primary); color: #fff; font-weight: 600;
  }
  .tbtn.primary:hover { background: var(--primary-deep); border-color: var(--primary-deep); color: #fff; }
  .tbtn.primary[disabled] { opacity: .6; }

  /* ---- 公告卡片 ---- */
  .n-card {
    border: 1px solid var(--hairline); border-radius: 8px; background: var(--canvas);
    margin-bottom: 14px; overflow: hidden;
    animation: n-in .34s var(--ease) both;
    transition: border-color .2s var(--ease);
  }
  .n-card:hover { border-color: color-mix(in srgb, var(--primary) 32%, var(--hairline)); }
  @keyframes n-in { from { opacity: 0; transform: translateY(8px); } to { opacity: 1; transform: none; } }

  .n-head {
    display: flex; align-items: center; gap: 10px; padding: 11px 14px;
    background: var(--soft); border-bottom: 1px solid var(--hairline-soft);
    cursor: pointer; user-select: none;
  }
  .n-head .idx {
    color: var(--muted); font-size: 12px; font-variant-numeric: tabular-nums; min-width: 20px;
  }
  .n-head .title {
    flex: 1; min-width: 0; color: var(--ink); font-size: 14px; font-weight: 600;
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
  }
  .n-head .title.empty { color: var(--muted); font-weight: 400; font-style: italic; }
  .n-head .chev {
    color: var(--muted); font-size: 12px; transition: transform .22s var(--ease);
  }
  .n-card[data-open="1"] .n-head .chev { transform: rotate(180deg); }

  .lvl {
    font-size: 11.5px; font-weight: 600; letter-spacing: .02em;
    padding: 2px 8px; border-radius: 999px; white-space: nowrap;
  }
  .lvl.info { background: var(--hairline-soft); color: var(--muted); }
  .lvl.warn { background: #fff6e5; color: #9a6700; }
  .lvl.critical { background: var(--danger-wash); color: var(--danger); }
  @media (prefers-color-scheme: dark) {
    .lvl.warn { background: #2a2010; color: #e3b341; }
  }

  .mini {
    border: 1px solid var(--hairline); background: var(--canvas); color: var(--muted);
    width: 26px; height: 26px; border-radius: 6px; cursor: pointer; font: inherit; font-size: 12px;
    display: inline-grid; place-items: center; padding: 0;
    transition: border-color .16s ease, color .16s ease, background .16s ease;
  }
  .mini:hover { border-color: var(--primary); color: var(--ink); }
  .mini.danger:hover { border-color: var(--danger); color: var(--danger); }
  .mini[disabled] { opacity: .35; cursor: not-allowed; }

  .n-body {
    display: none; grid-template-columns: minmax(0, 1.25fr) minmax(0, 1fr);
    gap: 0; overflow: hidden;
  }
  /* 展开时给一段位移+淡入，收起直接消失：内容高度不固定，max-height 动画会裁切 */
  .n-card[data-open="1"] .n-body {
    display: grid;
    animation: n-body-in .28s var(--ease) both;
  }
  @keyframes n-body-in {
    from { opacity: 0; transform: translateY(-5px); }
    to { opacity: 1; transform: none; }
  }
  @media (max-width: 900px) {
    .n-body { grid-template-columns: minmax(0, 1fr); }
  }
  .n-fields { padding: 14px 16px 16px; min-width: 0; }
  .n-side {
    padding: 14px 16px 16px; border-left: 1px solid var(--hairline-soft);
    min-width: 0; align-self: start;
  }
  @media (max-width: 900px) {
    .n-side { border-left: 0; border-top: 1px solid var(--hairline-soft); }
  }

  .n-fields .form-grid { gap: 12px 16px; }
  .n-fields .form-cell textarea { min-height: 108px; font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
  .n-fields .form-cell input[type="datetime-local"] { padding-right: 6px; }

  /* ---- 预览 ---- */
  .pv-label {
    display: flex; align-items: center; gap: 6px; color: var(--muted);
    font-size: 11.5px; letter-spacing: .04em; text-transform: uppercase; margin-bottom: 10px;
  }
  .pv-card { border: 1px solid var(--hairline); border-radius: 8px; background: var(--canvas); padding: 12px 14px; }
  .pv-head { display: flex; align-items: baseline; gap: 8px; flex-wrap: wrap; margin-bottom: 8px; }
  .pv-head .pv-title { color: var(--ink); font-size: 13.5px; font-weight: 600; }
  .pv-head .pv-time { color: var(--muted); font-size: 11px; margin-left: auto; font-variant-numeric: tabular-nums; }
  .pv-body { color: var(--body); font-size: 13px; line-height: 1.62; }
  .pv-body p { margin: 0 0 8px; }
  .pv-body p:last-child { margin-bottom: 0; }
  .pv-body ul { margin: 0 0 8px; padding-left: 20px; }
  .pv-body li { margin: 2px 0; }
  .pv-body h3 { margin: 10px 0 6px; color: var(--ink); font-size: 13.5px; font-weight: 600; }
  .pv-body code {
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 12px;
    background: var(--soft); border: 1px solid var(--hairline-soft); border-radius: 4px; padding: 1px 4px;
  }
  .pv-body a { color: var(--link); }
  .pv-body .pv-empty { color: var(--muted); font-style: italic; }
  .pv-link {
    display: inline-block; margin-top: 8px; color: var(--link); font-size: 12px;
  }
  .pv-note { margin-top: 10px; color: var(--muted); font-size: 11.5px; line-height: 1.5; }

  /* ---- 提示条 / toast ---- */
  .banner .row { display: flex; align-items: center; gap: 10px; margin-top: 10px; }
  .banner .row .tbtn { padding: 5px 10px; font-size: 12px; }

  .toast {
    position: fixed; left: 50%; bottom: 28px; z-index: 90;
    transform: translateX(-50%) translateY(14px); opacity: 0;
    padding: 10px 16px; border-radius: 8px; font-size: 13px;
    border: 1px solid var(--hairline); background: var(--canvas); color: var(--ink);
    transition: opacity .22s var(--ease), transform .22s var(--ease);
    pointer-events: none; max-width: 78vw;
  }
  .toast.show { opacity: 1; transform: translateX(-50%) translateY(0); }
  .toast.ok { border-left: 3px solid #17a34a; }
  .toast.bad { border-left: 3px solid var(--danger); }

  .saved-hint { color: var(--muted); font-size: 12.5px; margin: 0 0 16px; }
  .saved-hint:empty { display: none; }
  .saved-hint b { color: var(--ink); font-weight: 600; }

  .foot-actions { display: flex; justify-content: flex-end; gap: 10px; margin-top: 4px; }
  .file-pick { display: none; }

  /* ---- 窄屏：工具条别一直粘在顶上，顶栏挤不下就收掉副标题 ---- */
  @media (max-width: 720px) {
    .toolbar { position: static; }
    .notice-bar { padding: 12px 16px; gap: 8px; }
    .notice-bar .brand span { display: none; }
    .notice-bar .session { display: none; }
    .notice-bar .bar-right { gap: 8px; }
    .notice-bar .ghost-btn { padding: 5px 9px; font-size: 12px; }
    #notice-main { padding: 0 16px 48px; }
    h1 { font-size: 24px; }
  }
`;

export const NOTICE_ADMIN_UI_JS = String.raw`
(function () {
  'use strict';
  var DATA = window.__NOTICE__ || {};
  var LIMITS = DATA.limits || { notices: 50, body: 12000 };

  var $ = function (id) { return document.getElementById(id); };
  var list = $('n-list');
  var banner = $('n-banner');
  var stateEl = $('n-state');
  var toastEl = $('n-toast');

  var model = {
    updated: DATA.board && DATA.board.updated ? DATA.board.updated : '',
    notices: (DATA.board && Array.isArray(DATA.board.notices) ? DATA.board.notices : []).map(normalize)
  };
  var meta = { source: DATA.source || 'empty', saved_at: DATA.saved_at || 0, revisions: DATA.revisions || [] };
  var dirty = false;
  var openIds = {};

  function normalize(n) {
    return {
      id: String(n.id || ''),
      title: String(n.title || ''),
      level: ['info', 'warn', 'critical'].indexOf(n.level) >= 0 ? n.level : 'info',
      time: n.time || '',
      body: String(n.body || ''),
      link: String(n.link || ''),
      link_text: String(n.link_text || '查看详情'),
      popup: n.popup !== false,
      _key: 'k' + Math.random().toString(36).slice(2, 9)
    };
  }

  // ---------------- 小工具 ----------------
  function esc(s) {
    return String(s == null ? '' : s)
      .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;').replace(/'/g, '&#39;');
  }
  function fmtLocal(iso) {
    if (!iso) return '—';
    var d = new Date(iso);
    if (isNaN(d.getTime())) return iso;
    return d.toLocaleString('zh-CN', { hour12: false });
  }
  function isoToInput(iso) {
    if (!iso) return '';
    var d = new Date(iso);
    if (isNaN(d.getTime())) return '';
    var pad = function (n) { return (n < 10 ? '0' : '') + n; };
    return d.getFullYear() + '-' + pad(d.getMonth() + 1) + '-' + pad(d.getDate()) +
      'T' + pad(d.getHours()) + ':' + pad(d.getMinutes());
  }
  function inputToIso(v) {
    if (!v) return '';
    var d = new Date(v);
    return isNaN(d.getTime()) ? '' : d.toISOString();
  }
  function nowInput() {
    return isoToInput(new Date().toISOString());
  }
  function autoId(n, index) {
    var d = n.time ? new Date(n.time) : new Date();
    if (isNaN(d.getTime())) d = new Date();
    var pad = function (x) { return (x < 10 ? '0' : '') + x; };
    var stamp = '' + d.getFullYear() + pad(d.getMonth() + 1) + pad(d.getDate());
    var base = (n.title || '').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');
    return (base ? base.slice(0, 32) : 'notice') + '-' + stamp + (index ? '-' + index : '');
  }
  var lvlText = { info: '公告', warn: '注意', critical: '重要' };

  var toastTimer = null;
  function toast(text, kind) {
    if (!toastEl) return;
    toastEl.textContent = text;
    toastEl.className = 'toast show ' + (kind || '');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { toastEl.className = 'toast ' + (kind || ''); }, 2600);
  }

  function markDirty(value) {
    dirty = value;
    renderState();
  }
  function renderState() {
    if (stateEl) {
      if (dirty) {
        stateEl.className = 'state dirty';
        stateEl.innerHTML = '<span class="pip"></span>有改动没保存';
      } else if (meta.saved_at) {
        stateEl.className = 'state saved';
        stateEl.innerHTML = '<span class="pip"></span>已发布到云端';
      } else {
        stateEl.className = 'state';
        stateEl.innerHTML = '<span class="pip"></span>还没在后台发布过';
      }
    }
    renderHeaderBits();
    var saveBtn = $('n-save');
    if (saveBtn) saveBtn.disabled = model.notices.length === 0 && !dirty;
  }

  /** 标题旁的来源徽标、上次发布时间、按钮可用状态，全部按当前状态重画 */
  function renderHeaderBits() {
    var tag = $('n-source-tag');
    if (tag) {
      tag.className = 'badge ' + (meta.source === 'kv' ? 'l3' : 'l1');
      tag.textContent = meta.source === 'kv' ? 'KV 已接管' : meta.source === 'repo' ? '仓库文件' : '空公告板';
    }
    var hint = $('n-savedat');
    if (hint) {
      if (meta.saved_at) {
        hint.innerHTML = '上次发布 <b>' + esc(fmtLocal(new Date(meta.saved_at).toISOString())) +
          '</b>，当前 ' + model.notices.length + ' 条';
      } else {
        hint.textContent = '';
      }
    }
    var reset = $('n-reset');
    if (reset) {
      reset.disabled = meta.source !== 'kv';
      reset.title = meta.source === 'kv'
        ? '清掉 KV 覆盖，客户端改读仓库里的 notice/notice.json'
        : '现在本来就用仓库内容';
    }
  }

  function bannerHtml() {
    if (meta.source === 'kv') {
      return '';
    }
    return '<div class="banner"><strong>现在客户端读的还是仓库里的 notice/notice.json</strong>' +
      '<p style="margin:6px 0 0">后台还没发布过公告。点「保存并发布」后，Worker 会以 KV 里的内容为准，' +
      '仓库文件变成兜底；想改回仓库内容随时点「改回仓库内容」。</p></div>';
  }
  function renderBanner() {
    if (!banner) return;
    banner.innerHTML = bannerHtml();
  }

  // ---------------- Markdown 预览（够用就好） ----------------
  var BT = String.fromCharCode(96);
  var RE_CODE = new RegExp(BT + '([^' + BT + ']+)' + BT, 'g');
  var RE_BOLD = /\*\*([^*]+)\*\*/g;
  var RE_LINK = /\[([^\]]+)\]\(([^)\s]+)\)/g;

  function inline(text) {
    var out = esc(text);
    out = out.replace(RE_CODE, function (_, code) { return '<code>' + code + '</code>'; });
    out = out.replace(RE_BOLD, '<strong>$1</strong>');
    out = out.replace(RE_LINK, function (_, label, url) {
      if (!/^https?:\/\//i.test(url)) return label;
      return '<a href="' + url + '" target="_blank" rel="noreferrer">' + label + '</a>';
    });
    return out;
  }
  function previewHtml(text) {
    var lines = String(text || '').split(/\r?\n/);
    var html = '';
    var inList = false;
    var para = [];
    function flushPara() {
      if (para.length) { html += '<p>' + para.map(inline).join('<br>') + '</p>'; para = []; }
    }
    function flushList() {
      if (inList) { html += '</ul>'; inList = false; }
    }
    lines.forEach(function (line) {
      var t = line.trim();
      if (!t) { flushPara(); flushList(); return; }
      var h = t.match(/^#{1,6}\s+(.*)$/);
      if (h) { flushPara(); flushList(); html += '<h3>' + inline(h[1]) + '</h3>'; return; }
      var li = t.match(/^[-*+]\s+(.*)$/);
      if (li) {
        flushPara();
        if (!inList) { html += '<ul>'; inList = true; }
        html += '<li>' + inline(li[1]) + '</li>';
        return;
      }
      flushList();
      para.push(t);
    });
    flushPara(); flushList();
    if (!html) html = '<p class="pv-empty">正文为空，客户端里只显示标题。</p>';
    return html;
  }

  // ---------------- 卡片渲染 ----------------
  function cardHtml(n, i) {
    var open = openIds[n._key] !== false;
    var titleText = n.title.trim() || '未命名公告';
    var timeText = n.time ? fmtLocal(n.time) : '无时间';
    return '<div class="n-card" data-key="' + n._key + '" data-i="' + i + '" data-open="' + (open ? '1' : '0') + '">' +
      '<div class="n-head" data-act="toggle">' +
        '<span class="idx">#' + (i + 1) + '</span>' +
        '<span class="lvl ' + n.level + '">' + lvlText[n.level] + '</span>' +
        '<span class="title' + (n.title.trim() ? '' : ' empty') + '">' + esc(titleText) + '</span>' +
        '<span class="muted mono" style="font-size:11.5px">' + (n.popup ? '弹窗' : '仅页面') + '</span>' +
        '<button class="mini" data-act="up" title="上移" ' + (i === 0 ? 'disabled' : '') + '>↑</button>' +
        '<button class="mini" data-act="down" title="下移" ' + (i === model.notices.length - 1 ? 'disabled' : '') + '>↓</button>' +
        '<button class="mini" data-act="dup" title="复制一条">⧉</button>' +
        '<button class="mini danger" data-act="del" title="删除">×</button>' +
        '<span class="chev">▾</span>' +
      '</div>' +
      '<div class="n-body">' +
        '<div class="n-fields">' +
          '<div class="form-grid">' +
            '<div class="form-cell" style="grid-column: 1 / -1">' +
              '<label>标题</label>' +
              '<input data-k="title" value="' + esc(n.title) + '" placeholder="公告标题，客户端里就是这一行的粗体">' +
            '</div>' +
            '<div class="form-cell">' +
              '<label>等级</label>' +
              '<select data-k="level">' +
                '<option value="info"' + (n.level === 'info' ? ' selected' : '') + '>公告（灰）</option>' +
                '<option value="warn"' + (n.level === 'warn' ? ' selected' : '') + '>注意（黄）</option>' +
                '<option value="critical"' + (n.level === 'critical' ? ' selected' : '') + '>重要（红）</option>' +
              '</select>' +
            '</div>' +
            '<div class="form-cell">' +
              '<label>时间</label>' +
              '<input type="datetime-local" data-k="time" value="' + esc(isoToInput(n.time)) + '">' +
            '</div>' +
            '<div class="form-cell" style="grid-column: 1 / -1">' +
              '<label>正文（Markdown）</label>' +
              '<textarea data-k="body" rows="6" placeholder="支持 加粗、行内代码、列表、链接 这类 Markdown 写法">' + esc(n.body) + '</textarea>' +
              '<span class="sub" data-role="count"></span>' +
            '</div>' +
            '<div class="form-cell">' +
              '<label>链接（可选）</label>' +
              '<input data-k="link" value="' + esc(n.link) + '" placeholder="https://…">' +
            '</div>' +
            '<div class="form-cell">' +
              '<label>链接文案</label>' +
              '<input data-k="link_text" value="' + esc(n.link_text) + '" placeholder="查看详情">' +
            '</div>' +
            '<div class="form-cell" style="grid-column: 1 / -1">' +
              '<label>id</label>' +
              '<input data-k="id" value="' + esc(n.id) + '" placeholder="留空自动生成">' +
              '<span class="sub">客户端靠 id 判断「读过没有」；改了 id 等于一条新公告，会再弹一次。</span>' +
            '</div>' +
            '<div class="form-cell" style="grid-column: 1 / -1">' +
              '<label class="check"><input type="checkbox" data-k="popup"' + (n.popup ? ' checked' : '') + '> 启动时弹窗提醒</label>' +
              '<span class="sub">不勾就只出现在「公告」页里，不弹窗打扰</span>' +
            '</div>' +
          '</div>' +
        '</div>' +
        '<div class="n-side">' +
          '<div class="pv-label"><span>客户端里大致长这样</span></div>' +
          '<div class="pv-card">' +
            '<div class="pv-head">' +
              '<span class="lvl ' + n.level + '">' + lvlText[n.level] + '</span>' +
              '<span class="pv-title">' + esc(n.title.trim() || '未命名公告') + '</span>' +
              '<span class="pv-time">' + esc(timeText) + '</span>' +
            '</div>' +
            '<div class="pv-body" data-role="preview">' + previewHtml(n.body) + '</div>' +
            (n.link ? '<a class="pv-link" href="' + esc(n.link) + '" target="_blank" rel="noreferrer">' + esc(n.link_text || '查看详情') + '</a>' : '') +
          '</div>' +
          '<p class="pv-note">时间和等级只在客户端里染色，正文按 Markdown 渲染；' + (n.popup ? '这条会在启动时弹窗。' : '这条只挂在公告页里，不弹窗。') + '</p>' +
        '</div>' +
      '</div>' +
    '</div>';
  }

  function renderList() {
    if (!list) return;
    if (!model.notices.length) {
      list.innerHTML = '<div class="empty"><p class="empty-title">还没有公告</p>' +
        '<p class="muted" style="margin:0">点上面的「新增公告」写第一条；也可以点「改回仓库内容」把仓库里的公告拉过来。</p></div>';
      return;
    }
    list.innerHTML = model.notices.map(cardHtml).join('');
  }

  function updateCounters() {
    Array.prototype.forEach.call(list.querySelectorAll('.n-card'), function (card) {
      var key = card.getAttribute('data-key');
      var n = model.notices.filter(function (x) { return x._key === key; })[0];
      if (!n) return;
      var counter = card.querySelector('[data-role="count"]');
      if (counter) {
        var len = n.body.length;
        counter.textContent = len + ' / ' + LIMITS.body + ' 字' + (len > LIMITS.body ? '（超了会被截断）' : '');
        counter.style.color = len > LIMITS.body ? 'var(--danger)' : '';
      }
    });
  }

  function nodeOf(key) {
    return model.notices.filter(function (n) { return n._key === key; })[0] || null;
  }
  function cardOf(el) {
    while (el && el !== document.body) {
      if (el.classList && el.classList.contains('n-card')) return el;
      el = el.parentNode;
    }
    return null;
  }

  // ---------------- 交互 ----------------
  function rerender() {
    renderList();
    updateCounters();
    renderState();
  }

  list.addEventListener('click', function (e) {
    var btn = e.target.closest ? e.target.closest('[data-act]') : null;
    if (!btn) return;
    var card = cardOf(btn);
    if (!card) return;
    var key = card.getAttribute('data-key');
    var n = nodeOf(key);
    if (!n) return;
    var act = btn.getAttribute('data-act');
    var i = model.notices.indexOf(n);

    if (act === 'toggle') {
      var openNow = card.getAttribute('data-open') === '1';
      card.setAttribute('data-open', openNow ? '0' : '1');
      openIds[key] = !openNow;
      return;
    }
    if (act === 'up' && i > 0) {
      model.notices.splice(i, 1);
      model.notices.splice(i - 1, 0, n);
      markDirty(true); rerender(); return;
    }
    if (act === 'down' && i < model.notices.length - 1) {
      model.notices.splice(i, 1);
      model.notices.splice(i + 1, 0, n);
      markDirty(true); rerender(); return;
    }
    if (act === 'dup') {
      var copy = normalize(JSON.parse(JSON.stringify(n)));
      copy._key = 'k' + Math.random().toString(36).slice(2, 9);
      copy.id = '';
      model.notices.splice(i + 1, 0, copy);
      openIds[copy._key] = true;
      markDirty(true); rerender(); return;
    }
    if (act === 'del') {
      if (!confirm('删掉这条公告？保存并发布后才对客户端生效。')) return;
      model.notices.splice(i, 1);
      markDirty(true); rerender(); return;
    }
  });

  list.addEventListener('input', function (e) {
    var el = e.target;
    var k = el.getAttribute && el.getAttribute('data-k');
    if (!k) return;
    var card = cardOf(el);
    if (!card) return;
    var n = nodeOf(card.getAttribute('data-key'));
    if (!n) return;

    if (k === 'popup') n.popup = el.checked;
    else if (k === 'time') n.time = inputToIso(el.value);
    else n[k] = el.value;

    if (k === 'time' || k === 'level' || k === 'popup' || k === 'title') {
      refreshCard(card, n);
    }
    if (k === 'body') {
      var pv = card.querySelector('[data-role="preview"]');
      if (pv) pv.innerHTML = previewHtml(n.body);
      updateCounters();
    }
    markDirty(true);
  });
  list.addEventListener('change', function (e) {
    var el = e.target;
    var k = el.getAttribute && el.getAttribute('data-k');
    if (!k) return;
    var card = cardOf(el);
    var n = card && nodeOf(card.getAttribute('data-key'));
    if (!n) return;
    refreshCard(card, n);
    markDirty(true);
  });

  /** 只重画卡片头部和预览头部，避免打字时整卡重建把焦点弄丢 */
  function refreshCard(card, n) {
    var head = card.querySelector('.n-head');
    if (head) {
      var lvl = head.querySelector('.lvl');
      if (lvl) { lvl.className = 'lvl ' + n.level; lvl.textContent = lvlText[n.level]; }
      var title = head.querySelector('.title');
      if (title) {
        title.textContent = n.title.trim() || '未命名公告';
        title.className = 'title' + (n.title.trim() ? '' : ' empty');
      }
      var flags = head.querySelectorAll('.muted.mono');
      if (flags.length) flags[0].textContent = n.popup ? '弹窗' : '仅页面';
    }
    var pvHead = card.querySelector('.pv-head');
    if (pvHead) {
      var pl = pvHead.querySelector('.lvl');
      if (pl) { pl.className = 'lvl ' + n.level; pl.textContent = lvlText[n.level]; }
      var pt = pvHead.querySelector('.pv-title');
      if (pt) pt.textContent = n.title.trim() || '未命名公告';
      var pm = pvHead.querySelector('.pv-time');
      if (pm) pm.textContent = n.time ? fmtLocal(n.time) : '无时间';
    }
    var side = card.querySelector('.n-side');
    if (side) {
      var note = side.querySelector('.pv-note');
      if (note) {
        note.textContent = '时间和等级只在客户端里染色，正文按 Markdown 渲染；' +
          (n.popup ? '这条会在启动时弹窗。' : '这条只挂在公告页里，不弹窗。');
      }
    }
  }

  // ---------------- 工具条 ----------------
  var addBtn = $('n-add');
  if (addBtn) addBtn.addEventListener('click', function () {
    var n = normalize({ title: '', level: 'info', time: new Date().toISOString(), popup: true, link_text: '查看详情' });
    model.notices.unshift(n);
    openIds[n._key] = true;
    markDirty(true);
    rerender();
    var first = list.querySelector('.n-card input[data-k="title"]');
    if (first) first.focus();
  });

  function payload(action, extra) {
    // 手填的 id 先占位，自动生成的再往后挑不重复的
    var used = {};
    model.notices.forEach(function (n) {
      var id = (n.id || '').trim();
      if (id) used[id] = true;
    });
    var body = {
      updated: model.updated,
      notices: model.notices.map(function (n, i) {
        var id = (n.id || '').trim();
        if (!id) {
          var base = autoId(n, i + 1);
          id = base;
          var bump = 1;
          while (used[id]) { bump++; id = base + '-' + bump; }
          used[id] = true;
        }
        return {
          id: id,
          title: n.title.trim(),
          level: n.level,
          time: n.time || '',
          body: n.body,
          link: n.link.trim(),
          link_text: (n.link_text || '查看详情').trim(),
          popup: Boolean(n.popup)
        };
      })
    };
    return Object.assign({ action: action }, body, extra || {});
  }

  function api(method, body) {
    return fetch('/notice/admin.json', {
      method: method,
      headers: { 'content-type': 'application/json', 'x-fetch': '1' },
      body: method === 'GET' ? undefined : JSON.stringify(body)
    }).then(function (res) {
      return res.json().then(function (data) { return { ok: res.ok, status: res.status, data: data }; });
    });
  }

  function applyServer(data) {
    if (!data) return;
    meta.source = data.source || 'kv';
    meta.saved_at = data.saved_at || Date.now();
    meta.revisions = data.revisions || meta.revisions;
    if (data.board && Array.isArray(data.board.notices)) {
      model.updated = data.board.updated || model.updated;
      model.notices = data.board.notices.map(normalize);
    }
    renderBanner();
    rerender();
    renderRevBtn();
  }

  var saveBtn = $('n-save');
  if (saveBtn) saveBtn.addEventListener('click', function () {
    if (!model.notices.length) { toast('至少写一条公告', 'bad'); return; }
    for (var i = 0; i < model.notices.length; i++) {
      if (!model.notices[i].title.trim()) { toast('第 ' + (i + 1) + ' 条还没写标题', 'bad'); return; }
    }
    saveBtn.disabled = true;
    var old = saveBtn.textContent;
    saveBtn.textContent = '发布中…';
    api('POST', payload('save')).then(function (r) {
      saveBtn.disabled = false;
      saveBtn.textContent = old;
      if (r.ok) {
        dirty = false;
        applyServer(r.data && r.data.data ? r.data.data : r.data);
        toast('已发布，客户端下次启动就能看到', 'ok');
      } else {
        toast((r.data && r.data.message) || '保存失败', 'bad');
      }
    }).catch(function (e) {
      saveBtn.disabled = false;
      saveBtn.textContent = old;
      toast('保存失败：' + e.message, 'bad');
    });
  });

  var resetBtn = $('n-reset');
  if (resetBtn) resetBtn.addEventListener('click', function () {
    if (meta.source !== 'kv') { toast('现在本来就用仓库内容', ''); return; }
    if (!confirm('清掉后台发布的公告，改回仓库里的 notice/notice.json？客户端会立刻读回仓库版本。')) return;
    api('POST', { action: 'reset' }).then(function (r) {
      if (r.ok) {
        var d = r.data && r.data.data ? r.data.data : r.data;
        applyServer(d);
        toast('已改回仓库内容', 'ok');
      } else {
        toast((r.data && r.data.message) || '操作失败', 'bad');
      }
    });
  });

  var revBtn = $('n-rev');
  function renderRevBtn() {
    if (!revBtn) return;
    var has = meta.revisions && meta.revisions.length;
    revBtn.disabled = !has;
    revBtn.title = has ? '恢复 ' + fmtLocal(new Date(meta.revisions[0]).toISOString()) + ' 发布的那版' : '还没有可恢复的历史版本';
  }
  if (revBtn) revBtn.addEventListener('click', function () {
    if (!meta.revisions || !meta.revisions.length) return;
    var ts = meta.revisions[0];
    if (!confirm('恢复到 ' + fmtLocal(new Date(ts).toISOString()) + ' 的那一版？当前内容会被替换（仍可在历史里找回）。')) return;
    api('POST', { action: 'restore', ts: ts }).then(function (r) {
      if (r.ok) {
        applyServer(r.data && r.data.data ? r.data.data : r.data);
        toast('已恢复上一版', 'ok');
      } else {
        toast((r.data && r.data.message) || '恢复失败', 'bad');
      }
    });
  });
  renderRevBtn();

  var exportBtn = $('n-export');
  if (exportBtn) exportBtn.addEventListener('click', function () {
    var out = { updated: new Date().toISOString(), notices: payload('save').notices };
    var text = JSON.stringify(out, null, 2);
    var blob = new Blob([text], { type: 'application/json;charset=utf-8' });
    var url = URL.createObjectURL(blob);
    var a = document.createElement('a');
    a.href = url;
    a.download = 'notice.json';
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    setTimeout(function () { URL.revokeObjectURL(url); }, 1000);
  });

  var importBtn = $('n-import-btn');
  var importFile = $('n-import-file');
  if (importBtn && importFile) {
    importBtn.addEventListener('click', function () { importFile.click(); });
    importFile.addEventListener('change', function () {
      var file = importFile.files && importFile.files[0];
      if (!file) return;
      var reader = new FileReader();
      reader.onload = function () {
        try {
          var parsed = JSON.parse(String(reader.result));
          var arr = Array.isArray(parsed) ? parsed : (parsed.notices || []);
          if (!Array.isArray(arr) || !arr.length) throw new Error('文件里没有 notices 数组');
          model.notices = arr.map(normalize);
          model.updated = parsed.updated || '';
          markDirty(true);
          rerender();
          toast('已导入 ' + arr.length + ' 条，记得点保存发布', 'ok');
        } catch (err) {
          toast('导入失败：' + err.message, 'bad');
        }
        importFile.value = '';
      };
      reader.readAsText(file);
    });
  }

  window.addEventListener('beforeunload', function (e) {
    if (!dirty) return;
    e.preventDefault();
    e.returnValue = '';
  });

  // ---------------- 启动 ----------------
  renderBanner();
  rerender();
})();
`;
