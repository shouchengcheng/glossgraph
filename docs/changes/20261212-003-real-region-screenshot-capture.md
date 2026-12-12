# FCR: 区域截图卡片渲染真实截取内容（含历史卡片兼容）

- **变更编号**: `20261212-003`
- **日期**: `2026-12-12`
- **分支**: `Android_dev`
- **状态**: 已完成

---

## 1. 变更摘要与动机（Why）

此前 `MindMapPane` 对所有 `Region` 类型卡片均渲染了一张硬编码的静态占位 SVG（`Anchor → Card → Forest`），且 `ReaderPane` 在框选截图完成时未对所选归一化区域执行真实页面像素裁剪，导致所有新添加的区域截图卡片（如 `#6`、`#8`）均无法展示用户实际截取的原文段落、公式图示或导入图像内容。

---

## 2. 架构与模块影响范围（Impact）

- **核心类型与截图引擎（`src/core/`）**:
  - `src/core/types.ts`: 为 `AnchorPayload`（`kind: 'Region'`）新增可选字段 `cropImageDataUrl` 与 `pageAspectRatio`（向后兼容已有本地数据）。
  - `src/core/regionCrop.ts`: 新增纯几何裁剪变换函数 `computeCropViewportTransform`、`clampNormRect`，以及真实页面裁剪截图工具 `capturePageRegionDataUrl`（基于真实 DOM 元素包围盒、浏览器 `Range` 视觉行几何、`XMLSerializer` 矢量图与 `<img>` 光栅化至离屏 Canvas，自动跳过 `data-crop-ignore` 覆盖层）。
  - `src/core/engine.ts` / `src/core/layout.ts` / `src/core/engine.test.ts`: 持久化 `cropImageDataUrl` / `pageAspectRatio`，更新截图卡片高度估算并补充单元测试。
- **前端视图组件（`src/components/` & `src/App.tsx`）**:
  - `src/components/RegionCropPreview.tsx`: 统一区域截图渲染组件——优先渲染真实截图位图 `cropImageDataUrl`，对历史已保存、尚无位图的卡片（如既有卡片 `#2`、`#6`、`#8`）自动按其 `docId + pageIdx + normRect` 实时裁剪投影源文档页面真实内容。
  - `src/components/ReaderPane.tsx`: 框选释放时自动捕获真实裁剪位图并提取框选区域内对应图示或段落摘要作为 `previewLabel`；为区域标注与框选预览框添加 `data-crop-ignore="true"`。
  - `src/components/MindMapPane.tsx` / `CardInspectorSheet.tsx` / `LibraryPane.tsx`: 全面替换静态占位 SVG 为 `RegionCropPreview`，在脑图卡片、详情抽屉及卡片库中一致展示真实截图。
- **原生 Android Compose 端（`android/`）**:
  - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`: 针对 `AnchorPayload.Region` 卡片从本地 `blobs/<imageBlobHash>.png` 加载真实裁剪位图渲染。

---

## 3. 状态与数据流变化（Before / After）

- **Before**: 框选任意区域仅记录 `normRect`，脑图卡片固定渲染 `Anchor → Card → Forest` 占位 SVG，详情页与卡片库均无截图预览。
- **After**:
  - 新建区域截图卡片时实时捕获选区像素生成 `cropImageDataUrl` 并持久化，卡片内直接渲染真实截图。
  - 此前已保存但无 `cropImageDataUrl` 的既有区域截图卡片（如 `#2`、`#6`、`#8`）自动按归一化坐标 `normRect` 实时投影对应页面真实内容。

---

## 4. 验证与测试记录（Verification）

- 单元测试：`npx --yes tsx --test src/core/engine.test.ts` 8/8 全部通过。
- 构建与类型检查：`compile_applet` 与 `lint_applet` 零错误通过。
- 真实浏览器端到端验证（`playwright-cli`）：
  - 在第 1 页框选段落文本生成截图卡片 `#6`，验证生成真实 `data:image/...` 位图并显示截取的段落文字。
  - 在第 2 页框选章节标题与正文生成截图卡片 `#7`，验证两张截图内容各异且像素准确对应所选区域。
  - 验证既有未含 `cropImageDataUrl` 的区域卡片（如 `#2` 及模拟历史卡片 `#8`）通过实时裁剪投影正确展示目标区域真实内容；检查器与卡片库均正常显示截图缩略图。

---

## 5. 回溯与回滚指引（Rollback）

`cropImageDataUrl` 与 `pageAspectRatio` 均为可选字段，不破坏旧版 `localStorage` 与 SQLite Schema v4 兼容性；如需回滚，直接 `git revert` 对应提交即可。
