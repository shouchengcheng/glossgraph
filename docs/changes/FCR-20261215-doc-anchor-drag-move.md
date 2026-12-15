# [FCR-20261215-001] 文档中选中截图框内部直接拖拽移动

- **日期**：2026-12-15
- **状态**：Completed
- **关联模块**：`gloss-ui`（复用 `gloss-core` / `gloss-doc` / `gloss-storage` / `gloss-app` 既有 `UiIntent::RecropRegionAnchor` 极速更新与 Undo 链路）

---

## 1. 变更摘要与动机（Why）
当前左侧文档阅读器选中已有截图框（`AnchorPayload::Region`）后，仅支持拖拽 8 个角点/边缘控制柄调整尺寸（`ActiveRegionResize`），不支持在截图框内部直接按住左键平移整个框体。当用户需要将截图框整体微调对齐段落或图表时，必须分别拖拽多条边，操作繁琐且容易破坏原有宽高比。

本次变更在 `gloss-ui` 文档阅读器中引入 **已选中截图框内部直接拖拽移动（`ActiveRegionMove`）**，严格遵守 Z-Order 命中优先级与保宽高边界钳制，并在松手提交时复用现有 `< 2ms` 内存裁剪直通 GPU 与异步落盘管线。

---

## 2. 架构与范围影响（Impact）
- **涉及的 Crate 与关键文件**：
  - `crates/gloss-ui/src/view_model.rs`：新增 `REGION_MOVE_COMMIT_THRESHOLD_PT`（`2.0`）、`ActiveRegionMove` 状态结构体、`UiLocalState::active_region_move` 与 `region_move_cancelled_until_release` 字段、纯函数 `apply_region_move_delta(orig: NormRect, delta_norm: egui::Vec2) -> NormRect`，并在 `transition_layout_mode` 中清理残余拖拽状态。
  - `crates/gloss-ui/src/lib.rs`：导出 `ActiveRegionMove`、`apply_region_move_delta` 与 `REGION_MOVE_COMMIT_THRESHOLD_PT`，保持 `#![forbid(unsafe_code)]`。
  - `crates/gloss-ui/src/reader_pane.rs`：在 `draw_anchor_overlay` 与聚焦截图框交互区块实现严格 Z-Order 命中分发、通过 `active_area_rect` 结合 `visible_last_frame` 剔除已关闭浮层的陈旧 `Memory::area_rect`、对可见浮层内边距兜底拦截新建框选、框内 `Grab`/`Grabbing` 光标反馈、拖动隐藏就地浮层、位移 `>= 2pt` 松手提交 `UiIntent::RecropRegionAnchor`（含同帧 `committed_preview_norm` 防闪烁与视口外释放兜底），以及失焦/右键/`PointerGone` 取消无损回滚。
  - `crates/gloss-ui/src/shortcuts.rs`：在 `C-g` / `Esc` 顶层取消分支中优先取消 `active_region_move`（与 `active_region_resize`），无损回滚至拖动前 `orig_rect` 且保留当前选中态。
  - `crates/gloss-ui/src/help_overlay.rs`：在 `MOUSE_ITEMS` 补充「拖拽已选中截图框内部」中文操作说明。
- **底层 Crate 零改动（复用既有闭环）**：
  - `apps/gloss-app/src/controller.rs#L1292` 中的 `UiIntent::RecropRegionAnchor` 已具备：
    1. 从当前页 1 页 RAM 缓存（`cached_page_rgba`）做零重绘 `memcpy` 裁剪；
    2. 原始 RGBA 直通脑图卡片 GPU 纹理缓存（`pending_region_textures`）；
    3. 派发 `Command::UpdateRegionAnchorRect`，将 `(old_norm_rect, new_norm_rect)` 压入 Undo/Redo 栈；
    4. 投递后台串行 Worker 异步更新 `.glossgraph/assets/` 截图文件与 SQLite WAL `anchors.norm_rect`。
  - `gloss-core`、`gloss-doc`、`gloss-graph`、`gloss-storage`、`apps/gloss-app` 与 `android/` 本次零修改。
- **数据模型 / SQLite Schema 变更**：
  - 无。
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [ ] 是
  - [x] 否（纯 UI 交互状态扩展，不涉及跨 Crate 架构或状态机拓扑变化）

---

## 3. UI 交互规约与行为变化（Apple HIG & PC Ergonomics）

### 3.1 文档视图命中 Z-Order（从高到低）
1. **就地操作浮层**（`reader_selected_region_popover` / `reader_selection_popover` / `reader_micro_pill`，仅当 `visible_last_frame` 且逻辑可见条件成立时生效）
2. **8 个缩放控制柄**（`region_resize_handle`）
3. **已选中截图框内部**（`region_move_body`，采用 `Sense::drag()` 并以 `REGION_MOVE_COMMIT_THRESHOLD_PT = 2.0` 过滤微动，避免 `egui` 默认 `max_click_dist = 6pt` 吞掉 `[2pt, 6pt]` 精细对齐拖拽）
4. **未选中截图框**（单击选中并弹出就地浮层）
5. **文档空白处**（左键拖拽新建框选 / 短距离单击 `< 4pt` 取消选中）

### 3.2 交互状态机与视觉反馈（Before vs. After）
- **变更前**：
  - 选中截图框后，鼠标移入框体内部仍显示默认光标；左键拖拽会落入底层页面 `canvas_rect`，意外触发“新建框选”。
- **变更后**：
  - **悬停态**：鼠标悬停在已选中截图框内部（非 8 个控制柄区域且未命中可见浮层）时，光标切换为 `CursorIcon::Grab`。
  - **拖拽态（`ActiveRegionMove`）**：
    - 框内按下左键并拖动，进入 `ActiveRegionMove`，光标切换为 `CursorIcon::Grabbing`；
    - 拖动期间自动隐藏就地操作浮层（`render_selected_region_popover`），消除遮挡；
    - 禁止底层 `drag_mode_active` 启动新建框选；
    - 实时以 `apply_region_move_delta(orig_rect, delta_norm)` 计算 `preview_rect` 并重绘框体与 8 个控制柄位置，**零 PDF 重渲染、零 PNG 编码、零 SQLite 写入**。
  - **保宽高边界钳制**：
    - 严格保持 `width = orig.width`、`height = orig.height` 不变；
    - 左上角坐标钳制：`x = (orig.x + dx).clamp(0.0, (1.0 - width).max(0.0))`，`y = (orig.y + dy).clamp(0.0, (1.0 - height).max(0.0))`，并修正 IEEE-754 1-ULP 溢出防 `NormRect::new` 缩边，贴边拖动绝不越界、绝不压缩宽高。
  - **松手提交与防误触**：
    - 释放左键时，若屏幕拖拽位移 `>= 2.0pt` 且 `preview_rect != orig_rect`，发射单次 `UiIntent::RecropRegionAnchor`；
    - 若位移 `< 2.0pt`，视为点击未移动，静默结束且不产生冗余 Undo 记录或落盘写入，同时保持当前截图框选中态。
  - **无损取消回滚**：
    - 拖动途中按 `C-g` / `Esc`、切换全屏视图、窗口失焦或触发右键/`PointerGone` 取消，立即清空 `local.active_region_move` 并回滚至 `orig_rect`，不发射 `RecropRegionAnchor`，且在松手前锁死框选/空白取消直到松键。

### 3.3 边界条件与异常处理
- 拖动过程中若目标 `anchor_id` 被外部撤销/删除，下一帧自动清理 `local.active_region_move = None`。
- `canvas_rect` 宽高异常或 `delta_norm` 含非有限值（`NaN`/`Inf`）时，安全退回 `orig_rect`，绝不产生非法归一化坐标。
- `reader_selection_popover` 关闭后，不再让 `egui::Memory::area_rect` 的陈旧矩形阻塞重叠区域截图框的悬停/移动交互。

---

## 4. Phase 2 分 Crate 派发计划（Task Plan）
| 顺序 | Sub-Agent | 目录/文件权限 | 核心交付物与单元测试 |
| :--- | :--- | :--- | :--- |
| Step 2.1 | `ui_worker` | 仅限 `crates/gloss-ui/src/{view_model.rs, lib.rs, reader_pane.rs, shortcuts.rs, help_overlay.rs}` | 1. 落地 `ActiveRegionMove`、`apply_region_move_delta` 与公开导出；<br>2. 实现文档视图 Z-Order 框内拖拽、`Grab`/`Grabbing` 光标、拖动隐藏浮层、关闭浮层防幽灵遮挡、`>= 2pt` 提交 `RecropRegionAnchor` 与失焦/取消回滚；<br>3. `shortcuts.rs` 中 `C-g`/`Esc` 优先无损回滚 `active_region_move`；<br>4. 补充 7 项单元测试覆盖钳制、Z-Order、`C-g`/`Esc` 回滚与浮层关闭回归。 |
| Step 3 | `gatekeeper` | 只读审查 | 经初审暴露陈旧 `area_rect` 阻塞问题并修复回归后，复审返回代码与分层/HIG 门禁 `PASS`。 |

---

## 5. 验证记录（Verification）
- [x] `cargo fmt --all -- --check`（通过，无格式差异）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（通过，0 警告）
- [x] `cargo test --workspace`（全量 203 项测试全部通过：`gloss-core` 36 + `gloss-doc` 36 + `gloss-graph` 28 + `gloss-storage` 22 + `gloss-ui` 60 + `gloss-app` 21，0 失败）
- **核心新增测试用例（`gloss-ui` +7 项）**：
  1. `view_model::tests::apply_region_move_delta_preserves_size_and_clamps_to_bounds`：验证向四边越界拖动时严格保持 `(width, height)` 并钳制在 `[0, 1 - w] × [0, 1 - h]`，非有限值安全退回。
  2. `shortcuts::tests::cancel_key_rolls_back_active_region_move_without_recrop`：验证 `C-g` 与 `Esc` 无损清空 `active_region_move`、保留 `selected_anchor_id` 且不发射 `RecropRegionAnchor`。
  3. `reader_pane::tests::selected_region_internal_drag_move_updates_preview_hides_popover_and_commits_on_release`：验证无头帧交互下框内拖拽 `>= 2pt` 切 `Grab`/`Grabbing`、隐藏浮层、不误触新建框选并在松手提交单次 `RecropRegionAnchor`。
  4. `reader_pane::tests::selected_region_resize_handle_takes_z_order_priority_over_internal_move`：验证 8 个缩放控制柄 Z-Order 严格高于框体内部移动。
  5. `reader_pane::tests::selected_region_micro_drag_below_threshold_does_not_recrop_and_keeps_selection`：验证位移 `< 2pt` 时不触发重裁与落盘，且保留当前选中框。
  6. `reader_pane::tests::selected_region_drag_move_cg_mid_drag_rolls_back_without_recrop`：验证拖动中按 `C-g` 后松手不提交重裁且保留选中框。
  7. `reader_pane::tests::closed_selection_popover_stale_area_rect_does_not_block_region_drag_move`：回归验证关闭 `reader_selection_popover` 后其陈旧 `area_rect` 不阻塞重叠截图框的 `Grab` 与内部拖拽。

---

## 6. 回溯与回滚指引（Rollback）
本变更完全隔离在 `crates/gloss-ui` 视图交互层，无任何数据库 Schema 或文件格式变动。若需回滚，直接 `git revert` 对应 commit 即可完全恢复至仅 8 点缩放的交互行为，不影响已有工作区数据。
