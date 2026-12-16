# Linux ARM64（aarch64）支持

本文记录 `screen` 在 Linux ARM64 上的构建、发布、运行前提与真机测试方法。
适用于 Ubuntu 22.04+ / Debian 12+ 等提供 `libwebkit2gtk-4.1` 的 aarch64 系统。

## 1. dytes 平台规范

ARM64 在 dytes 中不是 `linux-arm64`，而是独立的平台键 **`arm`**：

| 项 | 值 |
| --- | --- |
| `platform-exports` 键 | `arm` |
| 产物后缀 | `.arm` |
| 产物名 | `screen.arm` |
| 远程目录 | `core/screen/<version>/arm/` |
| 清单 | `core/screen/dytes.json` |

约定来源：

- `dytes` 的 `normalize_platform` 会把 `arm` / `arm64` / `aarch64` 统一为 `arm`；
- `current_platform()` 在 Linux aarch64 上自动返回 `arm`；
- 发布时 `dytes check` 会校验 `arm` 平台至少有一个 `.arm` 产物，写成 `.bin` 会被拒绝。

注意：部分旧版本 dytes CLI 对 `--platform arm64` 不做别名归一化，发布与校验时一律显式写 `arm`。发布 ARM 包建议使用 dytes `v0.2.33+`。

`dytes.json` 中的对应配置：

```json
"platform-exports": {
  "linux": { "./target/release/screen": "screen.bin" },
  "arm":   { "./target/release/screen": "screen.arm" },
  "windows": { "./target/release/screen.exe": "screen.exe" },
  "macos": { "./target/release/screen": "screen.app" }
}
```

## 2. 构建

### 2.1 CI

`.github/workflows/release.yml` 的 `publish` 矩阵包含：

| platform | runner | 产物 |
| --- | --- | --- |
| `linux` | `ubuntu-24.04` | `screen.bin` |
| `arm` | `ubuntu-22.04-arm` | `screen.arm` |
| `windows` | `windows-latest` | `screen.exe` |
| `macos` | `macos-latest` | `screen.app` |

ARM job 使用 **原生 arm64 runner**，不交叉编译。`gtk` / `webkit2gtk-4.1` 交叉编译缺少可用 sysroot，原生构建是当前唯一稳妥方式。

系统依赖与 x86 Linux 相同：

```bash
sudo apt-get update
sudo apt-get install -y \
  pkg-config build-essential \
  libglib2.0-dev libgtk-3-dev libwebkit2gtk-4.1-dev \
  libsoup-3.0-dev libgdk-pixbuf-2.0-dev \
  libatk1.0-dev libpango1.0-dev libcairo2-dev
```

### 2.2 基线

- 构建机：`ubuntu-22.04-arm`
- glibc 基线：**2.35**
- CI 门禁：`file` 必须为 `aarch64`，`readelf` 最大 GLIBC 符号不得超过 `2.35`

### 2.3 本地构建（ARM 主机）

```bash
cargo build --release --locked
file target/release/screen    # 期望 ELF 64-bit ... ARM aarch64
```

## 3. 发布

```bash
git tag v1.0.15
git push origin v1.0.15
```

`v*` tag 触发 `.github/workflows/release.yml`：

1. `prepare`：校验 tag / `Cargo.toml` / `dytes.json` 版本一致；
2. `quality`：fmt / clippy / test；
3. `publish`：四平台矩阵构建并上传。

产物：

```
core/screen/<version>/arm/screen.arm
core/screen/dytes.json
```

### 3.1 清单缓存（重要）

又拍云 CDN 会对未版本化的 `core/screen/dytes.json` 缓存约 8 天。**只上传同名对象不会让 CDN 立即回源**，发布后必须显式刷新，否则 `dytes install` 会继续读到旧版本清单。

当前 screen 的 `release.yml` 还没有自动刷新步骤，发布后需要手动 purge：

```
http(s)://packages.funxdata.com/core/screen/dytes.json
```

参考 `dytescn/dytes/.github/workflows/purge-cache.yml` 的签名与请求方式。需要仓库配置 `UPYUN_CDN_OPERATOR` / `UPYUN_CDN_PASSWORD`（S3 的 `UPYUN_API_KEY` / `UPYUN_API_SECRET` 不能用于 CDN 刷新）。

## 4. ARM 机器运行前提

| 项 | 要求 |
| --- | --- |
| 系统 | Ubuntu 22.04+ / Debian 12+ |
| 浏览器 | 系统预装 `chromium-browser`（板厂 rkmpp 版本）；ARM64 默认使用，可用 `SCREEN_CHROMIUM` 指定路径 |
| WebKit 依赖 | `screen` 二进制链接 `libwebkit2gtk-4.1`，目标机必须安装 `libwebkit2gtk-4.1-0`；默认 Chromium 模式不创建 WebView，但仍需要该库 |
| glibc | ≥ 2.35 |
| 图形会话 | X11 或 Wayland，需要 GL / EGL |
| 运行时 | 工作目录或可执行文件目录存在 `cyctron.arm` 或无后缀 `cyctron` |
| 工作目录 | 默认是可执行文件所在目录，可用 `--work-dir` / `SCREEN_HOME` 覆盖 |

### 4.1 浏览器后端（ARM 默认 Chromium）

RK3588 / Panfrost 上 WebKitGTK 的 DMABUF 视频渲染不兼容：启用 DMABUF 时视频蓝屏/白屏，禁用后画面正常但 CPU 合成接近跑满。因此 Linux ARM64 默认改为 **Chromium 启动器模式**：

- `screen` 不再创建 WebKit 窗口，而是启动并守护系统 Chromium：
  `chromium-browser --kiosk --app=<url> --user-data-dir=<work-dir>/chromium ...`
- 查找顺序：`SCREEN_CHROMIUM` > `chromium-browser` > `chromium` > `google-chrome` > `google-chrome-stable`。
- Chromium 输出写入 `<work-dir>/logs/chromium.log`。
- Chromium 异常退出按 1s / 5s / 30s 退避重启，最多 3 次。
- `screen stop` 会同时停止 Chromium 与 cyctron。
- 回退 WebKit：`SCREEN_BROWSER=webkit ./screen.arm start`。

kiosk 能力差异：Chromium 没有内置的同源导航白名单、右键菜单拦截和光标隐藏；`--disable-pinch` 已禁用缩放，右键/光标需要在页面或窗口管理器层补充。

`screen` 的 cyctron 候选名按平台裁剪：

| 平台 | 候选 |
| --- | --- |
| Linux aarch64 | `cyctron`、`cyctron.arm` |
| Linux x86_64 | `cyctron`、`cyctron.bin` |
| Windows | `cyctron`、`cyctron.exe` |
| macOS | `cyctron`、`cyctron.app` |

因此 ARM 上不会误选 x86 的 `cyctron.bin`。若目录里只有其他架构的 cyctron，会直接报“未找到 cyctron”，而不是 `Exec format error`。

cyctron 的 ARM64 产物由 `sys/cyctron` 发布（平台键 `arm`，产物 `cyctron.arm`）。screen 的 `dytes.json` 目前没有声明 `dependencies-core`，所以 `dytes install core screen` **不会自动安装 cyctron**；需要单独安装或在工作目录手动放置。

## 5. 真机测试步骤

### 5.1 获取产物

```bash
curl -fLO https://packages.funxdata.com/core/screen/1.0.15/arm/screen.arm
chmod +x screen.arm
```

### 5.2 基础校验

```bash
file screen.arm
# 期望：ELF 64-bit LSB pie executable, ARM aarch64

ldd screen.arm | grep -E 'webkit2gtk-4.1|gtk-3|not found'
# 期望：能找到 webkit2gtk-4.1 与 gtk-3，且没有 not found
# 即使使用 Chromium 模式，二进制仍链接 WebKitGTK，目标机必须安装该库

chromium-browser --version
# 期望：Chromium 114+（板厂 rkmpp 版本）

./screen.arm --version
```

### 5.3 准备运行时

把 `cyctron.arm` 放到 `screen.arm` 同目录，并确认可执行位：

```bash
chmod +x cyctron.arm
```

如果使用 dytes 安装，安装器会创建无后缀 `cyctron` 入口，screen 会优先使用它。若目录中没有 `cyctron.arm`，screen 会自动回退内置静态服务托管 `web/`；也可显式加 `--static`。

注意：带 `--size` 或 `--watch` 等 clis 调试参数时，ARM64 会改走 WebKit 路径（不走 Chromium 启动器）；大屏 `start` 默认仍使用 Chromium。

### 5.4 冒烟

```bash
./screen.arm debug    # 普通窗口，自动打开 DevTools
./screen.arm start    # 全屏 kiosk（Chromium）
./screen.arm stop     # 结束 Chromium、cyctron 并清理 run.pid
```

检查日志：

```bash
tail -n 100 logs/screen.log
tail -n 100 logs/chromium.log
```

`logs/screen.log` 应包含：

- `浏览器=Chromium（Linux ARM64）`
- Chromium 路径与 PID
- cyctron 路径与 PID
- 页面地址与退出原因

回退 WebKit 对比：

```bash
SCREEN_BROWSER=webkit ./screen.arm start
```

### 5.5 验收清单

- [ ] `file` 显示 aarch64
- [ ] `ldd` 无 `not found`
- [ ] `logs/screen.log` 包含 `浏览器=Chromium`
- [ ] `screen debug` 能打开窗口与 DevTools
- [ ] `screen start` 全屏、页面正常、视频播放流畅
- [ ] Chromium 进程存在，`logs/chromium.log` 有输出
- [ ] cyctron 启动成功，日志有路径与 PID
- [ ] `screen stop` 能同时结束 Chromium 与 cyctron，并删除 `run.pid`
- [ ] 缺少 cyctron 时 Chromium 显示错误页而不是黑屏

## 6. 常见问题

| 现象 | 原因 / 处理 |
| --- | --- |
| `Exec format error` | 运行的仍是 x86_64 产物；用 `file` 确认架构 |
| `GLIBC_2.3x not found` | 目标系统 glibc 低于 2.35，需升级系统或在更低基线重建 |
| `error while loading shared libraries: libwebkit2gtk-4.1.so.0` | 目标机缺少 WebKitGTK 4.1；`screen` 二进制链接该库，Chromium 模式也需要，安装 `libwebkit2gtk-4.1-0` |
| 日志提示“未找到 Chromium” | 安装板厂 `chromium-browser`，或设置 `SCREEN_CHROMIUM=/path/to/chromium`；也可 `SCREEN_BROWSER=webkit` 回退 |
| Chromium 窗口黑屏 / 无响应 | 查看 `logs/chromium.log`；确认 `DISPLAY` 可用、`chromium-browser --version` 正常 |
| WebKit 模式窗口黑屏 / 花屏 | 试 `WEBKIT_DISABLE_DMABUF_RENDERER=1 ./screen.arm start`，或改用默认 Chromium |
| Chromium 有右键菜单 / 光标未隐藏 | Chromium kiosk 的已知差异；右键在页面注入脚本，光标用 `unclutter` 或窗口管理器设置 |
| 页面空白，日志提示未找到 cyctron | 确认同目录有 `cyctron.arm` 或无后缀 `cyctron`，且已 `chmod +x` |
| 页面空白但 cyctron 已启动 | 检查 cyctron 是否支持 `/index.html` 磁盘优先，以及工作目录下 `dytes.json` / `web/` 是否存在 |
| dytes 安装后清单仍是旧版本 | CDN 缓存；刷新 `core/screen/dytes.json`（见 3.1） |
| 提示“已有实例在运行” | 检查 `<work-dir>/run.pid`，执行 `screen stop` 或清理残留文件 |

## 7. 已知限制

- CI 只能验证编译、架构和 glibc 基线，**图形渲染必须在 ARM 真机验证**。
- 当前只支持 Linux ARM64；Windows ARM64、macOS Intel 不在本次范围（macOS 产物由 arm64 runner 构建）。
- 产物仍是裸二进制，没有 deb / AppImage / systemd unit；需要开机自启时自行配置。
- ARM64 默认依赖系统预装 Chromium；Chromium 运行时不由 screen 分发。screen 二进制仍链接 WebKitGTK 4.1，目标机需同时安装 `libwebkit2gtk-4.1-0`。
- Chromium kiosk 不具备 WebKit 模式的同源导航白名单、右键拦截和光标隐藏能力，需要页面/窗口管理器补充。

## 8. 相关文件

| 文件 | 作用 |
| --- | --- |
| `.github/workflows/release.yml` | ARM job、aarch64 与 GLIBC 门禁、上传路径 |
| `dytes.json` | `arm` 平台导出（`screen.arm`） |
| `src/core/paths.rs` | 按平台裁剪 cyctron 候选名 |
| `src/core/chromium.rs` | ARM64 Chromium 启动器：参数、查找、重启、日志、错误页 |
| `docs/build.md` | 通用构建与发布流程 |
| `docs/architecture.md` | 模块与发布机制 |
