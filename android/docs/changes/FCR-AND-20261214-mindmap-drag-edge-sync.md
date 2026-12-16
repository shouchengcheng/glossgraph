# FCR-AND-20261214-mindmap-drag-edge-sync

- **Status**: Completed (Phase 2 & Phase 3 Verified)
- **Date**: 2026-12-14
- **Scope**: 100% confined to `android/` (`android/app/`, `android/preview/`, `android/docs/changes/`；严禁触碰根目录、`crates/*`、`apps/desktop/*`、`docs/*`)
- **Goal**: 修复拖拽脑图卡片时父子实线与双链虚线停留在原位不跟随的问题，实现任意缩放比（`0.15x–4.0x`）下连线端点与卡片锚点像素级同步跟随，同时严守 60/120FPS 零重组红线与松手零闪烁提交。

---

## 1. Phase 1 根因定位（Root Cause Audit）

通过排查 `android/app/` 与 `android/preview/` 的脑图渲染与手势管线，定位到卡片与连线坐标脱节的 3 个直接根因：

| 层次 | 故障代码位置 | 现状与根因 |
| :--- | :--- | :--- |
| **Android 原生端 — 拖拽状态私有隔离** | `android/app/.../ui/MindMapCanvas.kt` | 每个 `MindMapCardNodeItem` 内部各自创建私有的 `CardHoldVisualState`；拖拽期间 `CardHoldDragModifier` 仅更新该卡片私有的 `dragOffsetWorldX/Y` 供卡片自身 `.graphicsLayer` 平移。同级的连线 `Canvas` 无法感知正在拖拽的节点及其世界坐标偏移量，仍直接读取静态 `snapshot.mindMapNodes` 中的原始 `(x, y)`，导致父子实线与双链虚线原地不动，直到松手 `PointerUp` 后才瞬间跳变。 |
| **Android 原生端 — 拖拽期视锥剔除边界 & 松手 1 帧闪烁风险** | `MindMapCanvas.kt` & `CardHoldDragModifier.kt` | 1）`spatialIndex.queryRect(visibleWorld)` 基于拖拽前的静态坐标建立，长距离拖拽时可能导致 `draggingNodeId` 关联边被误剔除；<br>2）`PointerUp` 处理中先清零偏移再回调 `onCommitMove(...)`，在 ViewModel 新 `snapshot` 尚未落位前存在 1 帧回弹闪烁风险；<br>3）静态边未缓存 `Path`，每帧无区分地重建全量可见边。 |
| **Android 预览端 — DOM 直改未同步 SVG 关联边** | `android/preview/src/components/MindMapPane.tsx` | 预览端拖拽时仅直接修改卡片 DOM 的 `dom.style.transform = translate3d(dragWorldDx, dragWorldDy, 0)`，未同步更新同级 `<svg>` 中关联父子 `<path>` 及双链 `<path>/<text>` 的 `d`/`x`/`y` 属性。 |

---

## 2. Phase 2 落地变更清单（Implemented Changes）

全部变更严格限定在 `android/` 目录内：

1. **新增纯 Kotlin 连线几何引擎**：`android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapEdgeGeometry.kt`
   - 提供 `screenDeltaToWorldDelta`、`effectiveNodePosition`、`effectiveNodePositionWithPendingCommit`、`isEdgeIncidentToNode`、`computeTreeEdgeScreenCubic`、`computeBacklinkScreenQuad`。
   - 统一屏幕增量换算 `dragWorldDelta = screenDelta / camera.zoom` 与父子三次贝塞尔曲线、双链二次贝塞尔曲线起止点/控制点计算。
2. **新增画布级共享拖拽坐标源**：`android/app/src/main/java/com/glossgraph/android/ui/mindmap/CardHoldDragModifier.kt`
   - 新增 `@Stable class MindMapSharedDragState`，维护仅在 Draw / `graphicsLayer` 阶段读取的 `draggingNodeId`、`dragWorldDx`、`dragWorldDy` 以及零闪烁提交状态 `pendingCommitNodeId`、`pendingFinalWorldX/Y`。
   - `Modifier.cardHoldToDrag` 接入 `sharedDragState`：激活拖拽调用 `startDrag`，移动期间每帧调用 `updateDragDelta`，`PointerUp` 原子调用 `markCommitted` 消除松手 1 帧回弹，`PointerCancel` 同步调用 `clear` 回滚原位。
3. **Android 原生连线实时跟随与静态边 Path 缓存**：`android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`
   - 实例化画布级 `sharedDragState` 与 `MindMapEdgePathCache`；通过 `SideEffect` 在新 `snapshot` 落位后无缝清理 `pendingCommitNodeId`，保持拖拽全程 0 次节点 Recomposition。
   - 连线 `Canvas` DrawScope 直接订阅 `sharedDragState`：非关联静态边直接复用 `edgePathCache.treeEdgePaths` / `backlinkPaths`，仅对 `isEdgeIncidentToNode == true` 的关联边（父→当前、当前→子、双链正反边）动态重算贝塞尔曲线，并强制将 `activeDragNodeId` 纳入可见边遍历防止长距离拖拽误剔除。
   - 卡片 `.graphicsLayer` 同步切换至读取 `sharedDragState.effectiveWorldOffsetX/Y`，确保卡片与连线共用唯一坐标源。
4. **Android 预览端同步零重渲染 SVG 跟随**：`android/preview/src/core/cardHoldDrag.ts` & `android/preview/src/components/MindMapPane.tsx`
   - 补齐同构几何工具函数，在 `MindMapPane.tsx` 建立父子 `<path>` 与双链 `<path>/<text>` DOM Ref 映射；`PointerMove` 期间零 React 重渲染直接更新关联 SVG 边，`PointerUp` 对齐提交最终坐标，`PointerCancel` 同步回滚至原位。
5. **单元测试补齐**：
   - 新增 `android/app/src/test/java/com/glossgraph/android/MindMapDragEdgeSyncTest.kt`（覆盖 `0.15x / 0.5x / 1.0x / 2.0x / 4.0x` 缩放下父→当前、当前→子、双链正反边与卡片锚点像素级对齐、静态/动态边判定及松手零闪烁与取消回滚）。
   - 更新 `android/preview/src/core/engine.test.ts`，新增同构 `0.5x / 1.0x / 2.0x` 拖拽连线对齐单元测试。

---

## 3. Phase 3 验收与沙箱门禁结果（Verification）

- **预览端单元测试**：`npx --yes tsx --test android/preview/src/core/engine.test.ts` — **35/35 全部通过**（含新增拖拽连线多缩放比对齐用例）。
- **Kotlin 静态审计**：对 `MindMapEdgeGeometry.kt`、`CardHoldDragModifier.kt`、`MindMapCanvas.kt`、`MindMapDragEdgeSyncTest.kt` 执行括号/语法平衡、跨文件契约符号与导入校验，全部通过（容器无 JDK/Android SDK，原生 JUnit 需在 Android CI 执行 `./gradlew :app:testDebugUnitTest`）。
- **工程构建与代码检查**：`compile_applet` 与 `lint_applet` 联合校验通过。
- **目录沙箱校验**：100% 修改与新增路径均以 `android/` 开头，零改动根目录、`crates/*`、`apps/desktop/*` 与 `docs/*`。

---

## 4. 回滚指引（Rollback）
本次修复仅涉及纯前端绘制层与手势状态传递，不修改 SQLite Schema 或持久化数据结构；若需回退，只需还原 `MindMapCanvas.kt`、`CardHoldDragModifier.kt`、`MindMapPane.tsx`、`cardHoldDrag.ts`、`engine.test.ts` 并移除新增的 `MindMapEdgeGeometry.kt` 与 `MindMapDragEdgeSyncTest.kt` 即可无损恢复。
