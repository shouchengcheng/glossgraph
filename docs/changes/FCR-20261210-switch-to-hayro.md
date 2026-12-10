# [FCR-20261210-switch-to-hayro] 替换 PDF 引擎为纯 Rust `hayro` 并修复 Fit-to-Width 渲染布局

- **日期**：2026-12-10
- **状态**：Completed
- **关联模块**：`gloss-doc` / `gloss-ui` / `gloss-app` / `Cargo.toml` / `.github/workflows`（底层 `gloss-core` / `gloss-storage` / `gloss-graph` 严格只读不改）

---

## 1. 变更摘要与动机（Why）
彻底移除 PDFium 外部 DLL 与 `libloading` FFI 依赖，在 `crates/gloss-doc` 中切换为 100% 纯 Rust、零 `unsafe` 的 **`hayro 0.10.0`**（开启 `embed-fonts`、`embed-cmaps` 特性），解决真实 PDF 解析出 `page_count == 0` 导致 `invalid page index 0 (page count: 0)` 的问题，并在桌面端文档阅读区默认启用高 DPI **Fit-to-Width（适应左侧面板宽度，左右各 24pt 留白）**，修复 PDF 显示过小及拖动中间分栏分割线不自适应宽度的问题。

## 2. 架构与范围影响（Impact）
- **严格只读 Crate（0 行改动）**：
  - `crates/gloss-core`、`crates/gloss-storage`、`crates/gloss-graph`：0 改动。
- **实际修改/删除的文件清单**：
  - `Cargo.toml` & `Cargo.lock`：移除 `libloading`，新增 `hayro = { version = "0.10.0", features = ["embed-fonts", "embed-cmaps"] }`。
  - `crates/gloss-doc/`（全 Crate 升级为 `#![forbid(unsafe_code)]`）：
    - 删除 `src/pdfium_ffi.rs`（彻底消除全部 22 处 `unsafe` FFI 代码）。
    - `Cargo.toml`、`src/lib.rs`、`src/error.rs`：移除 `libloading`、`pdfium_ffi`、`PdfiumUnavailable`，导出 `HayroBackend`。
    - `src/backend.rs`：基于 `std::fs::read` + `hayro::hayro_syntax::Pdf::new` + `hayro::render`（白底 + 缩放夹紧 + 最大边 `4096 px` 防 OOM + `take_rgba8(ImageAlphaType::Alpha)`）实现 `HayroBackend`；`pages.is_empty()` 严格返回 `DocError::InvalidPdf`；通过 `hayro_interpret::interpret_page` 实现 `TextExtractionDevice` 提取归一化 `CharBox`。
    - `src/worker.rs`：`DocResponse::DocumentOpened` 附带 `page_metrics: Vec<PageMetrics>`，并在 `handle_open_document` 层再次防御性拦截 `page_count == 0`。
    - `tests/doc_pipeline.rs`：升级为全目录零 `unsafe` 审计测试，新增 0 页/损坏 PDF 拒绝测试。
  - `crates/gloss-ui/`：
    - `src/view_model.rs`：新增 `active_page_size_pt: Option<[f32; 2]>`、`fit_to_width: bool`、`UiIntent::SetFitToWidth`、`UiIntent::RequestRenderScale`、`READER_HORIZONTAL_MARGIN_PT = 24.0` 与 `compute_reader_page_layout(...)`。
    - `src/reader_pane.rs`：默认启用 Fit-to-Width（可用宽度减左右各 24pt 留白 × 真实宽高比，水平居中）+ `pixels_per_point()` 高 DPI 渲染倍率计算 + 80ms 分栏拖动防抖重渲染（期间平滑拉伸旧纹理零闪烁）+ 底部微胶囊 `适宽` 切换按钮。
    - `src/shortcuts.rs` & `src/lib.rs` & `src/command_palette.rs`：`Cmd/Ctrl + 0` 重置缩放并恢复 `SetFitToWidth(true)`，导出布局辅助函数。
  - `apps/gloss-app/`：
    - `src/controller.rs`：缓存 `doc_page_metrics`、默认 `fit_to_width = true`、追踪 `render_scale`、防御性拒绝 `page_count == 0` 注册、响应 `SetFitToWidth` / `RequestRenderScale`。
    - `src/app.rs`：平滑上传纹理（匹配 `(doc_id, page_idx)` 而不因缩放过渡丢帧闪烁）。
  - `.github/workflows/release-windows.yml`：移除 `pdfium.dll` 下载打包步骤，产出 100% 纯 Rust 零 DLL 的 Windows 便携包与单文件可执行程序。
- **数据模型 / SQLite Schema 变更**：
  - 无。
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [x] 是（已同步更新头部架构路线、目录结构、`gloss-doc` Worker 线程图与 FMEA 表格）
  - [ ] 否

## 3. 行为与状态变化（Before vs. After）
- **变更前**：`gloss-doc` 含 22 处 `unsafe` PDFium FFI 代码并在缺库时回退到简易正则解析器，导致现代压缩 PDF 解析出 `page_count == 0` 触发 `invalid page index 0`；左侧 PDF 直接按像素尺寸绘制，在高 DPI 屏幕上偏小且拖动分栏不重适配。
- **变更后**：全 Workspace 6 个 Crate 全部启用 `#![forbid(unsafe_code)]`（零 `unsafe`、零外部 DLL）；`hayro` 精准解析真实页数与每页原始 pt 宽高，0 页或损坏 PDF 严格报错拦截；左侧文档视图默认高 DPI Fit-to-Width 自适应，拖动中间分栏分割线自动无闪烁重适配。

## 4. 验证记录（Verification）
- [x] `cargo fmt --all -- --check`（本地 & Windows CI 通过）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（本地 & Windows CI 零警告通过）
- [x] `cargo test --workspace`（本地 & Windows CI 全部通过：**79 passed, 0 failed, 0 ignored**）
  - `gloss-core`：13 passed
  - `gloss-storage`：10 passed（2 unit + 8 integration）
  - `gloss-doc`：16 passed（13 unit + 3 integration，含零 `unsafe` 审计与 0 页/损坏 PDF 拒绝测试）
  - `gloss-graph`：13 passed
  - `gloss-ui`：19 passed（含 Fit-to-Width 24pt 留白/高 DPI 缩放单测与分栏拖动重适配测试）
  - `gloss-app`：8 passed（6 unit + 2 E2E integration，含 0 页 PDF 拒绝注册与 `RequestRenderScale` 测试）
- **安全与边界审计**：
  - `rg -n "unsafe" crates/ apps/` 确认全库 6 个 Crate 仅存在 `#![forbid(unsafe_code)]` 与测试名，零 `unsafe` 块。
  - `git diff --name-only 3324646..HEAD -- crates/gloss-core crates/gloss-storage crates/gloss-graph` 为空（0 行改动）。
- **Windows 自动构建与 Releases 验证**：
  - **Workflow Run**：https://github.com/shouchengcheng/glossgraph/actions/runs/48498698766 （`windows-latest` / `x86_64-pc-windows-msvc`，耗时 `7m12s`，全步骤通过）
  - **Published Release**：https://github.com/shouchengcheng/glossgraph/releases/tag/latest （Tag: `latest`，基于提交 `05efaf6`）
  - **产物**：`glossgraph-windows-x86_64.zip`（`10,423,152` bytes，纯 Rust 零 DLL）、`gloss-app-windows-x86_64.exe`（`24,143,872` bytes）、`SHA256SUMS.txt`（`193` bytes）。

## 5. 回溯与回滚指引（Rollback）
本次变更零数据库 Schema 变更。如需回滚，执行 `git revert 05efaf6` 即可恢复至前一基线，本地 SQLite 数据库与历史摘录锚点完全兼容不受影响。
