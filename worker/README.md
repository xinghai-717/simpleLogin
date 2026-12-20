# 更新代理 Worker

`src/index.js` 就是跑在 `simplelogin.wrh6.qzz.io` 上的那份脚本，改完推到 master 由
`.github/workflows/deploy-worker.yml` 自动部署（只认 `worker/**` 的改动，改 Rust 代码不会触发）。

## 路由

| 路径 | 作用 |
| --- | --- |
| `GET /last.json` | 原样代理仓库根目录的 `latest.json`（回落清单） |
| `GET /simple_login` | 把 `latest.json` 翻成 PCL 风格的 `{ code, data }` |
| `GET /simplelogin.exe` | 流式代理最新 Release 里的 exe，支持 Range / HEAD |
| `GET /cert/ban.json` | 原样代理仓库根的 `cert/ban.json`（证书黑名单） |

## 依赖的环境变量

| 名称 | 类型 | 说明 |
| --- | --- | --- |
| `SOURCE_URL` | 普通变量（可选） | 清单源地址，不填用脚本里的 GitHub raw 默认值 |
| `BAN_SOURCE_URL` | 普通变量（可选） | 黑名单源地址，不填用 `cert/ban.json` 的 raw 地址 |
| `GITHUB_TOKEN` | Secret | 拉 `api.github.com/releases/latest` 用，public 仓库只读 PAT 即可 |

两个都在面板配置：Workers → 该 Worker → Settings → Variables and Secrets。
`GITHUB_TOKEN` 选了 Secret 之后就不会被部署覆盖，改代码不用重配。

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

## 本地预览（可选）

```bash
cd worker
npx wrangler dev          # 本地起一份，默认 http://localhost:8787
npx wrangler deploy       # 手动部署，和 CI 走同一份 wrangler.toml
```

本地跑要用 `.dev.vars` 放 `GITHUB_TOKEN=...`，这个文件已在 `.gitignore` 里。
