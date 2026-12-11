# [FCR-20261210-multi-format-md-notes-and-ux-polish] 快捷索引文档、多格式支持、Markdown 批注渲染、工作区拷贝导入与交互精细化

- **日期**：2026-12-10
- **状态**：Completed
- **关联模块**：`gloss-core` / `gloss-storage` / `gloss-doc` / `gloss-ui` / `gloss-app`（`gloss-graph` 严格只读，0 改动）
- **主线提交**：`2059113`
- **Windows Release**：[GlossGraph Latest Windows Build (2059113)](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)（CI Run `#48730942836`）

---

## 1. 变更摘要与动机（Why）

围绕桌面精读全链路闭环，本次迭代完成 7 项能力与人体工程学升级，严格坚守纯 Rust 零外部 DLL（Option B）、全 Workspace `#![forbid(unsafe_code)]`、100% 简体中文界面与 Apple HIG 克制美学准则：
1. **快捷键命令面板索引并打开文档**：`Ctrl/Cmd + K` 接入工作区全部已索引文档，清晰分为「文档」「卡片」「命令」分组并展示格式徽章（`PDF` / `IMG` / `MD` / `TXT` / `EPUB`），选中文档按 `Enter` 直接在左侧打开。
2. **多格式文档统一加载与阅读**：`gloss-doc` 抽象统一 `DocumentBackend` 接口，在保留 `hayro`（PDF）的基础上新增纯 Rust 零 DLL 支持图片（`.png/.jpg/.jpeg/.webp`）、Markdown（`.md`）、纯文本（`.txt`）与 EPUB（`.epub`）；流式文档采用固定逻辑页宽虚拟分页，确保连续滚动与锚点坐标不随窗口缩放漂移。
3. **批注按 Markdown 格式渲染与缓存**：引入纯 Rust `pulldown-cmark`，在脑图下方批注小框与右侧卡片详情区按 Markdown 渲染标题、粗体/斜体、列表、引用与代码块（详情区支持点击切换编辑态/渲染态），按 `(内容哈希, 宽度)` 缓存解析结果，严禁 60FPS 循环每帧重复解析。
4. **文档拷贝导入至当前工作区**：支持文件选择对话框与拖拽外部文件到窗口，将文档拷贝至当前工作文件夹；同名冲突按 `BLAKE3` 内容哈希判定（相同直接复用，不同自动追加 `-1`/`-2` 序号防覆盖），拷贝完成后自动刷新工作区索引并打开。
5. **独立的侧边栏「文档」与「卡片」标签页**：侧边栏抽屉提供清晰分段标签（`文档` | `卡片` | `详情`），「文档」页专门管理工作文件夹下全部受支持文档（格式徽章、关联卡片数、快捷导入、点击切换与删除）。
6. **优化文档/脑图分栏拖拽占比与防卡顿**：保持 `1px` 极简视觉分割线、拓宽交互热区至 `10pt`、悬停 `ew-resize` 光标与柔和反馈、比例范围 `[20%, 80%]`、双击重置 `50%/50%`；拖拽期间仅缩放已有 GPU 纹理实时预览，松手后（或 `120ms` 防抖）再触发一次高清重渲染。
7. **阅读区空白单击取消摘录框选中与紧凑浮层防遮挡**：空白处单击（未命中摘录框与控制柄且位移 `< 4pt`）立即取消选中并关闭颜色浮层（同步保留 `Esc`）；收紧浮层为紧凑胶囊并定位在选区框外侧（优先上方，空间不足翻转下方），避免遮挡正文。

---

## 2. 核心架构与详细设计

### 2.1 多格式文档抽象与固定逻辑页宽虚拟分页（`gloss-core` + `gloss-doc` + `gloss-storage`）

#### A. 领域模型与 Schema `v3 -> v4`
- **`crates/gloss-core/src/model.rs`**：
  - 新增 `DocumentFormat` 枚举：`Pdf`、`Image`、`Markdown`、`PlainText`、`Epub`（默认 `Pdf`，支持 `from_path(path)`、`badge_label()`、`is_supported_extension(ext)`）。
  - `Document` 新增 `#[serde(default)] pub format: DocumentFormat`；`Command::RegisterDocument` 同步增加 `#[serde(default)] pub format: DocumentFormat`。
- **`crates/gloss-storage/src/migrations.rs` & `repository.rs`**：
  - `CURRENT_SCHEMA_VERSION` 升级至 **`4`**，在单事务内执行幂等迁移：
    ```sql
    ALTER TABLE documents ADD COLUMN format TEXT NOT NULL DEFAULT 'Pdf';
    ```
  - 迁移时按既有 `file_path` 扩展名回填真实格式，全量兼容旧数据库。

#### B. `DocumentBackend` 统一抽象（`crates/gloss-doc/src/backend.rs`）
```rust
pub trait DocumentBackend: Send + Sync {
    fn format(&self) -> DocumentFormat;
    fn page_count(&self) -> u32;
    fn page_size_pt(&self, page_idx: u32) -> Result<(f32, f32), DocError>;
    fn render_page_rgba(&self, page_idx: u32, scale_factor: f32) -> Result<RenderedPage, DocError>;
    fn extract_text_in_rect(&self, page_idx: u32, norm_rect: NormRect) -> Result<String, DocError>;
}
```
全部后端强制 `#![forbid(unsafe_code)]`，纯 Rust 零外部 DLL：
1. **`HayroPdfBackend`（`.pdf`）**：沿用纯 Rust `hayro 0.10`（`embed-fonts`, `embed-cmaps`）。
2. **`ImageDocBackend`（`.png` / `.jpg` / `.jpeg` / `.webp`）**：启用 `image 0.25` 纯 Rust 特性 `["png", "jpeg", "webp"]`，单页加载，逻辑页尺寸按 `72 DPI` 映射并保持原始宽高比；缩放渲染时高质量重采样输出 RGBA，区域截图直接裁剪。
3. **`ReflowTextBackend`（`.md` / `.txt` / `.epub`）**：
   - **固定逻辑页宽虚拟分页（零漂移保证）**：
     - 统一设定逻辑页帧为 **`595.0 × 842.0 pt`**（页边距 `40.0 pt`，排版内容宽 `515.0 pt`，内容高 `762.0 pt`）。
     - `.md` 通过纯 Rust `pulldown-cmark` 解析标题/正文/列表/引用/代码块；`.txt` 按段落排版；`.epub` 通过纯 Rust `zip`（`default-features = false, features = ["deflate"]`，零 C 依赖）解包 `META-INF/container.xml` 与 OPF `spine` 章节 XHTML，轻量提取结构化文本。
     - 使用 `cosmic-text` 按固定内容宽 `515.0 pt` 排版，按行纵坐标切片为稳定虚拟页帧 `Page 0..N-1`，并记录每行/片段的归一化包围盒以支持 `extract_text_in_rect`。
     - 光栅化使用 `cosmic-text` 内置 `SwashCache` 按 `scale_factor` 直接渲染高 DPI RGBA 位图。由于分页基准锁定为固定 `595 × 842 pt`，无论窗口宽度或分栏比例如何变化，页数与 `[0, 1] × [0, 1]` 锚点坐标 100% 稳定。
- 扫描器扩展：`scan_vault_documents(vault_dir)` 递归发现全部 5 类受支持格式（跳过 `.glossgraph/` 等隐藏目录），`DiscoveredDocument` 携带 `format: DocumentFormat`（保留 `scan_vault_pdfs` 兼容别名）。

---

### 2.2 工作区文档拷贝导入与冲突策略（`gloss-doc` + `gloss-app`）

在 `crates/gloss-doc/src/fingerprint.rs`（或新建 `import.rs`）中提供纯 Rust `import_document_to_vault(source: &Path, vault_dir: &Path) -> Result<ImportOutcome, DocError>`：
1. 校验源文件存在且扩展名属于 `DocumentFormat::is_supported_extension`。
2. 若源文件规范化路径已位于 `vault_dir` 内部，直接返回 `ImportOutcome::AlreadyInVault(canonical_path)`。
3. 计算源文件完整 `BLAKE3` 哈希 `src_hash`。
4. 构造候选路径：先检查 `<vault_dir>/<filename>`，若不存在则拷贝；若已存在：
   - 计算目标文件完整 `BLAKE3` 哈希：
     - **哈希相同**：直接复用现有文件，返回 `ImportOutcome::ReusedDuplicate(target_path)`；
     - **哈希不同**：依次尝试 `<vault_dir>/<stem>-1.<ext>`、`-2`、`...`，若某候选文件存在且哈希相同同样复用，否则拷贝至首个空位，返回 `ImportOutcome::CopiedRenamed(target_path)`。
5. **非阻塞执行**：文件选择对话框（`rfd::FileDialog`）与窗口拖拽文件（`ctx.input(|i| i.raw.dropped_files)`）均通过后台 `DocRequest::ImportDocumentsToVault { sources, vault_dir }` 异步执行拷贝，完成后返回 `DocResponse::DocumentsImported`，`AppController` 自动触发 `RefreshVaultFolder` 并将最新导入文档设为当前打开文档。

---

### 2.3 Markdown 批注渲染与缓存设计（`crates/gloss-ui/src/markdown_view.rs`）

- 引入纯 Rust `pulldown-cmark`（`default-features = false`）。
- 设计 `MarkdownRenderCache`（驻留于 `UiLocalState` 或独立传入 `render_workspace_ui`）：
  - 缓存键：`(content_hash: u64, quantized_width_px: u32)`（宽度按 `4pt` 步进量化，容量上限 `256` 项按访问序淘汰）。
  - 缓存值：`Arc<Vec<MdBlock>>`（含 `Heading { level, spans }`、`Paragraph { spans }`、`ListItem { marker, spans }`、`BlockQuote { spans }`、`CodeBlock { text }`）及预估总高度 `estimated_height_pt: f32`。
  - **60FPS 零重复解析**：仅在内容哈希或量化宽度变化时调用 `pulldown-cmark` 解析一次；渲染帧直接遍历 `MdBlock` 用 `theme.rs` Design Tokens 绘制。
- **双场景接入**：
  - **脑图卡片下方批注小框**：直接用 `markdown_view::render_markdown_compact` 渲染，并将高度同步接入 `compute_mindmap_note_box_extra_height`，保证自适应排布零重叠。
  - **右侧卡片详情区**：新增 `local.inspector_note_editing: bool`（默认 `false` 渲染态）；点击批注渲染区或 `编辑` 按钮进入多行 `TextEdit` 编辑态，`完成`/失焦保存并回到 Markdown 渲染态。

---

### 2.4 UI 交互精细化与状态转移（Apple HIG 规约）

| 需求项 | 状态与交互转移 | 视觉与人体工程学指标 |
| :--- | :--- | :--- |
| **命令面板文档索引** | `Ctrl/Cmd + K` -> 过滤展示「文档」「卡片」「命令」三组 -> `↑/↓` 跨组选择 -> 文档项 `Enter` 发出 `SelectDocument(doc_id)` 并关闭面板 | 每条文档左侧显示紧凑格式徽章（`PDF`/`IMG`/`MD`/`TXT`/`EPUB`），右侧显示相对路径 |
| **侧边栏独立文档页** | `InspectorTab` 扩展为 `Documents \| CardPool \| CardDetails`；顶栏与侧边栏支持直达「文档」页 | 顶部提供「导入文档」「刷新扫描」极简按钮；行内展示格式徽章、关联卡片数、点击打开与删除入口 |
| **分栏拖拽与防卡顿** | `local.split_ratio: f32`（默认 `0.45`，钳制 `[0.20, 0.80]`）+ `local.is_dragging_divider` + `local.divider_settled_at` | 视觉线 `1px`（`BORDER_SUBTLE`），交互热区 `10pt`，悬停 `ResizeHorizontal` 光标；双击重置 `0.50`；拖拽中仅缩放已有 GPU 纹理，松手或 `120ms` 防抖后才发送 `SyncVisiblePages` |
| **空白单击取消与紧凑浮层** | 记录页面 `pointer_down_pos`；左键松手位移 `< 4pt` 且未命中摘录框/8 控制柄/浮层 -> 清空 `selected_anchor_id` 与 `pending_selection` | 色点直径 `14pt`、紧凑胶囊内边距，优先定位在选区框正上方外侧（上方不足时翻转正下方外侧）并经 `clamp_to_viewport(..., 12.0)` 钳制 |

---

## 3. Phase 2 分 Crate 任务派发计划（Task Plan）

1. **Step 2.1 [`core_worker` — 仅修改 `crates/gloss-core/*`]**
   - 新增 `DocumentFormat` 枚举及路径/扩展名/徽章映射；扩展 `Document` 与 `Command::RegisterDocument` 携带 `format`（`#[serde(default)]` 向后兼容）；补齐单元测试。
2. **Step 2.2 [并行 Domain Workers]**
   - **`storage_worker`（仅修改 `crates/gloss-storage/*`）**：Schema `v3 -> v4` 幂等迁移（`documents.format` 列与存量回填），更新 `repository.rs` 读写与 `v3 -> v4` 磁盘升级集成测试。
   - **`doc_worker`（仅修改 `crates/gloss-doc/*` & 根 `Cargo.toml` 新增 `pulldown-cmark` / `zip` / `image` 纯 Rust 特性）**：
     - 抽象 `DocumentBackend` Trait，落地 `HayroPdfBackend`、`ImageDocBackend`（PNG/JPG/WEBP）、`ReflowTextBackend`（MD/TXT/EPUB 固定 `595×842pt` 逻辑页宽虚拟分页 + `cosmic-text` 光栅化与选区文本提取）。
     - 落地 `scan_vault_documents` 与 `import_document_to_vault`（`BLAKE3` 同名冲突复用/自动重命名）及 `DocRequest::ImportDocumentsToVault` / `DocResponse::DocumentsImported`。
     - 补齐 5 种格式加载渲染、虚拟分页坐标稳定、以及拷贝导入去重/防覆盖单元测试。
   - *(`crates/gloss-graph` 严格只读，0 改动)*
3. **Step 2.3 [UI & App Workers]**
   - **`ui_worker`（仅修改 `crates/gloss-ui/*`）**：
     - 新增 `markdown_view.rs`（`pulldown-cmark` + `(hash, width)` 缓存）并接入脑图批注小框与右侧详情区（点击切换编辑/渲染态）。
     - 升级 `command_palette.rs`（文档/卡片/命令分组 + 格式徽章 + `Enter` 打开文档）。
     - 升级 `inspector_pane.rs` 新增独立 `文档` 标签页（格式徽章、关联卡片数、导入/切换/删除）。
     - 改造 `lib.rs` 双栏分栏拖拽（`1px` 视觉 / `10pt` 热区 / `ew-resize` / `20%–80%` / 双击重置 `50%` / 拖拽期间冻结重渲染请求、`120ms` 防抖或松手后触发高清重渲染）及窗口文件拖放监听（`UiIntent::ImportExternalDocuments(Vec<PathBuf>)`）。
     - 升级 `reader_pane.rs`：空白处单击（`< 4pt`）立即取消摘录框选中并关闭浮层；收紧颜色与操作浮层为选区外侧紧凑胶囊防遮挡。
     - 补齐 Markdown 缓存、命令面板文档打开、分栏拖拽防抖与空白单击取消单元测试。
   - **`app_worker`（仅修改 `apps/gloss-app/*`）**：
     - 接入多格式 `DocumentFormat` 注册、文件导入对话框（多格式过滤）与窗口拖放导入流程（后台拷贝 -> 自动刷新工作区 -> 自动打开新文档）。
     - 补齐端到端 E2E 集成测试（MD/IMG/EPUB 导入拷贝、BLAKE3 同名冲突去重/重命名、工作区扫描注册与打开渲染）。
4. **Step 2.4 [Phase 3 双重门禁 + Phase 4 交付与 Windows Release]**
   - 全 Workspace `cargo fmt`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、零 `unsafe` 与 UI Design Tokens 审计；提交推送 `origin/main` 并验证 GitHub Actions Windows Release 自动构建发布；同步更新 `ARCHITECTURE.md`、`README.md` 与本 FCR 为 `Completed`。

---

## 4. 实际修改文件与验证记录（Verification）

### 4.1 实际修改文件清单（`2059113`）
- **Workspace**：`Cargo.toml`、`Cargo.lock`（新增纯 Rust `pulldown-cmark`、`zip` 纯 Rust deflate 及 `image` 的 `jpeg`/`webp` 特性）
- **`crates/gloss-core`**：`src/model.rs`、`src/command.rs`、`src/state.rs`、`src/lib.rs`
- **`crates/gloss-storage`**：`src/migrations.rs`、`src/repository.rs`、`tests/storage_integration.rs`
- **`crates/gloss-doc`**：`Cargo.toml`、`src/lib.rs`、`src/error.rs`、`src/backend.rs`、`src/image_backend.rs`（新增）、`src/reflow_backend.rs`（新增）、`src/fingerprint.rs`、`src/worker.rs`、`tests/doc_pipeline.rs`
- **`crates/gloss-graph`**：**0 改动**（严格只读）
- **`crates/gloss-ui`**：`Cargo.toml`、`src/markdown_view.rs`（新增）、`src/theme.rs`、`src/view_model.rs`、`src/mindmap_pane.rs`、`src/inspector_pane.rs`、`src/command_palette.rs`、`src/doc_library.rs`、`src/reader_pane.rs`、`src/lib.rs`、`src/shortcuts.rs`
- **`apps/gloss-app`**：`src/app.rs`、`src/controller.rs`、`tests/e2e_closed_loop.rs`
- **`docs` & 根目录**：`docs/architecture/ARCHITECTURE.md`、`README.md`、`docs/changes/FCR-20261210-multi-format-md-notes-and-ux-polish.md`

### 4.2 门禁与发布验证
- [x] `cargo fmt --all -- --check`（PASS，0 差异）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（PASS，0 警告）
- [x] `cargo test --workspace`（PASS，共 **145 项测试 100% 通过**：`gloss-core` 29 / `gloss-doc` 24 / `gloss-graph` 20 / `gloss-storage` 20 / `gloss-ui` 36 / `gloss-app` 16）
- [x] 多格式（PDF/IMG/MD/TXT/EPUB）加载、固定逻辑页宽虚拟分页与区域摘录测试全绿
- [x] 拷贝导入同名 `BLAKE3` 复用与自动重命名测试（含 `e2e_multi_format_copy_import_dedup_rename_and_open_md_img_epub`）全绿
- [x] Markdown 批注缓存渲染、命令面板文档分组、分栏拖拽防抖与空白单击取消/紧凑浮层测试全绿
- [x] Phase 3 双重门禁审计（全 Workspace 零 `unsafe`、`crates/gloss-ui` 零硬编码颜色/圆角、`crates/gloss-graph` 0 改动）& Windows Release 自动发布验证：CI Run `#48730942836` 全绿（含 Windows 测试），已发布 `gloss-app-windows-x86_64.exe`、`glossgraph-windows-x86_64.zip`、`SHA256SUMS.txt` 至 [`latest` Release](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)

## 5. 回溯与回滚指引（Rollback）
本变更包含向前兼容的 SQLite Schema `v3 -> v4` 迁移（新增 `documents.format` 列，默认 `'Pdf'`），不破坏存量数据；如需回滚，执行 `git revert 2059113` 即可恢复至基线（`a804ae5`）。
