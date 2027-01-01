#!/bin/bash
# 把编出来的 simple_login 打包成能双击运行的 SimpleLogin.app
#
# 只在 macOS 上跑：图标要 sips + iconutil，plist 要 plutil 校验。
# 没走 Apple 开发者签名公证，所以产物只能自己用 / 内部分发，
# 别人下载后要先 `xattr -dr com.apple.quarantine SimpleLogin.app` 才打得开。
#
# 用法：packaging/macos/make_app.sh <二进制路径> [输出目录，默认 dist]
set -euo pipefail

BIN="${1:?用法: make_app.sh <二进制路径> [输出目录]}"
OUT="${2:-dist}"

cd "$(dirname "$0")/../.."
ROOT="$(pwd)"

if [ ! -f "$BIN" ]; then
  echo "找不到二进制: $BIN" >&2
  exit 1
fi

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
COMMIT="${SIMPLELOGIN_BUILD_SHA:-local}"
APP="$OUT/SimpleLogin.app"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp "$BIN" "$APP/Contents/MacOS/simple_login"
chmod +x "$APP/Contents/MacOS/simple_login"

# ---- 图标：从 400px 的 app.png 生成标准尺寸的 .icns ----
# sips 缩放 + iconutil 合成，都是 macOS 自带工具，不依赖第三方
ICONSET="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$ROOT/assets/app.png" \
    --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "$ROOT/assets/app.png" \
    --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/app.icns"
rm -rf "$(dirname "$ICONSET")"

# ---- Info.plist ----
sed -e "s/__VERSION__/$VERSION/g" -e "s/__COMMIT__/$COMMIT/g" \
  "$ROOT/packaging/macos/Info.plist" > "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"

# ---- 临时签名 ----
# 没签名的话每次运行 Keychain 都会问「是否允许访问」，而且隔离属性解不干净；
# 用 "-" 做 ad-hoc 签名，至少让系统能把它认成同一个程序
if command -v codesign >/dev/null 2>&1; then
  if codesign --force --deep --sign - "$APP" 2>/dev/null; then
    echo "已做 ad-hoc 签名"
  else
    echo "ad-hoc 签名失败，继续（功能不受影响，Keychain 可能多问几次）"
  fi
fi

echo "打包完成: $APP (v$VERSION, commit $COMMIT)"
du -sh "$APP" 2>/dev/null || true
