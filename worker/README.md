# 更新代理 Worker

`src/index.js` 就是跑在 `simplelogin.wrh6.qzz.io` 上的那份脚本，改完推到 master 由
`.github/workflows/deploy-worker.yml` 自动部署（只认 `worker/**` 的改动，改 Rust 代码不会触发）。

## 路由

| 路径 | 作用 |
| --- | --- |
| `GET /` | 官网首页：介绍 + 下载入口 + 最新版本信息（清单拉不到时只留下载按钮） |
| `GET /last.json` | 原样代理仓库根目录的 `latest.json`（回落清单） |
| `GET /simple_login` | 把 `latest.json` 翻成 PCL 风格的 `{ code, data }` |
| `GET /simplelogin.exe` | 流式代理最新 Release 里的 exe，支持 Range / HEAD；先打不需要 token 的 `releases/latest/download` 直链，不通才回落 GitHub API |
| `GET /cert/ban.json` | 原样代理仓库根的 `cert/ban.json`（证书黑名单） |
| `GET /cert/hwid.json` | 原样代理仓库根的 `cert/hwid.json`（允许签发 L2 的电脑白名单） |
| `POST /cert/report` | 客户端检查更新时上报本机证书的公开信息，写进 KV |
| `GET /cert` | 证书工具首页：**签发证书** + **查验证书**，都在浏览器本地算，不用登录 |
| `GET /cert/admin` | 证书后台（表格 + 树状图 + 详情抽屉），**必须登录** |
| `POST /cert/login` | 登录，成功下发 24 小时 HttpOnly Cookie，带限速防爆破 |
| `GET /cert/logout` | 退出登录，清 Cookie |
| `GET /cert/list.json` | 同样的数据，机器可读（要同一个登录 Cookie） |

## 依赖的环境变量

| 名称 | 类型 | 说明 |
| --- | --- | --- |
| `SOURCE_URL` | 普通变量（可选） | 清单源地址，不填用脚本里的 GitHub raw 默认值 |
| `BAN_SOURCE_URL` | 普通变量（可选） | 黑名单源地址，不填用 `cert/ban.json` 的 raw 地址 |
| `HWID_SOURCE_URL` | 普通变量（可选） | 签发白名单源地址，不填用 `cert/hwid.json` 的 raw 地址 |
| `GITHUB_TOKEN` | Secret | 拉 `api.github.com/releases/latest` 用，public 仓库只读 PAT 即可 |
| `CERTS` | KV 命名空间绑定 | 存证书上报记录和登录限速计数，绑定名必须是 `CERTS`（详见下面「证书登记」） |
| `CERT_ADMIN_PASSWORD` | Secret | 登记页登录密码，**不配置的话 `/cert` 直接提示「还没设置访问密码」** |
| `CERT_ADMIN_USER` | 普通变量（可选） | 登录账号，默认 `admin` |

两个都在面板配置：Workers → 该 Worker → Settings → Variables and Secrets。
`GITHUB_TOKEN` 选了 Secret 之后就不会被部署覆盖，改代码不用重配。

## 日志

`wrangler.toml` 里开了 Workers 观测（`[observability]` + `[observability.logs]`，
`invocation_logs = true`、抽样率 1），日志走 Cloudflare 的 Logs：

- 面板：Workers → simplelogin → Logs（可实时看，也能按时间回查）
- 命令行：`npx wrangler tail simplelogin --format pretty`（本地装了 wrangler 时）

代码里的日志都在 `src/log.js`，统一输出**一行一个 JSON**：

```json
{"level":"error","event":"cert_kv_put_failed","ts":"2027-01-01T07:48:52.443Z","rid":"81e8ec04","key":"cert:abcd","serial":"abcd","error":{"name":"Error","message":"quota exceeded","stack":"..."}}
```

约定：

- `rid` 是每次请求的短 id，同一次请求的所有日志都带同一个；出错的响应会带
  `x-request-id: <rid>`（JSON 响应里也有 `request_id`），拿它去 Logs 里搜就能看到这次请求的全过程
- `event` 命名是「名词_动词过去式」，可以直接按名字过滤，常用的有：
  `manifest_upstream_failed`、`manifest_parse_failed`、`source_upstream_failed`、
  `release_api_failed`、`release_asset_missing`、`release_download_failed`、
  `cert_report_bad_json`、`cert_kv_put_failed`、`cert_kv_get_failed`、`cert_report_all_failed`、
  `login_failed`、`login_locked`、`unhandled_exception`
- `request` / `request_failed` 是每次请求的收尾行，带 `status`、`ms`、`colo`、`country`
- 不写密码、Cookie、私钥；IP 会被 `maskIp` 掐成 `1.2.x.x` 这种，够定位又不留完整地址

另外 `POST /cert/report` 的响应里现在会回 `{ saved, failed }`，KV 全部写失败时返回 500
（提示看日志），只失败一部分仍然返回 200 并带 `failed` 计数。

## 维护证书黑名单

改仓库根的 `cert/ban.json` 就够了，推上去 Worker 立刻转发生效，不用发版：

```json
{
  "code": 2,
  "data": {
    "Ban_1": {
      "Reason": "证书私钥外泄",
      "Key": "证书签名 base64 或 serial"
    }
  }
}
```

`Key` 填证书签名（base64）或 serial 都认，客户端会先拿签名比、再拿 serial 比。
`code` 必须是 2，客户端写死校验这个值。链上任意一张命中都会拒绝导入，
叶证书自己没中、只是上级被拉黑的，界面会写「上级证书已被拉黑」。

## 维护签发白名单

L3 签 L2 时，签发工具会先取本机 HWID、再问云端 `cert/hwid.json`，不在名单里就拒绝。
加一台机器：

1. 在那台电脑上跑 `python tools/certchain.py hwid`，拿到形如 `2C1C-EC0D-2CC0-C9F6` 的值
2. 写进仓库根的 `cert/hwid.json`：

```json
{
  "code": 2,
  "data": {
    "Dev_1": {
      "Reason": "管理员工作站",
      "HWID": "2C1C-EC0D-2CC0-C9F6"
    }
  }
}
```

`HWID` 大小写和连字符都不敏感，工具会归一化后再比。`Reason` 只是给人看的。
`code` 必须是 2；白名单读不到（网络不通或 404）时签发会被直接拒绝，这是有意的：
「验证不了」和「没授权」都按没授权处理。

## 证书工具（/cert）

`/cert` 分三个入口：

| 入口 | 要不要登录 | 做什么 |
| --- | --- | --- |
| 签发证书 | 不要 | 用父证书 + 父私钥在**浏览器里**算新证书，私钥只在页面内存，签完自己下载 |
| 查验证书 | 不要 | 把任意证书链粘进来，验签名链、层级、有效期、防跳级绑定行，可勾选顺带查云端黑名单 |
| 证书后台 | 要 | 看 KV 里的上报记录（原来的登记页），入口在 `/cert/admin` |

签发/查验的 Ed25519 和证书链规则是整段内嵌到页面里的脚本，源码放在
`worker/src/client_ed25519.js`（RFC 8032 的纯 BigInt 实现）和 `worker/src/client_certs.js`
（canonical 序列化、seal、解析、链校验、签发），页面样式与交互在 `worker/src/cert_home.js`。
**这三份逻辑必须和 `tools/certchain.py` 保持一致**，改规则要两边一起改，否则网页签出来的链
桌面端验不过。这两份脚本用 `String.raw` 包着，正则里的 `\s`、`\n` 才会原样保留。

浏览器签发**不支持 L3 签 L2**：那要先把本机 HWID 报云端白名单，网页拿不到 Windows HWID，
页面会直接拒绝并提示改用本地 `tools/certchain_gui.py`。

登录后 `next` 只允许跳回本站路径（`/` 开头、不含 `//` 或反斜杠），防止被当成开放重定向。

## 证书登记

客户端每次检查更新（自动、手动都算）时，如果本机导入了有效证书，就 `POST /cert/report`
把证书链里每张证书的**公开字段**报上来：序列号、主体、签发者、等级、kid、公钥、
签名、签发/到期时间。私钥从不上传，证书文件里本来也只有公钥和签名。

Worker 按序列号做键（`cert:<serial>`）写进 KV，同一张证书重复上报只累加
`seen_count`、刷新 `last_seen`，不会重复建条目。打开 `https://simplelogin.wrh6.qzz.io/cert`
登录后能看到两种视图：

- **树状图**（默认）：按 `issuer_serial` 自动连成信任链，滚轮缩放、拖动平移、点节点看详情抽屉，
  悬停会高亮从该证书到根的整条链
- **表格**：等级、主体、哪个版本报的、首次/最近上报时间、上报次数

### 登录与防爆破

`/cert/admin` 要求登录，凭 `CERT_ADMIN_PASSWORD` 这个 Secret 校验：

- 登录成功下发 `sl_cert_admin` Cookie，`HttpOnly` + `Secure` + `SameSite=Strict`，
  `Max-Age=86400`（24 小时），令牌本身是 `<过期秒>.<HMAC-SHA256>`，Worker 每次访问都重算校验，
  改密码即让所有旧 Cookie 立即失效
- 同一 IP 10 分钟内错 5 次后开始锁定，时长阶梯 60s → 300s → 900s → 3600s，再错继续按 3600s 锁
- 密码比较走定长比较 + 每次失败固定延迟 260ms，避免按字符提前返回泄露前缀
- 想再上一层，可以在 Cloudflare 面板 Security → WAF 加一条 Rate limiting 规则挡 `/cert/login`

### 启用步骤

1. 面板 → Storage & Databases → KV → Create instance，名字随意（例如 `simplelogin-certs`）
2. 打开 `worker/wrangler.toml`，把 `[[kv_namespaces]]` 这几行的注释去掉，`id` 填命名空间 ID
3. 推到 master，`deploy-worker` 工作流会自动部署
4. 面板 → Workers → 该 Worker → Settings → Variables and Secrets → 新增 Secret
   `CERT_ADMIN_PASSWORD`，值就是登录密码（可选加 `CERT_ADMIN_USER` 换账号名，默认 `admin`）

没绑定 KV 时 Worker 不会报错，只是 `POST /cert/report` 返回 503、页面提示未绑定；
没配 `CERT_ADMIN_PASSWORD` 时 `/cert/admin` 返回 503 并说明怎么配（`/cert` 的签发和查验不受影响）。

## 本地预览（可选）

```bash
cd worker
npx wrangler dev          # 本地起一份，默认 http://localhost:8787
npx wrangler deploy       # 手动部署，和 CI 走同一份 wrangler.toml
```

本地跑要用 `.dev.vars` 放 `GITHUB_TOKEN=...`，这个文件已在 `.gitignore` 里。
