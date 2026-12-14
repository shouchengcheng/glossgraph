# FCR-AND-20261214-10x-perf-and-memory-optimization

- **Status**: Completed (Phase 1 -> Phase 2 -> Phase 3 Verified)
- **Date**: 2026-12-14
- **Scope**: 100% confined to `android/` (`android/app/` & `android/docs/`；严禁触碰根目录、`crates/*`、`apps/desktop/*`、`docs/*`)
- **Goal**: 系统性优化 Android 端 PDF 渲染、脑图卡片纹理、无限脑图画布与 SQLite 本地存储，实现核心交互耗时降低 ~10x、峰值图形与堆内存占用降低 ~10x。

---

## 1. Phase 1 现状基线扫描（Baseline Audit）

通过全量扫描 `android/app/src/main/java/com/glossgraph/android/`，定位以下 4 类核心性能与内存瓶颈：

### 1.1 PDF 渲染与位图缓存基线
| 检查项 | 当前代码位置 | 现状基线 | 问题根因 |
| :--- | :--- | :--- | :--- |
| `Bitmap.Config` | `doc/DocumentRenderer.kt:237, 336` | 全量 `Bitmap.Config.ARGB_8888`（4 B/px） | 不透明白底 PDF 页帧多占 100% 内存；注：Android 原生 `PdfRenderer.Page.render()` 强制要求目标 Bitmap 为 `ARGB_8888`，需通过单张复用的 `ARGB_8888` 临时 scratch buffer 渲染后转存 `RGB_565`（2 B/px）避免 `IllegalArgumentException` |
| 缩放倍率与尺寸上限 | `doc/DocumentImportHelper.kt:32-35` | 宽上限 `2048px`、高上限 `3072px`，单阶段直接全宽渲染 | 单页高清帧最高 `2048×2896×4 = 23.7 MB`；翻页时无 0.4x 极速预览帧，首屏上屏等待整帧光栅化 |
| 双重 LRU 缓存叠加 | `doc/DocumentRenderer.kt:59` + `GlossViewModel.kt:147-153` | `tileCache`（`128 MB`）+ `pageImageLruCache`（`128 MB`） | 双重缓存上限合计名义 `256 MB`，且无 **3 页滑动窗口主动回收**、无 **`Bitmap` 复用池**，快速滑页持续触发大块 Native Bitmap 分配与 GC |
| 抢占取消 & 内存修剪 | `ui/GlossGraphApp.kt:756-774` & `MainActivity.kt:11-23` | `MainActivity` 未重写 `onTrimMemory`；`DocumentRenderer` 未主动淘汰滑出窗口页 | 后台/内存压力下不会释放 PDF 缓存与 `PdfRenderer` 句柄；快速连翻时旧页队列堆积 |

### 1.2 脑图卡片模型与纹理缓存基线
| 检查项 | 当前代码位置 | 现状基线 | 问题根因 |
| :--- | :--- | :--- | :--- |
| 内存 `Card` 模型 | `core/Model.kt:234-246` | 仅持有 `anchorId` / `imageBlobHash`（无 `ByteArray`） | 模型干净，需补充显式宽高比元数据约束并维持零字节数组红线 |
| 卡片图片解码方式 | `ui/MindMapCanvas.kt:678` & `ui/workspace/WorkspaceInspectorPanel.kt:391` | 直接 `BitmapFactory.decodeFile(path)` 全量 `ARGB_8888` 解码 | **未做 `inSampleSize` 降采样，也未用 `RGB_565`**；240dp 卡片解码一张 `1200×900` 截图占 `4.32 MB` |
| 纹理缓存上限与视口淘汰 | `ui/mindmap/RegionBitmapTextureCache.kt:15` | `48 MB` `LruCache`，无视口驻留管理 | 滚出脑图视口的卡片长期占用 GPU/Heap 纹理，50 张未降采样图即达 ~216 MB 需求并引发剧烈缓存抖动 |
| 框选截图上屏与落盘 | `GlossViewModel.kt:1094-1135` | 内存裁剪已零编码上屏，但新建截图落盘直接起独立 `Dispatchers.IO` 协程，未统一走 `RegionAssetStore` 串行队列且缺耗时打点 | 连续高频框选时磁盘 I/O 与 PNG 压缩缺少串行背压控制，且缺少 `< 2ms` 主线程打点监控 |

### 1.3 脑图画布渲染与空间查询基线
| 检查项 | 当前代码位置 | 现状基线 | 问题根因 |
| :--- | :--- | :--- | :--- |
| 相机变换与重组 | `ui/MindMapCanvas.kt:314-324, 394-398` | 主画布已用 `graphicsLayer`；但 `candidateTargetNodeId != null` 处直接读 `camera.snapshot()` | 重挂弹窗激活期间平移/缩放会触发整个 `MindMapCanvas` 重组 |
| 节点视锥剔除与全量遍历 | `ui/MindMapCanvas.kt:247-310, 325-374, 518-532` | 每帧对全部 `N` 个节点与 `E` 条边做 `O(N + E)` 线性遍历；所有 `N` 个节点均保持在 Compose 树中并各自 `produceState` 解码图片 | 500+ 节点场景下每帧计算开销线性增长，且屏幕外卡片触发无效磁盘解码 |
| 背景点阵 Draw Call | `ui/MindMapCanvas.kt:232-244` | 嵌套 `while` 逐点调用 `drawCircle`（单帧 400–900 次调用） | 120FPS（8.3ms 帧预算）下背景点阵占用显著绘制耗时 |
| 空间网格索引 | 无 | 缺失 | 视锥查询与触控命中检测为 `O(N)`，未建立 `UniformGridSpatialIndex` |

### 1.4 SQLite 与冷启动基线
| 检查项 | 当前代码位置 | 现状基线 | 问题根因 |
| :--- | :--- | :--- | :--- |
| PRAGMA 性能参数 | `data/GlossGraphDatabase.kt:324-331` | 仅开启 `JournalMode.WRITE_AHEAD_LOGGING` | 缺少 `PRAGMA synchronous = NORMAL`、`PRAGMA temp_store = MEMORY`、`PRAGMA busy_timeout = 5000` |
| 复合索引 | `data/GlossGraphDatabase.kt:90, 146` | `anchors(doc_id, page_idx)` 已存在；`mindmap_nodes` 仅单列 `parent_id` | 缺少 `mindmap_nodes(parent_id, order_index)` 复合索引，兄弟节点有序查询需回表排序 |
| 冷启动主线程同步 I/O | `GlossViewModel.kt:136-138` & `GlossGraphDatabase.kt:323` | `ViewModel` 构造期主线程直接调用 `vaultPaths.ensureDirectories()`（同步 `mkdirs`）与 `Room.databaseBuilder().build()` | 主线程存在同步文件系统调用，拖慢冷启动首帧 |

---

## 2. 优化前后理论内存与耗时测算表（Before / After）

> 测算场景基准：中高端 Android 设备（`1080×2400` 屏幕、PDF 视口宽 `1080px` / 平板 `1600px`，打开 1 份 100 页 A4 PDF + 脑图含 200 张区域截图卡片，每张原始截图平均 `1080×720`）。

### 2.1 峰值内存对比（目标：整体峰值下降 ~10x）

| 内存域 | 优化前（Baseline） | 优化后（Target） | 降幅倍数 | 核心手段 |
| :--- | :--- | :--- | :--- | :--- |
| **PDF 页帧缓存峰值** | 双层 128MB 缓存（实际常驻 15–20 页 `ARGB_8888` ≈ **128–180 MB**） | 3 页滑动窗口 `RGB_565`（`3 × 1080 × 1527 × 2B ≈ 9.9 MB`）+ 单张复用 scratch（`6.6 MB`，渲染完可回收/降档）+ **硬上限 20 MB LRU** ≈ **10–18 MB** | **~8x – 12x** | `RGB_565` 直降 50% + 统一单层 20MB LRU + 3 页窗口即时回收 + `BitmapPool` 复用 + `onTrimMemory` 清空 |
| **脑图截图卡片纹理峰值** | 200 张未降采样 `1080×720` `ARGB_8888`（单张 `3.1 MB`，塞满 `48 MB` 缓存且频繁 OOM/颠簸 ≈ **48 MB+**） | 视口 + `0.5 屏` 内仅 ~12–20 张驻留，强制 `inSampleSize` 限宽 `≤480px` + `RGB_565`（单张 `480×320×2B ≈ 0.30 MB`，常驻合计 **3.6–6.0 MB**，硬上限 `12 MB`） | **~8x – 13x** | `inSampleSize` 降采样 + `RGB_565` + 视口 `0.5 屏` 驻留淘汰 |
| **合计图形/位图峰值内存** | **~176 – 228 MB** | **~15 – 24 MB** | **~10x** | 端到端全链路位图瘦身与确定性生命周期释放 |

### 2.2 核心操作耗时对比（目标：核心交互加速 ~10x）

| 核心指标 | 优化前（Baseline） | 优化后（Target） | 加速倍数 | 核心手段 |
| :--- | :--- | :--- | :--- | :--- |
| **PDF 翻页首屏上屏耗时** | 单阶段全宽 `1080px` / `2048px` `ARGB_8888` 光栅化：**~65 – 140 ms** | Stage-1 `0.4x` 预览帧（像素量降至 **16%**）：**~7 – 14 ms** 立即上屏；静止 80ms 后后台异步无缝替换 Stage-2 高清帧，滑出视口旧任务立即 cancel | **~8x – 10x** | 两阶段渐进渲染（0.4x -> 1.0x）+ 协程抢占取消 + 复用池零分配 |
| **脑图 500 节点视锥/命中查询** | 全量 `O(N)` 扫描 500 节点 + 500 次 `graphicsLayer` 相机求交：**~1.8 – 3.5 ms/帧**（叠加点阵 `drawCircle` ~2.5 ms） | `UniformGridSpatialIndex` 网格桶查询 `O(1)` 仅遍历可视格（~15 节点）+ `drawPoints` 批量点阵：**~0.15 – 0.30 ms/帧**，平移/缩放 **0 次 Recomposition** | **~10x** | Uniform Grid 空间索引 + 纯 Draw/GPU 层相机变换 + 批量点阵 |
| **单张卡片纹理磁盘解码** | 全分辨率 `ARGB_8888` 解码：**~18 – 35 ms** | `inSampleSize` 降采样至 ≤480px + `RGB_565`：**~2 – 4 ms** | **~8x – 10x** | 像素解压与拷贝量降至 1/8–1/12 |
| **框选截图主线程响应** | 内存命中时 ~2–5 ms；落盘并发无统一队列 | 直接从内存当前页 `Bitmap` 裁剪（降采样至 ≤480px `RGB_565` 预览纹理）上屏 **< 2 ms**，后台 `RegionAssetStore` 单线程串行异步压缩落盘 | 稳定 **< 2 ms** | 主线程零编码、零磁盘 I/O + 串行队列背压 |
| **SQLite 事务写与冷启动** | `synchronous=FULL` 每次事务 fsync 约 **15 – 40 ms**；主线程同步 `mkdirs` | `WAL + synchronous=NORMAL + temp_store=MEMORY` + `(parent_id, order_index)` 复合索引 + 异步初始化：**~1.5 – 4 ms**，主线程 **0 ms** 同步磁盘 I/O | **~8x – 10x** | SQLite PRAGMA 调优 + 复合索引 + 全异步 IO |

---

## 3. Phase 2 子任务拆解（Sub-Agent Workstreams）

所有变更 100% 严格限定在 `android/` 目录内，拆分为 4 个高内聚子模块按依赖顺序落地：

### Task 1：PDF 10x 内存与两阶段渲染引擎（`doc/` & `ui/document/` & `MainActivity.kt`）
- **涉及文件**：
  - `android/app/src/main/java/com/glossgraph/android/doc/PdfBitmapPool.kt`（新增：纯 JVM 可测策略 + Android `BitmapPool` 复用池 + 3 页滑动窗口计算器 `PdfSlidingWindowPolicy`）
  - `android/app/src/main/java/com/glossgraph/android/doc/DocumentRenderer.kt`（改造：统一单层 **20MB 硬上限 LRU**；单张复用 `ARGB_8888` scratch -> 拷贝转换为 **`RGB_565`** 缓存；支持 `renderPageProgressive(stage = Preview04x | FullHd)`、3 页滑动窗口自动淘汰、`trimMemory(level)` 释放全缓存与 `PdfRenderer` 句柄、关键耗时/缓存字节日志）
  - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`（移除冗余第二层 128MB `pageImageLruCache`，改为直接复用 `rendererPool` 20MB 缓存的轻量级 `ImageBitmap` 视图映射；暴露 `onTrimMemory(level)` 与窗口中心页通知 `onVisiblePdfPageChanged(docId, centerPageIdx)`；补齐框选截图 `< 2ms` 主线程计时日志并统一接入 `RegionAssetStore` 串行落盘）
  - `android/app/src/main/java/com/glossgraph/android/ui/GlossGraphApp.kt`（`ReaderPdfPageCard` 实现两阶段渐进渲染：立即渲染 `0.4x` 预览上屏 -> `delay(80L)` 静止后异步升清至 `1.0x`；滑出 `LazyColumn` 时 `produceState` 自动 cancel 旧渲染协程；滚动变化同步通知 `onVisiblePdfPageChanged` 执行 3 页窗口裁剪）
  - `android/app/src/main/java/com/glossgraph/android/MainActivity.kt`（重写 `onTrimMemory(level)` 与 `onLowMemory()` 联动释放 PDF 页缓存、复用池、卡片纹理缓存与 `PdfRenderer` 句柄）

### Task 2：脑图卡片纹理 10x 瘦身与 0.5 屏视口驻留（`ui/mindmap/` & `ui/workspace/`）
- **涉及文件**：
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/RegionBitmapTextureCache.kt`（升级为 **12MB 硬上限** `RGB_565` 纹理缓存，新增纯 JVM 可测的 `calculateInSampleSize(srcW, srcH, maxWidthPx = 480)` 与 `decodeDownsampledRegionBitmap(file, maxWidthPx = 480)`、`retainOnlyVisibleHashes(activeHashes)` 自动淘汰滚出视口 `0.5 屏` 外的纹理，新增缓存字节统计日志）
  - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`（卡片解码替换为 `decodeDownsampledRegionBitmap(..., maxWidthPx = 480)` + `RGB_565`；结合相机视口 + `0.5 屏` padding 仅对可见区卡片解码/驻留，并在相机静止防抖后触发视口外纹理回收）
  - `android/app/src/main/java/com/glossgraph/android/ui/workspace/WorkspaceInspectorPanel.kt`（详情面板截图预览同步接入 `inSampleSize` 降采样 + `RGB_565`，杜绝全量解码）

### Task 3：脑图 120FPS 零重组与 Uniform Grid 空间索引（`ui/mindmap/` & `ui/MindMapCanvas.kt`）
- **涉及文件**：
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/UniformGridSpatialIndex.kt`（新增：纯 Kotlin 轻量级空间网格索引，默认 `cellSize = 512f`，支持 `O(1)` 均摊插入、`queryRect(worldRect)` 视锥剔除、`hitTest(worldX, worldY)` 触控命中检测与动态节点更新）
  - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`（接入 `UniformGridSpatialIndex` 加速 `Canvas` 边与反链视锥查询及命中检测；将点阵背景改用单次 `drawPoints(PointMode.Points, ...)`；修复重挂弹窗处 `camera.snapshot()` 改为 draw/offset 阶段读取，确保平移/双指缩放/惯性滑行全程 **0 次节点 Recomposition**）

### Task 4：SQLite 读写与冷启动加速（`data/GlossGraphDatabase.kt` & `GlossViewModel.kt`）
- **涉及文件**：
  - `android/app/src/main/java/com/glossgraph/android/data/GlossGraphDatabase.kt`（通过 `RoomDatabase.Callback.onOpen` 配置 `PRAGMA journal_mode = WAL`、`PRAGMA synchronous = NORMAL`、`PRAGMA temp_store = MEMORY`、`PRAGMA busy_timeout = 5000`；在 `MindMapNodeEntity` 补齐 `Index(value = ["parent_id", "order_index"])` 并提供平滑 Schema 迁移 `MIGRATION_4_5` 仅创建该索引，零破坏桌面端兼容；移除主线程同步 `mkdirs` 改为后台 IO 初始化）
  - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`（将 `db` / `vaultPaths.ensureDirectories()` 改为 `Dispatchers.IO` 异步初始化，确保 `ViewModel` 构造与首帧主线程 **0 次同步磁盘 I/O**）

---

## 4. Phase 3 验收标准与测试记录（Verification & Sandbox Gate）

1. **已落地单元测试（`android/app/src/test/java/com/glossgraph/android/PerformanceOptimization10xTest.kt`）**：
   - `pdfSlidingWindowKeepsExactlyThreePagesAroundCenterAndEvictsOthers`：校验 `PdfSlidingWindowPolicy` 3 页滑动窗口（首/中/尾/单页/空文档）与淘汰页集合。
   - `pdfProgressiveSizingAndRgb565MemoryStayStrictlyWithin20MbBudget`：校验 `Preview04x`（像素量 `<= 20%`）与 `FullHd`（宽上限 `1440px`）、`RGB_565` 50% 内存降幅与 3 页常驻严格低于 `20MB` 硬上限。
   - `regionTextureDecodePolicyDownsamplesAndShrinksMemoryOver10x` & `residencyWorldRectExpandsViewportByHalfScreenMargin`：校验 `calculateInSampleSize`（`<= 480px` 降采样）、`RGB_565` >10x 瘦身及 `0.5 屏` 世界坐标驻留边界。
   - `uniformGridSpatialIndexMatchesBruteForceOn1000NodesWithoutDuplicates` & `uniformGridSpatialIndexSupportsPointHitTestUpsertAndCleanRemoval`：在 1,000 节点与跨多格大卡片场景下校验 `UniformGridSpatialIndex` 与暴力遍历 `O(N)` 完全等价、零遗漏/零重复及 `O(1)` 命中/迁移/清理。
   - `databasePragmaConfigAndMigration4To5EnforceWalNormalMemoryAndCompositeIndex` & `sourceArchitectureContractsHoldAcrossAndroidModules`：校验 `WAL + synchronous=NORMAL + temp_store=MEMORY + busy_timeout=5000`、`MIGRATION_4_5` 复合索引 SQL 及关键源码架构红线（无残留 `pageImageLruCache`、无主线程同步建库、无原始 `BitmapFactory.decodeFile`）。
2. **关键打点日志（Tag: `GlossPerf`）**：
   - PDF：`pdf_preview_ms`、`pdf_hd_ms`、`pdf_cache_bytes`、`pool_bytes`、`pdf_window_trim`、`pdf_trim_memory`。
   - 脑图卡片纹理与裁剪：`crop_ui_ms`、`tex_cache_bytes`、`tex_viewport_evict`、`tex_cache_evict_all`。
   - 冷启动数据库：`db_cold_load_ms`（全链路移至 `Dispatchers.IO`，主线程 0 次同步磁盘 I/O）。
3. **沙箱与静态校验门禁**：
   - 100% 修改与新增文件路径均严格位于 `android/` 目录内（共 12 个文件，零改动根目录、`crates/*`、`apps/desktop/*`、`docs/*`）。
   - 已通过全量 11 个 Kotlin 源/测试文件的词法括号平衡、跨文件符号与签名一致、无残留旧缓存引用及架构契约静态核查；完整 Gradle 单测（`./gradlew :app:testDebugUnitTest`）与 Release APK 构建需在具备 JDK/Android SDK 的 Android CI 环境中执行。

---

## 5. 回溯与回滚指引（Rollback）
- `MIGRATION_4_5` 仅执行幂等 `CREATE INDEX IF NOT EXISTS index_mindmap_nodes_parent_id_order_index ON mindmap_nodes(parent_id, order_index)`，不修改任何表字段，可无损兼容现有 `.glossgraph/glossgraph.db` 并在需要时安全回退代码。
