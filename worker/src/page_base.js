/**
 * 所有网页共用的底层样式：设计令牌（Cloudflare 那套配色）、页面骨架、
 * 登录页、证书表格与树状图。
 *
 * 单独抽出来是因为 GitHub Pages 的静态镜像也要用同一份样式，
 * 不能为了镜像再抄一遍，不然改配色就得改两处。
 */

export const PAGE_BASE_CSS = String.raw`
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
`;
