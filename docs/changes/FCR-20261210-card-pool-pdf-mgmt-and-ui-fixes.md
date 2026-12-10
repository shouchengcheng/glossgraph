# [FCR-20261210-card-pool-pdf-mgmt-and-ui-fixes] 卡片库彻底删除、PDF 框选调整、脑图截图渲染、浮层防裁切与文档库管理

- **日期**：2026-12-10
- **状态**：Completed
- **关联模块**：`gloss-core` / `gloss-storage` / `gloss-doc` / `gloss-graph` / `gloss-ui` / `gloss-app`

---

## 1. 变更摘要与动机（Why）
基于真实桌面端交互实测，本次迭代集中解决 7 项高频体验与功能闭环痛点，严守 `AGENTS.md` 分层红线、全 Workspace 零 `unsafe`、100% 简体中文界面与 Apple HIG 极简人体工程学标准：
1. **脑图节点内实时渲染截图预览**：关联区域截图的脑图节点直接在卡片内等比渲染截图缩略图（最大宽 `240pt`），GPU 纹理按 `card_id` 缓存，零逐帧重复解码。
2. **侧边栏「卡片列表」标签页与彻底删除**：侧边栏分为「卡片详情」与「卡片列表」（支持 `全部` / `未在脑图中` 筛选）；明确区分「移出脑图」（保留卡片与 PDF 蓝框，可再次加入脑图）与「彻底删除」（单事务级联清理节点、卡片、PDF 锚点、双链，并支持 `Ctrl/Cmd + Z` 原子撤销）。
3. **PDF 截图框范围调整与颜色修改**：选中 PDF 截图框显示 8 个角点/边缘拖拽控制柄，实时调整归一化 `norm_rect`，松手后后台异步重裁截图并刷新脑图与详情预览；提供 5 组低饱和语义色就地浮层，PDF 边框色与脑图卡片色双向实时同步。
4. **脑图拖拽调整兄弟顺序与父子挂载**：直接拖拽节点时，悬停目标上/下边缘显示水平插入指示线（调整同级 `order_index`）、悬停目标中心高亮外框（挂载为子节点，严格防环校验）、拖至空白区释放可脱离父节点成为独立根节点。
5. **全量浮层防裁切与命令面板竖线修复**：引入统一视口边界钳制 `clamp_to_viewport(rect, viewport, margin = 12.0)`，彻底修复底部页码/缩放导航条及各类浮层越界截断问题；修复命令面板异常竖线绘制问题。
6. **快捷键与功能说明速查面板**：顶栏右侧新增极简 `?` 按钮，绑定 `F1` / `Shift + ?` 呼出分组中文速查浮层，`Esc` 关闭。
7. **MarginNote 式 PDF 文档库管理与删除**：顶部文档下拉菜单新增「文档库管理…」入口，展示全部已导入 PDF 的文件名、页数、关联卡片数与路径状态；删除 PDF 时确认浮层明确告知级联清理的摘录/卡片数量并声明“不会删除电脑本地原始 PDF 文件”，确认后单事务清理数据库与瓦片缓存并自动切换/清空文档视图。

---

## 2. 数据模型增量与架构影响（Impact）

### 2.1 `crates/gloss-core`（`#![forbid(unsafe_code)]`，零 UI/DB/IO 依赖）
- **模型增量（`src/model.rs`）**：
  - `AnchorPayload::Region` 增加向后兼容字段 `#[serde(default)] pub color: Option<AnnotationColor>`（默认 `None` 时 UI 使用主题强调色）。
- **命令与事件增量（`src/command.rs` & `src/state.rs`）**：
  - `Command::DeleteCardPermanently { card_id: CardId }`：单步原子 Undo/Redo；级联移除引用该卡片的全部 `MindMapNode`（先重挂存活子节点保持 FK 安全）、所有关联 `CardLink`、`Card` 本身，以及仅归属该卡片的全部 `Anchor`（含 `anchor_id` 与 `extra_anchor_ids`）。
  - `Command::UpdateRegionAnchorRect { anchor_id: AnchorId, norm_rect: NormRect, image_blob_hash: String, now_ms: i64 }`：单步原子 Undo/Redo；校验 `norm_rect` 与 `image_blob_hash`，更新区域锚点几何与截图哈希，发出 `DomainEvent::AnchorUpdated(Anchor)`。
  - `Command::RemoveDocument { doc_id: DocumentId }`：单事务级联清理该文档的所有 `Anchor`、纯属该文档的 `Card`（对于合并了多篇文档锚点的卡片仅移除归属该文档的锚点引用）、关联 `MindMapNode` 与 `CardLink`，最后移除 `Document` 并发出 `DomainEvent::DocumentRemoved(DocumentId)`（清空涉及该文档的 Undo 历史以防悬空恢复）。
  - `Command::SetCardsColor` 增强：除更新 `AnchorPayload::Text` 外，同步更新绑定 `AnchorPayload::Region { color: Some(color), .. }` 并发出 `DomainEvent::AnchorUpdated(Anchor)`。
  - `Command::ReparentMindMapNode` 增强：在校验防环后，对目标父级下的同级兄弟节点按目标插入位重排连续 `order_index`（发出 `MindMapNodeUpdated` 并原子入 Undo 栈），确保拖拽排序持久化稳定。
  - `DomainEvent::DocumentRemoved(DocumentId)`：新增文档删除事件。

### 2.2 `crates/gloss-storage`（`#![forbid(unsafe_code)]`）
- 无需升级 SQLite Schema 版本（沿用 Schema v2：`AnchorPayload::Region.color` 序列化在 `anchors.payload_json` 中向后兼容，`documents` 表已配置外键级联）。
- `repository.rs`：`apply_events_sync` 新增处理 `DomainEvent::DocumentRemoved(doc_id)`（`DELETE FROM documents WHERE id = ?1`），并在单事务内按 FK 安全顺序应用 `DeleteCardPermanently` 与 `RemoveDocument` 产生的全部事件。

### 2.3 `crates/gloss-doc`（`#![forbid(unsafe_code)]`）
- `worker.rs`：
  - 新增 `DocRequest::RecropRegionAnchor { doc_id: DocumentId, page_idx: u32, anchor_id: AnchorId, norm_rect: NormRect, now_ms: i64 }` 与 `DocResponse::RegionAnchorRecropped { anchor_id: AnchorId, norm_rect: NormRect, blob_hash: String, now_ms: i64 }`，复用后台有界队列与 `crop_rgba_to_png_blob` 异步重裁。
  - 新增 `DocRequest::CloseDocument { doc_id: DocumentId }`：从 `open_docs` 卸载文档句柄并调用 `tile_cache.invalidate_doc(doc_id)` 立即释放 LRU 缓存内存。

### 2.4 `crates/gloss-graph`（`#![forbid(unsafe_code)]`）
- `forest.rs`：新增 `SiblingOrderInsert { Before(MindMapNodeId), After(MindMapNodeId) }` 与 `target_order_index_for_sibling(...)` 辅助方法，配合 `ForestIndex::would_create_cycle` 为拖拽插槽排序与父子挂载提供确定性防环校验与插入索引计算。

### 2.5 `crates/gloss-ui` & `apps/gloss-app`（`#![forbid(unsafe_code)]`，100% 简体中文，Apple HIG）
- **统一视口边界钳制（`crates/gloss-ui/src/view_model.rs`）**：
  - 定义 `pub const VIEWPORT_CLAMP_MARGIN: f32 = 12.0;` 与纯函数：
    ```rust
    pub fn clamp_to_viewport(rect: egui::Rect, viewport: egui::Rect, margin: f32) -> egui::Rect
    ```
  - 逻辑：先构造安全区 `safe = viewport.shrink(margin)`（若视口极窄则退化为 `viewport`）；若 `rect` 宽高超过 `safe` 则按安全区夹紧尺寸，再将 `min.x`/`min.y` 钳制至 `[safe.min.x, safe.max.x - width]` 与 `[safe.min.y, safe.max.y - height]`，确保任何浮层/胶囊绝不被窗口或面板边缘裁切。
  - 统一接入至：PDF 底部页码/缩放胶囊、PDF 选区浮层、PDF 截图框色板浮层、脑图节点微胶囊、脑图多选批处理胶囊、脑图右下角胶囊、命令面板、快捷键速查面板、文档库管理浮层、Toast。
- **命令面板异常竖线修复（`crates/gloss-ui/src/command_palette.rs`）**：
  - 将面板内容显式包裹在 `ui.vertical(|ui| { ... })` 中，并使用显式水平细线 `egui::Separator::default().horizontal()`，消除水平上下文中 `ui.separator()` 绘制异常竖线的缺陷。
- **脑图节点内实时截图预览（`crates/gloss-ui/src/mindmap_pane.rs` & `apps/gloss-app/src/app.rs`）**：
  - `UiViewModel` 新增 `pub card_region_textures: &'a HashMap<CardId, RegionTextureView>`（以及每篇文档路径是否有效的只读映射 `doc_path_exists: &'a HashMap<DocumentId, bool>`）。
  - `GlossDesktopApp` 维护 `card_region_tex_cache: HashMap<CardId, (String, egui::TextureHandle)>`（按 `card_id` 缓存，且比对 `blob_hash` 变化自动失效重解码），后台 `BlobLoaderWorker` 批量异步解码可见区域截图卡片，UI 线程零阻塞、零每帧重复解码。
  - 节点内按等比缩放渲染截图预览（最大宽度 `240pt`，遵循 `theme::RADIUS_SM` 与 `theme::SPACE_SM` 内边距），节点高度随截图等比自适应。
- **侧边栏「卡片列表」与彻底删除（`crates/gloss-ui/src/inspector_pane.rs`）**：
  - 侧边栏顶部新增轻量分段标签：**「卡片详情」** | **「卡片列表」**；「卡片列表」支持 `全部` / `未在脑图中` 筛选，卡片条目提供 `加入脑图`（未入图时）与 `彻底删除`（触发 `DeleteCardPermanently`，附带可点击“撤销”的非阻塞中文 Toast）。
- **PDF 截图框 8 控制柄缩放 + 5 色语义同步（`crates/gloss-ui/src/reader_pane.rs`）**：
  - 选中区域截图锚点时绘制 8 个控制柄（四角 + 四边中点），拖拽时实时更新局部预览矩形，松手后发出 `UiIntent::RecropRegionAnchor`；附近弹出受 `clamp_to_viewport` 钳制的 5 色语义浮层，点击色点触发 `SetCardsColor` 双向同步 PDF 边框与脑图卡片颜色。
- **脑图拖拽排序/挂载/脱离（`crates/gloss-ui/src/mindmap_pane.rs`）**：
  - 普通左键拖拽节点时：悬停目标节点上 25%/下 25% 显示水平插入指示线（同级重排）、悬停中间 50% 高亮外框（挂载为子节点，带防环校验，环路时显示禁用提示）、拖至空白处释放时若为子节点且拖离父节点超过阈值或拖入脱离区则脱离为独立根节点（非 `Shift` 合并、非 `Alt` 建链）。
- **快捷键与功能说明面板（`crates/gloss-ui/src/help_overlay.rs` & `lib.rs` & `shortcuts.rs`）**：
  - 顶栏右侧增加极简 `?` 按钮，绑定 `F1` / `Shift + ?` 打开居中中文速查面板（分组展示全部键鼠操作与快捷键），`Esc` 关闭。
- **PDF 文档库管理与删除（`crates/gloss-ui/src/doc_library.rs` & `lib.rs` & `apps/gloss-app/src/controller.rs`）**：
  - 顶部文档下拉菜单新增「文档库管理…」入口，弹窗列表展示每篇 PDF 的文件名、页数、关联卡片数、路径状态（`正常` / `路径失效` + `重定位`）与 `删除` 按钮。
  - 点击 `删除` 展示带统计数据的确认视图（“将同时清理 X 条摘录与 Y 张关联卡片，不会删除电脑本地原始 PDF 文件”），确认后单事务删除数据库记录、关闭 `DocWorkerPool` 文档句柄并淘汰瓦片缓存，自动切换至剩余首篇文档或清空视图。

---

## 3. 验证记录（Verification）
- [x] `cargo fmt --all -- --check`（本地 & Windows CI 通过）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（本地 & Windows CI 零警告通过）
- [x] `cargo test --workspace`（本地 & Windows CI 全部通过：**109 passed, 0 failed, 0 ignored**）
- [x] Phase 3 双重门禁审计（全库零 `unsafe`、`crates/gloss-ui` 零硬编码色/圆角、零主线程阻塞 I/O）
- **各 Crate 测试结果**：
  1. `gloss-core`（23 passed）：覆盖 `DeleteCardPermanently`、`UpdateRegionAnchorRect`、`SetCardsColor` 区域同步、`ReparentMindMapNode` 连续 `order_index` 重排、`RemoveDocument`（含跨文档合并卡片保护与影响计数）及全部原子 Undo/Redo。
  2. `gloss-storage`（14 passed：3 unit + 11 integration）：覆盖单事务 `DeleteCardPermanently` + `Undo`/`Redo`、`UpdateRegionAnchorRect`、`RemoveDocument` 落盘与重启恢复一致性。
  3. `gloss-doc`（17 passed：14 unit + 3 integration）：覆盖 `RecropRegionAnchor` 异步重裁新哈希与 `CloseDocument` 卸载句柄并清零对应文档 LRU 瓦片缓存。
  4. `gloss-graph`（17 passed）：覆盖 `SiblingInsertSlot` 兄弟插入索引计算与防环校验。
  5. `gloss-ui`（28 passed）：覆盖 `clamp_to_viewport` 四边及超限视口钳制、8 控制柄拖拽几何、脑图拖拽上/中/下热区判定、`compute_mindmap_node_size` 240pt 限宽等比计算、帮助速查面板与文档库管理无头渲染及 `Esc` 退出。
  6. `gloss-app`（10 passed：6 unit + 4 E2E integration）：覆盖按 `card_id` 缓存 GPU 纹理、区域重裁刷新哈希、卡片彻底删除+撤销、拖拽排序持久化与删除 PDF 级联清理并自动切换文档（本地原 PDF 文件完好）。
- **Windows 自动构建与 Releases 验证**：
  - **Workflow Run**：https://github.com/shouchengcheng/glossgraph/actions/runs/48517738736 （`windows-latest` / `x86_64-pc-windows-msvc`，耗时 `2m54s`，全步骤通过）
  - **Published Release**：https://github.com/shouchengcheng/glossgraph/releases/tag/latest （Tag: `latest`，基于提交 `7e5f4a4`）
  - **产物**：`glossgraph-windows-x86_64.zip`（`10,605,292` bytes，纯 Rust 零 DLL）、`gloss-app-windows-x86_64.exe`（`24,656,384` bytes）、`SHA256SUMS.txt`（`193` bytes）。

## 4. 回溯与回滚指引（Rollback）
本次变更零 SQLite Schema 版本升级（沿用 Schema v2，`Region.color` 向后兼容）。如需回滚，直接 `git revert` 对应提交即可无损恢复至前一基线（`d5ee490`）。
