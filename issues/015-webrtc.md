# 015 · 支持 webrtc

- **来源**：GitHub issue [#11 支持webrtc](https://github.com/funxdata/screen/issues/11)
- **状态**：open
- **作者**：dowell2020
- **创建**：2025-10-07
- **最后更新**：2025-10-07
- **同步时间**：2026-12-05（screen 1.0.10）

## 原始描述

通过 webrtc 调用后端视频数据。当页面实现预加载，大屏出现多视频加载的时候，浏览器会缓存大量的视频数据，出现卡顿的情况。如果跳转到某个页面在加载新的视频，视频会出现停顿一下。

## 线上讨论

> dowell2020（2025-10-07）：
> 使用 hls，比使用 webrtc，更适合本地视频的加载，画面基本没有压缩。操作上面没有卡顿。

## 归属

结论：该问题应归 **`funxdata/videoplayer`**（<https://github.com/funxdata/videoplayer>），不是 screen。

- screen `src/` 中没有视频播放实现，只负责窗口、WebView 与 cyctron 托管。
- videoplayer 负责本地文件 HLS 切片、分片加载、切片缓存、多视频切换复用播放器，以及 RTSP/RTMP 拉流转 HLS；其 `docs/plugin-api.md` 的 `capabilities` 明确声明 `webrtc: false`，WebRTC/HLS 能力由它实现和暴露。
- videoplayer 已有同类问题：005（低配 1080p 卡顿）、020（弱网下 HLS 卡顿）、023（WebKit 合成开关）。
- 线上讨论倾向 HLS，而 HLS 正是 videoplayer 的现有主路径。

建议：将 GitHub `screen#11` 转移到 `funxdata/videoplayer`，或在 videoplayer 新建条目（当前最大编号 023，取 024）后关闭 screen 侧并保留引用。

## 位置

- `src/` 中没有视频播放实现；screen 只负责窗口、WebView、cyctron 托管与本地页面加载。
- 视频加载、预加载与缓存策略由业务 Web 页面（`dependencies-web`）和 cyctron 提供。

## 现状

- 当前版本未实现 webrtc / hls 相关能力。
- 讨论倾向 HLS：更适合本地视频加载，画面压缩小、操作不易卡顿。

## 影响

- 多视频预加载时浏览器缓存增长，可能出现卡顿。
- 切换到新页面并加载新视频时会出现停顿。
- 问题落在大屏页面侧，不在 screen 窗口层。

## 建议

1. 先确认业务页面当前的视频加载方式：预加载数量、缓存策略、码流格式。
2. 优先评估 HLS 方案（与线上讨论一致），对比 WebRTC 的延迟与实现成本。
3. screen 侧暂不需要改动；若最终需要在 WebView 内注入播放器或缓存策略，再按 kiosk 约束单独评估。

## 验收标准

- [ ] 明确最终采用 HLS 还是 WebRTC，并记录理由。
- [ ] 多视频预加载场景下无明显持续卡顿，页面切换时视频停顿可接受。
- [ ] 方案在 Linux（含 ARM64）/ Windows / macOS 的 WebView 上验证通过。

## 备注

线上 issue 仍为 open；本地关闭时把结论补充到 `issues/README.md` 的「已关闭」表。
