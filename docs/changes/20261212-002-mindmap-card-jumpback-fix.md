# FCR: 修复脑图卡片回溯原文无法跳转对应文档页面

- **变更编号**: `20261212-002`
- **日期**: `2026-12-12`
- **分支**: `Android_dev`
- **状态**: 已完成

---

## 1. 变更摘要与动机（Why）

用户在脑图界面点击卡片上的回溯操作或选中卡片后的底部操作栏「回溯原文」按钮时，出现无法跳转或无法滚动定位到对应文档页面与锚点的问题。经定位存在以下根因：

1. **底部操作栏 `pointerdown` 冒泡卸载**：脑图选中卡片后的底部操作栏位于画布 `containerRef` 内部，未阻止 `pointerdown` 冒泡，点击「回溯原文」时先触发画布背景 `onSelectNode(null)`，导致操作栏在 `click` 触发前即被卸载，回调完全未执行。
2. **重复回溯与跨视图挂载滚屏竞态**：`ReaderPane` 仅监听 `focusedAnchorId` 变化且未维护单调递增的 `jumpRequestSeq`；同一卡片二次回溯、或从全屏脑图/移动端脑图标签页切换回精读视图时，无法重新触发精确滚屏定位，且 `scrollIntoView` 未区分双端响应式隐藏容器。
3. **多锚点卡片与原生 Compose 端同步缺失**：`MindMapPane` 仅读取 `card.anchorId` 而忽略 `extraAnchorIds`；原生 Kotlin/Compose 端 `MindMapCanvas` 缺少卡片直达「回溯」入口，且 `ReaderTabView` 未按 `jumpRequestSeq` 滚动并高亮目标锚点。

---

## 2. 架构与模块影响范围（Impact）

- **Android 交互预览端（`src/`）**:
  - `src/App.tsx`: 新增 `jumpRequestSeq` 单调序列状态并在 `handleJumpToSource` 中递增与弹出跳转页码提示。
  - `src/components/MindMapPane.tsx`: 为底部操作栏标注 `data-mindmap-ui="true"` 并阻断 `onPointerDown` 冒泡；为卡片「回溯」「编辑」「折叠」按钮显式阻断 `pointerdown`；增强卡片「回溯」按钮辨识度与点击热区；统一通过 `cardAllAnchorIds(card)[0]` 获取主锚点。
  - `src/components/ReaderPane.tsx`: 监听 `jumpRequestSeq`，在双帧 `requestAnimationFrame` 后于可见的 `scrollContainerRef` 内精确计算并平滑滚动至具体文本/区域锚点 DOM 节点。
- **原生 Android Kotlin / Compose 端（`android/`）**:
  - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`: `GlossUiState` 新增 `focusedAnchorId` 与 `jumpRequestSeq`，`jumpToCardSource` 同步更新并切换至精读页与目标页码。
  - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`: 卡片底栏新增直达「回溯」按钮，直接触发 `onJumpToSource(card.id)`。
  - `android/app/src/main/java/com/glossgraph/android/ui/GlossGraphApp.kt`: `ReaderTabView` 绑定 `LazyListState` 与 `LaunchedEffect(state.jumpRequestSeq)` 自动滚动并高亮目标锚点。

---

## 3. 状态与数据流变化（Before / After）

- **Before**:
  - 点击脑图底部操作栏「回溯原文」 -> 画布 `pointerdown` 清空选中 -> 按钮卸载 -> 无任何跳转。
  - 二次点击同一卡片回溯或跨 Tab 切换回溯 -> `focusedAnchorId` 不变或容器布局未就绪 -> 文档页不滚动。
- **After**:
  - 无论点击卡片底栏「回溯」按钮还是选中后底部操作栏「回溯原文」按钮，均稳定阻断画布拖拽/取消选中事件，递增 `jumpRequestSeq`，自动打开对应文档标签页、切回精读/分栏视图，并精准滚动至目标页与高亮锚点（重复点击同样生效）。

---

## 4. 验证与测试记录（Verification）

- 单元测试：`npx --yes tsx --test src/core/engine.test.ts` 全部通过。
- 构建与类型检查：`compile_applet` 与 `lint_applet` 零错误通过。
- 真实浏览器端到端验证（`playwright-cli`，桌面 `1440x900` + 移动端 `390x844`）：
  - 桌面全屏脑图点击跨文档卡片 `#5`「回溯」 -> 自动切分栏并打开 `GlossGraph Android 架构与触控交互规范` 第 1 页，高亮 `md1-b2`。
  - 点击卡片 `#4`「回溯」 -> 切回 `Spatial Knowledge Graphs for Deep Reading` 并滚动至第 3 页（`scrollTop > 0`），手动滚回顶部后再次点击 `#4`「回溯」仍能再次滚动至第 3 页。
  - 选中卡片 `#3` 后点击底部操作栏「回溯原文」 -> 稳定跳转并滚动至第 2 页 `p2-b2`。
  - 移动端 `390x844` 从底部「脑图」Tab 点击卡片 `#4` 回溯 -> 自动切换至「精读」Tab 并定位到第 3 页锚点。

---

## 5. 回溯与回滚指引（Rollback）

本变更不涉及 SQLite Schema 变更，仅修改前端视图事件处理与状态序列字段，若需回退直接 `git revert` 对应提交即可无损恢复。
