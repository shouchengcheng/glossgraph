# [FCR-20261210-layout-overlap-hard-delete-and-docs] 脑图自适应包围盒排布、彻底删除同步清理截图资产与开源文档补全

- **日期**：2026-12-10
- **状态**：Completed
- **关联模块**：`gloss-core` / `gloss-graph` / `gloss-storage` / `gloss-ui` / `gloss-app` / 仓库根目录（`LICENSE`、`README.md`）
- **主线提交**：`92ce7b3`
- **Windows Release**：[GlossGraph Latest Windows Build (92ce7b3)](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)（CI Run `#48693275341`）

---

## 1. 问题根因定位与变更动机（Why & Root Cause Audit）

### 1.1 脑图自动排布同级卡片重叠根因
1. **`crates/gloss-graph/src/layout.rs`（L11–L39, L95–L175, L189–L260）**：
   - `LayoutConfig` 仅定义了全局硬编码固定尺寸 `node_width: 220.0`、`node_height: 72.0`；
   - `compute_forest_layout` 在 Pass 1–4 均按固定 `72pt` 计算每个节点的子树垂直带宽，按固定 `220pt` 计算跨层水平步进 `h_step`；当同级节点包含区域截图（渲染高度最高约 `250pt–296pt`）、多行折行摘录或下方展开的批注小框（额外增加约 `24pt–90pt`）时，真实渲染高度远超 `72pt`，导致同级截图卡片与划线卡片严重重叠。
   - `suggest_child_position` 同样基于固定 `config.node_height` 计算底部边界与碰撞检测，新插入同级节点时也会与高卡片重叠。
2. **`crates/gloss-ui/src/view_model.rs`（L1200–L1211）与 `crates/gloss-ui/src/mindmap_pane.rs`（L37, L1495–L1582）**：
   - `compute_mindmap_node_size(has_region_img)` 仅考虑截图尺寸且未区分 `custom_title: Option<String>` 隐藏状态、未计入文本摘录折行高度、也未计入节点下方展开态批注小框的高度。
3. **`apps/gloss-app/src/controller.rs`（L917–L927）**：
   - `UiIntent::AutoLayoutMindMap` 直接调用 `compute_forest_layout(..., &LayoutConfig::default())`，未传入各节点的真实包围盒；且在截图解码完成/重新裁剪、批注内容修改、切换全局或单卡批注显隐时未自动触发增量重排。

### 1.2 彻底删除卡片时数据库/磁盘残留截图根因
1. **`crates/gloss-storage/src/repository.rs`（L478–L481, L569–L572）**：
   - 虽然 `migrations.rs`（L103）已在建连时执行 `PRAGMA foreign_keys = ON;`，且 `apply_single_event` 执行了 `DELETE FROM cards WHERE id = ?1` 与 `DELETE FROM anchors WHERE id = ?1`，但 `StorageEngine` 未管理磁盘截图目录，事务提交后**从未删除** `<工作文件夹>/.glossgraph/blobs/<hash>.png`（及可能存在的 `assets/` 目录）中已失去引用的截图文件。
   - `DomainEvent::CardRemoved` 仅执行了单条 `DELETE FROM cards WHERE id = ?1`，未在同一事务内显式防御性清理关联的 `card_links`、`mindmap_nodes`、`card_anchors` 与孤儿 `anchors`。
2. **`apps/gloss-app/src/controller.rs`（L1063–L1066）**：
   - `UiIntent::DeleteCardPermanently` 仅派发核心命令，未清理 `self.decoded_blob_hashes` / `card_region_textures` 中的旧缓存与磁盘文件。

### 1.3 开源协议与项目文档缺失
- 仓库根目录尚未包含 `LICENSE`（MIT 2026）与 `README.md`。

---

## 2. 架构与接口契约设计（Before / After）

### 2.1 `crates/gloss-graph`：真实包围盒自适应森林排布
- 新增值类型 `NodeSize { pub width: f32, pub height: f32 }`（支持 `new(w, h)` 与安全下限钳制 `>= 1.0`）。
- 新增 `compute_forest_layout_with_sizes(snapshot, forest, config, node_sizes: &HashMap<MindMapNodeId, NodeSize>) -> Vec<(MindMapNodeId, f32, f32)>`：
  - **自底向上 Pass 1**：每个节点取自身真实高度 $h_i$（缺省回退 `config.node_height`），子树真实垂直跨度 $H_i = \max\left(h_i, \sum_{c \in \text{children}(i)} H_c + v_{\text{gap}} \cdot (\deg(i) - 1)\right)$，其中 `vertical_gap` 确保 $\ge 16.0\text{pt}$（默认 `24.0pt`）。
  - **自顶向下 Pass 2 & 居中 Pass 3**：按各子树真实垂直带宽分配 `band_top`，父节点按首尾子节点的真实中心对齐并钳制在 `[band_top, band_top + H_i - h_i]`，彻底杜绝同级卡片与跨子树重叠。
  - **动态列宽 Pass 4**：按每层最大真实宽度 $\max_{u \in \text{depth } d} w_u$ 累加列起始 X 坐标，防止宽截图卡片（`240pt+`）与子节点水平碰撞。
- 同步新增 `suggest_child_position_with_sizes(..., node_sizes, new_node_size)`；原有 `compute_forest_layout` 与 `suggest_child_position` 保留为空表委托封装以兼容既有调用。

### 2.2 `crates/gloss-ui` & `apps/gloss-app`：真实包围盒计算与自动增量重排
- 在 `crates/gloss-ui/src/view_model.rs` 中新增统一确定性函数：
  - `compute_mindmap_card_body_size(card: &Card, region_size_px: Option<[u32; 2]>) -> (f32, f32)`：精确综合计算是否有 `custom_title`、区域截图等比缩放高度（最大宽 `240pt`）、以及文字摘录折行高度。
  - `compute_mindmap_note_box_height(card: &Card, card_width: f32, note_visible: bool) -> f32`：与 `mindmap_pane.rs` 渲染完全一致的批注小框高度（隐藏或无批注时为 `0.0`）。
  - `compute_mindmap_node_total_size(card, region_size_px, note_visible) -> (f32, f32)`：返回含下方批注小框（若当前展开）在内的真实渲染包围盒 `(width, total_height)`。
- 扩展 `UiIntent::AutoLayoutMindMap` 携带真实节点尺寸映射与是否记录撤销栈标志：
  - `AutoLayoutMindMap { node_sizes: HashMap<MindMapNodeId, (f32, f32)>, record_undo: bool }`（手动点击自动排版 `record_undo = true`；截图尺寸就绪/批注内容或显隐变化触发的自动增量重排 `record_undo = false` 避免污染用户撤销栈）。
- 在 `crates/gloss-ui/src/mindmap_pane.rs` 中追踪每帧可见节点的 `(node_id -> (width, total_height))` 签名变化：当截图尺寸更新、批注内容修改、或全局/单卡批注显隐切换导致任意节点真实包围盒变化时，自动发出一次 `AutoLayoutMindMap { ..., record_undo: false }` 触发增量重排。

### 2.3 `crates/gloss-core` & `crates/gloss-storage`：彻底删除单事务级联 + 提交后同步清理磁盘截图
- **`crates/gloss-storage/src/repository.rs`**：
  - `StorageEngine` 支持关联可选磁盘资产目录 `blob_dirs: Vec<PathBuf>`（新增 `StorageEngine::open_with_blob_dirs(db_path, blob_dirs)`；`StorageEngine::open(db_path)` 自动探测同级 `blobs/` 与 `assets/` 目录）。
  - 每次 `apply_events_sync` 开头确认 `PRAGMA foreign_keys = ON;`，在 `BEGIN IMMEDIATE` 单事务内：
    - 处理 `DomainEvent::CardRemoved(card_id)` 时，显式级联删除 `card_links`（`source_id = ?1 OR target_id = ?1`）、`mindmap_nodes`（`card_id = ?1`）、`card_anchors`（`card_id = ?1`）与 `cards`（`id = ?1`）；
    - 处理 `DomainEvent::AnchorRemoved(anchor_id)` / `DomainEvent::DocumentRemoved(doc_id)` 时，先在事务内查询将被删除的 `kind = 'region'` 锚点 `payload_json` 中的 `image_blob_hash` 并记录到待清理集合，再执行删除；
    - 事务提交前检查待清理 `image_blob_hash` 是否仍被数据库中任意残余 `anchors` 行引用（引用计数为 0 的才标记为孤儿哈希）；
  - **事务提交（`tx.commit()?`）成功后**：遍历孤儿哈希列表，同步删除 `<工作文件夹>/.glossgraph/blobs/<hash>.png` 及 `<工作文件夹>/.glossgraph/assets/<hash>.png`（文件不存在时静默忽略，确保幂等）。
- **`crates/gloss-core/src/state.rs`**：
  - 复核 `handle_delete_card_permanently` 与 `DeleteCardPermanentlyUndo`，确认删除顺序与事件发射完整覆盖 `card_links`、`mindmap_nodes`、`cards` 与所有无其他引用的 `anchors`（主锚点 + 合并附带的 `extra_anchor_ids`）；若需要为静默增量重排新增 `Command::ApplyMindMapLayoutSilent`（或参数 `record_undo: bool`），在 `gloss-core` 中以最小增量落地。
- **`apps/gloss-app/src/controller.rs` & `app.rs`**：
  - 将 `data_dir.join("blobs")` 与 `data_dir.join("assets")` 传入 `StorageEngine::open_with_blob_dirs`，并在 `DeleteCardPermanently` 后同步清理内存中的 `decoded_blob_hashes`、`queued_blob_hashes` 与 `card_region_textures`。

### 2.4 开源协议与项目文档（仓库根目录）
- **`LICENSE`**：标准 MIT License（Copyright (c) 2026 GlossGraph Contributors）。
- **`README.md`**：准确呈现项目定位、Option B 纯 Rust 零外部 DLL 架构（`eframe/egui` + `wgpu` + `cosmic-text` + `hayro` + SQLite WAL，全 Workspace 零 `unsafe`）、核心功能闭环、明确 Non-Goals、Workspace 目录结构、Folder-First 工作区目录布局、核心快捷键速查表以及本地构建/测试/运行命令。

---

## 3. Phase 2 分 Crate 任务派发计划（Task Plan）

1. **Step 2.1 [`core_worker` — 仅修改 `crates/gloss-core/*`]**
   - 复核 `DeleteCardPermanently` 级联完整性（含合并后 `extra_anchor_ids` 的多截图锚点场景），并在 `Command::ApplyMindMapLayout` 中支持静默增量重排（不污染 Undo 栈）或补充单测验证。
2. **Step 2.2 [并行 Domain Workers]**
   - **`graph_worker`（仅修改 `crates/gloss-graph/*`）**：实现 `NodeSize`、`compute_forest_layout_with_sizes`、`suggest_child_position_with_sizes`（自底向上真实子树高度 + 动态列宽 + 最小垂直间距 `>= 16pt`），并新增混合截图卡片/文本卡片/展开批注卡片的零重叠单元测试。
   - **`storage_worker`（仅修改 `crates/gloss-storage/*`）**：实现 `PRAGMA foreign_keys = ON` 强校验、单事务显式级联删除、`tx.commit()` 后同步清理无引用磁盘截图文件（`blobs/` & `assets/`），并新增集成测试验证彻底删除后数据库截图锚点记录与磁盘 PNG 文件均彻底归零（同时验证被其他卡片共享引用时不会误删）。
3. **Step 2.3 [UI & App Workers]**
   - **`ui_worker`（仅修改 `crates/gloss-ui/*`）**：落地 `compute_mindmap_card_body_size` / `compute_mindmap_note_box_height` / `compute_mindmap_node_total_size`，使卡片渲染高度与排布包围盒完全一致；当截图尺寸更新、批注变更或批注显隐切换时触发增量重排，并补充单元测试。
   - **`app_worker`（仅修改 `apps/gloss-app/*`）**：接入 `compute_forest_layout_with_sizes` 与 `suggest_child_position_with_sizes`，绑定 `StorageEngine::open_with_blob_dirs` 与内存截图缓存淘汰，补充 E2E 集成测试验证自适应零重叠排布与彻底删除磁盘截图归零。
4. **Step 2.4 [根目录文档]**
   - 创建根目录 `LICENSE`（MIT 2026）与 `README.md`。
5. **Step 2.5 [Phase 3 双重门禁 + Phase 4 交付与 Windows Release]**
   - 全 Workspace `cargo fmt`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、零 `unsafe` 与 Design Tokens 审计；提交推送 `origin/main` 并验证 GitHub Actions Windows Release 自动构建发布；更新 `ARCHITECTURE.md` 与本 FCR 为 `Completed`。

---

## 4. 实际修改文件与验证记录（Verification）

### 4.1 实际修改文件清单（`92ce7b3`）
- **`crates/gloss-core`**：`src/command.rs`、`src/state.rs`
- **`crates/gloss-graph`**：`src/layout.rs`、`src/lib.rs`
- **`crates/gloss-storage`**：`src/repository.rs`、`tests/storage_integration.rs`
- **`crates/gloss-ui`**：`src/view_model.rs`、`src/mindmap_pane.rs`、`src/lib.rs`
- **`apps/gloss-app`**：`src/controller.rs`、`src/app.rs`、`tests/e2e_closed_loop.rs`
- **仓库根目录**：`LICENSE`（新增，MIT 2026）、`README.md`（新增）
- **`docs`**：`docs/architecture/ARCHITECTURE.md`、`docs/changes/FCR-20261210-layout-overlap-hard-delete-and-docs.md`

### 4.2 门禁与发布验证
- [x] `cargo fmt --all -- --check`（PASS，0 差异）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（PASS，0 警告）
- [x] `cargo test --workspace`（PASS，共 **129 项测试 100% 通过**：`gloss-core` 26 / `gloss-doc` 19 / `gloss-graph` 20 / `gloss-storage` 18 / `gloss-ui` 31 / `gloss-app` 15）
- [x] 脑图混合截图/文本/批注卡片自动排布零重叠测试（`compute_forest_layout_with_sizes_mixed_cards_zero_overlap_and_dynamic_columns`、`suggest_child_position_with_sizes_clears_tall_screenshot_sibling_and_wide_parent`、`automatic_incremental_relayout_emits_real_sizes_on_note_toggle_and_region_texture_arrival`、`e2e_adaptive_mindmap_layout_prevents_overlap_and_silent_relayout_preserves_undo` 全绿）
- [x] 彻底删除卡片后数据库截图记录与磁盘 PNG 文件彻底归零测试（`hard_delete_card_clears_db_region_anchors_and_deletes_disk_blob_files`、`hard_delete_card_preserves_shared_region_blob_file_when_referenced_by_another_card`、`e2e_delete_card_permanently_clears_db_region_anchor_and_disk_png_blob` 全绿）
- [x] Phase 3 双重门禁审计（全 Workspace 零 `unsafe`、`crates/gloss-ui` 零硬编码颜色/圆角）& Windows Release 自动发布验证：CI Run `#48693275341` 全绿（含 Windows 测试），已发布 `gloss-app-windows-x86_64.exe`、`glossgraph-windows-x86_64.zip`、`SHA256SUMS.txt` 至 [`latest` Release](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)

## 5. 回溯与回滚指引（Rollback）
本变更不涉及破坏性 SQLite Schema 版本变更；若需回滚，执行 `git revert 92ce7b3` 即可无损恢复至基线（`f0c884b`）。
