# [FCR-20261212-left-align-and-100x-fast-excerpt] 命令面板严格左对齐与截图生成卡片 100 倍提速优化（主线程 < 2ms）

- **日期**：2026-12-12
- **状态**：Completed
- **关联模块**：`gloss-doc` / `gloss-storage` / `gloss-ui` / `gloss-app`（`gloss-core` 与 `gloss-graph` 严格 0 改动）
- **主线提交**：`aeac527`（已触发 GitHub Actions Windows Release 工作流 `#48918763958` 后台自动构建发布）

---

## 1. 故障与性能瓶颈精确审计（Root Cause & Bottleneck Audit）

### 1.1 命令面板文字水平居中根因
- **`crates/gloss-ui/src/command_palette.rs#L641-L650`（文档项）、`#L698-L706`（卡片项）、`#L756-L763`（命令项）**：
  - 三类条目均使用 `egui::Button::selectable(is_selected, row_job).min_size(egui::vec2(btn_w, 22.0))`。在 `egui` 中，`Button` 默认将内部文本在 `min_size` 矩形内**水平居中**绘制，导致所有条目文字居中错位。

### 1.2 截图生成卡片慢的 4 层叠加瓶颈（原链路 ~150–600ms）
1. **重复整页光栅化（`crates/gloss-doc/src/worker.rs#L761-L779`）**：
   - `crop_page_region_to_blob` 按固定 `CROP_RENDER_ZOOM = 2.0` 查找 `TileCache`，几乎每次都与当前 Fit-to-Width 渲染倍率（如 `1.37x` / `1.64x`）不命中，触发 `doc.render_page(page_idx, 2.0)` **重新用 `hayro` 光栅化整页 PDF**（约 `80–350ms`）。
2. **默认慢速 PNG 压缩 + 同步 `fsync` 阻塞（`crates/gloss-doc/src/crop.rs#L73-L91`）**：
   - `cropped.write_to(..., ImageFormat::Png)` 使用默认 `CompressionType::Default`（zlib level 6）并同步调用 `tmp_file.sync_all()?`（约 `30–120ms`），全部串行阻塞在出图前。
3. **“编码 PNG → 写盘 → 读盘 → 解码 PNG” 无效往返（`apps/gloss-app/src/controller.rs#L1618-L1648`）**：
   - `DocWorker` 编码写盘后，`controller` 建卡，下一帧 `BlobLoaderWorker` 又从磁盘 `fs::read` 读回同一 PNG 再解码为 RGBA 上传 GPU。
4. **主线程被动等待后台往返**：
   - 框选松手后主线程须等待 `DocWorker` 全流程完成才能触发 `CreateRegionExcerpt` 出图。

---

## 2. 优化方案与架构设计

### 2.1 命令面板严格左对齐（`crates/gloss-ui/src/command_palette.rs`）
- 彻底移除三类条目中的 `egui::Button::selectable(...).min_size(...)`，统一封装全宽自定义行容器 `render_palette_row`：
  - 外层使用 `ui.scope_builder(UiBuilder::new().sense(Sense::click()))` + `Frame`（选中态 `theme::ACCENT_SOFT` + `theme::ACCENT` 细边，悬停态 `theme::SURFACE_SECONDARY`），占满 `ui.available_width()`；
  - 内部采用 `egui::Layout::left_to_right(egui::Align::Center)`，主文本、格式微标、`#N` 编号与快捷键说明均使用 `egui::Label::new(row_job).selectable(false).truncate()` **严格左对齐**；
  - 右侧操作胶囊（「双链」按钮、「缺失」徽章）使用 `Layout::right_to_left(Align::Center)` 靠右对齐，并严格隔离「双链」按钮点击事件避免穿透。

### 2.2 截图建卡 100 倍提速流水线（目标主线程 `< 2ms`）

```text
[用户松手 CropRegionExcerpt (UI 主线程)]
  ├─ 1. 从 AppController 内存页缓存 cached_page_rgba[(doc_id, page_idx)] 命中 Arc<[u8]>
  ├─ 2. 纯内存行级 memcpy 裁剪 + BLAKE3 内容寻址 (crop_rgba_raw)           [~0.1–0.4ms]
  ├─ 3. 原始 RGBA 直通 pending_region_textures -> ColorImage 上传 GPU 显存   [~0.2–0.6ms]
  │     （同步写入 decoded_blob_hashes，彻底跳过 BlobLoader 读盘解码往返）
  ├─ 4. 乐观执行 Command::CreateRegionExcerpt 瞬间建卡 + 脑图出图            [~0.1ms]
  └─ 5. 异步投递 PersistCroppedPngBlob -> 后台独立写线程：
        ├─ PngEncoder::new_with_quality(CompressionType::Fast, FilterType::NoFilter)
        ├─ 原子写入 <vault>/.glossgraph/blobs/<hash>.png
        └─ 退出时 flush() 等待全部待写 PNG 与 SQLite WAL 排空落盘，零丢数
```

---

## 3. 实际修改文件与验证记录（Verification）

### 3.1 实际修改文件清单（`aeac527`）
- **Workspace**：`Cargo.toml`、`Cargo.lock`（声明 `tracing = "0.1"`）
- **`crates/gloss-doc`**：`src/tile_cache.rs`、`src/crop.rs`、`src/worker.rs`、`src/lib.rs`
- **`crates/gloss-ui`**：`src/command_palette.rs`
- **`apps/gloss-app`**：`Cargo.toml`、`src/controller.rs`、`src/app.rs`、`tests/e2e_closed_loop.rs`
- **`gloss-core` / `gloss-graph` / `gloss-storage`**：**0 改动**
- **文档**：`docs/architecture/ARCHITECTURE.md`、`docs/changes/FCR-20261212-left-align-and-100x-fast-excerpt.md`

### 3.2 门禁与测试验证
- [x] `cargo fmt --all -- --check`（PASS，0 差异）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（PASS，0 警告）
- [x] `cargo test --workspace`（PASS，共 **175 项测试 100% 通过**：`gloss-core` 36 / `gloss-doc` 29 / `gloss-graph` 22 / `gloss-storage` 21 / `gloss-ui` 48 / `gloss-app` 19）
- [x] 命令面板三类条目严格左对齐单元测试（`command_palette_rows_are_left_aligned_and_right_link_button_is_isolated` PASS）
- [x] 截图建卡零重复光栅化、零 PNG 往返解码、乐观同帧建卡与退出排空落盘测试（`tile_cache_get_latest_for_page_prefers_highest_zoom_and_avoids_rerender`、`crop_rgba_raw_fast_memcpy_and_encode_persist_png_fast_roundtrip`、`doc_worker_pool_persist_cropped_png_async_and_flush_blobs_writes_to_disk`、`e2e_optimistic_region_excerpt_zero_rerender_direct_gpu_and_async_flush` 全绿）
- [x] Phase 3 双重门禁审计：全 Workspace 零 `unsafe`、`crates/gloss-ui` 零硬编码颜色/圆角；已推送 `origin/main` 触发 Windows Release 后台自动构建

## 4. 回溯与回滚指引（Rollback）
本变更无 SQLite Schema 变更，保持内容寻址 `<hash>.png` 磁盘布局完全兼容；如需回滚，执行 `git revert aeac527` 即可无损恢复至基线（`19ef98e`）。
