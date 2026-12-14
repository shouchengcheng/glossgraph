# [FCR-20261214-10x-memory-and-latency-opt] 10 倍内存瘦身（≤ 50MB）与 10 倍等待时间极限优化

- **日期**：2026-12-14
- **状态**：Completed
- **关联模块**：`gloss-doc` / `gloss-storage` / `gloss-graph` / `gloss-ui` / `gloss-app`（`gloss-core` 已确认零图像字节驻留、0 改动）

---

## 1. Phase 1 代码量化摸底审计（Baseline Forensic Audit）

| 审计维度 | 当前代码位置 | 现状问题 | 内存 / 延迟瓶颈影响 |
| :--- | :--- | :--- | :--- |
| **1. PDF 文件读取与解析树常驻** | `crates/gloss-doc/src/backend.rs#L231,L308`<br>`crates/gloss-doc/src/worker.rs` (`open_docs`) | 使用 `fs::read(path)` 将整份 PDF 读入堆 `Vec<u8>` 常驻；`open_docs` 无上限，多标签同时持有全部 `hayro::Pdf` 解析树 | 打开 3–5 份大 PDF 堆内存直接飙升 `150–400 MB` |
| **2. PDF 瓦片缓存与 RAM/VRAM 双份常驻** | `crates/gloss-doc/src/tile_cache.rs#L9`<br>`apps/gloss-app/src/controller.rs#L1611,L2470` | `DEFAULT_TILE_CACHE_MAX_BYTES = 256 MB`；`cached_page_rgba` 保留 `active_page ± 2` 共 5 页全分辨率 RAM 像素，与 GPU `page_textures` 双份常驻 | 单文档双份常驻 + 放大 `>1.5x` 整页光栅化可达 `100–256 MB` |
| **3. 单线程全分辨率阻塞渲染** | `crates/gloss-doc/src/worker.rs#L276,L469` | 仅 1 条 `gloss-doc-worker` 线程串行执行全分辨率 `hayro` 光栅化，无 Pass 1 低清首帧、无 `viewport_gen` 抢占、无缓冲复用 | 翻页/首次打开白屏等待 `150–450 ms`，快速滚动队列阻塞 |
| **4. 脑图卡片纹理永不淘汰且无降采样** | `apps/gloss-app/src/app.rs#L86-L87`<br>`crates/gloss-doc/src/crop.rs#L207` | `blob_tex_cache` 与 `card_region_tex_cache` 解码原图尺寸且永不淘汰（无视锥淘汰、无 VRAM 上限） | 数百张截图卡片 VRAM 持续增长至 `80–200 MB+` |
| **5. 脑图视锥剔除与命中检测** | `crates/gloss-ui/src/mindmap_pane.rs` | 每帧线性遍历 `O(N)` 全部脑图节点做视锥相交与指针命中 | 千级节点时每帧 CPU 扫描开销线性上升 |
| **6. 目录扫描全量读取哈希** | `crates/gloss-doc/src/fingerprint.rs#L155` | `scan_vault_documents` 每次扫描对每份文件均 `open + read 128KB + BLAKE3` | 500 份文件扫描耗时 `150–500 ms` |
| **7. SQLite 页缓存与复合索引** | `crates/gloss-storage/src/migrations.rs#L63-L68,L102-L111` | 未配置 `PRAGMA cache_size = -4000;`；缺少 `mindmap_nodes(parent_id, order_index)` 复合索引 | SQLite 页缓存未封顶，子树排序查询需额外排序 |

---

## 2. 优化前后内存预算表与耗时目标表

### 2.1 进程内存硬预算（目标总峰值 $\le 50\text{ MB}$）

| 内存子系统 | 优化前典型峰值 | 优化后硬预算上限 | 核心治理手段 |
| :--- | :---: | :---: | :--- |
| **PDF 原始文件与解析树（Hot Pool）** | `150–400 MB` | **`≤ 6 MB`**（OS 按页换入） | `memmap2` 只读映射替代 `Vec<u8>` + Hot `hayro::Pdf` 解析池硬上限 **2 个**，后台闲置标签自动降级释放解析树 |
| **PDF CPU 瓦片缓存（`TileCache`）** | `256 MB` | **`≤ 24 MB` + 3 页滑窗** | `DEFAULT_TILE_CACHE_MAX_BYTES = 24 MB` + 严格 3 页滑窗 + `ScratchPool` 复用像素缓冲 |
| **UI 线程 RAM 像素缓冲** | `20–60 MB`（5 页双份） | **`≤ 4–8 MB`（仅 1 页）** | 纹理上传 `wgpu` 后立即释放非当前可见页 RAM 缓冲，仅保留当前主视口 1 页供 `< 1.5ms` 零重绘截图裁剪 |
| **脑图卡片纹理 VRAM（`card_region_tex_cache`）** | `80–200 MB+`（永不淘汰） | **`≤ 16 MB`** | 后台解码统一降采样至 `max_width = 480px` + 视锥驱动淘汰（移出视口 `0.5` 屏外即释放 `TextureHandle`） |
| **SQLite 页缓存** | 默认无显式 4MB 封顶 | **`≤ 4 MB`** | `PRAGMA cache_size = -4000;` |
| **应用本体 + `Card` 领域模型 + 空间索引** | `~25 MB` | **`≤ 16 MB`** | 确认 `Card` 零图像字节驻留 + 轻量 Uniform Grid |
| **综合峰值驻留（RAM）** | **`350–700 MB`** | **`≤ 50 MB`（≥ 10x 瘦身）** | 全链路硬配额 + 视锥/窗口主动驱逐 |

### 2.2 核心等待时间目标（目标 $\le 1/10$）

| 核心操作 | 优化前典型耗时 | 优化后目标 | 核心提速机制 |
| :--- | :---: | :---: | :--- |
| **打开 PDF 首帧上屏（`doc_open_first_paint_ms`）** | `200–500 ms` | **`< 30 ms`** | `memmap2` 零拷贝映射 + Pass 1 (`0.35x`) 极速上屏 |
| **翻页首图（`page_pass1_ms`）** | `150–350 ms` | **`< 25 ms`** | Pass 1 `0.35x` 立即上屏 + `viewport_gen` 抢占取消 + 多核（`2–4` 线程）Pass 2 (`60ms` 静止后) 无缝替换 |
| **高倍率放大（`> 1.5x`）渲染** | `300–900 ms` / OOM 风险 | **`< 40 ms`** | 强制局部视口瓦片裁剪渲染（Sub-Tile），禁止生成超大整页位图 |
| **500 份文件目录增量索引（`vault_scan_ms`）** | `150–500 ms` | **`< 5 ms`** | 仅比对 `(rel_path, file_size, mtime_ns)` 元数据，未变更文件零打开、零哈希 |
| **脑图千节点视锥查询 / 命中** | `O(N)` 线性扫描 | **`O(1)`（`< 0.2 ms`）** | Uniform Grid 空间网格索引 |

---

## 3. 详细技术设计与安全边界说明

### 3.1 `memmap2` 的 `unsafe` 隔离合规说明（严格遵守 `AGENTS.md` §2.3）
- `memmap2::Mmap::map` 在 Rust 中属于 `unsafe` 操作（防范外部进程截断映射文件）。
- 严格遵循 `AGENTS.md` 第 2.3 条：仅在 `crates/gloss-doc/src/mmap_source.rs` 单一边界模块内封装 `MmapBytes(Mmap)`（`crates/gloss-doc/src/lib.rs` 改为 `#![deny(unsafe_code)]`，仅在 `mmap_source.rs` 内部局部 `#[allow(unsafe_code)]` 并附完整 `// SAFETY: ...` 不变量注释；其余 5 个 Crate 维持 `#![forbid(unsafe_code)]`）。当文件系统不支持 mmap 或文件为空时自动平滑降级。

### 3.2 `crates/gloss-doc`：零冗余内存、热解析池、两阶段多核渲染与增量扫描
1. **只读内存映射（`mmap_source.rs`）**：`MmapBytes` 实现 `AsRef<[u8]> + Send + Sync`，直接作为 `hayro::Pdf::new(Arc::new(mmap_bytes))` 底层数据源，彻底消除整文件 `Vec<u8>` 堆分配。
2. **热解析池（Hot Pool，上限 `MAX_HOT_OPEN_DOCS = 2`）**：
   - `DocWorkerPool` 维护热解析 LRU 表（最多常驻 **2 个** `Arc<dyn LoadedPdfDocument>`）；打开第 3 个文档时自动降级淘汰最久未用的后台标签解析树（仅释放解析树，不关闭 UI 标签、不丢滚动位置），切回该标签时按需瞬时重新 mmap 恢复。
3. **两阶段渐进渲染 + 多核 Worker 池（`2–4` 线程）+ `viewport_gen: AtomicU64` + `ScratchPool`**：
   - 渲染请求携带 `pass: RenderPass { PreviewPass1, HiResPass2 }`、`viewport_gen: u64` 与可选局部视口裁剪框 `sub_rect: Option<NormRect>`（当缩放 `> 1.5x` 时仅光栅化可见视口局部瓦片，严禁生成超大整页位图）。
   - `DocWorkerPool` 持有全局 `viewport_gen: Arc<AtomicU64>` 与 `2–4` 条并行光栅化线程（`std::thread::available_parallelism().clamp(2, 4)`）；每次滚动/翻页/切标签递增 `viewport_gen`，Worker 取任务与渲染前检查 `req.viewport_gen < current_gen` 立即抢占丢弃。
   - 轻量 `ScratchPool` 复用临时 RGBA 缓冲区（容量上限 4 块），减少频繁大块 `Vec<u8>` 堆分配与碎片。
   - `TileCache` 默认硬上限降至 **`24 MB`**（`DEFAULT_TILE_CACHE_MAX_BYTES = 24 * 1024 * 1024`）并附带 **3 页滑窗** 驱逐策略。
4. **增量目录元数据扫描（`fingerprint.rs`）**：
   - 新增 `VaultFileMeta { abs_path, relative_path, title, format, file_size: u64, mtime_ns: i64 }` 与 `scan_vault_metadata(vault_dir)`：仅遍历目录并读取 `entry.metadata()`（`len()` + `modified()`），**完全不打开文件内容、不计算 `BLAKE3`**；只有新增/变动文件或需要重定位自愈时才按需计算指纹。
5. **后台降采样解码（`crop.rs`）**：
   - 新增 `load_blob_rgba_downsampled(blob_dir, hash, max_width: u32)`（默认 `480px`），仅在源图宽 `> max_width` 时按比例高质量降采样，将单张脑图卡片纹理 VRAM 压降至原来的 `1/6–1/15`。

### 3.3 `crates/gloss-graph`：Uniform Grid 空间网格索引
- 新增 `crates/gloss-graph/src/spatial_grid.rs`（`SpatialGrid`，默认单元格 `512.0 × 512.0 pt`）：
  - `rebuild` / `upsert(node_id, x, y, w, h)` / `remove(node_id)`；
  - `query_rect(min_x, min_y, max_x, max_y) -> Vec<MindMapNodeId>`（视锥剔除 `O(1)` 单元格查询）；
  - `query_point(wx, wy) -> Vec<MindMapNodeId>`（鼠标点击/悬停命中 `O(1)` 查询）。

### 3.4 `crates/gloss-storage`：SQLite 4MB 封顶与复合索引
- `migrations.rs`：
  - `configure_connection` 新增 `PRAGMA cache_size = -4000;`（硬限制 4MB 页缓存）；
  - Schema `v4 -> v5` 幂等迁移新增复合索引 `CREATE INDEX IF NOT EXISTS idx_nodes_parent_order ON mindmap_nodes(parent_id, order_index);`（并确认 `idx_anchors_doc_page ON anchors(doc_id, page_idx)` 已就位），以及可选 `documents.mtime_ns` 增量扫描元数据列。

### 3.5 `crates/gloss-ui` & `apps/gloss-app`：两阶段上屏、1 页 RAM 留存与 16MB 视锥 VRAM 淘汰
- **两阶段渲染驱动（`reader_pane.rs` & `controller.rs`）**：
  - 翻页/滚动时立即提交 `Pass 1 (0.35x)` 极速首帧上屏；滚动静止 **`60ms`** 后提交 `Pass 2` 高清渲染无缝替换；当缩放 `> 1.5x` 时附带当前可见视口归一化子矩形 `sub_rect` 实现局部瓦片渲染。
- **1 页 RAM 留存（`controller.rs`）**：
  - `cached_page_rgba` 严格仅保留**当前主视口 1 页**（`active_page_idx`），其余页面纹理上传 `wgpu` 后立即释放 RAM 像素缓冲。
- **脑图 16MB VRAM 视锥淘汰（`app.rs` & `mindmap_pane.rs`）**：
  - `mindmap_pane.rs` 每帧通过 `SpatialGrid` 计算扩展 `0.5` 屏边距的可见节点集合，并回传 `visible_card_ids` 给 `app.rs`；
  - `app.rs` 仅按需解码可见卡片的 `480px` 降采样纹理，移出 `0.5` 屏外的节点自动释放 `TextureHandle`，并强制 `mindmap_tex_bytes <= 16 MB` LRU 硬上限。
- **量化 `tracing::info!` 统计**：
  - 关键路径输出 `doc_open_first_paint_ms`、`page_pass1_ms`、`vault_scan_ms`、`pdf_cache_bytes`、`mindmap_tex_bytes`。

---

## 4. Phase 2 分 Crate 派发计划（Task Plan）

1. **Step 2.1 [根 `Cargo.toml` 新增 `memmap2 = "0.9"` + 并行底层 Workers]**
   - **`storage_worker`（`crates/gloss-storage/*`）**：新增 `PRAGMA cache_size = -4000;`、Schema `v4 -> v5` 复合索引 `idx_nodes_parent_order`（与 `documents.mtime_ns`）及单测。
   - **`graph_worker`（`crates/gloss-graph/*`）**：实现 `SpatialGrid`（Uniform Grid `O(1)` 视锥查询与点命中）及单元测试。
   - **`doc_worker`（`crates/gloss-doc/*`）**：落地 `mmap_source.rs`（隔离唯一 `unsafe` + `// SAFETY:`）、Hot Pool 上限 2 个、`TileCache` `24MB` + 3 页滑窗、`2–4` 线程多核渲染池 + `viewport_gen` 抢占取消 + Two-Pass (`0.35x` / `HiRes`) + `> 1.5x` 局部视口瓦片 + `ScratchPool` + 增量元数据 `scan_vault_metadata` + `480px` 降采样解码 + 单元测试与 `tracing::info!` 埋点。
   - *(`crates/gloss-core` 仅核验 `Card` 零图像字节不变量并补充断言测试，零破坏性变更)*
2. **Step 2.2 [`ui_worker` — `crates/gloss-ui/*`]**
   - `reader_pane.rs` & `view_model.rs`：接入 Two-Pass (`Pass 1` 立刻触发 + `60ms` 静止触发 `Pass 2`)、`> 1.5x` 局部视口 `sub_rect` 计算与回传；
   - `mindmap_pane.rs`：接入 `SpatialGrid` 实现 `O(1)` 视锥剔除与命中检测，并向 `app` 回传扩展 `0.5` 屏边距的可见卡片集合以驱动 VRAM 淘汰；补充单元测试。
3. **Step 2.3 [`app_worker` — `apps/gloss-app/*`]**
   - 接入 `scan_vault_metadata` 增量目录比对（500 文件 `< 5ms`）、`viewport_gen` 抢占取消、Two-Pass 渲染调度、`cached_page_rgba` 严格 1 页留存、`480px` 降采样后台解码、`16MB` 视锥驱动 VRAM 淘汰及 `tracing::info!` 量化统计（`doc_open_first_paint_ms` / `page_pass1_ms` / `vault_scan_ms` / `pdf_cache_bytes` / `mindmap_tex_bytes`）；补充硬预算淘汰与抢占取消 E2E 测试。
4. **Step 2.4 [Phase 3 量化门禁 + Phase 4 同步合并推送与文档闭环]**
   - 全 Workspace `cargo fmt`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`AGENTS.md` 分层与 `unsafe` 边界审计；同步远程 `main` 后推送并立即闭环 FCR 与 `ARCHITECTURE.md`（不等待 Windows Release 工作流）。

---

## 5. 实际修改文件与验证记录（Verification）

### 5.1 实际修改文件清单
- **Workspace**：`Cargo.toml`、`Cargo.lock`（新增 `memmap2 = "0.9"`）
- **`crates/gloss-doc`**：`Cargo.toml`、`src/mmap_source.rs`（新增，唯一隔离 `unsafe` + `// SAFETY:`）、`src/lib.rs`、`src/backend.rs`、`src/tile_cache.rs`、`src/worker.rs`、`src/fingerprint.rs`、`src/crop.rs`、`tests/doc_pipeline.rs`
- **`crates/gloss-storage`**：`src/migrations.rs`、`src/repository.rs`、`tests/storage_integration.rs`
- **`crates/gloss-graph`**：`src/spatial_grid.rs`（新增）、`src/lib.rs`
- **`crates/gloss-ui`**：`src/view_model.rs`、`src/reader_pane.rs`、`src/mindmap_pane.rs`、`src/lib.rs`
- **`apps/gloss-app`**：`src/controller.rs`、`src/app.rs`、`src/lib.rs`、`tests/e2e_closed_loop.rs`
- **文档**：`docs/architecture/ARCHITECTURE.md`、`docs/changes/FCR-20261214-10x-memory-and-latency-opt.md`

### 5.2 门禁与量化验证
- [x] `cargo fmt --all -- --check`（PASS，0 差异）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（PASS，0 警告）
- [x] `cargo test --workspace`（PASS，共 **196 项测试 100% 通过**：`gloss-core` 36 / `gloss-doc` 36 / `gloss-graph` 28 / `gloss-storage` 22 / `gloss-ui` 53 / `gloss-app` 21）
- [x] Hot Pool 上限 2 / `TileCache` 24MB 3 页滑窗 / `viewport_gen` 抢占取消 / `16MB` VRAM 视锥淘汰 / 1 页 RAM 留存 / 500 文件 `< 5ms` 增量扫描 / `SpatialGrid` 1000 节点 `O(1)` 校验 / SQLite `PRAGMA cache_size = -4000` 与复合索引测试全绿
- [x] `AGENTS.md` 分层与安全隔离审计通过：唯一 `unsafe` 严格隔离于 `crates/gloss-doc/src/mmap_source.rs` 并附 `// SAFETY:` 注释，其余 5 Crate 维持 `#![forbid(unsafe_code)]`，`crates/gloss-ui` 零硬编码颜色/圆角，`android/` 0 改动

## 6. 回溯与回滚指引（Rollback）
本变更包含向前兼容的 SQLite Schema `v4 -> v5` 迁移（新增复合索引）；如需回滚，执行 `git revert` 对应提交即可无损恢复至基线（`c578697`）。
