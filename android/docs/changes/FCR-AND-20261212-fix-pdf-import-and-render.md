# [FCR-AND-20261212-fix-pdf-import-and-render] 诊断并修复 Android 导入 PDF 无法正确显示内容

- **日期**：2026-12-12
- **状态**：Completed
- **分支**：`main`
- **影响目录（严格限定在 `android/` 内）**：`android/app/src/main/java/com/glossgraph/android/`、`android/app/src/test/java/com/glossgraph/android/`、`android/docs/changes/`

---

## 1. 变更摘要与动机（Why）

### 故障现象
用户在 Android 端通过 SAF（`ActivityResultContracts.OpenDocument` / `ACTION_OPEN_DOCUMENT`）导入本地 PDF 文档后，文档阅读区无法稳定、正确地显示 PDF 页面内容，或在底层拷贝/解析/渲染异常时仅展示空白或模糊兜底提示。

### Phase 1 代码定位与根因诊断
经排查当前主分支 Android 代码（`GlossViewModel.kt`、`doc/DocumentRenderer.kt`、`data/GlossGraphDatabase.kt`、`ui/GlossGraphApp.kt`、`ui/workspace/DesktopSplitWorkspace.kt`），确认存在以下 3 类核心根因：

1. **SAF 导入拷贝静默吞错与 `content://` 回退泄露（`GlossViewModel.kt:478-545`）**
   - `runCatching { resolver.openInputStream(uri)?.use { ... } }` 静默吞掉了所有流打开失败（返回 `null`）、权限异常与磁盘 I/O 异常，未向 UI 透传任何错误原因。
   - 拷贝失败时（`!copiedOk`），第 492 行直接将 `resolvedPath` 回退为 `uri.toString()`（`content://...`）。许多 Android OEM 文件管理器 / 云盘文档提供器的 `content://` 句柄不可 `seek` 或在跨页面/重启后临时权限失效，导致 `PdfRenderer` 无法稳定渲染；同时还会与 `documents.file_path` 的 UNIQUE 索引产生冲突隐患。
   - 拷贝过程仅调用 `output.flush()`，未通过临时文件原子落盘 + `output.fd.sync()` + 失败残留清理，且未在拷贝失败时立即中止并报错。
   - 导入完成后调用 `scheduleDebouncedSave()`（300ms 延迟保存）而非立即事务写入 `.glossgraph/glossgraph.db`；同时未清空上一个激活文档的页级位图缓存，且缺少关键路径日志（文件字节数、解析出的 `pageCount`）。

2. **PDF 渲染管线错误静默吞没与原生 `PdfRenderer` 约束缺口（`doc/DocumentRenderer.kt:33-138`）**
   - `openParcelFileDescriptor` 仍允许传入 `content://` URI 并回退至 `contentResolver.openFileDescriptor(...)`，未强制 PDF 渲染仅接受已落盘的本地可读文件并通过 `ParcelFileDescriptor.open(localFile, ParcelFileDescriptor.MODE_READ_ONLY)` 打开。
   - `renderPageFromPath` 使用 `runCatching { ... }.getOrNull()` 静默吞掉所有运行时异常（`IOException`、`SecurityException`、`IllegalStateException`、`OutOfMemoryError` 或非法页码），上层只能拿到 `null`，导致 UI 无法提示真实失败原因。
   - 当前使用 `Canvas(bitmap).drawColor(Color.WHITE)` 而非要求规范的 `bitmap.eraseColor(Color.WHITE)` 预填纯白背景（防止透明底 PDF 在深色主题下不可见）。
   - 未建立受协程 `Mutex` 串行保护的活跃 `PdfRenderer` 实例生命周期管理（及 `GlossViewModel.onCleared()` 时的资源关闭释放），且缺少渲染宽高与耗时日志。

3. **阅读视口首屏触发、宽度门禁与页面布局缺口（`ui/GlossGraphApp.kt:453-911`）**
   - `ReaderTabView` 将 `viewportWidthPx` 与 `stableRenderWidthPx` 硬编码初始化为 `1080`；若视口首次测量前的初始宽度为 `0` 或在平板 `MindMapOnly -> Split` 分栏动画期间（`suspendPdfRerender = true`）触发 `onSizeChanged`，存在首屏渲染延迟、宽度阈值过滤（`> 120`）或重复无效渲染的问题。
   - `ReaderPdfPageCard` 中 `Image(contentScale = ContentScale.FillWidth, modifier = Modifier.fillMaxWidth())` 未显式绑定与位图一致的 `.aspectRatio(w / h)`，当量化渲染宽度与容器真实像素宽度不一致时易产生高度裁切或 `RegionBoxOverlay` 区域框坐标错位。
   - `ReaderPdfPageCard` 的 `produceState` 未包含 `doc.filePath` 键，且失败态未显示底层返回的具体错误原因；同时 `ReaderTabView` 的 `pageListState` 未在切换/新导入文档时复位到第 0 页。

---

## 2. 架构与目录影响范围（Impact）

- **实际修改/新增文件清单（100% 路径严格以 `android/` 开头）**：
  - `android/app/src/main/java/com/glossgraph/android/doc/DocumentImportHelper.kt`（新增纯 JVM 原子流拷贝校验、`content://` 路径拦截、宽度量化及 `SerializedPdfGate` 协程互斥门）
  - `android/app/src/main/java/com/glossgraph/android/doc/DocumentRenderer.kt`（重构原生 `PdfRenderer` 管线：强制本地文件 `ParcelFileDescriptor.open(..., MODE_READ_ONLY)`、协程 `Mutex` 串行化单文档句柄、`bitmap.eraseColor(Color.WHITE)`、`RENDER_MODE_FOR_DISPLAY`、结构化 `PdfRenderResult`、关键日志与线程安全 `close()`）
  - `android/app/src/main/java/com/glossgraph/android/ui/document/ReaderViewportRules.kt`（新增纯函数视口宽度决策规则，确保首次 `onSizeChanged` 获取 `width > 0` 即刻触发首屏渲染）
  - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`（接入 `DocumentImportHelper`、严禁 `content://` 回退、导入立即落盘 `.glossgraph/glossgraph.db`、激活新文档并清理旧文档页缓存、透传明确错误信息、`onCleared()` 释放渲染池）
  - `android/app/src/main/java/com/glossgraph/android/ui/GlossGraphApp.kt`（`ReaderTabView` 初始宽归零并在 `onSizeChanged` 获取有效宽度后立即触发首屏渲染、切文档复位 `LazyListState`、`ReaderPdfPageCard` 绑定位图等比高度并展示明确错误信息与重试按钮）
  - `android/app/src/test/java/com/glossgraph/android/PdfImportAndRenderTest.kt`（新增 8 项单元测试覆盖原子拷贝、空/断流/权限异常清理、`content://` 路径拒绝、宽度量化、首屏触发规则及 12 协程并发 `Mutex` 串行化）
  - `android/docs/changes/FCR-AND-20261212-fix-pdf-import-and-render.md`（本 FCR 文档）
- **Vault 数据互通影响（`.glossgraph/glossgraph.db` & `.glossgraph/assets/`）**：
  - 数据库 Schema v4 保持 100% 不变；导入文档统一落地在 `<vaultDir>/documents/<safeDocId>.<ext>` 并在导入成功后立即事务落盘 `documents` 表，兼容桌面端相对路径与本地文件路径模型。
- **是否需要同步更新 `android/docs/architecture/ARCHITECTURE.md` 与 `android/README.md`**：
  - [ ] 是
  - [x] 否（不涉及模块边界或 Schema 变更）

---

## 3. 子任务派发计划与接口契约（Task Plan）

- **Step 2.1 [Data & PDF Pipeline Worker]**（已完成）：落地 `DocumentImportHelper.kt`、重构 `DocumentRenderer.kt` 与 `GlossViewModel.kt` 导入/落盘/缓存清理链路。
- **Step 2.2 [Reader UI Worker]**（已完成）：落地 `ReaderViewportRules.kt` 与 `GlossGraphApp.kt` 首屏宽度触发、位图比例锁定、新文档滚回首页及明确错误/重试 UI。
- **Step 2.3 [Verification & Sandbox Gate]**（已完成）：新增 `PdfImportAndRenderTest.kt`，完成全量代码与目录边界核查。

---

## 4. 行为与状态变化（Before vs. After）

- **变更前**：
  - SAF 拷贝失败时静默吞错并把 `content://` 直接存入文档路径，后续 `PdfRenderer` 渲染失败又被 `runCatching { ... }.getOrNull()` 吞掉，页面表现为白屏或泛化错误提示；
  - 导入文档走 300ms 防抖保存且不清理旧文档页缓存；
  - PDF 渲染使用 `Canvas.drawColor(WHITE)`，未持有单文档受锁句柄；
  - 阅读区硬编码初始宽 `1080` 且 `Image` 未绑定位图宽高比，新导入文档未重置滚动位置。
- **变更后**：
  - SAF 导入严格通过 `ContentResolver.openInputStream(uri)` 原子拷贝至工作区本地文件并 `flush/fd.sync/close` 校验 `length() > 0`，严禁 `content://` 进入渲染管线；任何拷贝或 `pageCount == 0` / 加密 / 损坏错误均显式上报 UI；
  - 原生 `PdfRenderer` 强制 `ParcelFileDescriptor.open(localFile, MODE_READ_ONLY)`、协程 `Mutex` 串行化、`bitmap.eraseColor(Color.WHITE)` 白底、`RENDER_MODE_FOR_DISPLAY`，输出文件大小/`pageCount`/页渲染宽高与耗时日志；
  - 导入后立即落盘 `.glossgraph/glossgraph.db`、清空旧文档页缓存、激活新文档并复位至第 1 页，视口首次 `onSizeChanged` 获取 `width > 0` 后立刻渲染首屏可见页并等比完整展示。
- **触控与边界条件**：
  - 所有工具栏与重试操作按钮保持 `>= 48dp` 触控热区；
  - 所有文件 I/O、数据库事务写入与 PDF 光栅化 100% 运行在 `Dispatchers.IO`，主线程零阻塞；
  - 兼容手机单栏（`< 720dp`）与平板分栏（`>= 720dp`）以及 `MindMapOnly -> Split` 切换动画。

---

## 5. 双重门禁与验证记录（Verification）

- [x] 目录沙箱检查：本次全部新增与修改文件 100% 位于 `android/` 目录内，未触碰根目录与 Rust 桌面端任何文件（当前容器环境无 `.git` 元数据，已人工逐文件核对修改路径）。
- [ ] 核心逻辑与 PDF 管线单元测试：已编写 `PdfImportAndRenderTest.kt`（8 个测试用例）；当前容器未安装 JDK / Android SDK，待推送至 GitHub Actions CI（`release-android.yml`）或本地 Android Studio 运行 `./gradlew -p android testDebugUnitTest assembleDebug` 最终执行验证。
- [x] 静态人工走查：已核对全部 Kotlin 导入、Compose `produceState` 签名、协程 `Mutex` 锁边界、原子文件清理与线程安全关闭逻辑。
- [x] 关键路径日志校验：已在 `GlossPdf` Tag 下埋点导入文件字节数、解析出的 `pageCount`、页帧渲染宽高（`bitmap=WxH`）及耗时（`elapsedMs`）与异常堆栈日志。

---

## 6. 回滚指引（Rollback）

本次变更不涉及 SQLite Schema 迁移，也不触碰根目录及 Rust 桌面端代码。若引入任何回归，可直接 `git revert` 本次提交（或仅还原 `android/app/src/main/java/com/glossgraph/android/{doc,ui/document/ReaderViewportRules.kt,GlossViewModel.kt,ui/GlossGraphApp.kt}` 与 `PdfImportAndRenderTest.kt`），现有 `.glossgraph/glossgraph.db` 及已导入文档不受影响。
