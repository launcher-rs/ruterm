#!/usr/bin/env bash
# 把 cargo 产物组装成 RuTerm.app（macOS 应用包）。
#
# 用法：scripts/bundle-macos.sh <ruterm 可执行文件> <输出目录> [版本号]
# 输出：<输出目录>/RuTerm.app
#
# 可执行文件名必须是 RuTerm（与 Info.plist 的 CFBundleExecutable 一致）：
# AppKit 用进程名 / CFBundleName 显示系统菜单栏第一项，叫 ruterm 会显示成小写。
set -euo pipefail

bin="${1:?用法: bundle-macos.sh <ruterm 可执行文件> <输出目录> [版本号]}"
out="${2:?用法: bundle-macos.sh <ruterm 可执行文件> <输出目录> [版本号]}"
repo_root="$(cd "$(dirname "$0")/.." && pwd)"
version="${3:-$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' "$repo_root/Cargo.toml" | head -1)}"
version="${version#v}"

app="$out/RuTerm.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/RuTerm"
chmod +x "$app/Contents/MacOS/RuTerm"
sed "s/@VERSION@/${version}/g" "$repo_root/assets/macos/Info.plist" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"
echo "bundled $app (version ${version})"
