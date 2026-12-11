# [FCR-20261210-lazy-pdf-tabs-infinite-canvas-fuzzy] 修复显示截断、PDF 严格 Lazy 加载、顶部文档标签栏、无限脑图画布、Ctrl+K 模糊搜索与「定位脑图」全链路打通

- **日期**：2026-12-10
- **状态**：Completed
- **关联模块**：`gloss-core` / `gloss-storage` / `gloss-doc` / `gloss-graph` / `gloss-ui` / `gloss-app`
- **主线提交**：`c71894e`
- **Windows Release**：[GlossGraph Latest Windows Build (c71894e)](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)（CI Run `#48750877448`）

---

## 1. 故障根因精确审计（Root Cause Audit）

### 1.1 界面显示不全与左边缘裁切
1. **`Ctrl+K` 命令面板底部裁切**（`crates/gloss-ui/src/command_palette.rs#L279-L326`）：
   - `est_h` 固定回退 `360.0`，`max_scroll_h` 硬编码 `.clamp(120.0, 320.0)`，未按实际结果条数动态计算面板高度，且未按视口高度 `60%` 上限约束，导致紧凑窗口或结果增多时底部列表被裁切。
2. **左侧文档（TXT/MD/PDF）左边缘裁切**（`crates/gloss-ui/src/reader_pane.rs#L803-L833`）：
   - 阅读区仅使用 `egui::ScrollArea::vertical()`（无横向滚动），当放大或窄分栏下 `doc_layout.max_width + 2 * margin > pane_rect.width()` 时，页面宽于面板且缺乏安全左留白钳制，造成正文左边缘溢出裁切。

### 1.2 文件夹扫描阻塞渲染（非 Lazy 加载）
- **`apps/gloss-app/src/controller.rs#L1692-L1711`**：
  - `DocResponse::VaultFolderScanned` 遍历文件夹内所有新发现文档时，**立即循环提交 `DocRequest::OpenDocument`**；当文件夹内存在多份大 PDF 时，后台 `DocWorker` 队列（`cap=16`）被全量文件解析占满，导致当前打开文档的 `RenderPage` 长时间阻塞排队（“半天渲染中”）。

### 1.3 PDF 摘录框「定位脑图」点击无反应（双重根因）
1. **浮层事件被底层空白单击吞噬**（`crates/gloss-ui/src/reader_pane.rs#L1097-L1100` & `#L1131-L1183`）：
   - `response.clicked()`（`L1097`）与空白处单击清空逻辑（`L1131-L1147`）均在 `render_selected_region_popover`（`L1174`）**之前**执行；点击浮层内「定位脑图」按钮时，若指针落在页面区域内，底层先清空了 `local.selected_anchor_id`，导致浮层当帧未渲染或按钮回调被吞噬。
2. **定位链路未驱动画布相机与状态自愈**（`crates/gloss-ui/src/reader_pane.rs#L273-L282`、`apps/gloss-app/src/controller.rs#L831-L843` & `#L1101-L1102`）：
   - 「定位脑图」仅发送 `ExpandMindMapPath` + `SelectMindMapNode`，而 `controller.rs` 处理这两条 Intent 时**未设置 `self.focus_mindmap_node_request = Some(node_id)`**，且未自动退出其他分支的专注模式（Hoist）、未自动将过小缩放（`< 0.8`）恢复至 `1.0`、未触发节点脉冲高亮；
   - 当卡片已被“移出脑图”（`mapped_node_id == None`）时，缺少非阻塞 Toast 提示与侧边栏卡片列表定位兜底。

---

## 2. 核心架构与功能设计

### 2.1 修复界面显示不全与左边缘裁切（`gloss-ui`）
- **命令面板动态高度（`command_palette.rs`）**：
  - 按当前可见分组标题数与结果条数动态计算目标列表高度，面板总高严格上限 `viewport.height() * 0.60`，超出时内部 `ScrollArea::vertical()` 滚动，并继续经 `clamp_to_viewport(..., 12.0)` 钳制。
- **文档阅读区水平安全边界（`reader_pane.rs`）**：
  - 阅读区升级为 `egui::ScrollArea::both().auto_shrink([false, false])`；当页面宽度 $\le$ 面板可用宽度时水平居中显示；当页面宽度 $>$ 面板可用宽度时强制 `page_x >= content_rect.min.x + READER_HORIZONTAL_MARGIN_PT`（绝不出现负偏移裁切），支持水平平滑滚动浏览。

### 2.2 PDF 严格 Lazy 加载与渲染防阻塞（`gloss-doc` + `gloss-storage` + `gloss-app`）
- **零提前解析的文件夹扫描**：
  - `DocResponse::VaultFolderScanned` 对新发现文档**仅根据文件名、相对路径、格式与轻量文件指纹注册元数据**（`Command::RegisterDocument { page_count: 0, ... }`，严禁调用 `DocRequest::OpenDocument`），`gloss-core` 允许 `page_count == 0` 作为“未解析懒加载元数据态”，并在首次真正打开解析完成后通过 `Command::UpdateDocumentPageCount`（或更新 `RegisterDocument`）写入真实页数。
- **按需解析与取消令牌**：
  - 仅在用户主动点击文档（从顶栏下拉、侧边栏文档页、标签栏或 `Ctrl+K`）时触发 `DocRequest::OpenDocument`；
  - 切换文档、关闭标签或快速滚动时，立即触发旧 `CancellationToken::cancel()` 取消所有不可见页渲染任务，确保当前视口首帧优先渲染。

### 2.3 顶部已打开文档标签栏与关闭释放内存（`gloss-doc` + `gloss-ui` + `gloss-app`）
- **极简标签栏（Apple HIG）**：
  - `AppController` 维护有序 `open_doc_tabs: Vec<DocumentId>`，通过 `UiViewModel.open_doc_tabs` 投影到 `gloss-ui`；
  - 顶栏下方（仅当存在已打开文档时）渲染极简单行标签栏（遵循 `theme.rs` 间距与圆角），显示格式微标、文档标题、激活态弱底色指示与每个标签右侧 `×` 关闭按钮。
- **显式销毁与内存释放（`UiIntent::CloseDocumentTab(DocumentId)` / `Ctrl/Cmd + W`）**：
  - 触发 `DocRequest::CloseDocument { doc_id }`，在 `gloss-doc` 中**显式销毁**该文档的 `Arc<dyn DocumentBackend>` 解析实例，并立即从 `TileCache` 清除该 `doc_id` 全部 CPU 瓦片缓存；
  - 在 `gloss-app` 中同步清理该 `doc_id` 对应的全部 GPU `page_textures`、`doc_page_metrics`、`doc_page_sizes_pt` 与未完成渲染取消令牌，自动切换至相邻打开标签（若无剩余标签则显示干净空状态）；**完全不影响数据库中的卡片与锚点记录**。

### 2.4 文档切换与翻页快捷键（`gloss-ui` + `gloss-app`）
- **标签切换**：
  - `Ctrl + Tab` / `Ctrl + Shift + Tab`：顺/逆序循环切换已打开文档标签；
  - `Ctrl/Cmd + 1..9`：快速切换第 1–9 个已打开文档标签（与无修饰键 `1–5` 卡片语义色零冲突）；
  - `Ctrl/Cmd + W`：关闭当前已打开文档标签并释放内存。
- **阅读翻页**：
  - `PageUp` / `PageDown`、`[` / `]`：上一页 / 下一页；
  - `Home` / `End`：跳转至首页 / 末页（仅在非文本输入框聚焦态生效）。
- 同步更新 `crates/gloss-ui/src/help_overlay.rs`（`F1` 快捷键速查面板）。

### 2.5 无限脑图画布（`gloss-graph` + `gloss-ui` + `gloss-app`）
- **无界二维坐标系与无级缩放**：
  - 解除任何画布坐标边界限制，支持任意方向无限平移与以光标为中心的无级缩放 **`0.15x – 4.0x`**（保留 `Ctrl/Cmd + 0` 一键适应全图、`Ctrl/Cmd + 1` 重置 `100%`）。
- **程序化屏幕空间点阵背景**：
  - 在 `mindmap_pane.rs` 中根据相机 `(pan, zoom)` 按屏幕空间取模偏移程序化绘制极简低对比度点阵（零额外显存、随缩放平滑自适应步距）。
- **视口视锥剔除（Frustum Culling）**：
  - 在 `gloss-graph` 中提供纯数学辅助函数 `compute_camera_center_on_node` 与视锥相交判定；`mindmap_pane.rs` 仅绘制与当前画布可见世界矩形相交的节点、父子连线与跨分支双链贝塞尔曲线，维持 60FPS。

### 2.6 `Ctrl+K` 纯 Rust 模糊匹配搜索（`gloss-core` + `gloss-ui`）
- 在工作区根 `Cargo.toml` 引入纯 Rust 零 `unsafe` 模糊匹配引擎 **`nucleo-matcher`**（并在 `gloss-core` 中封装纯 Rust `fuzzy_match_score(query, candidate) -> Option<FuzzyMatch { score: u32, indices: Vec<u32> }>`，支持多词空格分词 AND 匹配、跳字模糊匹配与中英文混排）。
- `command_palette.rs` 对文档（标题/相对路径/格式）、卡片（`#N`/自定义标题/摘录/批注/标签）与内置命令统一使用模糊匹配，按得分降序排列，并在 UI 中使用强调色高亮命中的字符区间。

### 2.7 追加修复：PDF 摘录框「定位脑图」全链路打通（`gloss-graph` + `gloss-ui` + `gloss-app`）
1. **事件优先级修复（`crates/gloss-ui/src/reader_pane.rs`）**：
   - 将 `render_selected_region_popover` 与 `render_selection_popover` 的命中检测与按钮渲染严格置于“空白处单击取消选中”之前（或通过 `popover_interacted: bool` 标志在浮层消费点击后跳过底层取消选中），确保点击「定位脑图」「改色」「彻底删除」100% 触发回调、绝不被吞噬。
2. **新增统一语义意图 `UiIntent::LocateAnchorInMindMap { anchor_id }`**：
   - **当目标卡片存在对应 `MindMapNode` 时**：
     1. 自动展开目标节点全部折叠祖先（`Command::ExpandMindMapPath { node_id }`）并刷新可见布局；
     2. 若当前处于其他分支专注模式（`hoist_root_id` 非空且目标节点不在该专注子树内），自动退出专注模式（`hoist_root_id = None`）；
     3. 通过 `gloss-graph` 的 `compute_camera_center_on_node(node_rect, canvas_size, current_zoom)` 计算目标相机：若 `current_zoom < 0.8` 自动恢复至 `1.0`，并将画布中心平滑平移至目标节点的真实世界中心；
     4. 同步选中该脑图节点并触发柔和脉冲高亮动画（`1200ms` 衰减脉冲）。
   - **空节点兜底（卡片此前已被移出脑图）**：
     - 禁止静默无反应：弹出非阻塞 Toast 提示（`"该摘录卡片已移出脑图，已在侧边栏为您定位"`），自动打开右侧侧边栏切换至「卡片」列表并选中高亮该卡片。

---

## 3. Phase 2 分 Crate 任务派发计划（Task Plan）

1. **Step 2.1 [`core_worker` — `crates/gloss-core/*` & 根 `Cargo.toml`]**
   - 引入纯 Rust `nucleo-matcher`，新增 `fuzzy.rs`（`FuzzyMatch`、`fuzzy_match_query` 多词跳字模糊匹配 + 命中字符索引 + 单元测试）。
   - 支持 Lazy 未解析文档元数据注册（允许 `RegisterDocument` 接受 `page_count = 0`，并在首次打开后通过 `Command::UpdateDocumentMetadata { doc_id, page_count }` 幂等更新真实页数）。
2. **Step 2.2 [并行 Domain Workers]**
   - **`storage_worker`（`crates/gloss-storage/*`）**：适配 `DomainEvent::DocumentMetadataUpdated`（更新 `documents.page_count`）并补齐单测。
   - **`doc_worker`（`crates/gloss-doc/*`）**：确保 `scan_vault_documents` 严格只读文件名与轻量元数据/指纹不解析内容；强化 `CloseDocument` 显式销毁解析实例 + 立即淘汰全部关联瓦片缓存并新增内存释放单测。
   - **`graph_worker`（`crates/gloss-graph/*`）**：新增 `compute_locate_node_plan`（给定 `node_id`、当前 `hoist_root_id`、折叠祖先链、节点真实包围盒与画布视口/缩放，返回需展开祖先列表、是否需退出 Hoist 与居中目标相机 `(pan_x, pan_y, zoom)`，满足 `zoom < 0.8 -> 1.0`）及单元测试。
3. **Step 2.3 [UI & App Workers]**
   - **`ui_worker`（`crates/gloss-ui/*`）**：
     - 修复 `command_palette.rs` 动态高度（上限视口 `60%` + 内部滚动）并接入 `gloss_core::fuzzy_match_query` 排序与命中字符高亮。
     - 修复 `reader_pane.rs` 左边缘裁切（`ScrollArea::both()` + 安全左留白）与浮层事件优先级（浮层严格优先于空白单击取消），「定位脑图」发出 `UiIntent::LocateAnchorInMindMap { anchor_id }`。
     - 新增顶部极简已打开文档标签栏（含 `×` 关闭钮）、全部标签与翻页快捷键（`Ctrl+Tab`/`Ctrl+Shift+Tab`/`Ctrl+1..9`/`Ctrl+W`/`PageUp`/`PageDown`/`[`/`]`/`Home`/`End`）并同步 `help_overlay.rs`。
     - 升级 `mindmap_pane.rs` 为无限二维画布（`0.15x–4.0x` 无级缩放、屏幕空间取模点阵背景、节点与连线视锥剔除、节点定位脉冲高亮动画）。
     - 补齐上述全部 UI 单元测试。
   - **`app_worker`（`apps/gloss-app/*`）**：
     - 改造 `VaultFolderScanned` 为严格 Lazy 元数据注册（严禁提前 `OpenDocument`），维护 `open_doc_tabs` 与 `CloseDocumentTab`（销毁解析实例 + 清理 GPU/CPU 纹理缓存）。
     - 打通 `UiIntent::LocateAnchorInMindMap` 全链路（折叠祖先自动展开 + 退出异分支 Hoist + 相机居中与 `< 0.8 -> 1.0` 缩放恢复 + 脉冲高亮 + 已移出脑图卡片 Toast & 侧边栏定位兜底）。
     - 补齐端到端 E2E 集成测试（Lazy 扫描零提前解析、关闭标签清理缓存、「定位脑图」折叠分支展开与空节点兜底）。
4. **Step 2.4 [Phase 3 双重门禁 + Phase 4 交付与 Windows Release]**
   - 全 Workspace `cargo fmt` / `cargo clippy -D warnings` / `cargo test`、零 `unsafe` 与 Design Tokens 审计；提交推送 `origin/main` 并验证 GitHub Actions Windows Release 自动构建发布；同步更新 `ARCHITECTURE.md`、`README.md` 与本 FCR 为 `Completed`。

---

## 4. 实际修改文件与验证记录（Verification）

### 4.1 实际修改文件清单（`c71894e`）
- **Workspace**：`Cargo.toml`、`Cargo.lock`（新增纯 Rust `nucleo-matcher`）
- **`crates/gloss-core`**：`Cargo.toml`、`src/fuzzy.rs`（新增）、`src/command.rs`、`src/state.rs`、`src/lib.rs`
- **`crates/gloss-storage`**：`src/repository.rs`、`tests/storage_integration.rs`
- **`crates/gloss-doc`**：`src/fingerprint.rs`、`src/tile_cache.rs`、`src/worker.rs`
- **`crates/gloss-graph`**：`src/camera.rs`（新增）、`src/lib.rs`
- **`crates/gloss-ui`**：`src/view_model.rs`、`src/command_palette.rs`、`src/reader_pane.rs`、`src/mindmap_pane.rs`、`src/lib.rs`、`src/shortcuts.rs`、`src/help_overlay.rs`
- **`apps/gloss-app`**：`src/controller.rs`、`src/app.rs`、`tests/e2e_closed_loop.rs`
- **`docs` & 根目录**：`docs/architecture/ARCHITECTURE.md`、`README.md`、`docs/changes/FCR-20261210-lazy-pdf-tabs-infinite-canvas-fuzzy.md`

### 4.2 门禁与发布验证
- [x] `cargo fmt --all -- --check`（PASS，0 差异）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（PASS，0 警告）
- [x] `cargo test --workspace`（PASS，共 **163 项测试 100% 通过**：`gloss-core` 36 / `gloss-doc` 26 / `gloss-graph` 22 / `gloss-storage` 21 / `gloss-ui` 40 / `gloss-app` 18）
- [x] 折叠祖先自动展开 + 「定位脑图」居中坐标计算 + 空节点兜底测试全绿（`compute_locate_node_plan_expands_collapsed_ancestors_exits_other_hoist_and_centers_camera`、`reader_popover_click_takes_priority_over_blank_click_and_emits_locate_anchor_in_mindmap`、`infinite_canvas_locate_node_centers_exits_hoist_restores_zoom_and_pulses`、`e2e_locate_anchor_in_mindmap_expands_collapsed_ancestors_and_handles_unmapped_card`）
- [x] Lazy 扫描零提前解析 + 关闭标签清理 `gloss-doc` 实例与 GPU 纹理缓存测试全绿（`scan_vault_documents_is_strictly_lazy_and_does_not_parse_corrupt_pdf`、`close_document_destroys_backend_and_evicts_all_cpu_tiles`、`e2e_lazy_vault_scan_does_not_open_pdfs_and_close_tab_releases_memory`）
- [x] `Ctrl+K` 模糊匹配排序高亮 + 动态高度防裁切 + 无限画布视锥剔除 + 标签/翻页快捷键测试全绿
- [x] Phase 3 双重门禁审计（全 Workspace 零 `unsafe`、`crates/gloss-ui` 零硬编码颜色/圆角）& Windows Release 自动发布验证：CI Run `#48750877448` 全绿（含 Windows 测试），已发布 `gloss-app-windows-x86_64.exe`、`glossgraph-windows-x86_64.zip`、`SHA256SUMS.txt` 至 [`latest` Release](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)

## 5. 回溯与回滚指引（Rollback）
本变更无破坏性 SQLite Schema 变更；如需回滚，执行 `git revert c71894e` 即可无损恢复至基线（`5162a63`）。
