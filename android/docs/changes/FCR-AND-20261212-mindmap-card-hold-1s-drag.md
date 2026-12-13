# [FCR-AND-20261212-mindmap-card-hold-1s-drag] 优化脑图卡片拖拽逻辑为“按住停留 1 秒激活”

- **日期**：2026-12-12
- **状态**：Completed
- **分支**：`Android_dev`
- **影响目录（严格限定在 `android/` 内）**：`android/app/`、`android/preview/`、`android/docs/`、`android/README.md`

---

## 1. 变更摘要与动机（Why）

### 1.1 当前卡片拖拽代码定位与问题审计
经审计 `android/` 目录下的原生 Compose 端与交互预览端代码，当前卡片拖拽手势定位在以下 3 处：

1. **原生 Android 卡片拖拽（`android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt:525-537`）**：
   - `MindMapCardNodeItem` 直接挂载了 `.pointerInput(node.id) { detectDragGestures { change, dragAmount -> change.consume(); latestOnMove(...) } }` 与 `.combinedClickable(onClick = onTapNode, onLongClick = onLongPressNode)`。
   - **问题 A（误拖 + 卡画布）**：手指落点在卡片上时，只要移动超过 `touchSlop` 就会立刻被 `detectDragGestures` 消费，既容易误拖卡片打乱排版，又会导致父层 `MindMapGestureModifier.kt:64`（`if (pressed.any { it.isConsumed }) continue`）被迫让出事件，使用户在卡片密集区域无法顺畅单指平移画布或双指捏合缩放。
   - **问题 B（拖拽期逐帧重组 & 无回滚）**：`detectDragGestures` 每帧回调 `latestOnMove` 改写 `WorkspaceSnapshot`，在拖拽过程中触发节点重组且未隔离 `PointerCancel` 回滚路径。
   - **问题 C（与既有 500ms 长按多选冲突）**：`combinedClickable.onLongClick` 在约 `500ms` 触发，会早于 `1000ms` 抢占按住手势。
2. **原生画布相机手势（`android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapGestureModifier.kt:42-136`）**：
   - 使用 `awaitEachGesture` + `awaitFirstDown(requireUnconsumed = false)` 监听未消费指针，并在 `pressed.any { it.isConsumed }` 时礼让子节点；当子节点在 `0–1000ms` 等待期不消费事件、仅在激活拖拽后消费时，可天然实现无缝交接给画布单指平移与双指缩放（同时需补充：若子卡片已消费单击，画布抬手不得触发 `onTapEmpty` 清除刚选中的节点）。
3. **预览端卡片拖拽（`android/preview/src/components/MindMapPane.tsx:157-166, 413-460, 519-538, 830-859`）**：
   - 卡片 `onPointerDown` 直接调用 `e.stopPropagation()` 并立即建立 `draggingNode` 且挂载 `420ms` `longPressTimerRef`，画布 `handleCanvasPointerDown` 对 `[data-mindmap-node="true"]` 直接 `return`，导致卡片上起手无法平滑转画布平移/双指缩放，且与 1 秒按住拖拽存在同款冲突。

### 1.2 本次迭代目标
- 将脑图卡片拖拽激活条件重构为**按住停留满 `1000ms`（常量 `CARD_DRAG_HOLD_TIMEOUT_MS = 1000L`）**。
- 未满 `1000ms` 时彻底消除误触与卡画布：短按抬手正常选中卡片；位移超过 `touchSlop`（`10–12dp`）立刻取消计时并无缝交接给无限画布单指平移；第二根手指按下立刻取消计时并无缝交接给双指捏合缩放；等待期间允许在 `touchSlop` 半径内手部微抖不中断计时。
- 补齐渐进式视觉与触觉反馈：`0–200ms` 静默 → `200–1000ms` 卡片边缘极简低饱和度蓄力进度提示 → `1000ms` 解锁瞬间触发 `HapticFeedbackType.LongPress` 震动 + 浮起态（`scale = 1.04f` + 柔和阴影 + 强调色高亮边框）。
- 拖拽期采用零重组 GPU 临时位移（`Modifier.graphicsLayer` / `translate3d`），仅在 `PointerUp` 提交最终坐标并异步落盘，收到 `PointerCancel` 无损回滚至拖拽前原位置。
- 解决与多选入口的手势冲突：移除卡片表面 `500ms` 长按抢占，在原生 `MindMapSingleStepAdjustBar` 补齐 `多选`（`>= 48dp`）按钮（与预览端保持 1:1 一致），多选模式下单击卡片直接勾选/反选，彻底消除手势歧义。

---

## 2. 架构与目录影响范围（Impact）

### 2.1 预计新建/修改文件清单（100% 以 `android/` 开头）
- **纯逻辑手势状态机与单元测试（Core / MindMap）**：
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/CardHoldDragStateMachine.kt`（新建：纯 Kotlin 无 UI 依赖状态机，集中定义 `CARD_DRAG_HOLD_TIMEOUT_MS = 1000L`、`CARD_DRAG_FEEDBACK_DELAY_MS = 200L`、`CARD_DRAG_LIFT_SCALE = 1.04f`；实现 `Idle / Holding / Dragging / CancelledToCanvas` 状态流转、`touchSlop` 微抖容错、多指即时取消、蓄力进度 `chargeProgress(elapsedMs)` 计算、`PointerUp` 提交与 `PointerCancel` 原位回滚）
  - `android/app/src/test/java/com/glossgraph/android/CardHoldDragStateMachineTest.kt`（新建：覆盖短按选中、未满 1 秒超 `touchSlop` 转画布平移、未满 1 秒双指按下转缩放、满 1 秒微抖内成功解锁拖拽、拖拽中 `PointerCancel` 无损回滚、`0–200ms` 静默与 `200–1000ms` 进度单调性）
  - `android/preview/src/core/cardHoldDrag.ts`（新建：与 Kotlin 完全同构的纯 TypeScript `CardHoldDragMachine` 与常量 `CARD_DRAG_HOLD_TIMEOUT_MS = 1000`）
  - `android/preview/src/core/engine.test.ts`（追加 6+ 个对应 TypeScript 单元测试，确保 Node 侧可直接全自动回归）
- **原生 Android 手势管线与视觉反馈（UI / MindMap）**：
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/CardHoldDragModifier.kt`（新建：Compose `Modifier.cardHoldToDrag(...)`——在 `Holding` 期**不消费**指针以保障画布平移/双指捏合无缝接管，使用 `withTimeoutOrNull` / 帧循环驱动 `200–1000ms` 低饱和度蓄力进度条与 `1000ms` `HapticFeedbackType.LongPress`，解锁后进入零重组 GPU 拖拽位移，`PointerUp` 一次性提交、`PointerCancel` 立即清零回滚）
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapGestureModifier.kt`（小幅增强：新增 `isCardTapOrDragConsumed` / 指针事件协同判定，确保卡片单击抬手不触发 `onTapEmpty`，而 `<1000ms` 移动超 `touchSlop` 或双指按下时画布从首帧起零跳变接管）
  - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`（重构 `MindMapCardNodeItem`：移除即时 `detectDragGestures` 与冲突的 `combinedClickable.onLongClick`，接入 `Modifier.cardHoldToDrag`、GPU 层 `translationX/Y + scaleX/Y(1.04f) + shadowElevation`、卡片顶部/边缘低饱和度 `200–1000ms` 蓄力进度绘制、强调色解锁高亮边框）
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapRelationUi.kt`（在 `MindMapSingleStepAdjustBar` 补充 `多选` 按钮 `>= 48dp`，确保取消卡片 `500ms` 长按后多选批量成组入口清晰可达）
- **交互预览端同步实现与文档（Preview & Docs）**：
  - `android/preview/src/components/MindMapPane.tsx`（重构卡片与画布指针协作：支持在卡片上起手未满 1 秒拖动/双指捏合无缝交接给无限画布，满 `1000ms` 触发 `navigator.vibrate?.(18)` + 浮起态 `scale(1.04)` + 柔和阴影 + 高亮边框 + `requestAnimationFrame` 零重渲染 GPU 拖拽、`PointerUp` 提交、`PointerCancel` 原位回滚，`200–1000ms` 极简蓄力边框进度条）
  - `android/docs/architecture/ARCHITECTURE.md` & `android/README.md`（Phase 4 同步记录新卡片拖拽状态机与多选入口约定）

### 2.2 Vault 数据互通影响（`.glossgraph/glossgraph.db` & `.glossgraph/assets/`）
- **零 Schema 变更**：完全复用 `mindmap_nodes (x, y)` 现有字段与既有防抖异步 SQLite WAL 写入机制（`GlossViewModel.moveMindMapNode`），拖拽过程零磁盘 IO，`PointerUp` 才提交并异步落盘，`PointerCancel` 不产生任何脏写。

### 2.3 是否需要同步更新 `android/docs/architecture/ARCHITECTURE.md` 与 `android/README.md`
- [x] 是（将在 Phase 4 同步完成）
- [ ] 否

---

## 3. 子任务派发计划与接口契约（Task Plan）

### Step 2.1 [Core / Gesture State Machine Worker]
- **目录写权限（严格限定）**：
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/CardHoldDragStateMachine.kt`
  - `android/app/src/test/java/com/glossgraph/android/CardHoldDragStateMachineTest.kt`
  - `android/preview/src/core/cardHoldDrag.ts`
  - `android/preview/src/core/engine.test.ts`
- **接口契约**：
  1. **核心常量**：
     - `const val CARD_DRAG_HOLD_TIMEOUT_MS = 1000L`
     - `const val CARD_DRAG_FEEDBACK_DELAY_MS = 200L`
     - `const val CARD_DRAG_LIFT_SCALE = 1.04f`
     - 默认手部微抖容错阈值遵循系统 `touchSlop`（无上下文纯测场景默认 `11.dp` / `11px` 档位，落在 `10–12dp` 区间）。
  2. **状态定义（`CardHoldDragPhase`）**：
     - `Idle`
     - `Holding(nodeId, pointerId, downScreenX, downScreenY, origWorldX, origWorldY, downTimeMs)`
     - `Dragging(nodeId, pointerId, downScreenX, downScreenY, lastScreenX, lastScreenY, origWorldX, origWorldY, dragWorldDx, dragWorldDy)`
     - `CancelledToCanvas`（未满 1 秒因超 `touchSlop` 或多指按下已交接给画布，直至全指抬起回到 `Idle`）
  3. **纯函数事件流转**：
     - `onPrimaryDown(nodeId, pointerId, screenX, screenY, origWorldX, origWorldY, nowMs, enabled)`
     - `onAdditionalPointerDown()` → 若处于 `Holding`，立即转 `CancelledToCanvas`（无缝转双指缩放）；若处于 `Dragging` 不破坏当前单指追踪。
     - `onPointerMove(pointerId, screenX, screenY, nowMs, zoom, touchSlopPx)` →
       - `Holding` 态下：计算欧氏位移 `hypot(screenX - downScreenX, screenY - downScreenY)`；若 `> touchSlopPx`，立刻取消计时并返回 `HandOffToCanvasPan`；若 `<= touchSlopPx`（手部微抖）则维持 `Holding` 且当 `nowMs - downTimeMs >= CARD_DRAG_HOLD_TIMEOUT_MS` 时激活进入 `Dragging` 并发出 `DragActivated` 效应（触发震动与浮起态）。
       - `Dragging` 态下：按 `(screenX - lastScreenX) / zoom` 累加 `dragWorldDx/Dy`，仅返回 GPU 偏移更新，不提交数据层。
     - `onTimerTick(nowMs)` → `Holding` 态下若 `nowMs - downTimeMs >= CARD_DRAG_HOLD_TIMEOUT_MS` 则立刻解锁进入 `Dragging` 并发出 `DragActivated`；同时提供 `chargeProgress(elapsedMs): Float`（`<= 200ms` 严格返回 `0f`，`200..1000ms` 线性映射 `0f..1f`）。
     - `onPointerUp(pointerId)` →
       - `Holding` 态（且未超 `touchSlop`）：回到 `Idle` 并返回 `TapSelect(nodeId)`；
       - `Dragging` 态：回到 `Idle` 并返回 `CommitMove(nodeId, origWorldX + dragWorldDx, origWorldY + dragWorldDy)`；
       - `CancelledToCanvas`：回到 `Idle`（`NoOp`）。
     - `onPointerCancel()` → 任意态（含 `Dragging`）立刻回到 `Idle` 并返回 `Rollback(nodeId, origWorldX, origWorldY)`，保证零脏数据落盘。
- **测试要求**：
  - Kotlin JUnit (`CardHoldDragStateMachineTest.kt`) + Node `tsx --test` (`engine.test.ts`) 双端完整覆盖全部 5 大核心场景与 `0–200ms` 静默/`200–1000ms` 蓄力进度。

### Step 2.2 [Feature / UI / Gesture Worker]
- **目录写权限（严格限定）**：
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/CardHoldDragModifier.kt`
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapGestureModifier.kt`
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapRelationUi.kt`
  - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`
  - `android/preview/src/components/MindMapPane.tsx`
  - `android/docs/architecture/ARCHITECTURE.md`、`android/README.md`
- **接口契约与交互规约**：
  1. **原生零重组与事件零阻塞传递**：
     - 每个卡片持有独立 `@Stable` `CardHoldVisualState`（`chargeProgress: Float`、`isDragging: Boolean`、`dragOffsetWorldX/Y: Float`），仅在 `Modifier.graphicsLayer` 与边缘 `drawWithContent` 中读取，拖拽与蓄力动画全程**零节点 Recomposition**。
     - `Holding` 期绝不调用 `change.consume()`，保证父层 `MindMapGestureModifier` 在位移超 `touchSlop` 或双指按下时瞬间平滑接管，无任何卡顿或跳变。
     - 解锁瞬间通过 `LocalHapticFeedback.current.performHapticFeedback(HapticFeedbackType.LongPress)` 震动反馈，并将卡片 `scaleX = scaleY = 1.04f`、`shadowElevation = 14.dp`、`zIndex = 50f` + 强调色高亮边框。
     - `PointerUp` 一次性调用 `onMoveNode(nodeId, finalX, finalY)` 提交坐标并异步落盘；`PointerCancel` 立即将 `dragOffsetWorldX/Y` 清零回滚。
  2. **蓄力视觉反馈**：
     - `0–200ms`：`chargeProgress == 0f`，视觉完全静默（单击选中零干扰）。
     - `200–1000ms`：沿卡片顶部边缘绘制极简低饱和度（`~45%` 透明度、细 `2.5dp` 弧角）蓄力进度条，不遮挡卡片文字与截图。
  3. **预览端 1:1 交互对齐**：
     - 在 `MindMapPane.tsx` 中让卡片与画布共享统一指针分发：卡片上 `<1000ms` 拖拽直接交接给画布 60/120FPS 平移、`<1000ms` 双指直接交接给画布双指捏合缩放、按住 `200–1000ms` 显示极简低饱和度蓄力进度条、满 `1000ms` 触发浮起高亮态与直接 DOM `translate3d` 拖拽（`0` React 重渲染）、`pointerup` 提交 Undo、`pointercancel` 无损回滚原位。

---

## 4. 行为与状态变化（Before vs. After）
- **变更前**：
  - 手指落在脑图卡片上稍微滑动即触发卡片拖拽，易误改布局且阻断画布平移/双指缩放；拖拽过程每帧修改图谱状态，缺少 `PointerCancel` 回滚；长按 `~500ms` 触发多选。
- **变更后**：
  - 卡片必须**按住停留满 `1000ms`** 才解锁拖拽（`0–200ms` 静默，`200–1000ms` 低饱和度蓄力进度，`1000ms` 触觉震动 + `1.04x` 浮起阴影高亮边框）；
  - `< 1000ms` 短按抬手正常单击选中；`< 1000ms` 移动超 `touchSlop` 无缝转为无限画布单指平移；`< 1000ms` 双指按下无缝转为双指捏合缩放；
  - 拖拽期全程 GPU 零重组位移，`PointerUp` 一次性提交异步落盘，`PointerCancel` 无损回滚原位；多选入口统一收敛至选中操作条 `多选` 按钮与外接键盘 `Shift+点击`，杜绝手势冲突。

---

## 5. 双重门禁与验证记录（Verification — 已完成）
- [x] 目录沙箱检查：核验根目录及 `crates/`、`apps/`、`docs/` 文件状态（当前容器无 `.git` 元数据，通过根目录时间戳核验确认本次源码与文档变更 100% 位于 `android/` 目录内，未触碰任何桌面端 Rust Crate 或根目录文件）
- [x] 核心状态机单元测试：`npx --yes tsx --test android/preview/src/core/engine.test.ts` — **29/29 PASS**（含新增 5 组 `CardHoldDragStateMachine` 测试：短按选中、`0–200ms` 静默与 `200–1000ms` 蓄力进度、未满 1 秒超 `touchSlop` 转画布平移、未满 1 秒双指转缩放、满 1 秒微抖内解锁拖拽与 `PointerUp` 提交、`PointerCancel` 无损回滚）
- [x] 静态检查与构建：`compile_applet` 与 `lint_applet`（`tsc --noEmit -p android/preview/tsconfig.json`）均通过，0 错误
- [x] 无头浏览器端到端验证（Headless Chromium `1440×900`，0 console error / 0 warning）：
  - 短按 `#3` 正常选中并弹出微调条（`shortTapMovedCard: false`）；
  - 从 `#1` 卡片上快速滑动（`<1000ms`）卡片静止不动、无限画布平滑平移（`swipeMovedCard: false`, `swipePannedCanvas: true`）；
  - 按住 `#1` 约 `600ms` 且伴随 `<= 6px` 微抖时卡片顶部呈现低饱和度蓄力进度条（`midHoldCharge: "0.59"`, `midHoldDragActive: "false"`）；
  - 持续按住满 `1000ms` 自动解锁浮起态（`unlockedDragActive: "true"`, `scale(1.04)` + 高亮边框与阴影），拖拽松手提交新坐标（`committedDeltaX: 93, committedDeltaY: 46`）；
  - 拖拽中途派发 `pointercancel` 无损回滚至拖拽前原位（`rollbackPreservedPos: true`, `rollbackClearedDragActive: true`）。
- [ ] 原生 Gradle 单测：容器未安装 JDK / Android SDK，已补充 `CardHoldDragStateMachineTest.kt`，需在本地 Android 环境执行 `./gradlew -p android testDebugUnitTest` 复验。

---

## 6. 回滚指引（Rollback）
本次变更 100% 隔离在 `android/` 目录内且零 SQLite Schema 改动；如遇回归可直接回退对应变更文件，不影响桌面端 Rust Workspace 或任何现有 `.glossgraph/` 数据文件。
