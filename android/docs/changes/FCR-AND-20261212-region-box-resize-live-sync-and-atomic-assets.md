# [FCR-AND-20261212-region-box-resize-live-sync-and-atomic-assets] Android 截图框移动/缩放调节、脑图实时联动与截图文件原子更新

- **日期**：2026-12-12
- **状态**：Completed
- **分支**：`Android_dev`
- **影响目录（严格限定在 `android/` 内）**：`android/app/`、`android/preview/`、`android/docs/`、`android/README.md`

---

## 1. 变更摘要与动机（Why）
当前 Android 客户端生成区域截图卡片后，截图框的归一化坐标（`NormRect`）与图片资产处于静态只读状态，用户无法在文档内微调选框位置与尺寸，若框选偏小或截断公式只能删除重截。

本次迭代严格限定在 `android/` 沙箱内，打通「**文档内截图框移动/缩放调节 → 脑图实时零编码预览与局部防重叠重排 → 后台串行版本化原子写盘与异常兜底**」完整闭环，同时保持与桌面端 `<vault_dir>/.glossgraph/glossgraph.db`（Schema v4）及 `.glossgraph/assets/<image_blob_hash>.png` 的 100% 互通。

---

## 2. 架构与目录影响范围（Impact）

### 2.1 实际新建/修改文件清单（100% 以 `android/` 开头）
- **纯逻辑与领域模型（Core / Graph）**：
  - `android/app/src/main/java/com/glossgraph/android/core/RegionGeometry.kt`（新建）
  - `android/app/src/main/java/com/glossgraph/android/core/WorkspaceEngine.kt`（修改）
  - `android/app/src/main/java/com/glossgraph/android/graph/ForestLayout.kt`（修改）
- **数据层、渲染缓存与原子资产存储（Data / Doc / ViewModel）**：
  - `android/app/src/main/java/com/glossgraph/android/data/RegionAssetStore.kt`（新建）
  - `android/app/src/main/java/com/glossgraph/android/data/GlossGraphDatabase.kt`（修改）
  - `android/app/src/main/java/com/glossgraph/android/doc/DocumentRenderer.kt`（修改）
  - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`（修改）
- **文档与脑图 UI 组件（UI）**：
  - `android/app/src/main/java/com/glossgraph/android/ui/document/RegionBoxOverlay.kt`（新建）
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/RegionBitmapTextureCache.kt`（新建）
  - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`（修改）
  - `android/app/src/main/java/com/glossgraph/android/ui/GlossGraphApp.kt`（修改）
- **单元测试与交互预览（Native JUnit + Preview）**：
  - `android/app/src/test/java/com/glossgraph/android/RegionResizeAndAssetStoreTest.kt`（新建：5 个 JUnit 用例）
  - `android/preview/src/core/regionGeometry.ts`（新建）
  - `android/preview/src/core/engine.ts`、`android/preview/src/core/layout.ts`、`android/preview/src/core/engine.test.ts`（修改）
  - `android/preview/src/components/ReaderPane.tsx`、`android/preview/src/components/MindMapPane.tsx`、`android/preview/src/components/RegionCropPreview.tsx`、`android/preview/src/App.tsx`（修改）
- **文档同步**：
  - `android/docs/architecture/ARCHITECTURE.md`（修改）
  - `android/README.md`（修改）
  - `android/docs/changes/FCR-AND-20261212-region-box-resize-live-sync-and-atomic-assets.md`（新建并闭环）

### 2.2 Vault 数据互通影响（`.glossgraph/glossgraph.db` & `.glossgraph/assets/`）
- **零 Schema 变更**：复用 Schema v4 `anchors.payload_json` 中的 `normRect` 与 `imageBlobHash` 字段。
- **文件命名完全兼容桌面端**：桌面端与 Android 端均通过 `<vault_dir>/.glossgraph/assets/<image_blob_hash>.png` 定位截图；令 `imageBlobHash = "<card_id>_v<rev>"`（对应磁盘文件 `<card_id>_v<rev>.png`），桌面端无需任何改动即可直接读取最新版本截图。

### 2.3 是否需要同步更新 `android/docs/architecture/ARCHITECTURE.md` 与 `android/README.md`
- [x] 是（已同步更新完成）
- [ ] 否

---

## 3. 子任务派发计划与接口契约（Task Plan）

### Step 2.1 [Core / Data / Bridge Worker]
- **目录写权限（严格限定）**：
  - `android/app/src/main/java/com/glossgraph/android/core/**`
  - `android/app/src/main/java/com/glossgraph/android/graph/**`
  - `android/app/src/main/java/com/glossgraph/android/data/**`
  - `android/app/src/main/java/com/glossgraph/android/doc/**`
  - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`
  - `android/app/src/test/**`
  - `android/preview/src/core/**`
- **接口契约**：
  1. **`RegionGeometry`（纯函数，JVM/Node 毫秒级可测）**：
     - `enum class RegionGestureTarget { TopLeft, TopRight, BottomLeft, BottomRight, Body, None }`
     - `hitTestRegionBox(touchPx, selectedRect, pageSizePx, handleTouchRadiusPx >= 24dp)`：严格按 **`四角控点 (>= 48dp 热区) > 选中框体内部 > None(透传给滚动)`** 返回命中目标。
     - `moveRegionRect(rect, deltaNormX, deltaNormY): NormRect`：保持宽高，强制钳制 `x ∈ [0, 1 - w]`、`y ∈ [0, 1 - h]`。
     - `resizeRegionRect(rect, handle, deltaNormX, deltaNormY, minNormW, minNormH): NormRect`：其中 `minNormW = (24dp_px / pageWidthPx).coerceIn(0.02f, 0.5f)`、`minNormH = (24dp_px / pageHeightPx).coerceIn(0.02f, 0.5f)`，严格限制在 `[0.0, 1.0]` 且杜绝零尺寸或翻转。
  2. **脑图局部增量防重叠重排**：
     - `estimateNodeHeightForRegion(card, normRect, pageAspectRatio, showNotes)`：依据新截图宽高比动态计算卡片高度。
     - `resolveLocalOverlapAfterResize(snapshot, resizedNodeId, nodeSizes)`：仅调整与 `resizedNodeId` 同列/下游发生 AABB 碰撞的兄弟及后继节点坐标，保证最小间隔 `>= 16dp`，不打乱无关分支的手工摆位。
  3. **`RegionAssetStore`（单线程串行原子持久化 + 异常兜底）**：
     - 内部使用 `Executors.newSingleThreadExecutor { Thread(it, "gloss-asset-io") }` 串行调度。
     - `enqueueRegionUpdate(cardId, anchorId, docId, pageIdx, normRect, rev, previousBlobHash, pageBitmapProvider, persistDbTx, onFailureRollback)`：
       - 按 `cardId` 合并积压任务，仅执行最新 `rev`，旧 `rev` 直接跳过；
       - 若页缓存未命中，通过 `pageBitmapProvider` 异步重渲染目标页并回填缓存；
       - 原子流程：写 `<card_id>_v<rev>.png.tmp` → `fsync` → `rename` 为 `<card_id>_v<rev>.png` → SQLite WAL 事务更新 `anchors.payload_json` → 事务提交成功后删除旧图片文件；
       - 任意阶段抛出异常时清理 `.tmp` 并回调 `onFailureRollback(cardId, error)` 回滚内存态与提示用户。
     - `deleteCardAssetsAfterCommit(blobHashes)`：删卡 SQLite 事务提交后在串行队列中删除磁盘文件并通知纹理缓存驱逐。
     - `cleanupOrphansAndTempsAsync(referencedHashes)`：工作区启动后后台扫描 `.glossgraph/assets/`，删除残留 `*.tmp` 与未被引用的孤儿 `.png`。
- **测试要求**：
  - 原生 JUnit 覆盖：边界钳制、最小 `24dp` 限制、手势 Z-Order 优先级、多任务合并按最新 `rev` 落盘、`.tmp -> rename -> DB -> 删旧图` 原子顺序、DB 失败回滚且不删旧图、启动清理 `.tmp` 与孤儿文件、局部增量重排零重叠。
  - 预览端 `npx --yes tsx --test android/preview/src/core/engine.test.ts` 全部通过并新增对应回归用例。

### Step 2.2 [Feature / UI Worker]
- **目录写权限（严格限定）**：
  - `android/app/src/main/java/com/glossgraph/android/ui/**`
  - `android/preview/src/components/**`
  - `android/preview/src/App.tsx`
  - `android/docs/architecture/ARCHITECTURE.md`
  - `android/README.md`
- **接口契约与触控规约**：
  1. **文档内截图框调节（`ui/document/RegionBoxOverlay.kt` & `ReaderPane.tsx`）**：
     - 单击已有截图框进入选中态，四角绘制可见控点（8–10dp 圆点/直角），背后绑定 **`>= 48dp × 48dp`** 隐形热区；
     - 拖拽期使用 `pointerInput` 严格遵循 `缩放角点 > 选中框体移动 > 文档滚动` Z-Order，非选中态不拦截文档纵向滚动与双指缩放；
     - 拖拽期间每 `16–33ms`（`~30–60FPS`）发射 `onLiveRegionAdjust(cardId, anchorId, draftRect)`，**严禁触发任何 PNG 编码或磁盘写操作**。
  2. **脑图实时预览与松手提交（`ui/mindmap/RegionBitmapTextureCache.kt`、`MindMapCanvas.kt` & `MindMapPane.tsx`）**：
     - 拖拽期间脑图卡片直接读取 `liveRegionPreviews[cardId]`：原生端使用 `drawImage(pageBitmap, srcOffset, srcSize)` UV 局部采样或零编码内存裁剪位图实时重绘；预览端使用 `RegionCropPreview` 直接以新 `normRect` 更新局部渲染视口；
     - 松手（`PointerUp`）立即乐观更新纹理缓存并触发局部增量重排，后台静默执行版本化原子写盘；若写盘失败展示 `Snackbar` 提示并自动恢复到旧选框与旧截图。

---

## 4. 行为与状态变化（Before vs. After）
- **变更前**：
  - 已有截图框在文档中仅支持点击定位脑图，无法二次调整位置或大小；
  - 截图资源写入直接覆盖/仅新建，无单线程串行版本号合并与 `.tmp -> rename` 原子替换；
  - 永久删除卡片未同步清理 `.glossgraph/assets/` 磁盘图片与纹理缓存，启动时也无残留 `.tmp`/孤儿图回收机制。
- **变更后**：
  - 选中已有截图框后可直接拖拽四角缩放（`>= 48dp` 隐形热区、最小尺寸 `>= 24dp`、`[0, 1]` 钳制）或在框内拖拽整体移动，手势严格满足 `角点 > 框体 > 滚动`；
  - 拖拽期脑图 `30–60FPS` 零编码实时同步预览，松手立即乐观刷新纹理并局部防重叠增量重排；
  - 后台单线程串行队列按 `card_id` 合并高频调节任务，以 `<card_id>_v<rev>.png` 版本化原子写盘，删卡同步清磁盘与纹理，启动自动清理残留 `.tmp` 及孤儿图，写盘异常自动回滚内存态并提示用户。

---

## 5. 双重门禁与验证记录（Verification — 已完成）
- [x] **目录沙箱检查**：`git status --porcelain` 与 `git diff --name-only` 确认本次迭代全部新增/修改文件 100% 位于 `android/` 目录内，桌面端 `crates/**`、`apps/desktop/**`、`docs/**`、`Cargo.toml`、`Cargo.lock` 零改动（注：工作区中未提交的根目录 `AGENTS.md` 系上一轮用户单独指令修改，本轮未触碰）。
- [x] **预览端单元测试**：`npx --yes tsx --test android/preview/src/core/engine.test.ts` 全部通过（**15/15 PASS**，覆盖 Z-Order 命中判定、`[0, 1]` 钳制与最小 `24dp` 约束、版本化 `<card_id>_v<rev>` 更新与局部防重叠增量重排）。
- [x] **预览端静态检查与构建**：`compile_applet` 构建通过、`lint_applet`（`tsc --noEmit -p android/preview/tsconfig.json`）零错误通过。
- [x] **无头浏览器端到端验证（Chromium `1440×900`）**：实测点击选中 `anc-1` 截图框呈现四角 `48×48px` 控制柄、拖拽右下角时脑图实时进入 `实时调节中` 零编码联动预览、松手后提交新选框并弹出 `已更新截图选区并同步脑图` 提示且脑图无重叠、拖拽框体内部整体平移正常，控制台 `Errors: 0, Warnings: 0`。
- [ ] **原生 Gradle 单测（受环境限制待本地执行）**：当前容器环境未安装 JDK / Android SDK，已补充完整 JVM JUnit 用例 `android/app/src/test/java/com/glossgraph/android/RegionResizeAndAssetStoreTest.kt`，需在本地或 CI 环境执行 `./gradlew -p android testDebugUnitTest` 验证。

---

## 6. 回滚指引（Rollback）
本次变更不修改桌面端 Schema v4 表定义，全部新增/修改文件严格隔离在 `android/` 目录下；若出现回归，可直接 `git revert <commit-hash>` 回退，已写入的 `<card_id>_v<rev>.png` 仍完全符合桌面端与旧版 Android 的 `<image_blob_hash>.png` 读取协议。
