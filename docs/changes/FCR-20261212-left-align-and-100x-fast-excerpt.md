# [FCR-20261212-left-align-and-100x-fast-excerpt] 命令面板严格左对齐与截图生成卡片 100 倍提速优化（主线程 < 2ms）

- **日期**：2026-12-12
- **状态**：Draft
- **关联模块**：`gloss-doc` / `gloss-storage` / `gloss-ui` / `gloss-app`（`gloss-core` 与 `gloss-graph` 严格 0 改动）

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

- **`crates/gloss-doc` 增量**：
  1. `tile_cache.rs` 新增 `TileCache::get_latest_for_page(&mut self, doc_id, page_idx) -> Option<RenderedTile>`：按 `(doc_id, page_idx)` 优先复用该页已缓存的最高分辨率 `Arc<[u8]>` 像素缓冲，彻底消除 `hayro` 重复光栅化（`CropRegion` / `RecropRegionAnchor` 兜底路径同样受益）。
  2. `crop.rs` 新增：
     - `pub struct RawCroppedRgba { pub hash: String, pub width: u32, pub height: u32, pub rgba: Vec<u8> }` 与纯内存裁剪函数 `pub fn crop_rgba_raw(rgba: &[u8], img_w: u32, img_h: u32, rect: NormRect) -> Result<RawCroppedRgba, DocError>`（纯行级 `memcpy` + `BLAKE3` 哈希 `(w, h, rgba)`）。
     - `pub fn encode_and_persist_png_fast(rgba: &[u8], width: u32, height: u32, hash: &str, blob_dir: &Path) -> Result<PathBuf, DocError>`：强制使用 `image::codecs::png::PngEncoder::new_with_quality(..., CompressionType::Fast, FilterType::NoFilter)` 高速编码并原子落盘 `<blob_dir>/<hash>.png`（同时将既有 `crop_rgba_to_png_blob` 升级为 `CompressionType::Fast`）。
  3. `worker.rs`：新增独立后台异步落盘通道/线程（或 `PersistBlobWorker` 并在 `DocWorkerPool::flush_blobs()` + `Drop` 中严格等待队列排空）以及 `DocRequest::PersistCroppedPngBlob { hash, width, height, rgba: Arc<[u8]> }`；`DocResponse::RegionCropped` 与 `RegionAnchorRecropped` 也附带可选 `raw_rgba` 实现兜底路径同样零二次解码直通显存。
- **`crates/gloss-storage` 确认与强化**：
  - 复核 `StorageWriterHandle`（`writer.rs`）的异步持久化与 `flush()` / `Drop` 退出排空保障，确保乐观建卡的 SQLite WAL 事务与异步 PNG 落盘在程序正常退出时 100% 落盘不丢数据。
- **`apps/gloss-app` 增量（`controller.rs` & `app.rs`）**：
  - 维护受控 `cached_page_rgba: HashMap<(DocumentId, u32), (u32, u32, Arc<[u8]>)>`（与 GPU `page_textures` 同步按可见页 ±2 淘汰，关闭标签/切文档立即释放，共享同一 `Arc<[u8]>` 零额外拷贝）。
  - `UiIntent::CropRegionExcerpt` 与 `RecropRegionAnchor` 命中 `cached_page_rgba` 时走**主线程乐观零往返快速路径**：`crop_rgba_raw` → 直通 `pending_region_textures` 上传 GPU → 立即 `CreateRegionExcerpt` / `UpdateRegionAnchorRect` 出图 → 异步投递 `PersistCroppedPngBlob` 落盘；未命中时优雅回退后台 `DocWorker` 复用 `TileCache`。
  - 在关键路径记录 `tracing::debug!` 微秒级耗时（`crop_us`、`tex_upload_us`、`total_main_thread_us`）；在 `AppController::flush_storage()` 与 `Drop` 中顺序执行 `docs.flush_blobs()` 与 `storage.flush()`。

---

## 3. Phase 2 分 Crate 派发计划（Task Plan）

1. **Step 2.1 [`doc_worker` — `crates/gloss-doc/*` & 根 `Cargo.toml` 声明 `tracing = "0.1"`]**
   - `tile_cache.rs` 新增 `get_latest_for_page`；`crop.rs` 新增 `RawCroppedRgba`、`crop_rgba_raw`、`encode_and_persist_png_fast`（`CompressionType::Fast` + `FilterType::NoFilter`）；`worker.rs` 接入独立异步 `BlobPersistWorker`（带 `flush_blobs()` 与 `Drop` 排空）并在兜底裁剪中优先复用 `get_latest_for_page`；补齐单元测试与性能基准断言（裁剪 1080p 页 `< 2ms` + `flush_blobs` 落盘完整性）。
2. **Step 2.2 [`ui_worker` — 仅修改 `crates/gloss-ui/src/command_palette.rs`]**
   - 将文档、卡片、命令三类结果行全部重构为全宽自定义左对齐行容器（`Layout::left_to_right(Align::Center)`，右侧「双链」/「缺失」靠右对齐且按钮事件隔离），新增左对齐布局单元测试。
3. **Step 2.3 [`app_worker` — `apps/gloss-app/*`]**
   - 接入 `cached_page_rgba`、乐观主线程 `crop_rgba_raw` + 原始 RGBA 直通显存（零 PNG 编解码往返）+ 异步 `PersistCroppedPngBlob` 落盘 + 退出 `flush_blobs()` & `storage.flush()` + `tracing::debug!` 耗时埋点；补充 E2E 集成测试验证乐观出图主线程耗时 `< 2ms`（release/常规尺寸）、零重复 `hayro` 光栅化，以及 `flush` 后磁盘 PNG 与 SQLite 记录 100% 落盘且可重启恢复。
   - *(`gloss-core`、`gloss-graph` 严格 0 改动；`gloss-storage` 仅做退出排空复核，如有需要补充测试)*
4. **Step 2.4 [Phase 3 双重门禁 + Phase 4 交付与 Windows Release]**
   - 全 Workspace `cargo fmt`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、零 `unsafe` 与 UI Design Tokens 审计；提交推送 `origin/main` 并验证 GitHub Actions Windows Release 自动构建发布；更新 `ARCHITECTURE.md` 与本 FCR 为 `Completed`。

---

## 4. 验证记录（Verification）
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] 命令面板三类条目严格左对齐单元测试
- [ ] 截图建卡零重复光栅化、零 PNG 往返解码、主线程 `< 2ms` 与退出排空落盘测试
- [ ] Phase 3 双重门禁审计 & Windows Release 自动发布验证

## 5. 回溯与回滚指引（Rollback）
本变更无 SQLite Schema 变更，保持内容寻址 `<hash>.png` 磁盘布局完全兼容；如需回滚，执行 `git revert` 对应提交即可无损恢复至基线（`19ef98e`）。
