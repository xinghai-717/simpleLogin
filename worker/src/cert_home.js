/**
 * /cert 首页（签发 + 查验）用到的样式和前端逻辑。
 * 前端逻辑只是字符串，由 index.js 原样塞进页面；真正跑起来是在浏览器里。
 */

export const CERT_HOME_CSS = String.raw`
  .tabs {
    display: flex; align-items: center; gap: 24px;
    border-bottom: 1px solid var(--hairline); margin: 4px 0 22px;
  }
  .tabs button, .tabs a {
    position: relative; border: 0; background: transparent; cursor: pointer;
    font: inherit; font-size: 14px; color: var(--muted); padding: 10px 0 12px;
    border-bottom: 2px solid transparent; text-decoration: none;
    transition: color .18s ease, border-color .18s ease;
  }
  .tabs button:hover, .tabs a:hover { color: var(--ink); }
  .tabs button[aria-selected="true"] {
    color: var(--ink); font-weight: 600; border-bottom-color: var(--primary);
  }
  .tabs button { margin-right: 0; }

  .card {
    border: 1px solid var(--hairline); border-radius: 8px; background: var(--canvas);
    padding: 18px 20px; margin-bottom: 16px;
  }
  .card h2 {
    margin: 0 0 4px; color: var(--ink); font-size: 15px; font-weight: 600;
  }
  .card .hint { margin: 0 0 14px; color: var(--muted); font-size: 12.5px; }
  .grid2 { display: grid; grid-template-columns: 1fr 1fr; gap: 16px; }
  .grid2 .card { margin-bottom: 0; }
  @media (max-width: 860px) { .grid2 { grid-template-columns: 1fr; } }

  textarea {
    width: 100%; resize: vertical; font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    font-size: 12px; line-height: 1.6; color: var(--ink);
    background: var(--soft); border: 1px solid var(--hairline); border-radius: 6px;
    padding: 10px 12px; outline: none;
    transition: border-color .18s ease, box-shadow .18s ease;
  }
  textarea:focus {
    border-color: var(--primary);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--primary) 16%, transparent);
  }
  textarea[readonly] { background: var(--soft); }

  .form-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 14px 18px; }
  @media (max-width: 860px) { .form-grid { grid-template-columns: 1fr; } }
  .form-cell { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
  .form-cell > label { color: var(--ink); font-size: 13px; font-weight: 500; }
  .form-cell input, .form-cell select {
    width: 100%; height: 36px; box-sizing: border-box;
    font: inherit; font-size: 13px; color: var(--ink); background: var(--canvas);
    border: 1px solid var(--hairline); border-radius: 6px; padding: 0 10px; outline: none;
    transition: border-color .18s ease, box-shadow .18s ease;
  }
  .form-cell select { padding-right: 6px; }
  .form-cell input:focus, .form-cell select:focus {
    border-color: var(--primary);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--primary) 16%, transparent);
  }
  .form-cell .sub { color: var(--muted); font-size: 12px; line-height: 1.5; }

  .row { display: flex; align-items: center; gap: 12px; margin-top: 10px; flex-wrap: wrap; }
  .actions { display: flex; justify-content: flex-end; gap: 10px; margin-top: 16px; }
  .btn-primary {
    border: 0; border-radius: 6px; cursor: pointer; font: inherit; font-weight: 600;
    background: var(--primary); color: #fff; padding: 9px 20px;
    transition: background .16s ease, opacity .16s ease, transform .1s ease;
  }
  .btn-primary:hover { background: var(--primary-deep); }
  .btn-primary:active { transform: scale(.995); }
  .btn-primary[disabled] { opacity: .55; cursor: not-allowed; }
  .check { display: inline-flex; align-items: center; gap: 7px; color: var(--body); font-size: 13px; cursor: pointer; }
  .check input { accent-color: var(--primary); width: 14px; height: 14px; }

  .banner {
    border-radius: 8px; padding: 14px 16px; margin-bottom: 16px; font-size: 13.5px;
    border: 1px solid var(--hairline); border-left-width: 3px; background: var(--soft);
  }
  .banner.ok { border-left-color: #17a34a; color: var(--body); }
  .banner.bad { border-left-color: var(--danger); color: var(--danger); }
  .banner strong { color: var(--ink); }

  .chain-row {
    display: flex; align-items: center; gap: 10px; padding: 10px 0;
    border-bottom: 1px solid var(--hairline-soft); font-size: 13px;
  }
  .chain-row:last-child { border-bottom: 0; }
  .chain-row .who { color: var(--ink); font-weight: 600; }
  .chain-row .meta { color: var(--muted); }
  .chain-row .mark-ok { color: #17a34a; margin-left: auto; }
  .chain-row .mark-bad { color: var(--danger); margin-left: auto; }
  .indent { margin-left: 18px; }

  .download { display: flex; gap: 10px; flex-wrap: wrap; margin-top: 10px; }
  .download a, .download button {
    font: inherit; font-size: 13px; text-decoration: none; color: var(--body);
    border: 1px solid var(--hairline); border-radius: 6px; padding: 6px 12px;
    background: var(--canvas); cursor: pointer;
    transition: border-color .16s ease, color .16s ease;
  }
  .download a:hover, .download button:hover { border-color: var(--primary); color: var(--ink); }
  .kv-inline { display: flex; gap: 14px; flex-wrap: wrap; color: var(--muted); font-size: 12.5px; }
  .kv-inline b { color: var(--ink); font-weight: 600; }
  .file-pick { display: none; }
`;

export const CERT_HOME_UI_JS = String.raw`
(function () {
  var C = window.SLCert;
  var $ = function (id) { return document.getElementById(id); };

  // ---------------- 页签 ----------------
  var tabBtns = Array.prototype.slice.call(document.querySelectorAll('.tabs [data-panel]'));
  var panels = { issue: $('panel-issue'), verify: $('panel-verify') };
  function showPanel(name) {
    tabBtns.forEach(function (b) {
      b.setAttribute('aria-selected', String(b.getAttribute('data-panel') === name));
    });
    Object.keys(panels).forEach(function (key) {
      if (panels[key]) panels[key].hidden = key !== name;
    });
    try { localStorage.setItem('cert-tab', name); } catch (e) {}
  }
  tabBtns.forEach(function (b) {
    b.addEventListener('click', function () { showPanel(b.getAttribute('data-panel')); });
  });
  var savedTab = 'issue';
  try { savedTab = localStorage.getItem('cert-tab') || 'issue'; } catch (e) {}
  showPanel(savedTab === 'verify' ? 'verify' : 'issue');

  function banner(node, kind, text) {
    node.innerHTML = '';
    var box = document.createElement('div');
    box.className = 'banner ' + kind;
    box.textContent = text;
    node.appendChild(box);
  }

  function download(name, text, mime) {
    var blob = new Blob([text], { type: mime || 'text/plain;charset=utf-8' });
    var url = URL.createObjectURL(blob);
    var a = document.createElement('a');
    a.href = url;
    a.download = name;
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    setTimeout(function () { URL.revokeObjectURL(url); }, 1500);
  }

  function copyText(text, btn) {
    var done = function () {
      var old = btn.textContent;
      btn.textContent = '已复制';
      setTimeout(function () { btn.textContent = old; }, 1200);
    };
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(done, done);
    } else {
      var ta = document.createElement('textarea');
      ta.value = text;
      document.body.appendChild(ta);
      ta.select();
      try { document.execCommand('copy'); } catch (e) {}
      document.body.removeChild(ta);
      done();
    }
  }

  function pickFile(cb) {
    var input = document.createElement('input');
    input.type = 'file';
    input.className = 'file-pick';
    input.addEventListener('change', function () {
      var file = input.files && input.files[0];
      if (!file) return;
      var reader = new FileReader();
      reader.onload = function () { cb(String(reader.result || ''), file.name); };
      reader.readAsText(file);
    });
    document.body.appendChild(input);
    input.click();
    return input;
  }

  // ---------------- 签发 ----------------
  var parentChain = $('parent-chain');
  var parentKey = $('parent-key');
  var parentStatus = $('parent-status');
  var issueOut = $('issue-result');
  var levelSel = $('issue-level');
  var issueBtn = $('do-issue');
  var parsedParent = null;

  function renderLevels(level) {
    levelSel.innerHTML = '';
    var allowed = (C.CHILDREN[level] || []);
    if (!allowed.length) {
      var opt = document.createElement('option');
      opt.value = '';
      opt.textContent = '本级已不能再签发';
      levelSel.appendChild(opt);
      return;
    }
    allowed.forEach(function (lv) {
      var o = document.createElement('option');
      o.value = lv;
      o.textContent = C.LEVEL_LABEL[lv] + '（' + lv + '）';
      if (lv === 'L2' && level === 'L3') o.disabled = true;
      levelSel.appendChild(o);
    });
    if (level === 'L3' && allowed.indexOf('L1') >= 0) levelSel.value = 'L1';
  }

  function refreshParent() {
    var text = parentChain.value.trim();
    parsedParent = null;
    if (!text) {
      parentStatus.textContent = '尚未加载父证书';
      levelSel.innerHTML = '';
      return;
    }
    var parsed;
    try {
      parsed = C.readChain(text);
    } catch (e) {
      parentStatus.textContent = '读不出证书：' + e.message;
      levelSel.innerHTML = '';
      return;
    }
    C.verifyChain(parsed.certs).then(function () {
      return parsed.bind ? C.verifyBind(parsed.bind, parsed.certs) : null;
    }).then(function () {
      var leaf = parsed.certs[0].payload;
      parsedParent = parsed;
      parentStatus.innerHTML = '';
      var line = document.createElement('span');
      line.className = 'kv-inline';
      line.innerHTML = '<span><b>' + escapeHtml(leaf.subject) + '</b></span>' +
        '<span>等级 <b>' + escapeHtml(C.levelText(leaf.level)) + '</b></span>' +
        '<span>有效期至 <b>' + escapeHtml(C.fmtTime(leaf.exp)) + '</b></span>' +
        '<span>剩余层数 <b>' + (leaf.max_depth === null ? '不限' : leaf.max_depth) + '</b></span>' +
        '<span>' + parsed.certs.length + ' 级</span>';
      parentStatus.appendChild(line);
      renderLevels(leaf.level);
      var hint = $('level-hint');
      if (hint) {
        var n = (C.CHILDREN[leaf.level] || []).length;
        hint.textContent = n
          ? '这张证书能往下签：' + (C.CHILDREN[leaf.level] || []).map(function (lv) { return C.LEVEL_LABEL[lv]; }).join('、')
          : '这张证书已到最底层，不能再签发下级';
      }
    }).catch(function (err) {
      parentStatus.textContent = '证书链校验失败：' + err.message;
      levelSel.innerHTML = '';
    });
  }

  function escapeHtml(s) {
    return String(s === null || s === undefined ? '' : s)
      .replace(/&/g, '&amp;').replace(/</g, '&lt;')
      .replace(/>/g, '&gt;').replace(/"/g, '&quot;');
  }

  parentChain.addEventListener('input', refreshParent);
  $('pick-parent').addEventListener('click', function () {
    pickFile(function (text) { parentChain.value = text.trim(); refreshParent(); });
  });
  $('pick-key').addEventListener('click', function () {
    pickFile(function (text, name) {
      parentKey.value = text.trim();
      parentKey.placeholder = name;
    });
  });

  function safeName(subject) {
    var base = String(subject || 'cert').replace(/[\\/:*?"<>|\s]+/g, '_').slice(0, 40);
    return base || 'cert';
  }

  issueBtn.addEventListener('click', function () {
    if (!parsedParent) {
      issueOut.hidden = false;
      banner(issueOut, 'bad', '先把父证书链粘进来（或者选一个 .lc 文件），等它显示签发者信息再签发。');
      return;
    }
    var keyText = parentKey.value.trim();
    var seed;
    try {
      seed = C.b64decode(keyText);
    } catch (e) {
      issueOut.hidden = false;
      banner(issueOut, 'bad', '父私钥解不开，应该是 .key 文件里的那一行 base64。');
      return;
    }
    if (seed.length !== 32) {
      issueOut.hidden = false;
      banner(issueOut, 'bad', '父私钥长度不对（应为 32 字节），确认拿的不是公钥或证书。');
      return;
    }

    issueBtn.disabled = true;
    var oldText = issueBtn.textContent;
    issueBtn.textContent = '签发中…';
    C.issue({
      parentChain: parentChain.value.trim(),
      parentSeed: seed,
      level: levelSel.value,
      subject: $('issue-subject').value,
      note: $('issue-note').value,
      days: Number($('issue-days').value || 0)
    }).then(function (out) {
      issueBtn.disabled = false;
      issueBtn.textContent = oldText;
      renderIssueResult(out);
    }).catch(function (err) {
      issueBtn.disabled = false;
      issueBtn.textContent = oldText;
      issueOut.hidden = false;
      banner(issueOut, 'bad', '签发失败：' + err.message);
    });
  });

  function renderIssueResult(out) {
    var name = safeName(out.payload.subject);
    issueOut.hidden = false;
    issueOut.innerHTML = '';
    var box = document.createElement('div');
    box.className = 'card';
    box.innerHTML =
      '<h2>签发完成</h2>' +
      '<p class="hint">下面这份证书链直接发给对方导入；私钥只给本级持有者，而且只在这次显示，记得下载保存。</p>' +
      '<div class="kv-inline" style="margin-bottom:12px">' +
      '<span>serial <b>' + escapeHtml(out.payload.serial) + '</b></span>' +
      '<span>等级 <b>' + escapeHtml(C.levelText(out.payload.level)) + '</b></span>' +
      '<span>有效期至 <b>' + escapeHtml(C.fmtTime(out.payload.exp)) + '</b></span>' +
      '<span>' + out.levels + ' 级</span></div>';

    var ta = document.createElement('textarea');
    ta.rows = 7;
    ta.readOnly = true;
    ta.value = out.chainText;
    box.appendChild(ta);

    var bar = document.createElement('div');
    bar.className = 'download';
    var copyBtn = document.createElement('button');
    copyBtn.type = 'button';
    copyBtn.textContent = '复制证书链';
    copyBtn.addEventListener('click', function () { copyText(out.chainText, copyBtn); });
    bar.appendChild(copyBtn);
    bar.appendChild(makeDownload(name + '.lc', out.chainText));
    bar.appendChild(makeDownload(name + '.key', out.keyText));
    bar.appendChild(makeDownload(name + '.pub', out.pubText));
    box.appendChild(bar);

    var warn = document.createElement('p');
    warn.className = 'hint';
    warn.style.marginTop = '10px';
    warn.textContent = '私钥文件（.key）只有本级持有者能拿；公钥（.pub）可以给管理员内置到客户端。';
    box.appendChild(warn);
    issueOut.appendChild(box);
  }

  function makeDownload(filename, text) {
    var a = document.createElement('a');
    a.textContent = filename;
    a.href = 'data:text/plain;charset=utf-8,' + encodeURIComponent(text);
    a.download = filename;
    a.addEventListener('click', function (e) {
      e.preventDefault();
      download(filename, text);
    });
    return a;
  }

  // ---------------- 查验证书 ----------------
  var verifyChainEl = $('verify-chain');
  var verifyOut = $('verify-result');
  var verifyBtn = $('do-verify');

  verifyChainEl.addEventListener('input', function () { verifyOut.innerHTML = ''; });
  $('pick-verify').addEventListener('click', function () {
    pickFile(function (text) {
      verifyChainEl.value = text.trim();
      verifyOut.innerHTML = '';
    });
  });

  verifyBtn.addEventListener('click', function () {
    var text = verifyChainEl.value.trim();
    if (!text) {
      banner(verifyOut, 'bad', '先把证书链粘进来。');
      return;
    }
    var parsed;
    try {
      parsed = C.readChain(text);
    } catch (e) {
      banner(verifyOut, 'bad', '解析失败：' + e.message);
      return;
    }
    verifyBtn.disabled = true;
    var oldText = verifyBtn.textContent;
    verifyBtn.textContent = '校验中…';

    var chainOk = false;
    C.verifyChain(parsed.certs).then(function () {
      chainOk = true;
      return parsed.bind ? C.verifyBind(parsed.bind, parsed.certs) : Promise.reject(new Error('缺少防跳级绑定行'));
    }).then(function () {
      var wantBan = $('check-ban').checked;
      return wantBan
        ? fetch('/cert/ban.json', { cache: 'no-store' }).then(function (r) { return r.json(); }).catch(function () { return null; })
        : null;
    }).then(function (ban) {
      verifyBtn.disabled = false;
      verifyBtn.textContent = oldText;
      renderVerifyResult(parsed, ban);
    }).catch(function (err) {
      verifyBtn.disabled = false;
      verifyBtn.textContent = oldText;
      verifyOut.innerHTML = '';
      banner(verifyOut, 'bad', (chainOk ? '绑定行校验失败：' : '校验失败：') + err.message);
      renderChainRows(parsed.certs, false);
    });
  });

  // 云端黑名单格式：{code:2, data:{"Ban_1":{"Key":"<签名或 serial>","Reason":"..."}}}
  // 和桌面端 certchain.rs 的 BanList 一致：Key 填签名 base64 或 serial
  function banEntries(json) {
    var out = {};
    var data = json && json.data;
    if (!data || typeof data !== 'object') return out;
    Object.keys(data).forEach(function (name) {
      var v = data[name];
      if (!v || typeof v !== 'object') return;
      var key = String(v.Key || v.key || '').trim();
      if (key) out[key] = String(v.Reason || v.reason || '未说明');
    });
    return out;
  }

  function banHit(entries, cert) {
    return entries[C.b64encode(cert.sig)] || entries[cert.payload.serial] || null;
  }

  function renderVerifyResult(parsed, banJson) {
    verifyOut.innerHTML = '';
    var entries = banEntries(banJson);
    var checkBan = $('check-ban').checked;
    var hitIndex = -1;
    var hitReason = '';
    if (checkBan) {
      parsed.certs.forEach(function (c, i) {
        if (hitIndex < 0) {
          var r = banHit(entries, c);
          if (r) { hitIndex = i; hitReason = r; }
        }
      });
    }

    if (!checkBan) {
      banner(verifyOut, 'ok', '校验通过：签名链、层级关系、防跳级绑定行都正确，共 ' + parsed.certs.length + ' 级。没查云端黑名单，需要的话勾上再验一次。');
    } else if (!banJson) {
      banner(verifyOut, 'ok', '校验通过：签名链、层级关系、防跳级绑定行都正确，共 ' + parsed.certs.length + ' 级。云端黑名单这次没拿到，本次跳过拉黑检查。');
    } else if (hitIndex >= 0) {
      var subject = parsed.certs[hitIndex].payload.subject || '（无主体）';
      banner(verifyOut, 'bad',
        '证书链本身合法，但链上第 ' + (hitIndex + 1) + ' 级「' + subject + '」已被拉黑：' + hitReason + '，客户端会拒绝导入。');
    } else {
      banner(verifyOut, 'ok', '校验通过：签名链、层级关系、防跳级绑定行都正确，共 ' + parsed.certs.length + ' 级，云端黑名单里也没命中。');
    }
    renderChainRows(parsed.certs, true);
  }

  function renderChainRows(certs, ok) {
    var box = document.createElement('div');
    box.className = 'card';
    var title = document.createElement('h2');
    title.textContent = '逐级结果';
    box.appendChild(title);
    var sub = document.createElement('p');
    sub.className = 'hint';
    sub.textContent = '从叶证书到根证书，每张的等级、主体、签发者和有效期。';
    box.appendChild(sub);

    certs.forEach(function (c, i) {
      var p = c.payload;
      var row = document.createElement('div');
      row.className = 'chain-row' + (i > 0 ? ' indent' : '');
      var badge = document.createElement('span');
      var up = String(p.level || '').toUpperCase();
      badge.className = 'badge ' + (up.indexOf('L3') === 0 ? 'l3' : up.indexOf('L2') === 0 ? 'l2' : up.indexOf('ROOT') === 0 ? 'l3' : 'l1');
      badge.textContent = p.level || '—';
      row.appendChild(badge);
      var who = document.createElement('span');
      who.className = 'who';
      who.textContent = p.subject || '（无主体）';
      row.appendChild(who);
      var meta = document.createElement('span');
      meta.className = 'meta';
      meta.textContent = '由 ' + (p.issuer || '—') + ' 签发 · serial ' + p.serial + ' · 有效期至 ' + C.fmtTime(p.exp);
      row.appendChild(meta);
      var mark = document.createElement('span');
      mark.className = ok ? 'mark-ok' : 'mark-bad';
      mark.textContent = ok ? '✓ 签名有效' : '✗ 未通过';
      row.appendChild(mark);
      box.appendChild(row);
    });
    verifyOut.appendChild(box);
  }
})();
`;
