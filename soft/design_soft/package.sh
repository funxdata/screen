#!/usr/bin/env bash
# 把当前平台构建产物复制到 soft/design_soft 供 CI 发布 design_soft 包。
set -euo pipefail
cd "$(dirname "$0")/../.."
case "${RUNNER_OS:-$(uname -s)}" in
  Windows|MINGW*|MSYS*) cp target/release/screen.exe soft/design_soft/screen.exe ;;
  *) cp target/release/screen soft/design_soft/screen.app ;;
esac
