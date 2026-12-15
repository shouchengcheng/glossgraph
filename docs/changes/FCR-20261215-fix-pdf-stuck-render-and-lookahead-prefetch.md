# [FCR-20261215-002] 根治 PDF 卡死在“正在渲染...” & 方向感知前瞻预取

- **日期**：2026-12-15
- **状态**：Draft
- **关联模块**：`gloss-doc` / `gloss-ui` / `gloss-app`（严格零改动 `gloss-core`、`gloss-storage`、`gloss-graph`、`android/`）

---

## 1. 变更摘要与动机（Why）
实测滚动 PDF 文档（例如滑动至第 7 页或快速翻阅/回看页面）时存在两大体验故障：
1. **页面永久卡死在“第 X 页（正在渲染…）”**：由于渲染状态记录与 GPU 纹理缓存淘汰不同步、微小滚动频繁递增全局 `viewport_gen` 导致 Worker 静默丢包且泄漏 `in_flight` 标记，以及缺少 `in_flight` 全路径清理与主动重绘唤醒，页面永远停留在占位文案无法出图。
2. **往下滑动翻页存在白屏等待**：当前仅在 `reader_pane` 静态请求可视页及前后 `±1` 对称页，后台无优先级调度队列（FIFO 易被旧任务阻塞），且未针对滚动方向提前预渲染后续页面。

本次变更通过**定位并消除 6 处确切根因**，并引入**方向感知非对称前瞻预取（向下 `[-1, +5]` / 向上 `[-5, +1]`）+ 三级优先级调度（`P0 > P1 > P2`）+ 48MB Pin-Visible 防自逐缓存**，彻底消灭卡死与滑动白屏。

---

## 2. 精确根因定位（Root Cause Locations）
1. **根因 #1 — `rendered_page_scales` 与 GPU `page_textures` 淘汰不同步造成永久死锁**：
   - `apps/gloss-app/src/app.rs#L325-L331` 无条件淘汰 `active_page ± 1` 之外的所有 GPU 页面纹理 `self.page_textures`。
   - `apps/gloss-app/src/controller.rs#L1721` 写入 `self.rendered_page_scales`，但在 GPU 纹理被淘汰时从不清理（仅在 `L481`/`L688` 删文档或关标签时清理）。
   - 当用户回滑到此前访问过的第 7 页，或缩小视图导致同屏超过 3 页时，`app.rs` 已无纹理，[reader_pane.rs#L885](file:///home/antigravity/shouchengcheng/glossgraph/crates/gloss-ui/src/reader_pane.rs#L885) 显示`“第 7 页（正在渲染…）”`；而 `controller.rs#L2536-L2556` 命中 `rendered_page_scales` 后直接 `continue` 跳过提交，形成**永久不派发任务**死锁。
2. **根因 #2 — 1px 微小滚动频繁递增全局 `viewport_gen` 导致 Worker 静默丢包与 `in_flight` 泄漏**：
   - `crates/gloss-ui/src/reader_pane.rs#L614-L631` 在任意 `|scroll_y - last_scroll_y| > 1.0pt` 帧上发射 `SyncVisiblePages { hires_ready: false }`。
   - `apps/gloss-app/src/controller.rs#L847-L848` 每次收到 `hires_ready == false` 都调用 `self.docs.bump_viewport_gen()`；但 `L854-L878` 对仍在窗口内的页面保留旧的 `inflight_page_renders` 条目，导致 `L2557-L2563` 跳过新 `viewport_gen` 提交。
   - 后台 `crates/gloss-doc/src/worker.rs#L732-L741`、`L1103-L1112`、`L1192-L1201` 发现 `req_viewport_gen < viewport_gen` 时直接 `return None` 静默丢弃任务，**不返回任何响应**。`inflight_page_renders` 中的旧条目永久泄漏，页面卡死。
3. **根因 #3 — GPU 纹理硬编码 `active_page ± 1` 自逐可见页**：
   - `apps/gloss-app/src/app.rs#L325-L331` 硬编码只保留 `active ± 1`（3 页），导致缩屏显示多页时视口内可见页也被当帧淘汰，同时直接丢弃所有方向感知前瞻预取成品。
4. **根因 #4 — CPU `TileCache` 24MB 上限及 `retain_page_window` 以预取页为中心自逐**：
   - `crates/gloss-doc/src/worker.rs#L1211` 在渲染完任意一页 `page_idx` 后调用 `cache.retain_page_window(doc_id, page_idx)`，以**刚刚渲染完的那一页**（而非当前活跃视口）为中心裁剪 `±1` 窗口，前瞻预取远端页时会反过来把当前可见页的 CPU 缓存逐出。
   - `crates/gloss-doc/src/tile_cache.rs#L9, L125-L131` 仅 24MB 且缺少可见页 Pin 保护，高 DPI 大图在队列写入时可能刚入即逐。
5. **根因 #5 — `DocWorkerPool` 回传结果缺少主动 `egui_ctx.request_repaint()` 唤醒**：
   - `crates/gloss-doc/src/worker.rs#L752, L789` 写入 `resp_tx` 后未触发 UI 线程唤醒回调，仅依赖 `apps/gloss-app/src/app.rs#L655-L666` 的 `has_pending_background_work()` 16ms 轮询，在状态切换或边界条件下存在 UI 线程休眠未能及时消费纹理/错误回包的风险。
6. **根因 #6 — 无单页错误信息展示、FIFO 无优先级且仅对称 `±1` 预取**：
   - `crates/gloss-ui/src/reader_pane.rs#L876-L889` 缺失纹理时一律硬编码显示`“第 {} 页（正在渲染…）”`，即便 `DocResponse::RequestFailed` 返回渲染错误，页面占位框也无明确错误提示，看似无限转圈。
   - `crates/gloss-doc/src/worker.rs#L420` 使用 FIFO `bounded(16)` 通道，无 `P0 > P1 > P2` 优先级抢占；`crates/gloss-ui/src/reader_pane.rs#L601-L602` 仅构建对称 `±1` 窗口。

---

## 3. 架构与范围影响（Impact）
- **涉及的 Crate 与关键文件**：
  - `crates/gloss-doc/src/{backend.rs, tile_cache.rs, worker.rs, lib.rs}`：
    - 新增 `RenderPriority { P0Visible = 0, P1NearPrefetch = 1, P2FarPrefetch = 2 }`、`PREFETCH_P2_PREVIEW_SCALE = 0.5` 与 `RenderPass::PrefetchPreview`（`0.5x` 远距轻量预取通道）。
    - 引入 `ActiveRenderWindow { doc_id, visible_min, visible_max, window_min, window_max }` 与 `DocWorkerPool::set_active_render_window(...)`：废除“微小滚动即递增全局 `viewport_gen` 误杀全部任务”机制，改为**按当前活跃文档与预取窗口 `[window_min, window_max]` + 独立取消令牌/文档关闭 epoch** 判定任务是否过期。
    - 将光栅化工作队列升级为有界优先级调度队列（`Mutex<PriorityRenderQueue>` + `Condvar`，容量 `32`）：严格按 `P0Visible > P1NearPrefetch > P2FarPrefetch` 出队，同页更高优先级或更新目标请求自动就地升级/去重；队列满时优先淘汰最低优先级 `P2`/窗口外任务，绝不丢弃 `P0` 可见页。
    - 新增结构化响应 `DocResponse::PageRenderCancelled { doc_id, page_idx, zoom_thousandths, pass, sub_rect }` 与 `DocResponse::PageRenderFailed { doc_id, page_idx, zoom_thousandths, pass, sub_rect, error }`，确保**每个提交到 Worker 的渲染任务无论成功、失败还是被取消都有确定性回包清理 `in_flight`**。
    - 新增 `DocWorkerPool::set_wake_callback(Arc<dyn Fn() + Send + Sync>)`（不引入 `egui` 依赖，严格守住 `gloss-doc` 分层红线），每次写入 `resp_tx` 立即触发 UI 唤醒。
    - 将 CPU `TileCache` 默认硬预算提升至 `48 MB`（`DEFAULT_TILE_CACHE_MAX_BYTES = 48 * 1024 * 1024`），新增可见页 Pin 保护（`set_pinned_pages`）与窗口保留（`retain_page_range`），绝不因预取或大图入库而自逐可见页。
  - `crates/gloss-ui/src/{view_model.rs, reader_pane.rs, lib.rs}`：
    - 在 `UiLocalState` 中追踪滚动方向 `ScrollDirection { Down, Up }`（含位移基准跟踪，不受 1px 抖动干扰），在 `reader_pane.rs` 生成非对称优先级预取计划：
      - **向下滚动**：预取窗口 `[-1, +5]`（向上滚动自动反转为 `[-5, +1]`）；
      - **`P0`（当前视口可见页 `[first_vis, last_vis]`）**：即时提交 Pass 1 快速上屏，静止 `60ms` 后升级 Pass 2 高清帧（已达高清则跳过重复 Pass 1）；
      - **`P1`（滚动方向前方紧邻 `1–2` 页）**：后台直接预渲染高清帧（`HiResPass2`），拉下去即为清晰成品；
      - **`P2`（滚动方向前方 `3–5` 页及后方 `1` 页）**：后台预渲染 `0.5x` 轻量预览帧（`PrefetchPreview`），零白屏兜底并在进入 `P1`/`P0` 后无缝升至高清。
    - 消除微小滚动抖动：仅在页范围、方向、缩放量化值或需要高清升级时发射 `SyncVisiblePages`，禁止每滚动 1pt 就打断渲染链。
    - `UiViewModel` 新增 `active_page_errors: &'a HashMap<u32, String>`，`reader_pane.rs` 在页面渲染失败时展示明确的中文错误原因（`“第 {} 页渲染失败：{err}”`），禁止无限转圈。
    - 注：为严守 `AGENTS.md` 单向依赖边界，`gloss-ui` 不引入 `gloss-doc` 依赖，而是在 `gloss-ui` 定义 `ReaderRenderPriority` / 计划条目并由 `apps/gloss-app` 桥接至 `gloss_doc::RenderPriority`。
  - `apps/gloss-app/src/{controller.rs, app.rs}` 及 `tests/e2e_closed_loop.rs`：
    - 启动及切换工作文件夹时将 `egui_ctx.request_repaint()` 注入 `DocWorkerPool::set_wake_callback`。
    - `controller.rs` 废除微小滚动 `bump_viewport_gen()`，改同步 `ActiveRenderWindow`；确保 `PageRendered` / `PageRenderFailed` / `PageRenderCancelled` 100% 清理 `inflight_page_renders`（按 `(doc_id, page_idx)` 精确匹配或清理过期条目）与 `waiting_active_page_render`；维护 `page_render_errors`；新增 `on_page_texture_evicted(doc_id, page_idx)` 在 GPU 纹理被淘汰时同步移除 `rendered_page_scales` 与 `cached_page_rgba` 条目。
    - `app.rs` 将 GPU 页面纹理缓存升级为 **`48 MB` Pin-Visible LRU 缓存**（`PAGE_TEX_VRAM_BUDGET_BYTES = 48 * 1024 * 1024`）：强制保留所有当前视口可见页 `[visible_min, visible_max]` 禁止自逐；按 LRU 仅淘汰窗外或超出 48MB 的非可见页，并在每次淘汰时回调 `controller.on_page_texture_evicted(doc_id, page_idx)`。
- **严禁修改范围**：
  - `crates/gloss-core`、`crates/gloss-storage`、`crates/gloss-graph`、`android/` 保持只读零改动。
- **数据模型 / SQLite Schema 变更**：
  - 无。
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [x] 是
  - [x] 否（不涉及跨 Crate 单向依赖边界或持久化数据模型变更）

---

## 4. 状态与数据流变化（Before vs. After）
- **变更前**：
  - 每次 `|scroll_y| > 1pt` 递增 `viewport_gen` -> Worker 静默丢包 -> `inflight_page_renders` 永久滞留；
  - GPU `page_textures` 仅留 `active ± 1`，淘汰后 `rendered_page_scales` 仍残留 -> 滑回第 7 页永不重新派发请求 -> 永久卡在`“第 7 页（正在渲染…）”`；
  - 前瞻仅对称 `±1`、FIFO 无优先级，快速下滑易白屏或被 `retain_page_window` 反向淘汰可见页。
- **变更后**：
  - 所有渲染任务带有显式 `in_flight` 生命周期闭环（成功 `PageRendered` / 失败 `PageRenderFailed` / 取消 `PageRenderCancelled` 均清理 `in_flight`），且每次写入 `resp_tx` 立即触发 `egui_ctx.request_repaint()`；
  - GPU 纹理淘汰与 `rendered_page_scales` 严格联动同步，回滑任何页面均保证按需重排或命中缓存；
  - 向下滚动自动按 `[-1, +5]` 窗口调度 `P0（当前可见） > P1（前方 1–2 页高清） > P2（前方 3–5 页 0.5x 预览）` 多核预取（向上自动反转为 `[-5, +1]`），CPU/GPU 双端 `48 MB` 预算且严格 Pin 当前可见页防自逐；
  - 若单个页面因 PDF 数据异常/页码越界等导致渲染失败，页面占位内直接提示`“第 X 页渲染失败：…”`，用户切页或重置后可清理重渲染。

---

## 5. Phase 2 分 Crate 派发计划（Task Plan）
| 顺序 | Sub-Agent | 目录/文件权限 | 核心交付物与单元测试 |
| :--- | :--- | :--- | :--- |
| Step 2.1 | `doc_worker` | 仅限 `crates/gloss-doc/src/{backend.rs, tile_cache.rs, worker.rs, lib.rs}` | 1. 落地 `RenderPriority`、`RenderPass::PrefetchPreview`（`0.5x`）、`ActiveRenderWindow` 与有界优先级渲染队列（cap=32）；<br>2. 发出结构化 `PageRenderCancelled` / `PageRenderFailed` 回包并触发 `wake_callback`；<br>3. 提升 `TileCache` 至 `48 MB` 并实现 `Pin Visible` 防自逐；<br>4. 补充单元测试：优先级严格排序 `P0 > P1 > P2`、溢出优先丢 `P2` 保 `P0`、可见页不被 LRU/预取自逐、窗口淘汰发出 `PageRenderCancelled`、渲染异常发出 `PageRenderFailed` 与唤醒回调计数。 |
| Step 2.2 | `ui_worker` | 仅限 `crates/gloss-ui/src/{view_model.rs, reader_pane.rs, lib.rs}` | 1. 追踪滚动方向 `ScrollDirection`（Down/Up）并生成非对称预取计划（Down `[-1,+5]` / Up `[-5,+1]`，`P0`/`P1`/`P2` 分级）；<br>2. 消除 1px 滚动抖动对高清/渲染的误重置；<br>3. `UiViewModel` 接入 `active_page_errors` 并在页面内清晰显示渲染错误；<br>4. 补充单元测试：向下 `[-1,+5]` 与向上 `[-5,+1]` 优先级计划准确度、滚动去抖稳定性与单页错误信息渲染。 |
| Step 2.3 | `app_worker` | 仅限 `apps/gloss-app/src/{controller.rs, app.rs}` 及 `apps/gloss-app/tests/e2e_closed_loop.rs` | 1. 绑定 `egui_ctx.request_repaint()` 到 `DocWorkerPool::set_wake_callback`；<br>2. 同步 `ActiveRenderWindow` 取代微小滚动 `bump_viewport_gen`；全路径清理 `inflight_page_renders`（成功/失败/取消）并记录单页错误；<br>3. `app.rs` 升级为 `48 MB` Pin-Visible GPU LRU 缓存并在淘汰时同步清理 `controller.rendered_page_scales`；<br>4. 补充单元测试与端到端测试：取消/报错 `in_flight` 必归零、GPU 淘汰后回访第 7 页正常重渲染无死锁、可见页永不被 48MB LRU 自逐、向下滚动触发 `[-1,+5]` 分级预取。 |
| Step 3 | `gatekeeper` | 只读审查 | 执行 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`，审计分层红线与 `unsafe` 隔离边界。 |

---

## 6. 验证记录（Verification）
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `cargo test --workspace`
- **核心验证覆盖**：
  1. `DocWorkerPool`：提交混排 `P2`/`P1`/`P0` 任务时严格先消费 `P0`，再 `P1`，最后 `P2`；窗外/被取消任务必发 `PageRenderCancelled`；错误必发 `PageRenderFailed`；每次回包触发唤醒回调。
  2. `TileCache` & GPU 缓存：`48 MB` 硬预算下当前可见页（Pin）永不被 LRU 自逐或被远距预取逐出；GPU 淘汰回调同步清除 `rendered_page_scales`。
  3. 端到端闭环：模拟滚动过第 7 页再返回、微小滚动抖动、以及 `[-1, +5]` 向下/`[-5, +1]` 向上预取，确认零死锁、零白屏与 `in_flight` 全清零。

---

## 7. 回溯与回滚指引（Rollback）
本次变更不涉及 SQLite Schema 迁移或持久化格式修改，影响面隔离在文档渲染调度与内存/显存缓存层。若需回滚，可直接 `git revert` 对应提交恢复原有调度策略，不影响用户工作区与数据库数据。

## 完成记录 (Completed)
- 实际改动：`crates/gloss-doc/src/{backend,lib,tile_cache,worker}.rs`、`crates/gloss-ui/src/*`（reader_pane/view_model 等）、`apps/gloss-app/src/{app,controller}.rs`、`tests/e2e_closed_loop.rs`。
- 与草案差异：新增 `PageRenderCancelled`/`PageRenderFailed` 响应；以 `ActiveRenderWindow` 取代滚动时 `viewport_gen` 递增；新增 `render_cancel_retries` 有界重试。
- 验证：fmt / clippy -D warnings / test --workspace 全部通过（约 215 个测试）。
