# [FCR-AND-20261212-mindmap-60fps-gesture-and-desktop-layout] Android 脑图 60/120FPS 手势优化与大屏 1:1 桌面端布局对齐

- **日期**：2026-12-12
- **状态**：Completed
- **分支**：`Android_dev`
- **影响目录（严格限定在 `android/` 内）**：`android/app/`、`android/preview/`、`android/docs/`、`android/README.md`

---

## 1. 变更摘要与动机（Why）

### 1.1 当前脑图平移/缩放卡顿根因定位（已精确定位）
经审计 `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt` 与 `android/preview/src/components/MindMapPane.tsx`，当前卡顿与缩放缺陷由以下 4 处具体实现导致：

1. **相机状态在 Composition / Layout 阶段被高频读取导致整树每帧重组（核心卡顿元凶）**：
   - `MindMapCanvas.kt:63-64` 定义的 `panOffset`、`zoom` 在 `lines 150-178` 的全量节点循环中被直接用于组合阶段计算：
     - `line 163`：`.width((220f * zoom).dp.coerceIn(140.dp, 320.dp))` 导致每次缩放都触发布局重测（Measure/Layout）并破坏等比缩放；
     - `line 170`：`.pointerInput(node.id, zoom)` 将 `zoom` 作为 key，每次缩放帧都会销毁并重建**所有节点**的触摸协程；
     - `lines 75-78` 修改 `panOffset`/`zoom` 会令整个 `MindMapCanvas` 及其内部所有卡片节点在 60/120Hz 触控事件中逐帧全量 Recompose。
2. **双指捏合缺少质心不动锚点、触点切换跳变且无惯性滑行**：
   - `MindMapCanvas.kt:75` 使用 `detectTransformGestures { _, pan, gestureZoom, _ -> ... }`，丢弃了双指中点 `centroid`，缩放退化为围绕左上角 `(0, 0)` 进行，且缩放范围仅 `0.25x–3.0x`；双指抬起一指切换为单指时无质心平滑交接，易产生画面突跳；同时未接入 `VelocityTracker` 与 `splineBasedDecay`，松手即骤停。
3. **缺少世界坐标系视锥剔除（Frustum Culling）且在 Draw 阶段每帧重复分配**：
   - `MindMapCanvas.kt:101-146` 每帧遍历全部边与双链，甚至在 `Canvas` 绘制闭包内每帧执行 `snapshot.mindMapNodes.values.associateBy { it.cardId }`（`line 128`）、反复构造 `Path()` 与 `PathEffect.dashPathEffect(...)`（`lines 115, 129, 136`）。
   - `MindMapCanvas.kt:150` 未按当前可见世界视口裁剪，画布外节点仍全量参与组合与绘制。
4. **预览端同步缺陷（`MindMapPane.tsx:81-83, 203-208`）**：
   - `pan`/`zoom` 通过 `React.useState` 逐帧触发全量组件重渲染，缺少双指捏合质心缩放与物理惯性滑行，且尚未按桌面端规范迁移至底部悬浮控制胶囊与右侧 `340px` 固定宽检查器。

### 1.2 大屏 1:1 对齐 Rust 桌面端布局动机
当前 `GlossGraphApp.kt:132` 仅在 `>= 600dp` 简单左右均分且保留移动端 `TopAppBar` + 底部 `NavigationBar`，缺少桌面端（只读参考 `crates/gloss-ui/src/lib.rs`、`inspector_pane.rs`、`mindmap_pane.rs`）的高效信息架构：
- 顶部极简栏（左：多文档标签切换与 `×` 关闭释内存；中：`文档 | 分栏 | 脑图` 三段切换；右：搜索、检查器、帮助）
- 可拖拽分栏分割线（视觉 `1dp` / 触控热区 `24dp`，`25%–75%` 钳制，双击复位 `50%/50%`，拖拽及 `220ms` 动画期间冻结 PDF 重绘）
- 右侧固定宽 `340dp` 可折叠检查器（`文档 | 卡片 | 详情` 三标签，防止横向撑开）
- 脑图底部安全区悬浮控制胶囊（居中适图、缩放复位、自动排版、批注显隐、双链显隐、标签过滤降噪至 `~20%` 透明度）

---

## 2. 架构与目录影响范围（Impact）

### 2.1 预计新建/修改文件清单（100% 以 `android/` 开头）
- **脑图 60/120FPS 相机数学、手势引擎与渲染优化（`android/app/.../ui/mindmap/`）**：
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapCamera.kt`（新建：纯 Kotlin 可测相机数学与状态容器 `MindMapCameraState`——`panX/panY/zoom`、`0.15x–4.0x` 钳制、双指质心不动缩放公式、双指↔单指无跳变交接计算、世界视口 Frustum Culling `visibleWorldBounds` / `intersectsViewport`、居中适图 `computeFitToViewCamera`）
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapGestureModifier.kt`（新建：基于 `awaitEachGesture` 的统一手势识别器——单指平移 + 双指质心捏合 + 触点增减无跳变 + `VelocityTracker` 与 `splineBasedDecay` 惯性 Fling + 新触摸瞬间打断）
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapFloatingControls.kt`（新建：底部安全区防裁切悬浮控制胶囊——居中适图、缩放比重置、自动排版、批注显隐、双链显隐、标签过滤）
  - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`（重构：零重组渲染管线——统一通过 `Modifier.graphicsLayer` 与 `Canvas` Draw 阶段读取相机矩阵、预分配/缓存 `Path` 与 `PathEffect`、屏幕空间取模无限点阵、世界坐标系视锥剔除、标签过滤不匹配节点降噪至 `0.2f` alpha、手势期零磁盘写入）
- **大屏 1:1 桌面端工作区布局与检查器（`android/app/.../ui/workspace/`）**：
  - `android/app/src/main/java/com/glossgraph/android/ui/workspace/WorkspaceLayoutState.kt`（新建：大屏断点 `720.dp` 判定、`WorkspaceLayoutMode(DocumentOnly / Split / MindMapOnly)`、`InspectorTab(Documents / Cards / Detail)`、分栏比例钳制 `0.25f..0.75f`、`220ms` 动画插值与 `suspendPdfRerender` 守门纯逻辑）
  - `android/app/src/main/java/com/glossgraph/android/ui/workspace/WorkspaceTopBar.kt`（新建：大屏顶部极简栏——左侧打开文档标签条带 `×` 关闭释放内存、居中 `文档 | 分栏 | 脑图` 三段切换、右侧搜索/检查器开关/帮助/撤销重做）
  - `android/app/src/main/java/com/glossgraph/android/ui/workspace/DesktopSplitWorkspace.kt`（新建：大屏左右分栏容器——`1dp` 视觉线 + `24dp` 触控热区分割线、拖拽 `25%–75%`、双击复位 `50%/50%`、`220ms` 回弹动画期间冻结 PDF 重绘并在结束后刷新高清页帧）
  - `android/app/src/main/java/com/glossgraph/android/ui/workspace/WorkspaceInspectorPanel.kt`（新建：右侧锁死 `340dp` 宽可折叠检查器——`文档 | 卡片 | 详情` 三标签页，支持整卡切换、纯截图详情、默认 `#序号` 单/双击命名、Markdown 批注渲染与编辑切换、标签胶囊增删、双链跳转与级联删除确认）
  - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`（扩展统一状态：`openDocIds`、`closeDocumentTab` 释放页缓存、`layoutMode`、`splitRatio`、`inspectorOpen`、`inspectorTab`、`searchOpen`、`helpOpen`、`suspendPdfRerender`、小屏/大屏共享同一份 `StateFlow<GlossUiState>`）
  - `android/app/src/main/java/com/glossgraph/android/ui/GlossGraphApp.kt`（接入 `maxWidth >= 720.dp` 大屏桌面级布局与 `< 720.dp` 小屏单栏 + Bottom Sheet 适配）
- **交互预览端同步实现与端到端验证（`android/preview/`）**：
  - `android/preview/src/core/mindmapCamera.ts`（新建：与 `MindMapCamera.kt` 同构的质心缩放 `0.15x–4.0x`、双指切单指无跳变、惯性衰减、世界视口 Frustum Culling、分栏 `25%–75%` 钳制与 `220ms` PDF 重绘冻结逻辑）
  - `android/preview/src/components/MindMapPane.tsx`（重构：零 React 帧重渲染的 `transform: translate3d(...) scale(...)` + `requestAnimationFrame` 直接操作 GPU 合成层平移/捏合/惯性 Fling、屏幕空间取模无限点阵、Frustum Culling、底部安全区悬浮控制胶囊与标签过滤 `~20%` 降噪）
  - `android/preview/src/components/InspectorSidebar.tsx`（新建：右侧固定 `340px` 可折叠三标签检查器 `文档 | 卡片 | 详情`，支持整卡切换、`#序号` 单/双击改名、Markdown 预览/编辑、标签胶囊与彻底级联删除）
  - `android/preview/src/App.tsx` & `android/preview/src/components/ReaderPane.tsx`（对齐大屏 `>= 720px` 1:1 桌面布局：顶部极简栏、左侧文档标签栏与 `×` 关闭、居中 `文档 | 分栏 | 脑图`、`1px` 视觉/`24px` 热区可拖拽分栏线 + 双击复位 `50%/50%` + `220ms` 过渡期冻结重绘、小屏 `< 720px` 保持单栏 + Bottom Sheet）
- **单元测试与文档**：
  - `android/app/src/test/java/com/glossgraph/android/MindMapCameraAndLayoutTest.kt`（新建：双指质心不动缩放不变量、触点切换零跳变、缩放 `0.15x–4.0x` 钳制、Frustum Culling 精确度、分栏 `25%–75%` 钳制与双击复位 `50%`、`220ms` 动画期 PDF 冻结守门）
  - `android/preview/src/core/engine.test.ts`（新增对应 TypeScript 单元测试用例）
  - `android/docs/architecture/ARCHITECTURE.md`、`android/README.md`（Phase 4 同步更新）

### 2.2 Vault 数据互通影响（`.glossgraph/glossgraph.db` & `.glossgraph/assets/`）
- **零 Schema 变更**：完全复用现有 Schema v4 表结构与 `.glossgraph/assets/` 截图文件格式，不影响桌面端双向互通。

### 2.3 是否需要同步更新 `android/docs/architecture/ARCHITECTURE.md` 与 `android/README.md`
- [x] 是（将在 Phase 4 同步完成）
- [ ] 否

---

## 3. 子任务派发计划与接口契约（Task Plan）

### Step 2.1 [Core / Camera / Layout State Worker]
- **目录写权限（严格限定）**：
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapCamera.kt`
  - `android/app/src/main/java/com/glossgraph/android/ui/workspace/WorkspaceLayoutState.kt`
  - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`
  - `android/app/src/test/java/com/glossgraph/android/MindMapCameraAndLayoutTest.kt`
  - `android/preview/src/core/mindmapCamera.ts`
  - `android/preview/src/core/engine.test.ts`
- **接口契约**：
  1. **`MindMapCameraMath` / `MindMapCameraState`**：
     - `const val MIN_ZOOM = 0.15f`，`const val MAX_ZOOM = 4.0f`
     - `applyZoomAroundCentroid(state, centroidPx, zoomFactor, panDeltaPx): CameraSnapshot`：严格保持世界坐标 `worldAtCentroid = (centroid - pan) / zoom` 在缩放前后映射回同一屏幕点 `centroid + panDelta`，杜绝左上角漂移。
     - `computeVisibleWorldRect(state, viewportWidthPx, viewportHeightPx, paddingWorld = 120f): WorldRect` & `intersectsViewport(nodeRect, visibleWorldRect): Boolean`：世界坐标系视锥剔除。
     - `computeFitToView(nodeBounds, viewportWidthPx, viewportHeightPx, paddingPx = 64f): CameraSnapshot`：居中适图（兼容空画布与单节点）。
  2. **`WorkspaceLayoutState` & `GlossViewModel` 扩展**：
     - `const val DESKTOP_BREAKPOINT_DP = 720`
     - `const val INSPECTOR_WIDTH_DP = 340`
     - `const val MIN_SPLIT_RATIO = 0.25f`，`const val MAX_SPLIT_RATIO = 0.75f`，`const val DEFAULT_SPLIT_RATIO = 0.50f`
     - `const val SPLIT_ANIM_DURATION_MS = 220`
     - `closeDocumentTab(docId)`：从 `openDocIds` 移除并立即调用 `rendererPool.evictDocument(docId)` + 清理对应页位图缓存，释放内存。
     - `shouldSuspendPdfRerender(isDraggingDivider: Boolean, isSplitAnimating: Boolean): Boolean`：拖拽分割线或 `220ms` 动画期间返回 `true`。
- **测试要求**：
  - Kotlin JUnit + Node `tsx --test` 双端覆盖：质心缩放零漂移（误差 `< 1e-4`）、双指切单指无跳变、缩放上下界 `[0.15, 4.0]`、视锥剔除边界（含部分相交与完全在视口外）、分栏 `[0.25, 0.75]` 钳制与双击复位 `0.50`、`220ms` 冻结 PDF 判定。

### Step 2.2 [Feature / UI / Gesture Worker]
- **目录写权限（严格限定）**：
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapGestureModifier.kt`
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapFloatingControls.kt`
  - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`
  - `android/app/src/main/java/com/glossgraph/android/ui/workspace/**`
  - `android/app/src/main/java/com/glossgraph/android/ui/GlossGraphApp.kt`
  - `android/preview/src/components/**`
  - `android/preview/src/App.tsx`
  - `android/docs/architecture/ARCHITECTURE.md`、`android/README.md`
- **接口契约与触控规约**：
  1. **零重组 60/120FPS 脑图管线**：
     - 相机 `(panX, panY, zoom)` 封装在 `MindMapCameraState`（`@Stable`），**绝不在父容器或节点列表的 Composition 阶段直接读取**；所有节点容器挂载在统一世界层 `Box(Modifier.graphicsLayer { translationX = camera.panX; translationY = camera.panY; scaleX = camera.zoom; scaleY = camera.zoom; transformOrigin = TransformOrigin(0f, 0f) })` 中，平移/缩放仅触发 GPU 渲染层更新（Draw Phase），实现 0 次节点 Recomposition。
     - 节点在世界坐标系中使用固定尺寸（不再随 `zoom` 重测 `.width((220f * zoom).dp)`），`pointerInput` 不再以 `zoom` 作为 key。
     - 背景 `Canvas` 在 Draw 阶段读取相机绘制屏幕空间取模无限点阵，并按世界视口 Frustum Culling 仅绘制可见的树边与双链（复用缓存 `Path` / `PathEffect`，零每帧大对象分配）。
     - 手势由 `awaitEachGesture` 统一接管：单指平移 + 双指质心捏合（`0.15x–4.0x`）+ 触点数变化重锚定防跳变 + `VelocityTracker` / `splineBasedDecay` 惯性滑行 + 新触摸瞬间 `flingJob?.cancel()` 打断；手势期间严禁触发任何磁盘或 SQLite 写入。
  2. **大屏（`>= 720dp`）1:1 桌面端工作区布局**：
     - 顶部极简栏：左已打开文档标签栏（单击切换、`×` 关闭并释放内存），中三段式 `文档 | 分栏 | 脑图`，右全局搜索、检查器开关、`?` 帮助。
     - 主区左右分栏：左文档 Fit-to-Width 连续垂直滚动 + 右无限脑图画布；中间 `1dp` 视觉线 / `24dp` 隐形热区，支持拖拽 `25%–75%` 与双击复位 `50%/50%`；拖拽及 `220ms` 切换动画期间冻结 PDF 重绘，松手/动画结束后触发高清重绘。
     - 右侧固定 `340dp` 宽可折叠检查器：`文档 | 卡片 | 详情` 三标签页，含整卡点击切换、纯截图详情、默认 `#序号` 单/双击命名、Markdown 批注渲染与源码编辑、标签胶囊与级联删除。
     - 脑图底部悬浮控制胶囊（视口安全区防裁切）：居中适图、缩放比点击复位 `100%`、自动排版、批注全局显隐、双链显隐、标签过滤（不匹配节点 `alpha = 0.2f` 降噪）。
  3. **小屏（`< 720dp`）兼容**：保持单栏切换与 Bottom Sheet 检查器，与大屏共用同一 `GlossViewModel` 状态。

---

## 4. 行为与状态变化（Before vs. After）
- **变更前**：
  - 脑图平移/缩放每帧触发所有节点 Recompose 与布局重测，缩放无质心锚点且无惯性滑行，无视锥剔除；
  - 大屏（`>= 600dp`）仅提供简单双栏，无桌面端顶部文档标签栏、无三段式视图切换、无 `24dp` 可拖拽分栏线、无固定 `340dp` 右侧三标签检查器、无脑图底部悬浮控制胶囊与标签降噪。
- **变更后**：
  - 脑图平移/捏合/惯性 Fling 全部运行在 `graphicsLayer` + `Canvas` Draw 阶段（零节点 Recomposition），支持 `0.15x–4.0x` 双指质心缩放、无跳变触点切换、物理惯性滑行（触摸即停）、Frustum Culling 与手势期零磁盘 IO；
  - `>= 720dp` 大屏 1:1 呈现 Rust 桌面端完整工作区（顶部极简栏、左右可调分栏 + PDF 重绘冻结保护、右侧 `340dp` 三标签检查器、脑图底部安全区悬浮控制胶囊与标签 `~20%` 降噪）；`< 720dp` 手机保持单栏与 Bottom Sheet 适配。

---

## 5. 双重门禁与验证记录（Verification — 已完成）
- [x] 目录沙箱检查：核验根目录及 `crates/`、`apps/`、`docs/` 文件修改时间戳，确认本次源码与文档变更 100% 位于 `android/` 目录内（未触碰任何桌面端 Rust Crate 或根目录文件）
- [x] 核心逻辑单元测试：`npx --yes tsx --test android/preview/src/core/engine.test.ts` — **24/24 PASS**（覆盖质心缩放 `0.15x–4.0x`、触点切换防跳变、惯性衰减、Frustum Culling、`720dp` 分栏 `25%–75%` 钳制与 PDF 冻结、`20%` 标签降噪）
- [x] 静态检查与构建：`compile_applet` 与 `lint_applet`（`tsc --noEmit -p android/preview/tsconfig.json`）均通过，0 错误
- [x] 无头浏览器端到端验证（Headless Chromium，0 console error / 0 warning）：
  - 大屏（`1440×900` >= `720px`）：验证顶部极简栏、文档标签切换与 `×` 关闭、三段式 `文档 | 分栏 | 脑图` 切换、`24px` 触控分栏线拖拽与双击复位 `50%/50%`、右侧固定 `340px` 三标签检查器（`文档 | 卡片 | 详情` + `#序号` 改名 + Markdown 渲染/编辑）、脑图缩放复位与标签过滤 `~20%` 降噪、底部悬浮控制胶囊无裁切；
  - 小屏（`390×844` < `720px`）：验证自动回退单栏与 Bottom Sheet，`scrollWidth === innerWidth` 零横向溢出。
- [ ] 原生 Gradle 单测：容器未安装 JDK / Android SDK，已补充 `MindMapCameraAndLayoutTest.kt`，需在本地 Android 环境执行 `./gradlew -p android testDebugUnitTest` 复验。

---

## 6. 回滚指引（Rollback）
本次变更 100% 隔离在 `android/` 内且无 SQLite Schema 改动；如遇回归可直接 `git revert <commit-hash>` 回退，不会影响桌面端 Rust Workspace 或任何现有 `.glossgraph/` 数据文件。
