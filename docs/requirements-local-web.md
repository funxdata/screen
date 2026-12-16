# screen 本地 Web 项目加载需求文档

- 状态：草案 v0.2（已按评审意见修订）
- 日期：2026-11-30
- 关联版本：screen 1.0.9、cyctron 本地运行时（44944）、dytes `web` 包
- 建议实现版本：screen 1.0.9

## 0. 评审结论（v0.2 变更）

| 议题 | 结论 |
| --- | --- |
| 「唯一项目」判定 | 只看应用清单 `dytes.json` 的 `dependencies-web`；只有一个依赖时即为默认项目 |
| 静态服务 | 继续使用 cyctron 的 **44944**（v0.1 中的 8864 是笔误），screen 不再指向公网 |
| 项目目录 | 依赖安装在 `<work-dir>/web/<依赖目录>/`；页面入口统一为 `<work-dir>/web/index.html` |
| 统一入口 | 由 screen 生成；内容**只包含选中项目的 `.js` 与 `.css`** |
| 多依赖默认值 | 未修改 `screen.json` 时，加载 `dependencies-web` 中的**第一个**项目（按清单书写顺序） |

## 1. 背景与现状

### 1.1 screen 当前的页面加载链路

1. `main.rs` 中 `DEFAULT_URL = "https://www.funxdata.com/"`，`resolve_url()` 的优先级为
   `--url` > `SCREEN_URL` > 线上默认地址，且只接受 http/https。
2. `main.rs` 在创建事件循环前调用 `App::start_runtime()` → `PidManager::start_cyctron()`，
   以 `<work-dir>/cyctron start` 启动本地运行时（`src/core/pid.rs` 的 `spawn`）。
3. `App::resumed()` 立即用上述 URL 创建 WebView（`src/application/browser.rs`
   的 `create_webview`），不等待 cyctron 端口就绪。
4. `PidManager::poll()` 每 2 秒检查 cyctron；异常退出按 1s / 5s / 30s 退避重启，
   成功后 `WebView::load_url` 重新加载同一个 URL。
5. WebView 约束：同源导航白名单、拒绝 `window.open`、禁用右键与缩放快捷键、
   `start` 形态隐藏光标/置顶/忽略关闭请求、Ctrl+Q 经 IPC 退出。

**现状结论**：screen 虽然启动并托管了 cyctron，但页面内容来自公网
`https://www.funxdata.com/`；cyctron 的本地静态服务完全没有被使用。

### 1.2 cyctron 的静态文件加载逻辑

cyctron 是本地 HTTP + WebSocket + SSE 服务，源码位于 `funxdata/cyctron`。

**启动参数与进程行为**

- `cyctron start [-port <port>]`，默认监听 `0.0.0.0:44944`。
- PID 文件为**当前工作目录**下的 `cyctron.pid`；`cyctron stop` 依赖它。
- 服务同时提供 `/soket`（WebSocket）、`/sse`（SSE）、`/api/*`，
  以及从 `./libary/<name>.<ext>` 加载动态库的插件路由。

**静态根**

- 静态根固定为 **cyctron 进程当前工作目录下的 `./web`**（`WEB_ROOT`）。
  因此「加载哪个目录的页面」由 cyctron 的 CWD 决定，而不是由命令行参数决定。
- 资源映射规则（见 `src/handler_static.c`）：
  - `/` 与 `/index.html`：仓库 `main` 分支优先返回磁盘上的 `./web/index.html`，
    不存在时才回退内置首页（内置首页加载 `/pages/browser.js`、`/pages/router.js`、
    `/init/init.js`）。
  - 带后缀：`/assets/app.js` → `./web/assets/app.js`。
  - 无后缀：`/<dir>` → `./web/<dir>/index.html`；文件不存在且浏览器接受 HTML 时，
    SPA 回退到首页。
  - 含 `..` 的路径直接 400。
- **版本前提**：本机已安装的 cyctron（`SETUP.md` 记为 1.0.18）实测在 `/` 与
  `/index.html` 上**始终返回内置首页**，忽略磁盘 `web/index.html`；只有显式
  `/<dir>/index.html` 才会命中磁盘文件。本方案要求 `web/index.html` 生效，
  因此需要 cyctron 升级到「磁盘优先」的版本（仓库 `main` 已具备）。
  screen 启动时会做一次自检，若拿到的不是自己生成的入口，则显示明确错误页，
  避免现场误判为黑屏。

### 1.3 本地 Web 项目的形态

- dytes `web` 包：`dytes.json` 中 `"type": "web"`，`exports` 把 `./assets/...`
  映射为安装目录内的目标文件名；安装布局为 `<应用目录>/web/<包名>/`。
- 应用清单 `<work-dir>/dytes.json` 通过 `dependencies-web` 声明 Web 依赖，
  **对象键的书写顺序即加载顺序**。
- `dytes.lock` 的 `package[].loader` 记录每个包实际落盘的文件
  `[源文件, 目标文件名]`，目标文件位于 `web/<包名>/<目标文件名>`。
- 本地开发项目（web-tkit）的 `deno task view` 在 8864 上以项目根为静态根，
  `deno task pack` 只产出 `assets/<项目名>_<入口>_<版本>.js|.css`。
  例如 `yumen65_screen_web` 的产物是
  `assets/yumen65_screen_web_app_0_1_0.js` 与
  `assets/yumen65_screen_web_base_0_1_0.css`，安装后目标名为
  `web/yumen65_screen_web/app.js`、`web/yumen65_screen_web/base.css`。

### 1.4 现状问题

| 编号 | 问题 | 影响 |
| --- | --- | --- |
| P1 | 默认加载公网 `www.funxdata.com` | 断网/内网现场无法启动；内容不可控 |
| P2 | cyctron 未设置 CWD | 静态根跟随启动 screen 的 CWD，从快捷方式/服务启动时不确定 |
| P3 | WebView 创建早于 cyctron 监听 | 本机加载时可能先拿到连接失败页，需手动刷新或等重启 |
| P4 | 没有「加载哪个项目」的配置 | 多项目共存时无法选择 |
| P5 | 项目缺少生产入口 | web-tkit 只产出 JS/CSS，项目自带 `index.html` 只适用于 dev server |
| P6 | 本地内容缺失时只有错误页/黑屏 | 运维无法从界面判断是项目缺失还是服务未起 |

### 1.5 与 Piksel 首页处理的对比

- Piksel 自 1.1.23 起删除了仓库内的 `index.html`，WebView 直接加载
  `http://127.0.0.1:44944`，由 cyctron 的**内置首页**返回内容；删除前的
  `index.html` 只加载 `/init/init.js`。
- cyctron 内置首页依次加载 `/pages/browser.js`、`/pages/router.js`、
  `/init/init.js`，依赖 init/pages 的数据库路由，属于「框架型」应用入口，
  不适合直接当作任意本地项目的入口。
- screen 需要挂载 `dependencies-web` 选中项目自己的业务 JS/CSS，因此保留
  screen 生成 `web/index.html` 的方案；容器结构（`#asides` / `#app` / `#popup`
  与 `type="module"`）与 Piksel 保持一致，只是脚本来源改为选中项目。
- 如需 Piksel 式行为，把 `init` 作为 `dependencies-web` 的选中项目即可，
  生成结果与旧版 Piksel `index.html` 等价。

## 2. 目标与非目标

### 目标

- G1：默认离线加载本地项目，不再默认访问公网。
- G2：screen 自动维护 `<work-dir>/web/index.html` 统一入口，只挂载选中项目的
  `.js` / `.css`。
- G3：通过 `<work-dir>/screen.json` 记录/覆盖项目选择；未修改时按
  `dependencies-web` 顺序取默认值。
- G4：启动过程可诊断：配置来源、项目、静态根、端口、最终 URL 全部落日志；
  失败有可读错误页。
- G5：不削弱既有 kiosk 约束与跨平台行为。

### 非目标

- 不修改 cyctron 本体（但要求其 `/index.html` 磁盘优先）。
- 不改造 web-tkit / dytes 的打包与安装流程。
- 不做运行时「切换项目」的 UI 或热更新。
- 不引入远程 CMS / 在线页面作为默认内容。
- 不新起第二个 HTTP 服务。

## 3. 术语

| 术语 | 定义 |
| --- | --- |
| 工作目录 | `--work-dir` > `SCREEN_HOME` > 可执行文件目录（现有 `core::paths` 规则） |
| 应用清单 | `<工作目录>/dytes.json`，其中的 `dependencies-web` 决定项目候选与顺序 |
| Web 根 | `<工作目录>/web`，即 cyctron 进程 CWD 下的 `web/` |
| 项目 | `dependencies-web` 中的一个 Web 依赖，安装于 `<Web 根>/<依赖名>/` |
| 统一入口 | screen 生成的 `<Web 根>/index.html` |
| 项目资产 | 该项目在 `dytes.lock` 中记录的 `.js` / `.mjs` / `.css` 目标文件 |

## 4. 需求

### R1 默认加载本地页面

- **R1.1** 删除公网默认值。未提供 `--url` / `SCREEN_URL` 时，最终 URL 为
  `http://127.0.0.1:<port>/`（根路径，兼容前端路由与 cyctron 内置首页；内置静态服务把 `/` 映射到 `web/index.html`）。
- **R1.2** 默认端口 `44944`；URL 主机固定使用 `127.0.0.1`
  （cyctron 实际监听 `0.0.0.0`，但 screen 只访问回环地址）。
- **R1.3** `--url` 与 `SCREEN_URL` 保留为显式覆盖，用于连接
  `deno task view`（8864）等开发服务器；显式给出时不再生成统一入口。
- **R1.4** 任何默认路径都不得再请求 `www.funxdata.com`。

### R2 `screen.json` 配置

**位置**：`<work-dir>/screen.json`。固定路径，不新增 CLI 参数。

**格式**（UTF-8、JSON、schema 版本 1）：

```json
{
  "version": 1,
  "port": 44944,
  "project": "yumen65_screen_web"
}
```

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `version` | number | 必填 | 仅支持 `1`；其他值视为无效配置 |
| `port` | number | `44944` | cyctron 监听端口，同时用于拼 URL；范围 1–65535 |
| `project` | string \| null | `null` | 选中的 `dependencies-web` 键名；`null` 表示按默认规则解析 |
| `url` | string | `""` | 非空时完全覆盖本地入口，仅接受 http/https |

**行为约束**

- **R2.1** 文件存在时只读，任何情况下都不自动覆盖（包括解析失败）。
- **R2.2** 未知字段忽略；`version` 缺失或不为 1 时按无效配置处理。
- **R2.3** `project` 为 `null`/空串时按 R3.3 动态解析，不落盘。
- **R2.4** 配置无效时：写日志、显示错误页，提示配置文件路径与具体字段问题；
  进程不退出（便于现场改文件后重启）。
- **R2.5** `url` 非空时忽略 `project`，也跳过统一入口生成。

### R3 项目选择与 `screen.json` 生成

- **R3.1** 读取 `<work-dir>/dytes.json` 的 `dependencies-web`，保持文件中的键顺序；
  清单缺失或字段为空时视为零候选。
- **R3.2 选择顺序**：
  1. `--url` / `SCREEN_URL` / `screen.json.url` 非空 → 不选项目；
  2. `screen.json.project` 非空 → 使用该值（必须在 `dependencies-web` 中，且目录存在）；
  3. `dependencies-web` 恰好一个 → 用它；
  4. `dependencies-web` 多于一个 → 用**第一个**；
  5. 零候选 → 若 `<web>/index.html` 已存在则直接使用，否则错误页。
- **R3.3 生成 `screen.json`**：文件缺失时生成：
  - 只有一个依赖：写 `project` 为该依赖名；
  - 多个依赖：写 `project: null`（未修改时运行时取第一个）；
  - 零候选：写 `project: null`。
  - 先生成临时文件，再原子 `rename`；日志记录生成路径、候选列表与最终选择。
- **R3.4** 生成后再次启动不覆盖；用户修改 `project` 后以配置为准。

### R4 统一入口 `web/index.html`

- **R4.1** 仅当使用本地 URL 且解析出项目时生成/更新。
- **R4.2 内容**：只包含选中项目的资产，不内联业务代码：
  - `<head>` 中按顺序输出该项目的 `.css`：`<link rel="stylesheet" href="/<项目>/<文件>">`；
  - `<body>` 末尾按顺序输出该项目的 `.js` / `.mjs`：
    `<script type="module" src="/<项目>/<文件>"></script>`；
  - 提供 `#asides`、`#app`、`#popup` 三个容器，兼容现有页面挂载方式；
  - 文件头写入 `<!-- generated by screen; do not edit -->` 标记。
- **R4.3 资产来源**：
  1. 优先读取 `<work-dir>/dytes.lock`，取 `name == 项目` 的 `loader` 目标文件名，
     只保留已存在的 `.js` / `.mjs` / `.css`，顺序与锁文件一致；
  2. 锁文件缺失或项目无记录时，扫描 `web/<项目>/` 顶层的
     `.js` / `.mjs` / `.css`，按文件名排序；
  3. 仍为空 → 错误页，说明项目目录与期望的资产来源。
- **R4.4** 内容与磁盘一致时不重写；不一致时原子写入并记录日志。
- **R4.5** 生成结果视为 screen 托管文件；用户自定义入口应通过 `url` 覆盖，
  而不是修改该文件。
- **R4.6** 资产文件名进入 HTML 前必须做属性转义；项目名做 R5 的路径校验。

### R5 项目与路径校验

- **R5.1 项目名校验**：非空、单段、只允许 `[A-Za-z0-9._-]`，且不是 `.` / `..`；
  出现路径分隔符或 `..` 时判为配置错误。
- **R5.2** 项目目录必须存在且为目录（`<web>/<project>/`）。
- **R5.3** 项目名必须存在于 `dependencies-web`；否则错误页提示可选列表。
- **R5.4** 生成的 URL 必须通过 `browser::is_supported_url` 校验。

### R6 cyctron 托管调整

- **R6.1 工作目录**：启动 cyctron 时显式 `current_dir(work_dir)`，
  保证 `./web` 与 `./libary` 指向工作目录；日志打印 cyctron 路径、CWD 与 Web 根。
- **R6.2 端口**：以 `start -port <port>` 启动，端口来自 `screen.json`。
  若启动前端口已被监听（已有 cyctron 实例），记录 warn 并直接复用，
  不再启动第二个进程。
- **R6.3 就绪等待**：
  - 仅当最终 URL 指向本地 cyctron 源（`127.0.0.1:<port>`）时启用；
  - 使用非阻塞轮询（每帧尝试 TCP 连接，间隔约 100ms，总超时 10s），
    不阻塞事件循环、不冻住窗口；
  - 就绪前显示内置「正在启动本地服务…」占位页（纯本地 HTML，无外部资源）；
  - 就绪后再加载目标 URL；超时显示错误页，并在日志中记录端口与耗时。
- **R6.4 入口自检**：本地模式下，就绪后先请求 `/index.html`，确认响应包含
  `<!-- generated by screen` 标记；不包含则显示「cyctron 版本不支持
  web/index.html」错误页。该检查只做一次 HTTP GET，不引入新依赖。
- **R6.5 cyctron 重启**：退避重启成功且端口再次就绪后，重新加载目标 URL。
- **R6.6 显式 URL**：当 `--url` / `SCREEN_URL` / `screen.json.url` 指向非本地
  地址时，cyctron 启动失败只记 warn，不阻断页面加载。
- **R6.7 退出**：沿用 `PidManager::shutdown()`，只停止自己启动的子进程；
  复用已有实例时不得结束它。

### R7 生效优先级

1. `--url`
2. `SCREEN_URL`
3. `screen.json` 的 `url`
4. `screen.json` 的 `project` → 本地 `http://127.0.0.1:<port>/`
5. 自动选择（唯一/第一个）→ 本地 `http://127.0.0.1:<port>/`

CLI/环境变量的非法值保持现有退出码 2；配置层非法值走错误页。启动日志必须打印
最终生效来源（cli/env/config/auto）与最终 URL。

### R8 错误处理与日志

- **R8.1** 以下情况必须同时写 `logs/screen.log` 并显示可读错误页：
  - 配置文件解析失败；
  - `dependencies-web` 为空且无现存入口；
  - 项目不在清单、目录不存在、无可用 `.js`/`.css`；
  - 统一入口自检失败（cyctron 未升级）；
  - cyctron 未找到 / 端口等待超时 / 连续重启失败。
- **R8.2** 错误页需包含：工作目录、Web 根、配置路径、项目名、清单候选，
  且全部经过 `escape_html`。
- **R8.3** 正常启动日志至少包含：配置来源、Web 根、项目、端口、最终 URL、
  服务就绪耗时、统一入口是否重写。
- **R8.4** 不新增裸 `println!` / `eprintln!`，统一走 `core::logging`。

### R9 安全约束（不回退）

- **R9.1** 保持同源导航白名单；本地源为 `http://127.0.0.1:<port>`。
- **R9.2** 保持拒绝 `window.open`、禁用右键与缩放快捷键、Ctrl+Q 受控退出。
- **R9.3** 项目名与资产文件名必须做路径/属性校验；配置中的任何路径都不能逃出
  Web 根。
- **R9.4** 错误页内容全部转义。
- **R9.5** 记录已知风险：cyctron 监听 `0.0.0.0`，局域网可访问静态内容与 API；
  本轮不修改（属 cyctron 范围），在文档与发布说明中标注。

### R10 兼容与迁移

- 继续支持 `--url` 指向开发服务器（如 `http://127.0.0.1:8864`）。
- 老部署未提供 `screen.json`、`dependencies-web` 为空且 `<web>/index.html`
  不存在时，行为从「显示公网页面」变为「显示未配置项目错误页」。
  迁移方式二选一：
  1. 在 `dytes.json` 中声明 `dependencies-web` 并安装依赖；
  2. 显式传 `--url`。
- README、`docs/architecture.md`、`docs/build.md` 中的默认 URL 与运行时约定需同步更新。

## 5. 典型场景

| 场景 | 状态 | 行为 |
| --- | --- | --- |
| 单依赖 | `dependencies-web` 只有 `yumen65_screen_web` | 首次启动生成 `screen.json`（project=该依赖），生成 `web/index.html`，加载 `http://127.0.0.1:44944/index.html` |
| 多依赖、未改配置 | `dependencies-web` 有 `a`、`b` | 生成 `project: null`；运行时取第一个 `a` |
| 多依赖、已改配置 | `screen.json.project = "b"` | 加载 `b` 的资产 |
| 显式 dev server | `--url http://127.0.0.1:8864` | 不生成入口，等待 cyctron 失败仅告警，直接加载 dev server |
| 零依赖但有入口 | 无 `dependencies-web`，`web/index.html` 已存在 | 直接加载 `/index.html` |
| 零依赖且无入口 | 什么都没有 | 错误页：「未配置 Web 项目」+ 清单路径 |
| 配置写错 | 项目不在清单 / 目录不存在 / 无资产 | 错误页 + 日志；不覆盖配置文件 |

## 6. 验收标准

| 编号 | 验收项 |
| --- | --- |
| AC1 | 断开公网后 `screen start` 能显示本地项目；日志中无 `www.funxdata.com` 请求 |
| AC2 | 首次启动自动生成 `<work-dir>/screen.json`，内容与 R3.3 一致 |
| AC3 | 单依赖自动选中；多依赖未改配置时取清单第一个 |
| AC4 | `<work-dir>/web/index.html` 只包含选中项目的 `.js` / `.css`，重复启动内容不变则不重写 |
| AC5 | 配置非法/项目缺失/无资产时显示错误页，配置文件保持原样 |
| AC6 | cyctron 以工作目录为 CWD、44944 端口启动；本地 URL 为 `/`，入口自检仍请求 `/index.html` |
| AC7 | cyctron 启动慢于窗口时，先显示占位页，就绪后自动加载，无需手动刷新 |
| AC8 | cyctron 不支持 `web/index.html` 时给出明确错误页，而不是静默显示内置首页 |
| AC9 | `--url` / `SCREEN_URL` 仍可覆盖并正常加载 dev server |
| AC10 | 导航白名单、`window.open` 拒绝、右键/缩放拦截、Ctrl+Q 行为不变 |
| AC11 | `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全绿 |

## 7. 测试计划

**单元测试（新增 `core::config` 为主）**

- `screen.json`：合法、缺字段、版本错误、非法端口、未知字段、非法 URL；
- `dependencies-web`：保持书写顺序、单依赖、多依赖、空清单；
- 选择规则：配置优先、单依赖、多依赖取第一、零候选；
- 资产发现：`dytes.lock` 命中、锁缺失时目录扫描、无资产报错；
- `index.html` 生成：只含选中项目的 `.js`/`.css`、顺序、转义、幂等；
- 项目名/路径校验：`..`、绝对路径、分隔符、空串、合法名；
- URL 生成与优先级：cli > env > config.url > config.project > auto。

**手工冒烟**

- Linux：单依赖、多依赖、零依赖、显式 dev server 四种场景各启动一次；
- 验证未升级 cyctron 时 R6.4 给出明确错误；
- Windows：同等场景确认路径分隔符与 CWD 行为。

## 8. 影响面（实现阶段）

| 文件 | 改动 |
| --- | --- |
| `src/core/config.rs`（新增） | `screen.json` 解析/生成、项目选择、资产发现、`index.html` 生成 |
| `src/core/paths.rs` | 新增 `screen_config_path`、`web_root` |
| `src/core/pid.rs` | cyctron 显式 CWD、`-port`、复用已有实例 |
| `src/core/app.rs` | 占位页、端口就绪后加载、入口自检、重启后重载、配置错误页 |
| `src/application/browser.rs` | 占位页、错误页复用；URL 校验沿用 |
| `src/main.rs` | 移除线上默认值，接入配置解析与日志 |
| `Cargo.toml` / `Cargo.lock` | 新增 `serde`、`serde_json`（含 `preserve_order`，保持清单顺序） |
| `README.md`、`docs/*.md` | 默认地址、配置项、运行约定同步 |

## 9. 建议实施顺序

1. `core::config`：解析、选择、资产发现、入口生成 + 单元测试；
2. `core::paths` / `core::pid`：Web 根、CWD、端口、复用；
3. `core::app` / `main`：接入配置、占位页、就绪后加载、入口自检、错误页；
4. 文档与 README 同步；
5. `cargo fmt` / `clippy` / `test` 与三平台编译冒烟。
