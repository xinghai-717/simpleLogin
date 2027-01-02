# SimpleLogin

Windows 上的校园网认证客户端，用来替代浏览器里的锐捷 RG-SMP 登录页。开机自动登录，掉线自动重连，开机自动最小化到托盘。

目前只适配本校门户（默认 `http://192.168.8.206`，认证入口 `/smp/commonauth`）。

## 为什么写这个

浏览器登录要等门户跳转有时候还跳不出来，并且每次开机老师如果装了对讲软件也需要先手动联网。

## 功能

- 多账号切换，可以给账号起备注名
- 开机自启
- 状态守护：后台按间隔探测网络，被踢下线就自动重登，连续失败会停下等你手动处理
- 托盘常驻，关窗口不退出；重复启动只激活已有窗口
- 托盘右键菜单是软件自己画的（跟随主题色、圆角、右侧开关），除「打开主界面 / 状态守护 / 退出」外还有一个「选项」子菜单
- 门户要验证码时弹窗输入，可以刷新换一张
- 内置更新，下载后校验 SHA-256 和 Ed25519 签名
- 日志页实时看输出，登录失败会写清楚卡在哪一步

## 使用

1. 从 Release 页下载 `simple_login.exe`，单文件exe无需安装即可使用
2. 第一次运行填账号和密码，点上线
3. 密码交给 Windows 凭据管理器，程序自己不落盘，也不上传任何东西
4. 设置页能打开开机自启，也能调内存占用和网络检测的间隔（默认 0.5 秒、5 秒）
5. 右键托盘图标能开关「状态守护」，展开「选项」子菜单可以改开机自启、最小化到托盘、自动更新、公告弹窗这些开关，也可以直接跳到设置页

## 文件在哪

```
%APPDATA%\SimpleLogin\runtime\config\smp.toml    账号列表、在线字段、各种开关
%APPDATA%\SimpleLogin\logs\yy-mm-dd_HH-mm-ss_SimpleLogin.log    一次启动一个文件，留最近 14 个
%APPDATA%\SimpleLogin\license.key                调试授权（导入后才有）
```

登录失败时还会把门户返回的页面存成 `login_stage1.html`、`login_stage2.html`，用浏览器打开就能看到到底返回了什么。

## 更新

启动后联网查一次清单。默认先请求 `https://serverupdate.wrh6.qzz.io/simple_login`，那里可以挂一份
PCL 风格的下发 JSON：

```json
{
  "code": 0,
  "data": {
    "version_name": "Releases",
    "version": "2.3.0",
    "sha256": "…",
    "release_note": "<summary>标题</summary>正文",
    "url": "https://…/simplelogin.exe"
  }
}
```

客户端把它翻译成 shipup 的清单（版本比较、公告交给 shipup），清单里的 `url` / `sha256` / `size`
另存一份交给**自带的下载器**。这个接口挂了（非 0 code、请求失败）就回落到原来那个
反代 `last.json` 的地址；这个路径直接挂 `last.json` 也能用。`release_note` 会显示在下载/安装进度条下方。

新格式没有签名字段，所以清单本身不验 Ed25519，完整性靠 HTTPS + 包体 SHA-256；下载下来以后照样比
SHA-256 再替换、重启。

### 下载器（自己写的，不用 shipup 的）

shipup 内置下载器什么都用 `reqwest` 的默认值：不锁 HTTP 版本（协商到 h2 时单流吞吐 ≈ 流窗口 / RTT，
高 RTT 链路上会被压得很低）、64 KiB 读缓冲、超时给得很短。用户实测同一条清单链接只有 **443 KB/s**，
手动单线程能到 **10 MB/s 以上**。所以 `src/download.rs` 照 curl 的做法自己实现了一条下载链路：

- 强制 HTTP/1.1（`http1_only`）、单条连接，窗口由系统 TCP 自动调
- 256 KiB 读缓冲，系统调用和进度回调都比 64 KiB 少四倍
- 断点续传：失败从已有字节发 `Range: bytes=<n>-`，最多试 4 次
- 自己算 sha256，对不上直接删包报错
- 安装：当前 exe 改名成 `*.old` 留回滚备份 → 新包上位 → 交给 `restart` 拉起新进程
  （运行中的 exe 不能覆盖写，但能改名，所以这条路在任何 Windows 上都成立）

也不做 Range 分片：边缘缓存**不存 206 响应**，分片在缓存冷的 PoP 上每次都要 Worker 现去 GitHub 取一段，
实测 8 路分片 443 KB/s，比整包慢一个量级。整包 GET 才会被写进缓存，之后同机房的人全吃命中。

### 下载走哪个地址
只用云端清单里给的那个地址（`/exe/v<版本>/<sha 前 16 位>/simplelogin.exe`），客户端不再自己挑源，
也不做 GitHub 直连探测——清单说什么就下什么。这样链路上只有一条路，出问题看日志就能定位。

### 安装包在边缘缓存
Worker 的下载地址是版本化的：`/exe/v<版本>/<sha256 前 16 位>/simplelogin.exe`。清单里自动生成这个地址，
老客户端只认 `url` 字段也照样吃缓存。缓存按**上游 URL**分区（上游取 `releases/download/v<版本>/` 的资产），
所以换版本必然换缓存条目，不会出现「清单已经发了新版本、边缘还在吐旧包」。

实测（同一台机器、37 MB 整包）：缓存未命中时经 Worker 回源约 6.7 MB/s，命中后单流约 7.0 MB/s
（这台机器到 CF 的单连接带宽封顶），命中的字节已核对过 sha256。

不带版本号的 `/simplelogin.exe` 仍然可用，只是只缓存 5 分钟，避免换版本时边缘发旧包。

### 强制测试更新（仅 debug 构建）

debug 包里「关于」页有个折叠项「调试：强制测试更新系统」，两个按钮：

- **测试下载（不安装）**：忽略版本号比较，跑一遍 检查 → 下载 → sha256 校验，然后删掉临时包，
  不替换当前程序。用来验证清单、大小字段、下载速度、sha256 校验整条链路
- **完整测试（会替换当前程序）**：连安装一起跑，debug 版程序会被 release 包顶掉

清单地址默认打线上端点（debug 平时走 localhost 的本地调试服务器），要换就设环境变量
`SIMPLELOGIN_UPDATE_URL`。无界面版本：

```bash
# 只测下载与校验，把速度打到 stdout
simple_login.exe --update-selftest
# 连安装一起
simple_login.exe --update-selftest-install
```

## 公告

客户端每次打开都会拉一次 `https://simplelogin.wrh6.qzz.io/notice.json`，离线时用上一次的缓存渲染，
拉到新的就替换。

**发布公告有两个入口，Worker 读的时候按顺序取：**

1. **后台可视化编辑（推荐）**：打开 <https://simplelogin.wrh6.qzz.io/notice/admin>，用证书后台那套
   管理员密码登录（和 `/cert/admin` 同一个密码、同一个 24 小时 Cookie，登录过证书后台就免登录），
   在页面上增删改、调顺序、看客户端预览，点「保存并发布」写进 Workers KV 的 `notice` 键。
   每次覆盖都会把上一版存进 `notice:rev:<时间戳>`（留最近 10 版、60 天过期），页面上可以一键回滚；
   点「改回仓库内容」会删掉 KV 覆盖，客户端立刻读回仓库里的文件。
2. **仓库文件**：直接改 [`notice/notice.json`](notice/notice.json) 推 master 也行（Worker 带分钟级
   cache buster 去取，不用等 CDN 缓存过期）。只有在没在后台发布过、或者后台点过「改回仓库内容」时
   才走这条；两边都没有就返回一块空公告板，客户端显示「暂时没有公告」。

```json
{
  "updated": "2027-01-02T00:30:00+08:00",
  "notices": [
    {
      "id": "2027-01-02-notice-system",
      "title": "公告系统上线",
      "level": "info",
      "time": "2027-01-02T00:30:00+08:00",
      "body": "Markdown 正文",
      "link": "https://github.com/xinghai-717/simpleLogin",
      "link_text": "查看详情",
      "popup": true
    }
  ]
}
```

- `id` 是「读过就不打扰」的依据，同一条公告不要改 id；不写会按日期和序号自动生成（后台会自动保证不重复）
- `level` 取 `info` / `warn` / `critical`，只影响徽标颜色，不改排版
- `time` 写 ISO 字符串（`2027-01-02T00:30:00+08:00`，时区可省略、按 UTC 算）或者 Unix 秒都行
- `popup` 默认 `true`：新的公告会在启动时弹窗；置 `false` 就只在「公告」页里出现
- `body` 按 Markdown 渲染，字段名也认 `content` / `text` / `markdown`

「已读」只记在本地配置（`smp.toml` 的 `read_notices`），不上报；公告页里可以关掉「启动时弹出新公告」，
关掉后只在左侧导航和页面上标未读。

## 认证

大致是这样，细节在 `src/smp/client.rs`：

1. 请求 204 探针拿到拦截地址，302 里的 `url` 参数就是门户认证入口，顺便判断当前是离线还是在线
2. GET 登录页，解析隐藏字段（mac、userIp、nasIp、module、exponent 等几十个）
3. 按门户前端的算法加密密码：纯 RSA，Tom Wu BigInt 分块 modpow，没有 AES。加密前按 `secret_format` 拼成 `Pwd` 或 `PwdMac`
4. POST 到 `commonauth`，`kind=preLogin`。有的门户会返回一个自动提交的中间页，这种情况只把该页自带的隐藏域再提交一次
5. 成败不看页面文字，看 204 探针有没有放行。RG-SMP 的成功页和失败页用的是同一套模板，光看文字会误判

## 调试模式

发布包默认按发布模式跑，日志记到 INFO，联网状态下锁着账号设置。需要排查问题时可以在
「设置 → 高级」里导入一份调试授权，切到调试模式：日志会记 DEBUG 级、日志页也能看到，
联网时允许改账号设置。随手切换不用重新编包，切换后立刻生效。

授权是一行文本（`<base64 载荷>.<base64 签名>`），Ed25519 签名，私钥只在本地
`keys\license.key`，程序里编的是公钥，所以别人改 exe 也造不出能过验签的授权。
载荷里带授权等级、授权人、被授权人、授权信息和到期时间，界面照原样显示；到期后自动回落到发布模式。
等级分 `L1-User`（学生）、`L2-Admin`（老师等）、`L3-Owner`（仅维护者），只用来标注这把钥匙交给谁，
老授权没有等级字段时按 `L3-Owner` 显示。

签发证书要按层级来：根证书签顶级证书，顶级证书再签 L3 / L2 / L1，L3 还能签 L2，L2 还能签 L1。
同级和越级签发都会被拒绝。产出是一份多行 `.lc` 文件，一行一张证书，叶证书在前、根证书在最后。

根证书只生成一次，私钥留在自己机器上：

```
py -3.13 tools\certchain.py root --subject "星海" --days 3650 --out keys\root.lc --key keys\root.key --pub-out keys\root.pub
```

`keys\root.pub` 要内置进 `src/certchain.rs` 的 `ROOT_KEYS`，换根就得发新版。

往下签发：

```
py -3.13 tools\certchain.py issue --parent keys\root.lc --parent-key keys\root.key --level top --subject "顶级" --days 3650 --key keys\top.key --out keys\top.lc

py -3.13 tools\certchain.py issue --parent keys\top.lc --parent-key keys\top.key --level l3 --subject "某某" --days 3650 --note "维护者" --key keys\l3.key --out keys\l3.lc
```

`l3.lc` 就是可以导入软件的那份授权（3 行：L3、顶级、根）。校验一条链：

```
py -3.13 tools\certchain.py verify keys\l3.lc          # 打印各级与有效期
py -3.13 tools\certchain.py verify keys\l3.lc --ban    # 顺带查云端黑名单
```

想要界面版就双击 `tools\证书链工具.bat`，或者：

```
py -3.13 tools\certchain_gui.py
```

界面版同样依赖 PySide6（`pip install PySide6`），三个页签分别是生成根证书、签发下级证书、
查看与校验，逻辑和命令行完全共用。

## 编译

### CI 出的 debug 包

每次推 `master` 都会跑 `Build Debug`，构建成功后自动推到 SourceForge 文件库的对应目录
（FRS 登录名是 `xinghai,simplelogin`，路径 `/home/pfs/project/simplelogin/Debug/<平台>`）：

| 平台 | 文件名 | FRS 目录 |
| --- | --- | --- |
| Windows | `simplelogin_debug_<yyyy_mm_dd_hh_mm>.exe` | `Debug/Windows` |
| Linux | `simplelogin_debug_<yyyy_mm_dd_hh_mm>` | `Debug/Linux` |
| macOS | `simplelogin_debug_macos_<yyyy_mm_dd_hh_mm>.zip`（内含 ad-hoc 签名的 .app） | `Debug/macOS` |

时间戳都是北京时间、精确到分钟，不会互相覆盖；每个包旁边还有一份同时间戳的 `SHA256_*.txt`。
公开页面：<https://sourceforge.net/projects/simplelogin/files/Debug/>。
同时保留一份在 Actions artifact 里（`simplelogin-debug-x64` / `-linux` / `-macos`，14 天）。

macOS 那条**默认不跑**：Actions 页点 Run workflow 时勾上 `build_macos` 才构建并上传，
省 macOS runner 的钱；Windows 与 Linux 在每次 push 时都编并都上传。

### Windows

需要 Rust 1.98 以上和 MSVC 工具链。

```
cargo build --release --bin simple_login
```

### macOS

macOS 版现在能编能跑，但还没走签名公证，属于「自己用 / 内部分发」的状态。

```
cargo build --release --bin simple_login
packaging/macos/make_app.sh target/release/simple_login dist
open dist/SimpleLogin.app
```

打包脚本会用 `sips` + `iconutil` 从 `assets/app.png` 生成 `app.icns`，
补 `Info.plist`，再做一次 ad-hoc 签名（`codesign --sign -`）。

拿到别人给的 `.app` 时，第一次打开多半会被 Gatekeeper 拦下，解一下隔离属性：

```
xattr -dr com.apple.quarantine SimpleLogin.app
```

CI 每次 push 都会编 macOS 版（`Build Debug` 里的 `macos-debug` job），
产物是 `simplelogin-debug-macos`，解开就是能双击的 `SimpleLogin.app`。

几个和 Windows 不一样的地方：

- **托盘**：macOS 的 NSStatusItem 要等 NSApplication 起来才能建，所以是
  GUI 初始化之后再创建；建不出来只少个菜单栏图标，不影响主界面。
  Windows 的右键菜单不是系统菜单，而是 `src/traymenu.rs` 用 egui 画的浮层
  （跟着主题配色走，带「选项」子菜单）；Linux/macOS 仍然用系统菜单。
- **密钥**：密码存 Keychain（服务名 `SimpleLogin`），第一次读写系统会弹授权框，
  ad-hoc 签名能让它记住「是这个程序」，不然每次启动都问。
- **更新**：清单里目前只有 Windows 的包，macOS 上检查更新只报版本、
  引导去官网下载，绝不替换 `.app` 自身（一换签名就废了）。
- **自启**：走 LaunchAgent，程序路径是 `.app/Contents/MacOS/simple_login`。

发布分三步：改版本号、跑 Release 工作流、**在本机签清单**。

```
# 1. 改 Cargo.toml 版本号，写 tools\release-notes\<版本>.md，提交推送
# 2. Actions 手动跑 Release 工作流填版本号：只构建 exe 和 SHA256.txt，不签名
# 3. 本机用离线私钥签名并提交清单
python tools\sign_manifest.py sign --version 4.0.1 --exe dist\simplelogin.exe ^
    --url https://simplelogin.wrh6.qzz.io/simplelogin.exe ^
    --notes-file tools\release-notes\4.0.1.md --days 365
python tools\sign_manifest.py verify
git add latest.json && git commit -S -m "chore: 更新发布清单 4.0.1" && git push
```

签名私钥只在本机 `keys\ed25519.key`，**不进仓库、不进 GitHub Secret、不进 CI**。
客户端 4.0.1 起强制校验清单的 Ed25519 签名（载荷 `SimpleLogin-Update:v1`，
覆盖 version / sha256 / force / expires / seq），没有私钥就签不出能过验的清单——

> 即使 GitHub token 泄露、有人往仓库发恶意 Release，也推不到用户机器上。

清单带 `expires_at`（过期即拒）和 `version_seq`（序号只增不减），用来挡重放旧版本。

CI 只做兜底：推 master 编 debug 包（顺带编一遍 license-gen）。发版在 Actions 里手动跑
Release 工作流并填版本号，构建在 master 上进行、tag 由 action 创建，这样发版缓存能跨版本复用。

## 目录

```
src/smp/       认证：客户端、配置、RSA、表单解析
src/pages/     界面：首页、账号、设置、日志、关于
src/license.rs 调试授权：验签、到期判断、导入导出
src/mode.rs    运行模式：调试 / 发布开关
src/bin/       工具：license-gen（签发调试授权）
src/           窗口、托盘、单实例、更新、日志初始化
src/traymenu.rs 托盘右键菜单：egui 自绘的浮层（不跟系统菜单走）
tools/         发布脚本与更新说明
keys/          公钥（私钥本地保留）
```

## 官网镜像

官网本身跑在 Cloudflare Worker 上（`https://simplelogin.wrh6.qzz.io`，首页由 `worker/src/site.js` 渲染）。
为了让官方域名万一被墙/被拦时还能看到介绍和下载，同一份首页会顺带发到 GitHub Pages：
`tools/build_pages.mjs` 在 Actions 里直接把 `worker/src` 的样式和文案渲染成静态 `index.html`，
下载键指向 GitHub Release 直链，证书工具、公告、更新清单这些依赖 KV 的入口一律指回官方域名。
样式不另存一份——`pageCss()` 与镜像都从 `worker/src/page_base.js` 的 `PAGE_BASE_CSS` 取，改配色只改一处。

开关在仓库 Settings → Pages，Source 选 GitHub Actions；工作流是 `.github/workflows/pages.yml`。

## 代码镜像

master 的每一次提交（以及 `v*` tag）都会顺带镜像到 SourceForge 的 git 仓库，作为第三方备份：

```
git clone https://git.code.sf.net/p/simplelogin/code   # 只读
git clone ssh://<你的 SF 用户名>@git.code.sf.net/p/simplelogin/code   # 有写权限时
```

⚠️ 这是只读镜像，**PR、issue、发布都仍然在 GitHub 上**，不要往 SourceForge 推提交，下次镜像会被覆盖。

工作流 `.github/workflows/mirror-sourceforge.yml`：`git clone --mirror` 拉全量历史 → 按 SourceForge 官方公布的
主机密钥指纹钉死 `known_hosts` → `git push` 推 heads/tags → 核对两边 `master` 提交与分支/tag 数量。
默认不强推、不删分支（SF 上多出来的分支只报警告），需要时手动 `workflow_dispatch` 勾 `force` / `prune`。

凭据：仓库 Secrets 里放 `SOURCEFORGE_SSH_KEY`（部署私钥，公钥贴到 <https://sourceforge.net/auth/shell_services>）；
SF 用户名与 GitHub 不同时再加 `SOURCEFORGE_USER`，否则默认 `xinghai`。没有这个 secret 时工作流只发一条提示就跳过。

## 使用手册（wiki）

面向普通用户的手册正文在 `docs/wiki/`（Markdown，一页一个文件，`_Sidebar.md` 是导航），
`.github/workflows/wiki-publish.yml` 在改动它们时自动发两份：

| 去处 | 地址 | 方式 |
| --- | --- | --- |
| SourceForge 网页空间 | <https://simplelogin.sourceforge.io/wiki/> | `tools/build_wiki.mjs` 渲染成静态 HTML（无第三方依赖），rsync 走 SF 的 SSH 上传 |
| GitHub wiki | <https://github.com/xinghai-717/simpleLogin/wiki> | 直接把 `docs/wiki/*.md` 推进 `.wiki.git` |

为什么要绕一下：SourceForge 自带的 wiki 工具只能通过 REST API 自动化，而 `sourceforge.net`
前面有 Cloudflare 的 JS 挑战，CI 里访问 `/rest/...` 一律 403，所以改成往项目网页空间丢静态页。

本地预览：`node tools/build_wiki.mjs` 生成 `dist-wiki/`，浏览器直接打开 `dist-wiki/index.html` 就行。

GitHub wiki 那条要仓库先初始化过一次（Wiki 页点一次「Create the first page」），
没初始化时工作流打印提示并跳过，不判失败。

## 安全

发现安全问题**不要开公开 issue**，走 GitHub 的私密漏洞报告（仓库 Security → Report a vulnerability），
或发邮件到 <xinghai_717@outlook.com>。范围、时限、测试边界都写在 [SECURITY.md](SECURITY.md) 里。

## 许可

GPL-3.0，见 [LICENSE](LICENSE)。