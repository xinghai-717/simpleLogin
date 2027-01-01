/**
 * 官网首页（issue #33）：挂在同一个 Worker 的 `/` 上，和证书工具共用域名。
 *
 * 只出 HTML 片段，外层骨架（pageHead / </html>）由 index.js 拼。
 * 视觉沿用同一条 Cloudflare 规则：橙色主色、1px 描边、8px 圆角、无投影、暗色跟随系统。
 */

export const SITE_CSS = String.raw`
  .site-top {
    display: flex; align-items: center; gap: 12px;
    max-width: 1100px; margin: 0 auto; padding: 18px 24px;
  }
  .site-top .spacer { margin-left: auto; }
  .site-nav { display: flex; align-items: center; gap: 20px; }
  .site-nav a {
    color: var(--muted); font-size: 13.5px; text-decoration: none;
    transition: color .16s ease;
  }
  .site-nav a:hover { color: var(--ink); }
  .site-top .mark {
    width: 30px; height: 30px; border-radius: 8px; font-size: 13px;
  }

  .site-wrap { max-width: 1100px; margin: 0 auto; padding: 0 24px 72px; }

  .hero { padding: 44px 0 24px; max-width: 760px; }
  .hero h1 {
    margin: 0 0 14px; font-size: 40px; line-height: 1.18; font-weight: 600; color: var(--ink);
    letter-spacing: -.01em;
  }
  .hero h1 em {
    font-style: normal; color: var(--primary);
  }
  .hero p {
    margin: 0 0 26px; font-size: 16px; line-height: 1.7; color: var(--body); max-width: 620px;
  }
  .hero-actions { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; }
  .btn-lg {
    display: inline-flex; align-items: center; gap: 8px;
    border-radius: 6px; padding: 11px 22px; font-size: 14.5px; font-weight: 600;
    text-decoration: none; border: 1px solid transparent;
    transition: background .16s ease, border-color .16s ease, color .16s ease;
  }
  .btn-lg.primary { background: var(--primary); color: #fff; }
  .btn-lg.primary:hover { background: var(--primary-deep); }
  .btn-lg.ghost { background: transparent; color: var(--body); border-color: var(--hairline); }
  .btn-lg.ghost:hover { border-color: var(--primary); color: var(--ink); }
  .meta-line {
    margin-top: 16px; color: var(--muted); font-size: 12.5px;
    display: flex; gap: 16px; flex-wrap: wrap;
  }
  .meta-line code {
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 12px;
    color: var(--body);
  }

  .section-title {
    font-size: 15px; font-weight: 600; color: var(--ink);
    margin: 36px 0 4px;
  }
  .section-lead { margin: 0 0 18px; color: var(--muted); font-size: 13px; }

  .features { display: grid; grid-template-columns: repeat(3, 1fr); gap: 14px; }
  @media (max-width: 900px) { .features { grid-template-columns: 1fr 1fr; } }
  @media (max-width: 620px) {
    .features { grid-template-columns: 1fr; }
    .hero h1 { font-size: 30px; }
    .hero { padding: 30px 0 18px; }
    .site-top { padding: 14px 18px; }
    .site-wrap { padding: 0 18px 48px; }
    .site-nav { gap: 14px; }
    .site-top .brand span { display: none; }
  }
  .feature {
    border: 1px solid var(--hairline); border-radius: 8px; background: var(--canvas);
    padding: 16px 18px;
    transition: border-color .18s ease;
  }
  .feature:hover { border-color: color-mix(in srgb, var(--primary) 45%, var(--hairline)); }
  .feature h3 { margin: 0 0 6px; font-size: 14px; font-weight: 600; color: var(--ink); }
  .feature p { margin: 0; font-size: 12.8px; line-height: 1.65; color: var(--muted); }
  .feature .tag {
    display: inline-block; margin-bottom: 10px; padding: 2px 8px; border-radius: 4px;
    font-size: 11.5px; background: var(--primary-wash); color: var(--primary-deep);
  }

  .steps { display: grid; grid-template-columns: repeat(3, 1fr); gap: 14px; counter-reset: step; }
  @media (max-width: 720px) { .steps { grid-template-columns: 1fr; } }
  .step {
    border: 1px solid var(--hairline); border-radius: 8px; padding: 16px 18px; background: var(--canvas);
    position: relative;
  }
  .step::before {
    counter-increment: step; content: counter(step);
    position: absolute; top: 14px; right: 16px;
    font-size: 12px; color: var(--muted);
    border: 1px solid var(--hairline); border-radius: 999px;
    width: 22px; height: 22px; display: grid; place-items: center;
  }
  .step h3 { margin: 0 0 6px; font-size: 14px; font-weight: 600; color: var(--ink); }
  .step p { margin: 0; font-size: 12.8px; line-height: 1.65; color: var(--muted); }
  .step a { color: var(--link); text-decoration: none; }
  .step a:hover { text-decoration: underline; }
  /* 三步之后给 wiki 留个入口：左侧对齐，跟上方卡片网格左边缘齐平 */
  .quickstart-more { margin-top: 16px; display: flex; align-items: center; gap: 10px; }

  .site-foot {
    margin-top: 56px; padding-top: 20px; border-top: 1px solid var(--hairline);
    display: flex; align-items: center; gap: 16px; flex-wrap: wrap;
    color: var(--muted); font-size: 12.5px;
  }
  .site-foot .spacer { margin-left: auto; }
  .site-foot a { color: var(--muted); text-decoration: none; }
  .site-foot a:hover { color: var(--ink); }
`;

/** 首页主体。meta 里的字段可能缺（清单拉不到就只显示下载按钮） */
export function siteBody(meta) {
  const version = meta.version ? String(meta.version) : '';
  const notes = meta.notes ? String(meta.notes) : '';
  const sha = meta.sha ? String(meta.sha).slice(0, 12) : '';

  const versionLine = version
    ? `<div class="meta-line"><span>最新版本 <code>v${version}</code></span>${
        notes ? `<span>${notes}</span>` : ''
      }${sha ? `<span>SHA-256 <code>${sha}…</code></span>` : ''}</div>`
    : `<div class="meta-line"><span>下载的是当前发布的最新版本</span></div>`;

  return `<div class="site-top">
  <span class="mark">SL</span>
  <span class="brand">SimpleLogin<span>校园网登录助手</span></span>
  <div class="spacer"></div>
  <nav class="site-nav">
    <a href="#download">下载</a>
    <a href="/cert">证书工具</a>
    <a href="https://sourceforge.net/projects/simplelogin/" target="_blank" rel="noreferrer">SourceForge</a>
    <a href="https://github.com/xinghai-717/simpleLogin" target="_blank" rel="noreferrer">GitHub</a>
  </nav>
</div>

<main class="site-wrap">
  <section class="hero">
    <h1>连校园网这件事，<em>交给它就好</em></h1>
    <p>
      SimpleLogin 帮你记住账号、开机自动登录、掉线自动重连，缩进托盘安安静静待着。
      更新清单强制签名校验，授权走分级证书链，私钥始终留在你自己的电脑上。
    </p>
    <div class="hero-actions" id="download">
      <a class="btn-lg primary" href="/simplelogin.exe">下载 Windows 版</a>
      <a class="btn-lg ghost" href="#quickstart">三步开始</a>
    </div>
    ${versionLine}
  </section>

  <h2 class="section-title">它能做什么</h2>
  <p class="section-lead">都是登录校园网时真会遇到的麻烦事。</p>
  <div class="features">
    <div class="feature">
      <span class="tag">登录</span>
      <h3>一键登录</h3>
      <p>填一次账号密码就行，之后点一下「登录」，剩下的门户跳转、参数拼接都由程序处理。</p>
    </div>
    <div class="feature">
      <span class="tag">守护</span>
      <h3>掉线自动重连</h3>
      <p>后台按间隔探测网络，掉线就自己重连；连续失败会停下并在托盘提示，不会无限重试。</p>
    </div>
    <div class="feature">
      <span class="tag">常驻</span>
      <h3>托盘与开机自启</h3>
      <p>最小化到托盘，开机自动登录并缩进托盘，不占任务栏也不打扰你。</p>
    </div>
    <div class="feature">
      <span class="tag">安全</span>
      <h3>更新带签名</h3>
      <p>更新清单必须通过 Ed25519 签名校验才生效，伪造的 Release 推不动你的客户端。</p>
    </div>
    <div class="feature">
      <span class="tag">授权</span>
      <h3>分级证书链</h3>
      <p>L3 / L2 / L1 分级授权，可签发、可查验、可拉黑；隐患证书进黑名单后立刻失效。</p>
    </div>
    <div class="feature">
      <span class="tag">跨平台</span>
      <h3>Windows 与 Linux</h3>
      <p>同一套界面，跟随系统深浅色，还能自定义主题色，日志按天落盘方便排查。</p>
    </div>
  </div>

  <h2 class="section-title" id="quickstart">三步开始</h2>
  <p class="section-lead">不需要安装，下载即可运行。</p>
  <div class="steps">
    <div class="step">
      <h3>下载程序</h3>
      <p>点上面的「下载 Windows 版」，得到一个单文件 exe，放到哪都行。</p>
    </div>
    <div class="step">
      <h3>填账号</h3>
      <p>首次启动填校园网账号与密码，勾上「自动登录」，程序会在本地记住。</p>
    </div>
    <div class="step">
      <h3>可选：导入授权</h3>
      <p>管理员给了证书就用「设置 → 授权信息」导入；普通使用不需要授权。</p>
    </div>
  </div>
  <div class="quickstart-more">
    <a class="btn-lg ghost" href="https://simplelogin.sourceforge.io/wiki" target="_blank" rel="noreferrer">跳转 wiki</a>
  </div>

  <div class="site-foot">
    <span>SimpleLogin · 更新源 <code>simplelogin.wrh6.qzz.io</code></span>
    <div class="spacer"></div>
    <a href="/cert">证书工具</a>
    <a href="/last.json">更新清单</a>
    <a href="https://sourceforge.net/projects/simplelogin/" target="_blank" rel="noreferrer">SourceForge</a>
    <a href="https://github.com/xinghai-717/simpleLogin" target="_blank" rel="noreferrer">GitHub</a>
  </div>
</main>`;
}
