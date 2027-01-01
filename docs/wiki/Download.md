# 下载与安装

## 从哪下载

按推荐顺序：

1. **官方站点**：<https://simplelogin.wrh6.qzz.io> —— 首页直接有「下载 Windows 版」，下载的是最新正式包
2. **GitHub Release**：<https://github.com/xinghai-717/simpleLogin/releases> —— 每个版本的 `simplelogin.exe` 都在这里

官方域名打不开时就用第 2 条。

文件名就是 `simplelogin.exe`，**单文件、免安装、绿色版**，放桌面、放 U 盘、放任何目录都能跑。体积约 37 MB（自带运行时，不需要另装 .NET 或 VC 运行库）。

调试版发在 SourceForge 的文件库：<https://sourceforge.net/projects/simplelogin/files/Debug/>，按平台分 `Windows` / `Linux` / `macOS` 三个目录，Windows 文件名形如 `simplelogin_debug_2027_01_02_17_30.exe`（每次构建按北京时间精确到分钟，不会互相覆盖），日志更啰嗦，日常用正式版就行。

## 系统要求

| 平台 | 状态 |
| --- | --- |
| Windows 10 / 11（x64） | 正式支持 |
| macOS | 测试中，能出 `.app`（ad-hoc 签名、未公证） |

macOS 版首次打开可能被 Gatekeeper 拦住：右键点图标 → **打开** → 再点一次「打开」即可。

## 第一次运行时可能遇到的两个提示

**1. Windows SmartScreen「已保护你的电脑」**

因为 exe 没有买商业代码签名证书，SmartScreen 会拦一下：点「更多信息」→「仍要运行」。

**2. 杀毒软件报可疑**

单文件 exe 在部分杀软眼里像打包器，可能提示「未知程序」。加白名单即可。想自己核对也行：Release 页面有 SHA-256，`certutil -hashfile simplelogin.exe SHA256` 对一下。

## 放在哪、要不要装

不用装，也不用建目录。嫌桌面乱就扔进一个固定文件夹，程序自己的配置和日志都在 `%APPDATA%\SimpleLogin\`，不往 exe 旁边写文件——所以放在只读目录（比如 `C:\Program Files`）也能跑，但自动更新时无法原地替换，建议还是放在你有写权限的位置。

## 卸载

- 托盘菜单里退出程序
- 删掉 `simplelogin.exe`
- 想连配置一起清：删 `%APPDATA%\SimpleLogin\` 整个目录，并到「Windows 凭据管理器 → Windows 凭据」里删掉 `SimpleLogin` 相关条目
