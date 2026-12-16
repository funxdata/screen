# 架构说明

本文描述 `screen` 的模块划分、启动与退出流程、路径与进程管理、WebView 配置、clis 调试能力以及版本发布方式。内容以 `src/` 下的当前实现为准。

## 1. 定位与技术栈

`screen` 是 Funxdata 数字大屏与设计软件的桌面外壳：本身不承载业务页面，只负责创建原生窗口、承载系统 WebView，并托管本地运行时 `cyctron`（或回退内置静态服务）。

运行形态由子命令与 `dytes.json` 的 `type` 共同决定：

- `screen start`：`type=core` 时为大屏形态，必须无边框全屏、隐藏光标并置顶、忽略普通关闭请求；`type=design_soft` 或未声明类型时按设计软件使用可调小窗口。
- `screen debug`：开发形态，普通窗口，自动打开 DevTools。
- `screen clis ...`：调试命令集，实时调节运行中窗口与监听 WebView；`clis watch` 等价于 `debug` + `--watch`。

| 关注点 | 依赖 | 说明 |
| --- | --- | --- |
| 事件循环 / 窗口 | `winit 0.30` | `ApplicationHandler` 驱动 |
| WebView | `wry 0.54` | Windows WebView2、macOS WKWebView、Linux WebKitGTK；启用 `devtools` feature |
| Linux ARM64 浏览器 | 系统 `chromium-browser` | 默认启动器模式（`src/core/chromium.rs`），规避 RK3588/Panfrost 的 WebKit DMABUF 问题；`SCREEN_BROWSER=webkit` 可回退 |
| 命令行 | `clap 4`（derive） | `start` / `debug` / `stop` / `clis`，全局 `--work-dir`、`--url`、`--static`、`--size`、`--watch` |
| 静态服务 | 标准库 `TcpListener` | `src/core/static_server.rs`，`--static` 或缺少 `cyctron` 时托管 `<work-dir>/web` |
| 进程管理 | 标准库 + `libc` / `windows-sys` | PID 文件、存活判断、信号与终止 |
| Linux 窗口 | `gtk 0.18` | 初始化 GTK 并手动泵送事件 |

## 2. 目录与分层

```
src/
├── main.rs                 CLI 解析入口、初始化、启动与事件循环
├── clis/
│   ├── mod.rs              clap 参数/子命令、clis 命令分发
│   ├── window.rs           尺寸解析、dytes.json type 判定、默认窗口形态
│   ├── channel.rs          <work-dir>/.clis/cmd 实时命令通道
│   └── monitor.rs          WebView 监听脚本与事件解析
├── core/
│   ├── app.rs              ApplicationHandler：窗口/WebView 生命周期、就绪等待、轮询、clis 命令执行、退出
│   ├── config.rs           screen.json、dependencies-web、统一入口 index.html
│   ├── chromium.rs         Linux ARM64 Chromium 启动器（kiosk、守护、错误页）
│   ├── net.rs              端口探测与入口自检
│   ├── pid.rs              单实例、存活判断、cyctron 托管、退出信号
│   ├── paths.rs            工作目录解析、cyctron 查找、PID/配置/Web 根路径
│   ├── static_server.rs    内置静态文件服务（静态根、SPA 回退、Range）
│   ├── web_watch.rs        轮询 <work-dir>/web 代码文件，变动后自动刷新页面
│   └── logging.rs          日志文件、panic hook、UTC 时间戳
├── application/
│   └── browser.rs          WebView 创建、URL 校验、导航白名单、占位页/错误页、监听与 IPC
└── platform/
    ├── mod.rs              WindowSize / WindowMode 与按 target 重导出 create_window
    ├── windows.rs          Windows 窗口属性
    ├── macos.rs            macOS 窗口属性
    └── linux.rs            Linux 窗口属性（含 GNOME 黑条处理）
```

职责边界：

- **platform** 只决定窗口属性（尺寸、标题、边框、全屏），接收 `WindowMode`，不接触 WebView。
- **application** 只决定 WebView 行为（URL、脚本、DevTools、导航约束、IPC/监听），不创建窗口。
- **core** 负责编排与副作用：`App` 持有窗口、WebView 和 `PidManager`；`PidManager` 负责 PID 文件、存活判断与子进程；`StaticServer` 负责回退静态服务。
- **clis** 是调试命令层：负责参数解析、窗口形态策略、运行中命令通道与监听事件解析，不直接创建窗口或 WebView。
- **main** 只做初始化顺序、启动分发与退出码。

## 3. 启动时序

1. `clis::Args::parse()` 解析子命令与全局参数；`clis` 非 `watch` 子命令只向 `<work-dir>/.clis/cmd` 发送命令后退出。
2. `paths::resolve_work_dir()` 决定工作目录：`--work-dir` > `SCREEN_HOME` > 可执行文件所在目录 > 当前目录。
3. `logging::init(work_dir)` 创建 `<work-dir>/logs/screen.log`，安装 panic hook。
4. 窗口形态解析（`clis::window::resolve_window_mode`）：
   - 读取 `<work-dir>/dytes.json` 的 `type`；
   - `type=core` 且非 `debug`：强制 `WindowMode::Fullscreen`，忽略 `--size` 并记录 warn；
   - 其他情况（`design_soft` / 未声明类型 / `debug`）：`WindowMode::Windowed`，默认 1280x800，可由 `--size WxH` 覆盖。
5. `config::prepare(work_dir, url)` 解析本地页面：
   - 读取或生成 `<work-dir>/screen.json`；
   - 从 `<work-dir>/dytes.json` 的 `dependencies-web` 选择项目（配置优先，否则唯一 / 第一个）；
   - 从 `dytes.lock` 或 `web/<project>/` 发现 `.js` / `.css`；
   - 生成统一入口 `<work-dir>/web/index.html`；
   - 最终 URL 为 `http://127.0.0.1:<port>/`，失败则生成错误页文案。
6. `PidManager::acquire()`：
   - 用 `OpenOptions::create_new(true)` 原子创建 `run.pid`；
   - 文件已存在时读取 PID，若进程存活则返回 `AlreadyRunning`；
   - 内容非法或进程已死则删除并重试一次。
7. `pid::install_exit_handler()` 注册 `SIGINT` / `SIGTERM`（Unix）或 `SetConsoleCtrlHandler`（Windows），处理器只置位退出标志。
8. Linux ARM64 默认进入 `core::chromium::run`：初始化日志、启动 cyctron 或内置静态服务、等待端口与入口、查找并启动系统 Chromium，然后轮询 cyctron / Chromium 状态直到退出。该路径不创建 GTK 或 winit 窗口；带 `--watch` / `--size` 调试参数时走 WebKit 路径。
9. 其他平台或 `SCREEN_BROWSER=webkit`：Linux 执行 `gtk::init()`。
10. 创建 `EventLoop` 与 `App`（`App` 接管 `PidManager` 的所有权，记录窗口形态、kiosk 标志与监听选项）。
11. `App::start_runtime()`：本地模式下若指定 `--static` 或找不到 `cyctron`，启动内置静态服务；否则查找并启动 `cyctron`（端口已监听时复用已有实例，失败时记录错误并安排重试）。
12. `event_loop.run_app(&mut app)` 进入主循环；本地模式下先显示占位页，端口就绪并完成入口自检后加载页面。
13. 循环结束后 `app.shutdown()`（幂等），停止静态服务与子进程并删除 `run.pid`。

## 4. 退出路径

所有退出都汇集到 `PidManager::shutdown()`：

- **信号**：处理器只置位；`App::about_to_wait` 检测到标志后调用 `event_loop.exit()`，`exiting` 中执行清理。
- **debug / 设计软件窗口关闭**：`CloseRequested` 直接退出，随后走 `exiting`。
- **core 全屏形态关闭窗口**：忽略请求并记录日志；现场通过 `screen stop`、`Ctrl+Q`、信号或结束进程退出。
- **`screen stop`**：读取 `run.pid`，确认进程存活后发送 `SIGTERM`（Unix）或 `TerminateProcess`（Windows），等待最多 3 秒并删除文件。
- **Linux ARM64 Chromium 模式**：轮询 `exit_requested`，退出时先停止 Chromium，再走 `PidManager::shutdown()` 停止 cyctron，并释放静态服务。
- **异常启动**：`EventLoop` 创建失败、GTK 初始化失败等路径会显式调用 `shutdown()`。

Windows 的 GUI 子系统进程默认不附加控制台，`CTRL_LOGOFF` / `CTRL_SHUTDOWN` 未必可达；容器或服务停止通常是 `TerminateProcess`，无法捕获，依赖 `run.pid` 的残留回收兜底。

## 5. 单实例与存活判断

- `run.pid` 写入当前 PID；只有内容仍等于自己的 PID 时 `release()` 才删除，避免误删其他实例的文件。
- Windows：`OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` 成功即存活；失败时按 `GetLastError` 区分：
  - `ERROR_INVALID_PARAMETER` → 进程不存在；
  - `ERROR_ACCESS_DENIED` → 进程存在但无权限，判为存活；
  - 其他错误 → 保守判为存活。
- Unix：`kill(pid, 0)` 为 0 即存活；`EPERM` 表示存在但无权限，判为存活；`ESRCH` 表示不存在。

## 6. cyctron 托管与内置静态服务

- 查找目录：工作目录、可执行文件目录；macOS 额外查找 `Contents/Resources`、`Contents` 与 bundle 外层。
- 候选文件名按平台裁剪：无后缀 `cyctron`（dytes 安装器创建），以及 Windows `cyctron.exe`、Linux x86_64 `cyctron.bin`、Linux ARM64 `cyctron.arm`、macOS `cyctron.app`；不会跨平台兜底。
- 启动命令：`<cyctron> start -port <port>`，CWD 固定为工作目录，
  使 `./web`、`./libary` 与 `cyctron.pid` 都相对工作目录；Windows 使用 `CREATE_NO_WINDOW`。
- 启动前先探测 `127.0.0.1:<port>`；端口已被监听时记录 warn 并复用已有实例，
  不再启动第二个进程。
- `App` 每 2 秒轮询一次 `try_wait()`；异常退出后按 1s / 5s / 30s 退避重启，最多 3 次。
- 本地模式下，重启后等待端口再次就绪并重新自检入口，再调用 `WebView::load_url`；
  连续失败达到上限后显示内置错误页。
- `PidManager` 未找到 `cyctron` 时也会安排重试，便于部署过程中补齐二进制。
- 本地模式下满足 `--static` / `SCREEN_STATIC=1` 或找不到 `cyctron` 时，改为启动内置静态服务：
  - 静态根为 `<work-dir>/web`，监听 `127.0.0.1:<port>`；
  - `/` 与 `/index.html` 映射到 `web/index.html`，带后缀路径映射到 `web/<path>`；
  - 无后缀且文件不存在时做 SPA 回退到 `web/index.html`；
  - 支持 GET / HEAD 与单段 Range（视频播放）；
  - 随 `App::shutdown` / `Drop` 停止。

## 7. 路径与日志

工作目录统一决定以下路径：

| 路径 | 位置 |
| --- | --- |
| PID 文件 | `<work-dir>/run.pid` |
| 日志 | `<work-dir>/logs/screen.log` |
| 调试命令通道 | `<work-dir>/.clis/cmd`（由 `screen clis ...` 追加，App 轮询消费） |
| 启动配置 | `<work-dir>/screen.json`（缺失时自动生成） |
| 应用清单 | `<work-dir>/dytes.json`（`dependencies-web` 与 `type` 的来源） |
| 安装锁 | `<work-dir>/dytes.lock`（Web 包实际文件） |
| Web 根 | `<work-dir>/web` |
| 统一入口 | `<work-dir>/web/index.html`（screen 生成） |
| cyctron | 首先在 `<work-dir>` 查找，其次在可执行文件目录 |

日志同时写入 stderr 与文件，行格式为 `2026-11-17T13:04:24Z [INFO] message`。级别由 `SCREEN_LOG=info|warn|error|off` 控制，默认 `info`。文件只追加、不轮转。

## 8. WebView、kiosk 与监听约束

`browser::create_webview` / `create_loading_webview` / `create_error_webview` 共享 `WebViewOptions`（`enable_devtools`、`monitor`），并统一挂载 IPC：

- 注入 `window.IS_DESKTOP = true`；
- 窗口与任务栏图标来自 `icons/screen_64.rgba`（`platform::app_icon()`）；Windows 可执行文件图标由 `build.rs` 嵌入 `icons/screen.ico`；
- `with_navigation_handler` 只允许与配置 URL 同源的导航，`about:blank` 放行；
- 用 `with_new_window_req_handler` 拒绝 `window.open`；
- kiosk 脚本注入主 frame 与**全部 iframe**（`with_initialization_script_for_main_only(..., false)`）：禁用右键菜单、拦截 `Ctrl` + `+/-/0` 与 `Ctrl` + 滚轮缩放、捕获 `Ctrl+Q` / `Cmd+Q`（`event.code === 'KeyQ'` 不依赖键盘布局与大小写）；
- iframe 没有 `window.ipc` 时通过 `window.postMessage` 把退出/监听消息逐级转发到顶层 frame，再由宿主 IPC 接收；
- Linux 额外在 WebKitGTK 控件上连接 GTK `key-press-event`（`WebViewExtUnix::webview()`），原生捕获 `Ctrl+Q`，不依赖页面脚本、输入法或 iframe 注入；
- IPC 处理 `quit`（Ctrl+Q / Cmd+Q）；以 `__SCREEN_CLIS__` 开头的消息交给 `clis::monitor`；
- `with_hotkeys_zoom(false)`：仅在 Windows 生效，macOS / Linux 由 wry 文档标注为不支持；
- debug 形态创建后调用 `open_devtools()`；
- 创建失败或 cyctron 连续失败时，用 `with_html` 加载内置错误页（消息经过 HTML 转义）。

kiosk 行为只属于 core 全屏 `start` 形态（`kiosk = !debug && Fullscreen`）：

- 隐藏光标并设置 `WindowLevel::AlwaysOnTop`；
- 忽略 `CloseRequested`，仅通过 `screen stop`、Ctrl+Q、信号或结束进程退出；
- `clis` 的 `size` / `windowed` 命令被拒绝并记录 warn。

设计软件（`design_soft` 等）与 `debug` 为普通可调窗口，可直接关闭窗口退出。

实时监听（`--watch` / `SCREEN_WATCH=1` / `screen clis watch`）：

- 注入 `clis::monitor::script()`，hook `console.log/info/warn/error/debug`、`window.error`、`unhandledrejection`、`DOMContentLoaded`、`load` 与防抖 `resize`；
- 事件经 `window.ipc.postMessage` 回传，宿主解析为 `MonitorEvent` 后写入日志（`[clis] ...`）；
- 同时注册 wry 的 `with_on_page_load_handler`（开始 / 完成）与 `with_document_title_changed_handler`；
- `App` 在窗口 `Resized` 时记录窗口物理尺寸变化（去重）。

本地项目模式下：

- `web/index.html` 由 `core::config` 生成，只挂载 `dependencies-web` 选中项目的
  `.js` / `.css`，不内联业务代码；
- 窗口创建后先加载内置占位页「正在启动本地服务…」；
- `about_to_wait` 以约 100ms 间隔探测 `127.0.0.1:<port>`，10 秒超时；
- 端口就绪后请求 `/index.html`，确认包含 `generated by screen` 标记，
  防止旧版 cyctron 返回内置首页时静默显示错误内容；
- 自检通过后再 `load_url`；失败或超时显示错误页；
- `core::web_watch` 在本地项目模式下每 400ms 轮询 `<work-dir>/web` 下的代码/前端资源（html / js / css / json / 图片 / 字体），忽略 `.git`、`node_modules`、`.dytes`、`logs`、`media`、`live`、`.clis` 与视频等媒体文件；检测到增删改并经过 200ms 防抖后自动 `load_url` 刷新页面（日志前缀 `[watch]`）。

## 9. clis 调试命令

- 启动参数：`--size <WxH>`（设计软件 / `debug` 生效）、`--watch`（监听模式）。
- 运行中子命令（写入 `<work-dir>/.clis/cmd`，App 每 100ms 消费并原子 rename 取走）：

| 子命令 | 行为 |
| --- | --- |
| `size <WxH>` | 调整窗口大小（core 全屏时忽略） |
| `windowed [WxH]` | 退出全屏并按尺寸恢复窗口（core 全屏时忽略） |
| `fullscreen` | 切换到无边框全屏 |
| `reload` | 重新加载当前 URL |
| `devtools` | 打开 DevTools（需以 `debug` / `clis watch` 启动） |
| `eval <JS>` | 在页面执行脚本（JSON 字符串转义，支持多行） |
| `quit` | 优雅退出（`pid::request_exit`）；Chromium 启动器模式也会消费该命令 |

- 命令通道对空目录/无运行实例是弱一致：命令留在文件中，下个实例启动后消费。
- App 轮询还负责 `clis` 命令执行后的 bounds 同步（`Resized` → `sync_bounds`）。

## 10. 平台差异

| 平台 | Fullscreen（core start） | Windowed（设计软件 / debug） | 备注 |
| --- | --- | --- | --- |
| Windows | 无边框、Borderless 全屏 | 带边框、可缩放、居中于主显示器 | 系统 WebView2 |
| macOS | 无边框、Borderless 全屏 | 带边框、可缩放 | DevTools 需 `devtools` feature |
| Linux | 主显示器尺寸、无装饰、定位 (0,0)、不可缩放 | 带边框、可缩放 | 手动初始化并泵送 GTK；全屏用 `outer_size()` 避免 GNOME 32px 黑条 |

Linux 的 `about_to_wait` 每轮泵送 GTK 事件，并以 `ControlFlow::WaitUntil(16ms)` 持续唤醒事件循环，避免空闲时 WebKit 停止渲染。

## 11. 包结构与发布

- 本仓库包含两个 dytes 包：
  - `./dytes.json`：`screen`，`type=core`，版本 `1.0.16`，远程前缀 `core/`（`dytes install core screen` 读取 `core/screen/dytes.json`）；
  - `soft/design_soft/dytes.json`：`design_soft`，由 `.github/workflows/soft.yml` 在 `soft-v*` tag 或手动触发时打包发布。
- `Cargo.toml` 的 `version` 必须与根 `dytes.json` 一致；`screen --version` 使用 `env!("CARGO_PKG_VERSION")`。
- `.github/workflows/release.yml` 由 `v*` tag 触发：
  1. `prepare` 校验 tag、`Cargo.toml`、`dytes.json` 三者一致；
  2. `quality` 运行 `cargo fmt --all -- --check`、`cargo clippy --all-targets --locked -- -D warnings`、`cargo test --locked`；
  3. `publish` 在 Linux x86_64 / Linux ARM64 / Windows / macOS 上 `cargo build --release --locked`，按 `platform-exports` 上传到 `core/screen/<version>/<platform>/`，同时上传清单到 `core/screen/dytes.json`。ARM64 的平台键是 `arm`、产物为 `screen.arm`，构建与运行细节见 [linux-arm64.md](linux-arm64.md)。
- 本地单平台发布可使用 `dytes publish`（需要目标平台产物与 `DYTES_S3_*` 凭证），详见 [build.md](build.md) 第 6 节。

## 12. 测试

单元测试位于各模块的 `#[cfg(test)]` 中，覆盖：

- CLI 解析（含 `clis` 子命令与 `--size` / `--watch`）、URL 校验与同源导航判断；
- 日志时间戳格式；
- 工作目录解析、cyctron 查找；
- PID 解析、存活判断、原子抢占与残留回收；
- `screen.json` 解析与生成、`dependencies-web` 顺序与选择规则；
- 资产发现（`dytes.lock` 优先、目录扫描兜底）、`web/index.html` 生成与幂等；
- 本地 URL、显式 URL 优先级与端口探测、内置静态服务路由与 Range；
- `clis` 窗口尺寸解析、`type=core` 全屏 / 设计软件小窗策略、命令通道编解码与收发、监听事件解析与格式化。

运行：

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```
