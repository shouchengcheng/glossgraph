# [FCR-20261210-switch-to-hayro] 替换 PDF 引擎为纯 Rust `hayro` 并修复 Fit-to-Width 渲染布局

- **日期**：2026-12-10
- **状态**：Draft
- **关联模块**：`gloss-doc` / `gloss-ui` / `gloss-app` / `Cargo.toml`（底层 `gloss-core` / `gloss-storage` / `gloss-graph` 严格只读不改）

---

## 1. 变更摘要与动机（Why）
当前 PDF 渲染模块存在三项核心问题：
1. **外部 FFI / DLL 依赖与 `unsafe` 负担**：`crates/gloss-doc` 依赖 `libloading` 动态加载外部 `pdfium.dll` / `libpdfium.so`（含 22 处 `unsafe` FFI 构造），未安装 PDFium 时回退到简易正则解析器 `FallbackPdfBackend`，无法正确解析现代压缩对象流（`/ObjStm` / XRef Stream）的真实 PDF。
2. **`invalid page index 0 (page count: 0)` 崩溃/报错**：真实 PDF 在简易解析器下解析出 `page_count == 0`，且 `open_document` 未拒绝零页文档，导致静默注册空文档并在渲染第 0 页时触发 `invalid page index 0`。
3. **左侧 PDF 页面显示过小**：`reader_pane.rs` 直接把渲染位图像素尺寸当作逻辑尺寸展示，未按左侧面板可用宽度做 **Fit-to-Width** 自适应，也未乘以高 DPI `pixels_per_point()`（`scale_factor`）进行清晰光栅化，拖动分栏分割线时不会重新适配宽度。

本次变更为彻底转向 **100% 纯 Rust、零 `unsafe`、零外部 DLL** 的 **`hayro`**（`0.10.0`，启用 `embed-fonts` 特性）PDF 解析与渲染管线，修复零页静默写入问题，并在桌面端文档视图默认落地高 DPI **Fit-to-Width** 适应宽度渲染与分栏动态重适配。

## 2. 架构与范围影响（Impact）
- **严格只读 Crate（0 行改动）**：
  - `crates/gloss-core`、`crates/gloss-storage`、`crates/gloss-graph`：**严格不改**。
- **涉及的配置文件与 Crate（规划）**：
  - 根 `Cargo.toml`：
    - 移除 `libloading` workspace 依赖。
    - 新增 `hayro = { version = "0.10.0", features = ["embed-fonts", "embed-cmaps"] }`（纯 Rust PDF 解析、字体嵌入与光栅化引擎）。
  - `crates/gloss-doc`（升级为全 Crate `#![forbid(unsafe_code)]`，彻底消除 `unsafe` 与外部 DLL）：
    - `Cargo.toml`：移除 `libloading`，引入 `hayro`。
    - 删除 `src/pdfium_ffi.rs`（彻底清除所有 FFI 绑定与 `unsafe` 代码）。
    - `src/lib.rs`：将 `#![deny(unsafe_code)]` 升级为 `#![forbid(unsafe_code)]`，移除 `pdfium_ffi` 与 `PdfiumBackend` 导出。
    - `src/backend.rs`：
      - `BackendKind` 精简为纯 Rust `Hayro` 引擎。
      - `HayroBackend` 使用 `std::fs::read(path)` 读取完整 PDF 字节流交由 `hayro::Pdf::new(...)` 解析，保存真实页数与每页原始宽高（pt）。
      - **零页/损坏硬拒绝**：若解析失败或 `pdf.pages().is_empty()`（`page_count == 0`），`open_file` 必须直接返回明确的 `Err(DocError::InvalidPdf(...))`，严禁静默返回 0 页文档。
      - 使用 `hayro::render` 按目标缩放倍率光栅化为 RGBA8 缓冲；保留并升级基于 `hayro-interpret` / 页面文本提取的归一化 `CharBox` 提取能力，确保文本高亮/下划线摘录与区域截图摘录功能零回归。
      - 保留 `create_minimal_test_pdf` 测试夹具生成函数（确保能被 `hayro` 正常解析并产出真实页数与文本）。
    - `src/worker.rs`：
      - `DocResponse::DocumentOpened` 附带每页原始宽高 `page_dimensions_pt: Vec<PageMetrics>`（或首页/当前页真实 `(width_pt, height_pt)`），以便 UI 端精准按真实宽高比计算 Fit-to-Width 逻辑尺寸。
      - 保持有界通道 `RENDER_QUEUE_CAPACITY = 16`、`CancellationToken` 与 `256 MB` 硬配额 LRU 瓦片缓存不变。
    - `tests/doc_pipeline.rs`：更新安全审计测试，验证整个 `crates/gloss-doc` 含 `src/` 与 `tests/` **零 `unsafe` 关键字**，并验证 0 页/损坏 PDF 严格报错不被注册。
  - `crates/gloss-ui`（保持 `#![forbid(unsafe_code)]`，零 DB/IO/doc 依赖）：
    - `src/view_model.rs`：
      - `UiViewModel` 增补 `active_page_size_pt: Option<[f32; 2]>`（当前页真实 PDF 宽高 pt）与 `fit_to_width: bool`。
      - `UiIntent` 增补 `SetFitToWidth(bool)` 与 `RequestRenderScale { scale: f32 }`（或 `ViewportMetricsChanged { render_scale: f32 }`）以便阅读区在 Fit-to-Width 或分栏拖动时驱动后台按精确高 DPI 像素倍率重新光栅化。
    - `src/reader_pane.rs`：
      - 默认启用 **Fit-to-Width**：计算 `available_w = (pane_rect.width() - 48.0).max(120.0)`（左右各留白 `24pt` = `theme::SPACE_XL`），按页面真实宽高比 `aspect = height_pt / width_pt` 计算逻辑绘制尺寸 `(logical_w, logical_h)`，水平居中渲染。
      - 计算高 DPI 渲染倍率 `target_render_scale = (logical_w / width_pt) * ctx.pixels_per_point()`，当面板宽度变化（如拖动中间分栏分割线）或 `pixels_per_point` 变化超过阈值（防抖/去抖动）时，自动发出重渲染意图，保证纹理始终清晰锐利。
      - 底部微胶囊支持一键切换 `适宽`（Fit-to-Width）与手动缩放（`−` / `{zoom}%` / `+`、`Cmd/Ctrl+滚轮`、`Cmd/Ctrl+0` 重置回适宽）。
  - `apps/gloss-app`（保持 `#![forbid(unsafe_code)]`）：
    - `src/controller.rs`：
      - 记录已打开文档的每页真实尺寸 `doc_page_metrics: HashMap<DocumentId, Vec<PageMetrics>>`，维护 `fit_to_width: bool`（默认 `true`）与 `effective_render_scale: f32`。
      - `DocumentOpened` 收到 `page_count == 0` 时防御性拒绝注册并展示中文错误 Toast。
      - 处理 `SetFitToWidth` 与 `RequestRenderScale`（取消旧 `CancellationToken` 并提交新 `RenderPage`）。
    - `src/app.rs`：在 `upload_pending_textures` 中不再因缩放比例细微差异丢弃刚渲染完成的纹理，保证分栏拖动过渡平滑不闪烁。
  - 可选同步清理（CI）：
    - `.github/workflows/release-windows.yml`：移除不再需要的 `pdfium.dll` 下载与打包逻辑（纯 Rust 单一 `gloss-app.exe` 零 DLL 依赖）。
- **数据模型 / SQLite Schema 变更**：
  - 无。
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [x] 是（将在 Phase 4 同步更新 `gloss-doc` 引擎描述与 FFI 章节：从 PDFium FFI 更新为纯 Rust `hayro`，全 Workspace 零 `unsafe`）
  - [ ] 否

## 3. 行为与状态变化（Before vs. After）
- **变更前**：
  - `gloss-doc` 依赖 `libloading` 动态加载外部 `pdfium.dll`，含 22 处 `unsafe`；缺库或解析现代压缩 PDF 时回退到简易正则解析器，可能返回 `page_count = 0` 并静默注册空文档，进而触发 `invalid page index 0 (page count: 0)`。
  - 左侧 PDF 阅读区直接按 `tex.size_px` 固定尺寸绘制，在高 DPI 或宽面板下显得过小，拖动中间分栏分割线不会自适应宽度。
- **变更后**：
  - `gloss-doc` 100% 纯 Rust（`hayro` + `embed-fonts`），全 Workspace 启用 `#![forbid(unsafe_code)]`，无任何外部 DLL 依赖。
  - `open_file` 使用 `std::fs::read` + `hayro::Pdf::new` 解析真实页数与每页原始宽高（pt）；解析失败或 `page_count == 0` 时直接返回明确 `DocError::InvalidPdf`，杜绝静默空文档。
  - 文档视图默认启用 **Fit-to-Width**（左右各 24pt 留白 + 真实宽高比 + 高 DPI `scale_factor` 清晰纹理上传），拖动分栏分割线自动重新适配宽度。
- **边界条件与异常处理**：
  - 空文件、非 PDF 文件、损坏/加密无法打开或 `pages().is_empty()` 的 PDF：均在 `open_file` 阶段直接返回明确中文/结构化错误，不向 `WorkspaceState` 写入任何文档记录。
  - 极端缩放或超宽分栏：对物理渲染倍率与单页最大像素尺寸做安全上限夹紧（防止超大位图 OOM，严格遵守 `256 MB` LRU 瓦片缓存配额）。
  - 连续拖动中间分栏分割线：纹理在旧尺寸上平滑拉伸预览，并在宽度稳定变化时通过 `CancellationToken` 取消过期渲染任务，仅光栅化最新目标宽度，主线程保持 60 FPS 零阻塞。

## 4. 验证记录（Verification）
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] Phase 3 门禁审计（确认全 Workspace 零 `unsafe`、零 `libloading`/`pdfium` 依赖、3 个核心 Crate 零改动）
- **核心测试用例（待 Phase 2/3 执行填报）**：
  1. `gloss-doc` 单元测试：`hayro` 打开多页 PDF 返回真实页数与原始 `PageMetrics (width_pt, height_pt)`、正常光栅化非空 RGBA 位图、正确提取归一化字符框。
  2. `gloss-doc` 异常测试：损坏 PDF / 0 页 PDF 严格返回 `Err(DocError::InvalidPdf)`，绝不静默返回 0 页文档。
  3. `gloss-doc` 安全审计测试：整个 `crates/gloss-doc` 零 `unsafe` 关键字。
  4. `gloss-ui` 单元测试：Fit-to-Width 逻辑尺寸计算（减去左右各 24pt 留白、严格保持原始宽高比）与高 DPI `scale_factor` 渲染倍率计算，以及拖动分栏改变面板宽度后自动触发重适配。
  5. `gloss-app` 端到端闭环集成测试：全部现有测试（含 11 步 E2E 闭环）在 `hayro` 引擎下 100% 通过，并补充 0 页/损坏 PDF 拒绝注册测试。

## 5. 回溯与回滚指引（Rollback）
本次变更零数据库 Schema 变更。如需回滚，执行 `git revert` 对应提交即可恢复至提交 `3e4b221`，本地 SQLite 数据库与历史摘录锚点完全兼容不受影响。
