---
name: screen-build
description: 构建 screen 的 release 产物、核对版本、打 tag 发布并排查四平台构建问题。需要出包或发布时使用。
---

# screen 构建与发布

按顺序执行：版本对齐 → 质量门禁 → 构建冒烟 → 打 tag → 校验上传。

## 1. 版本对齐

`dytes.json` 是发布版本的事实源：

- `dytes.json` 的 `version`（当前 `1.0.15`）；
- `Cargo.toml` 的 `[package].version`；
- `screen --version` 由 `env!("CARGO_PKG_VERSION")` 自动跟随，无需手改。

三处不一致时 `release.yml` 的 `prepare` 会直接失败。

## 2. 运行时前提

`cyctron` 不随包构建，也没有在 `dytes.json` 中声明为依赖。发布前确认：

- 运行目录下有 `cyctron`，或当前平台产物：`cyctron.exe`（Windows）/ `cyctron.bin`（Linux x86_64）/ `cyctron.arm`（Linux ARM64）/ `cyctron.app`（macOS）；
- Linux ARM64 运行机需要系统预装 `chromium-browser`（板厂 rkmpp 版），screen 默认用它承载页面；可用 `SCREEN_BROWSER=webkit` 回退 WebKit；
- 或运行时用 `--work-dir` / `SCREEN_HOME` 指向正确目录；
- 日志写到 `<work-dir>/logs/screen.log`，`run.pid` 也在该目录。

## 3. 质量门禁

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

CI 的 `quality` job 会重复执行这三项，任何一项失败都不会发布。

## 4. 构建与冒烟

```bash
cargo build --release --locked
```

冒烟项：

- `screen debug`：普通窗口，DevTools 自动打开，图标显示为 `icons/screen.png` 生成的图标；`--size` 可指定窗口大小；
- `screen start`：`dytes.json type=core` 时无边框全屏、光标隐藏、置顶、忽略关闭请求；设计软件（`design_soft`）默认小窗口；
- 全屏关闭：`Ctrl+Q` 在主页面 / iframe / 占位页 / 错误页都生效（Linux 有 GTK 原生按键兜底），`screen clis quit` 可作为远程退出；
- `screen clis watch` / `--watch`：实时输出页面 console、错误、加载、标题与尺寸事件到日志；
- `screen clis size 1024x600`：运行中实时调整窗口大小（core 全屏时忽略）；
- `screen stop`：能结束实例并删除 `run.pid`；
- 缺少 `cyctron` 时回退内置静态服务（需存在 `web/index.html`）；静态服务失败或 WebView 创建失败时窗口内出现错误页，而不是黑屏；
- Windows exe 资源图标（`icons/screen.ico`）可被系统提取；
- 日志文件包含启动参数、窗口形态、cyctron 路径、clis 事件与失败原因。

Windows release 无控制台，`println!` 不可见，改看 `logs/screen.log`。

## 5. 打 tag 发布

发布由 `.github/workflows/release.yml` 在推送 `v*` tag 时触发：

```bash
git tag v1.0.15
git push origin v1.0.15
```

流程：

1. `prepare`：校验 tag、`Cargo.toml`、`dytes.json` 版本一致；
2. `quality`：fmt / clippy / test；
3. `publish`：Linux x86_64 / Linux ARM64 / Windows / macOS 矩阵构建并上传。

普通 push 到 `main` 不会发布。

## 6. 上传结果与文件名

| 平台 | 产物 | 线上目录 |
| --- | --- | --- |
| Linux | `screen.bin` | `core/screen/<version>/linux/` |
| Linux ARM64 | `screen.arm` | `core/screen/<version>/arm/` |
| Windows | `screen.exe` | `core/screen/<version>/windows/` |
| macOS | `screen.app` | `core/screen/<version>/macos/` |

清单上传到 `core/screen/dytes.json`。`type` 决定远程前缀（`core` → `core/`），本包为 `core`。使用 secrets：`UPYUN_API_KEY`、`UPYUN_API_SECRET`、`UPYUN_BUCKET`。

又拍云 CDN 会缓存未版本化的清单约 8 天，发布后需刷新 `core/screen/dytes.json`，否则 `dytes install` 仍读旧版本。ARM64 的构建、运行前提与真机测试见 `docs/linux-arm64.md`。

## 检查清单

- [ ] `Cargo.toml` 与 `dytes.json` 版本一致且已递增
- [ ] `cargo fmt/clippy/test` 全绿
- [ ] `cargo build --release --locked` 成功
- [ ] `screen debug` 能开 DevTools，`screen start` 全屏无黑条
- [ ] 错误页与日志可用
- [ ] tag 名与清单版本一致（`v<version>`）
- [ ] 只提交预期文件（`target/`、`logs/`、`run.pid`、`cyctron*` 不进提交）

## 常见问题

| 现象 | 排查方向 |
| --- | --- |
| Windows 资源编译失败 | 缺少 MSVC / Windows SDK 的 `rc.exe` |
| Linux 缺 `webkit2gtk-4.1` | 按 `docs/build.md` 第 1 节安装依赖 |
| ARM `Exec format error` / `GLIBC_2.3x not found` | 用 `file` 确认 aarch64；目标机 glibc ≥ 2.35；见 `docs/linux-arm64.md` |
| ARM 黑屏 / 花屏 | 默认 Chromium 模式下查看 `logs/chromium.log`；回退 WebKit 时试 `WEBKIT_DISABLE_DMABUF_RENDERER=1` |
| 日志提示未找到 Chromium | 安装板厂 `chromium-browser`，或设置 `SCREEN_CHROMIUM`；也可 `SCREEN_BROWSER=webkit` 回退 |
| 窗口空白 / 黑屏 | 查看 `logs/screen.log`；确认 `cyctron` 在查找目录 |
| 提示已在运行 | 检查 `<work-dir>/run.pid`，执行 `screen stop` 或删除残留文件 |
| Linux 底部黑条 | 窗口用 `outer_size()` 与屏幕尺寸创建 |
| 页面需点击才刷新 | Linux 事件循环必须持续 `WaitUntil` 并泵送 GTK |
| DevTools 打不开 | 确认 `wry` 启用了 `devtools` feature，且使用 `debug` 形态 |
| 发布未触发 | 只有 `v*` tag 或手动 dispatch 会触发，push main 不会 |
