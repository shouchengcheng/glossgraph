# [FCR-20261210-001] GlossGraph 核心闭环功能完整实现

- **日期**：2026-12-10
- **状态**：Completed
- **关联模块**：`gloss-core` / `gloss-doc` / `gloss-graph` / `gloss-storage` / `gloss-ui` / `gloss-app`

---

## 1. 变更摘要与动机（Why）
从零初始化 GlossGraph Cargo Workspace（纯 Rust Option B 原生架构），完整落地 `AGENTS.md` 第 1 节定义的四大核心闭环功能，使桌面端应用形成端到端可用且可测试的精读与知识整理闭环：
1. **PDF 文档阅读与基础批注**：PDF 打开/翻页/缩放、文件头（`%PDF-`）与结构前置校验、文件指纹（文件大小 + 头尾 64KB `BLAKE3`）自愈重定位、文本高亮、下划线、基础 Markdown 批注。
2. **多形式摘录**：文本摘录、矩形区域截图摘录（PNG + `BLAKE3` 内容寻址落盘），全部绑定不可变归一化 `[0, 1] × [0, 1]` 原文锚点（`Anchor`）。
3. **脑图联动**：无限画布思维导图（森林结构），支持摘录直接入图、拖拽平移坐标（内存乐观更新 + 300ms 防抖批量刷盘）、拖拽/选择器重排父子关系（$O(\text{depth})$ 祖先链防环校验）、子树折叠/展开、确定性无重叠树形自动排版、删除节点不销毁底层 `Card`/`Anchor`、双击或点击 `[Source]`/`[Jump to Source]` 一键回溯原文页帧并聚焦锚点。
4. **卡片双向链接**：卡片间任意有向/双向关联（禁止自环与重复边）、基于双向邻接表的 $O(1)$ 正链与反链面板查询与一键跳转。
5. **基础架构闭环**：`gloss-core` 单一事实来源（SSOT）+ `Command`/`DomainEvent` + Undo/Redo 栈；`gloss-doc` PDFium 动态 FFI 隔离 + 有界通道（`cap=16`）+ `CancellationToken` + `256 MB` 硬配额 LRU 瓦片缓存；`gloss-storage` SQLite WAL 单一写者线程（Single-Writer Actor）；`gloss-ui`（`egui` + `wgpu` + `cosmic-text`）纯视图投影与输入采集；`gloss-app` 运行时装配与零阻塞主线程循环。

### 明确边界（本次不做）
- ❌ **不做 UI 视觉美化 / 主题换肤 / 复杂动效**：仅保证功能区划分清晰、键鼠交互顺畅可用。
- ❌ **不做跨书全文检索 / SQLite FTS5 检索接口与面板**：留待后续独立 FCR 与 Schema v2 实现。
- ❌ **严禁引入 `AGENTS.md` 非目标功能**：手写笔迹、内置词典/翻译/WebView、云同步/账号、任何 Web/JS 技术栈。

## 2. 架构与范围影响（Impact）
- **实际新建/变更文件列表**：
  - 根配置与忽略规则：`.gitignore`、`Cargo.toml`、`Cargo.lock`
  - `crates/gloss-core`（`#![forbid(unsafe_code)]`，仅依赖 `uuid`, `serde`, `serde_json`, `thiserror`）：
    - `Cargo.toml`
    - `src/lib.rs`
    - `src/id.rs`（`DocumentId`, `AnchorId`, `CardId`, `MindMapNodeId`, `LinkId` UUIDv7 newtypes）
    - `src/model.rs`（`NormPoint`, `NormRect`, `NormQuad`, `AnnotationColor`, `AnnotationStyle`, `AnchorPayload`, `Anchor`, `DocumentFingerprint`, `Document`, `Card`, `MindMapNode`, `CardLink`）
    - `src/command.rs`（`MindMapInsertSpec`, `Command`, `DomainEvent`, `CoreError`）
    - `src/state.rs`（`WorkspaceSnapshot`, `UndoRedoStack`, `WorkspaceState` 状态机与完整单测）
  - `crates/gloss-storage`（`#![forbid(unsafe_code)]`，仅依赖 `gloss-core`, `rusqlite`, `crossbeam-channel`, `serde_json`, `thiserror`）：
    - `Cargo.toml`
    - `src/lib.rs`
    - `src/error.rs`（`StorageError`）
    - `src/migrations.rs`（`CURRENT_SCHEMA_VERSION = 1`，强制 `WAL`/`NORMAL`/`foreign_keys=ON`/`busy_timeout=5000`，Schema v1 建表，无 FTS5）
    - `src/repository.rs`（`StorageEngine`，`ON CONFLICT(id) DO UPDATE` 安全幂等更新，避免触发 `ON DELETE CASCADE`/`RESTRICT` 误级联，支持单事务 `apply_events_sync` 与 `load_snapshot`）
    - `src/writer.rs`（`StorageWriterHandle`，`DEFAULT_DEBOUNCE_MS = 300`，Single-Writer Actor 合并高频 `MindMapNodeMoved` 并批量落盘）
    - `tests/storage_integration.rs`
  - `crates/gloss-doc`（`#![deny(unsafe_code)]`，仅 `src/pdfium_ffi.rs` 标记 `#[allow(unsafe_code)]`）：
    - `Cargo.toml`
    - `src/lib.rs`
    - `src/error.rs`（`DocError`）
    - `src/pdfium_ffi.rs`（`libloading` 动态加载 PDFium C API，全局互斥保护，前置 `%PDF-` 校验，22 处 `unsafe` 块/impl 全部附带紧邻 `// SAFETY:` 注释）
    - `src/backend.rs`（`validate_pdf_bytes`/`validate_pdf_file`、`PdfBackend`、`FallbackPdfBackend` 纯 Rust 解析降级实现、`PdfEngine`、`create_minimal_test_pdf`）
    - `src/coords.rs`（`CharBox`, `TextSelectionResult`, `pdf_rect_to_norm`, `norm_rect_to_pixel`, `extract_text_selection`）
    - `src/tile_cache.rs`（`DEFAULT_TILE_CACHE_MAX_BYTES = 256 MB` 字节级硬配额 LRU 缓存）
    - `src/crop.rs`（`CroppedBlob`, `crop_rgba_to_png_blob`, `load_blob_rgba`）
    - `src/fingerprint.rs`（`FINGERPRINT_CHUNK_BYTES = 64 KB`, `compute_file_fingerprint`, `find_relocated_file`）
    - `src/worker.rs`（`RENDER_QUEUE_CAPACITY = 16`, `CancellationToken`, `DocRequest`, `DocResponse`, `DocWorkerPool`）
    - `tests/doc_pipeline.rs`
  - `crates/gloss-graph`（`#![forbid(unsafe_code)]`，仅依赖 `gloss-core`）：
    - `Cargo.toml`
    - `src/lib.rs`
    - `src/link_index.rs`（`LinkIndex` 双向邻接表，$O(1)$ 正/反链查询与事件增量维护）
    - `src/forest.rs`（`ForestIndex` 森林索引、$O(\text{depth})$ 防环、折叠子树可见性裁剪）
    - `src/layout.rs`（`LayoutConfig`, `compute_forest_layout`, `suggest_child_position` 确定性无重叠森林布局）
  - `crates/gloss-ui`（`#![forbid(unsafe_code)]`，仅依赖 `gloss-core`, `gloss-graph`, `egui`, `egui-wgpu`, `wgpu`, `cosmic-text`）：
    - `Cargo.toml`
    - `src/lib.rs`（`render_workspace` & `render_workspace_ui` 四区布局装配）
    - `src/gpu.rs`（`PDF_PAGE_TEXTURE_FORMAT`, `wgpu` 纹理描述符与适配器描述辅助）
    - `src/text_shaper.rs`（`TextShaper` 基于 `cosmic-text 0.19` 的跨平台 CJK 断行与排版度量）
    - `src/view_model.rs`（`UiViewModel`, `UiIntent`, `UiLocalState`, 屏幕/归一化/画布坐标双向映射）
    - `src/reader_pane.rs`（PDF 页帧渲染、归一化向量批注覆盖层、选区/截图交互采集）
    - `src/mindmap_pane.rs`（无限画布平移缩放、贝塞尔连线、节点拖拽/重挂/折叠/回溯/自动排版）
    - `src/inspector_pane.rs`（摘录快照、区域截图预览、批注编辑、正链/反链双向跳转面板）
  - `apps/gloss-app`（`#![forbid(unsafe_code)]`）：
    - `Cargo.toml`
    - `src/lib.rs`
    - `src/main.rs`（`--data-dir` 解析，显式指定 `eframe::Renderer::Wgpu`，关闭 `glow`）
    - `src/controller.rs`（`AppController` 无头闭环控制、`BlobLoaderWorker` 后台读图线程、非阻塞队列轮询与取消令牌协调）
    - `src/app.rs`（`GlossDesktopApp` 实现 `eframe 0.38` `App::ui` 与后台 `rfd` 文件选择线程）
    - `tests/e2e_closed_loop.rs`（无头端到端闭环集成测试）
- **关键技术决策**：
  1. GUI 锁定 `eframe 0.38` + `egui 0.38` + `wgpu 30`（`default-features = false`，禁用 `glow`；`cargo tree -p gloss-app -i egui_glow` 验证解析图中无 `egui_glow`）。
  2. PDFium 通过 `libloading` 动态加载并在缺省环境下自动降级至 `FallbackPdfBackend`，保证无外部 `.so/.dll` 的测试环境与真实环境均稳定可用。
  3. 区域截图预览加载（`BlobLoaderWorker`）与系统文件选择器（`rfd`）均通过独立后台线程 + 通道非阻塞投递，严守 UI 主线程零阻塞磁盘 I/O。
- **数据模型 / SQLite Schema 变更**：
  - 新增 Schema `v1`（`schema_migrations`, `documents`, `anchors`, `cards`, `mindmap_nodes`, `card_links`），开启 `WAL`、`synchronous=NORMAL`、`foreign_keys=ON`；依本次范围约束未引入 FTS5 检索表。
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [ ] 是
  - [x] 否（实现完全对齐既有 Option B 六 Crate 蓝图与模块职责，仅暂缓 FTS5 跨书检索至后续 FCR）

## 3. 行为与状态变化（Before vs. After）
- **变更前**：仓库仅包含 `AGENTS.md`、`docs/architecture/ARCHITECTURE.md` 与 `docs/changes/TEMPLATE.md`，尚未初始化 Cargo Workspace 与任何业务代码。
- **变更后**：
  - 建立完整的 6-Crate 纯 Rust Cargo Workspace，单向依赖由 Cargo 依赖图强制保证，5 个非 FFI Crate 启用 `#![forbid(unsafe_code)]`。
  - 支持打开 PDF、翻页缩放、文本高亮/下划线摘录与矩形区域截图摘录、自动或手动入脑图、无限画布拖拽（300ms 防抖落盘）、重排防环、子树折叠、自动排版、一键回溯原文页帧、批注编辑与双向链接/反链查询、Undo/Redo、SQLite WAL 持久化重启恢复及文件移动指纹自愈重定位。
- **边界条件与异常处理**：
  - 非法/非 `%PDF-` 文件：前置校验拦截返回 `DocError::InvalidPdf`，不进入 PDFium FFI。
  - 缺少 `libpdfium` 动态库：显式报告状态并优雅降级至纯 Rust 解析器。
  - 脑图环路挂载：`gloss-core` 与 `gloss-graph` 双重 $O(\text{depth})$ 检测拒绝并返回 `CoreError::CycleDetected`。
  - 卡片自链/重复链接：返回 `CoreError::SelfLinkNotAllowed` / `CoreError::DuplicateLink`。
  - 快速翻页与高内存压力：有界队列（`cap=16`）+ `CancellationToken` 丢弃过期任务 + `256 MB` LRU 严格淘汰。

## 4. 验证记录（Verification）
- [x] `cargo fmt --all -- --check`（通过，exit code 0）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（通过，exit code 0，零警告）
- [x] `cargo test --workspace`（通过，exit code 0：**65 passed, 0 failed, 0 ignored**）
- **核心测试用例与门禁审计结果**：
  1. `gloss-core`（13 passed）：覆盖 UUIDv7 ID、归一化坐标/矩形/四边形校验、文档注册/重定位、文本/区域摘录原子性、脑图防环、删除节点保留卡片/锚点、双链防自环与去重、只读回溯、Undo/Redo 与 JSON 快照往返。
  2. `gloss-storage`（2 unit + 8 integration = 10 passed）：验证 `journal_mode=wal`、`foreign_keys=1`、Schema v1 无 FTS5 且幂等、全实体读写往返、300ms 防抖将 20 次快速移动合并为单次事务、`flush()` 与 `Drop` 刷盘、错误原子回滚。
  3. `gloss-doc`（13 unit + 2 integration = 15 passed）：验证 `%PDF-` 前置校验、PDF↔归一化坐标往返与多行选区归并、`256 MB` 字节配额 LRU 淘汰、有界队列 `cap=16` 与预取消任务丢弃、PNG+BLAKE3 裁剪、头尾 64KB 指纹与移动文件自愈扫描、以及 `unsafe` 严格隔离静态源码测试。
  4. `gloss-graph`（13 passed）：验证 $O(1)$ 正/反链查询及增量事件一致性、$O(\text{depth})$ 环路防御、折叠子树隐藏、多根森林确定性无重叠排版。
  5. `gloss-ui`（9 passed）：验证 `cosmic-text` CJK/英文混排度量、视口↔归一化与画布坐标映射及节点命中、只读 `wgpu` 纹理描述符、无头 `egui` 上下文完整渲染与拖拽意图采集。
  6. `gloss-app`（3 unit + 2 E2E integration = 5 passed）：覆盖无头桌面帧渲染不阻塞与 11 步端到端闭环（打开渲染 PDF → 高亮/下划线文本摘录 → 区域截图落盘 → 脑图拖拽防抖 → 重挂与防环拒绝 → 跨页回溯原文 → 删除节点保留卡片 → 双向链接正反链与校验 → Undo/Redo → Drop 重开 WAL 恢复 → PDF 移位指纹自愈）。
  7. Gatekeeper 审计：`rg -n "unsafe" crates/ apps/` 确认除 `crates/gloss-doc/src/pdfium_ffi.rs`（22 处均含 `// SAFETY:`）外零 `unsafe`；`cargo tree -p gloss-app -i egui_glow` 为空；`rg -i "fts5" crates/ apps/` 仅命中否定断言。

## 5. 回溯与回滚指引（Rollback）
本变更为初始 Workspace 与核心闭环落地，无历史生产数据兼容负担。如需安全回滚：
1. 执行 `git revert <commits>` 或回退至基线提交 `35d2a01`（FCR 草案）/ `eea23a9`（初始文档基线）。
2. 清理本地测试生成的 `glossgraph.db`（含 `-wal` / `-shm`）与 `blobs/` 目录即可，无外部云端状态残留。
