# FCR-AND-20261213-remove-pdf-mock-and-real-render

- **Status**: Completed
- **Date**: 2026-12-13
- **Scope**: 100% confined to `android/` (`android/preview/` & `android/app/` & `android/docs/`)

## 1. 变更摘要与动机（Why）
导入 PDF 文档后，文档阅读区没有展示真实的 PDF 页面图像，而是每页都渲染硬编码的占位假文案（“已导入 PDF 文档……共检测到 N 页……Android 原生端将通过系统 PdfRenderer 与 128MB LRU 瓦片缓存进行高清光栅化”）。

根因定位：
1. **`android/preview/src/core/documentImport.ts:137-170`**：此前对 PDF 格式未接入真实光栅化渲染，而是通过正则 `estimatePdfPageCount` 估算页数并构造硬编码文本段落充当页面内容。
2. **`android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`**：虽然已接入原生 `android.graphics.pdf.PdfRenderer` + `ParcelFileDescriptor.open(..., MODE_READ_ONLY)` + 协程 `Mutex` + 白底填充，但 Compose 侧 `ImageBitmap` 缓存仍使用无界 `ConcurrentHashMap<String, ImageBitmap>`，且区域截图失败时会对真实导入文档静默回退到 `synthesizeFallbackPageBitmap` 合成假图。

## 2. 架构与模块影响范围（Impact）
- **`android/preview/src/core/pdfRenderer.ts`（新增）**：
  - 实现 `validatePdfBytes`（校验非空字节与前 1024 字节 `%PDF-` 文件头）、`computeSafePdfRenderDimensions`（等比缩放上限 `2048x3072`）、`BoundedImageLruCache`（128MB 字节预算 LRU 淘汰）、`SerializedRenderQueue`（单文档互斥串行渲染队列）。
  - 接入真实 `pdfjs-dist` ESM 光栅化引擎，读取真实 `pdfDoc.numPages`，渲染前强制使用 `#FFFFFF` 填充 Canvas 白底，输出 PNG 位图供 `<img>` 绘制，加载或渲染失败时直接抛出真实异常。
- **`android/preview/src/core/documentImport.ts`**：
  - 彻底移除 `estimatePdfPageCount` 与全部硬编码 PDF 占位文案；导入 PDF 时直接校验并调用 `registerPdfSession`，失败时抛出明确错误。
- **`android/preview/src/core/types.ts`**：
  - `DocumentPage` 新增可选 `aspectRatio`，`GlossDocument` 新增可选 `isLivePdf` 标记。
- **`android/preview/src/components/ReaderPane.tsx`**：
  - 新增 `PdfPageRasterView` 组件：通过 `IntersectionObserver` + `ResizeObserver` 实现可见页 Lazy 光栅化、128MB LRU 缓存复用、真实 `<img>` 满宽绘制（无 `max-h-[420px]` 裁切）；渲染失败时展示真实错误原因与「重试渲染 / 重新导入 PDF」操作。
- **`android/preview/src/App.tsx`、`LibraryPane.tsx`、`InspectorSidebar.tsx`**：
  - 全链路捕获 `importFileToDocument` 异常并通过非阻塞提示展示真实失败原因；删除文档时调用 `evictPdfSession` 释放文档句柄与缓存。
- **`android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`**：
  - 将无界 `cachedPageImageByKey` 升级为有界 **`128MB` `android.util.LruCache<Int, ImageBitmap>`**（按 `width * height * 4` 计量并在切文档/导入/关标签/删文档/`onCleared` 时清理）。
  - 移除真实导入文档在区域截图时的 `synthesizeFallbackPageBitmap` 静默假图回退（仅保留内置 `doc-demo-*` 示例文档使用），真实 PDF 失败时显式上报错误。
- **`android/preview/src/core/engine.test.ts`**：
  - 新增 5 项单元测试覆盖 `%PDF-` 校验、`128MB` LRU 淘汰、渲染队列串行互斥、安全缩放尺寸及 `documentImport.ts` 零占位文案回归守护。

## 3. 状态与数据流变化（Before / After）
- **Before**: 选择 PDF -> `estimatePdfPageCount` -> 生成硬编码占位文本页 -> 阅读区显示占位文字。
- **After**:
  - **Android 原生端**：SAF `ContentResolver.openInputStream(uri)` 拷贝落盘校验 `exists && length > 0` 与 `%PDF-` -> `ParcelFileDescriptor.open(localFile, MODE_READ_ONLY)` + `PdfRenderer` + 协程 `Mutex` + `bitmap.eraseColor(Color.WHITE)` -> `128MB LruCache<Int, ImageBitmap>` -> Compose `Image(bitmap = ...)` 绘制；失败直出真实异常。
  - **Android 预览端**：`File.arrayBuffer()` 校验 `%PDF-` -> `registerPdfSession` 读取真实 `numPages` -> `IntersectionObserver` 按可见页串行光栅化（白底 Canvas）-> `128MB BoundedImageLruCache` -> `<img>` 真实页面渲染并支持直接框选区域截图；非法/损坏 PDF 直接弹出真实错误提示。

## 4. 验证与测试记录（Verification）
1. **单元测试**：运行 `npx --yes tsx --test android/preview/src/core/engine.test.ts` — **34/34 全部通过**。
2. **构建与静态检查**：`compile_applet` 与 `lint_applet` 全部通过；全局 `grep` 确认 `android/` 代码中已零残留 `已导入 PDF 文档` / `共检测到` / `Android 原生端将通过系统 PdfRenderer` 占位文案。
3. **浏览器实机联调（Playwright Headless Chromium `1440x900`）**：
   - 导入合成的真实 2 页矢量+文本 PDF：首屏第 1 页与滚动后第 2 页均真实光栅化为 PNG 页面图像（`naturalWidth > 0`），无任何占位文案，Console 零错误零警告。
   - 对真实 PDF 第 1 页执行「框选截图」：成功裁剪出真实图表区域位图入脑图与右侧检查器。
   - 导入无 `%PDF-` 头的损坏 PDF：未生成假文档，顶部非阻塞提示准确展示真实异常信息。
4. **原生 Kotlin 验证说明**：当前容器未安装 JDK / Android SDK，已对修改后的 `GlossViewModel.kt` 执行括号/导入/符号静态核查，后续可在 CI Gradle 任务中执行 `./gradlew :app:testDebugUnitTest :app:assembleRelease`。
5. **目录沙箱门禁**：执行 `git status --porcelain` 验证 100% 修改与新增路径严格位于 `android/` 目录内。

## 5. 回溯与回滚指引（Rollback）
- 如需回滚本次变更，直接 `git revert` 对应提交即可；本次变更不涉及 SQLite Schema 版本迁移或磁盘数据格式破坏性变更。
