# [FCR-20261210-folder-vault-and-ux-refinements] 卡片顺序编号与批注小框、PDF 连续虚拟滚动、防误触交互与文件夹工作区重构

- **日期**：2026-12-10
- **状态**：Completed
- **关联模块**：`gloss-core` / `gloss-storage` / `gloss-doc` / `gloss-ui` / `gloss-app`（`gloss-graph` 严格只读，0 改动）
- **主线提交**：`e49b000`
- **Windows Release**：[GlossGraph Latest Windows Build (e49b000)](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)（CI Run `#48529935993`）

---

## 1. 变更摘要与动机（Why）
基于真实桌面精读工作流反馈，本次迭代聚焦 5 项体验与数据组织重构，严格遵守 `AGENTS.md` 分层红线、全 Workspace 零 `unsafe`、100% 简体中文界面与 Apple HIG 极简人体工程学标准：
1. **卡片顺序编号与按需标题**：为 `Card` 引入持久化递增序号 `seq_no`（`#1, #2, #3...`）并将自定义标题字段明确为 `custom_title: Option<String>`（默认 `None`）；脑图卡片在未自定义命名时**不渲染顶部标题区**（彻底消除“未命名卡片”噪点），仅在侧边栏、命令面板与双链选择器中以 `#1`、`#2` 清晰标识。
2. **脑图卡片下方批注小框与一键显隐**：存在非空批注的卡片在节点正下方渲染简洁批注小框；支持单卡折叠与全局一键显隐（脑图控制栏按钮 + `Ctrl/Cmd + Shift + N`）。
3. **PDF 连续上下平滑滚动（Continuous Virtual Scroll）**：左侧文档阅读器升级为连续垂直虚拟滚动，按每页真实宽高比与当前缩放累计纵向坐标，滚轮平滑跨页并自动同步页码；仅渲染视口可见页及上下各 1 页，保持 60FPS 与受控内存，框选摘录、截图框 8 控制柄与回溯跳转全量精准对齐。
4. **移除拖拽卡片改变节点关系（防误触）**：移除脑图画布上直接鼠标拖拽节点触发父子挂载/兄弟插槽排序/脱离父级的逻辑，普通拖拽仅调整自由坐标；保留画布平移、微胶囊「重挂」「脱离」按钮与快捷键作为结构调整方式。
5. **文件夹工作区（Folder-First Vault）统一管理**：顶部入口改造为「选择/切换 PDF 工作文件夹」并记住上次打开的文件夹；数据库与截图统一存于 `<工作文件夹>/.glossgraph/` 实现自包含管理；每次点击顶部 PDF 下拉列表后台自动扫描并同步新/缺失 PDF，支持删除 PDF 记录（明确展示级联清理摘录/卡片数，并提供可选将原文件移入回收目录）。

---

## 2. 数据模型与 SQLite Schema `v2 -> v3` 平滑迁移方案

### 2.1 `crates/gloss-core`（`#![forbid(unsafe_code)]`，零 UI/DB/IO 依赖）
- **`Card` 模型变更（`src/model.rs`）**：
  - 新增 `#[serde(default)] pub seq_no: u64`（从 `1` 起严格单调递增，删除卡片不复用旧号）。
  - 将 `pub title: Option<String>` 重命名为 `#[serde(default, alias = "title")] pub custom_title: Option<String>`（默认 `None`，`alias = "title"` 兼容旧 JSON 快照）。
  - 新增辅助方法：
    - `Card::seq_label(&self) -> String`（返回 `"#1"` 等编号）。
    - `Card::custom_title_trimmed(&self) -> Option<&str>`（仅当用户设置了非空自定义标题时返回 `Some`）。
    - `Card::display_label(&self) -> String`（优先返回非空 `custom_title`，否则返回 `#N`；用于侧边栏、命令面板、双链选择器与面包屑）。
- **`Document` 模型增量（`src/model.rs`）**：
  - 新增 `#[serde(default)] pub relative_path: Option<String>`（相对当前工作文件夹的规范化 `/` 相对路径，便于文件夹迁移与自动同步）。
- **`WorkspaceSnapshot` & `WorkspaceState`（`src/state.rs`）**：
  - `WorkspaceSnapshot` 新增 `#[serde(default)] pub next_card_seq_no: u64`（初始化与加载时自动保证 `>= max(cards.seq_no) + 1` 且 `>= 1`）。
  - 所有创建卡片的命令（`CreateTextExcerpt`、`CreateRegionExcerpt`、`CreateStandaloneCard`、`GroupMindMapNodes`）均自动分配单调 `seq_no`；`CreateStandaloneCard` / `GroupMindMapNodes` 仅当传入标题非空且非占位时设置 `custom_title`（默认创建为 `custom_title: None`）。
  - `Command::RegisterDocument` 与 `Command::RelocateDocument` 同步维护 `relative_path: Option<String>`。

### 2.2 `crates/gloss-storage`（SQLite Schema `v2 -> v3` 事务性幂等迁移）
- `CURRENT_SCHEMA_VERSION` 从 `2` 升级为 **`3`**，在 `BEGIN IMMEDIATE` 单事务内执行平滑迁移：
  ```sql
  -- 1. 新增工作区元数据表，持久化单调递增序列号
  CREATE TABLE IF NOT EXISTS workspace_meta (
      key TEXT PRIMARY KEY,
      value TEXT NOT NULL
  );

  -- 2. cards 表增加 seq_no 与 custom_title，平滑迁移旧 title 数据
  ALTER TABLE cards ADD COLUMN seq_no INTEGER NOT NULL DEFAULT 0;
  ALTER TABLE cards ADD COLUMN custom_title TEXT;
  UPDATE cards SET custom_title = title WHERE title IS NOT NULL AND TRIM(title) != '';

  -- 3. documents 表增加工作文件夹相对路径索引列
  ALTER TABLE documents ADD COLUMN relative_path TEXT;
  CREATE INDEX IF NOT EXISTS idx_documents_relative_path ON documents(relative_path);
  ```
- **存量 `seq_no` 确定性回填**：在 `v2 -> v3` 迁移事务内查询 `SELECT id FROM cards ORDER BY created_at_ms ASC, id ASC`，依次回填 `seq_no = 1, 2, 3, ...`，并写入 `workspace_meta('next_card_seq_no', max_seq + 1)`。
- **`repository.rs`**：`upsert_card` 持久化 `seq_no`、`custom_title`（同时兼容写旧 `title` 列为相同值）并更新 `workspace_meta('next_card_seq_no')`；`upsert_document` 与 `DocumentRelocated` 持久化 `relative_path`；`load_snapshot` 恢复完整 `seq_no`、`custom_title`、`next_card_seq_no` 与 `relative_path`。

---

## 3. PDF 连续虚拟滚动坐标映射与缓存设计

### 3.1 纵向累积虚拟坐标（`crates/gloss-ui/src/view_model.rs`）
- 定义 `PAGE_VERTICAL_GAP_PT: f32 = 16.0`、`PageLayoutSlot { page_idx, top_y, size, render_scale }` 与 `ContinuousDocLayout { pages: Vec<PageLayoutSlot>, total_height, max_width }`。
- 对文档每页 $i \in [0, N)$：
  1. 复用既有 `compute_reader_page_layout(pane_width, page_size_pt[i], fit_to_width, zoom, pixels_per_point)` 计算单页逻辑尺寸 $(w_i, h_i)$ 与高 DPI 渲染倍率 $s_i$；
  2. 纵向起始偏移：$y_0 = 16.0$，$y_i = y_{i-1} + h_{i-1} + 16.0$；总高度 $H = y_{N-1} + h_{N-1} + 64.0$（底部预留悬浮导航胶囊安全高度）。
- **视口可见页窗口计算**：
  - 给定滚动视口垂直范围 $[v_{\text{top}}, v_{\text{bottom}}]$，定位相交页区间 $[p_{\text{start}}, p_{\text{end}}]$；
  - 仅绘制 $[p_{\text{start}}, p_{\text{end}}]$ 内的页面纹理、锚点覆盖层与控制柄；
  - 向后台提交渲染请求窗口限制为 $[\max(0, p_{\text{start}} - 1), \min(N - 1, p_{\text{end}} + 1)]$（可见页 + 上下各 1 页预取），视口外旧任务的 `CancellationToken` 自动取消，GPU 仅保留当前文档可见页 ± 2 页纹理。
- **坐标系精准对齐**：
  - 第 $i$ 页在屏幕中的矩形 `page_rect_i` 水平居中于滚动区域且纵向位于 `scroll_origin.y + y_i`；
  - 文本/区域框选、8 控制柄拖拽缩放、高亮/下划线覆盖层与锚点脉冲均严格基于所在页的 `page_rect_i` 换算归一化 `[0, 1] × [0, 1]` 坐标，零跨页偏移漂移。
  - **页码自动同步与精准跳转**：以最接近视口中线 `(v_top + v_bottom) * 0.5` 的页作为当前 `active_page_idx`；从脑图回溯原文或点击翻页按钮时，将滚动偏移设为 `y_target + anchor_norm_y * h_target - viewport_h * 0.25` 一步精准定位。

---

## 4. 文件夹工作区（Folder-First Vault）数据流设计

1. **目录布局**：
   - 应用级轻配置（`%LOCALAPPDATA%\glossgraph\app_config.json` 或 `$XDG_DATA_HOME/glossgraph/app_config.json`）：仅保存 `last_vault_dir: Option<PathBuf>`。
   - 每个工作文件夹 `<vault_dir>` 自包含：`<vault_dir>/.glossgraph/glossgraph.db`（SQLite WAL）+ `<vault_dir>/.glossgraph/blobs/`（截图 PNG）+ 可选 `<vault_dir>/.glossgraph/trash/`（安全回收目录）。
2. **非阻塞文件夹扫描（`crates/gloss-doc`）**：
   - 新增 `DocRequest::ScanVaultFolder { vault_dir: PathBuf }` 与 `DocResponse::VaultFolderScanned { vault_dir, pdfs: Vec<DiscoveredPdf> }`（后台递归扫描 `.pdf`，返回 `abs_path`、`relative_path`、`title`、`file_size`、`fingerprint`）。
   - 点击顶部 PDF 下拉列表或切换工作文件夹时触发后台扫描：
     - 新 PDF 自动打开解析并注册入 `.glossgraph/glossgraph.db`；
     - 已移动/重命名但指纹相同的 PDF 自动执行 `RelocateDocument` 自愈；
     - 文件夹中已不存在的 PDF 标记 `doc_path_exists = false`（下拉列表中清晰标注“缺失”并支持一键清理）。
3. **删除 PDF 确认选项**：
   - 确认浮层明确展示将级联清理的摘录与卡片数量，并提供复选框 **「同时将本地 PDF 移入回收目录（`.glossgraph/trash/`）」**（默认不勾选，保持本地原文件安全）。

---

## 5. Phase 2–4 分 Crate 任务派发计划

1. **Step 2.1 [`core_worker` — 仅修改 `crates/gloss-core/*`]**
   - `Card` 新增 `seq_no`、`custom_title`（`alias = "title"`）及 `seq_label`/`custom_title_trimmed`/`display_label`；`Document` 新增 `relative_path`；`WorkspaceSnapshot` 新增 `next_card_seq_no` 并保证单调递增（删除不复用）；更新全部单测并新增 `seq_no` 单调性与 `custom_title` 单测。
2. **Step 2.2 [并行 Domain Workers]**
   - **`storage_worker`（仅修改 `crates/gloss-storage/*`）**：落地 Schema `v2 -> v3` 幂等迁移（含存量 `seq_no` 回填、`title -> custom_title` 迁移、`workspace_meta` 与 `documents.relative_path`）及磁盘 `v2 -> v3` 升级集成测试。
   - **`doc_worker`（仅修改 `crates/gloss-doc/*`）**：新增 `DocRequest::ScanVaultFolder`、`DocResponse::VaultFolderScanned`、`DiscoveredPdf` 与后台扫描单测。
   - *(`crates/gloss-graph` 严格只读，0 改动)*
3. **Step 2.3 [UI & App Workers]**
   - **`ui_worker`（仅修改 `crates/gloss-ui/*`）**：
     - 脑图节点在 `custom_title == None` 时完全隐藏标题区（消除“未命名卡片”）；侧边栏、命令面板、双链选择器未命名卡片显示 `#1`、`#2`。
     - 脑图节点正下方渲染批注小框，支持单卡折叠与全局一键显隐（脑图底部 `批注` 钮 + `Ctrl/Cmd + Shift + N` + 更新 `help_overlay.rs`）。
     - 彻底移除脑图拖拽节点改变父子/兄弟/脱离关系的交互（仅保留自由平移 + 微胶囊「重挂」「脱离」与快捷键）。
     - `reader_pane.rs` 改造为连续垂直虚拟滚动（`compute_continuous_doc_layout`、视口可见页 ± 1 渲染、滚动自动同步页码、框选/8 控制柄/回溯精准对齐）。
     - 顶栏改造为「工作文件夹选择/切换」+「PDF 下拉自动扫描同步」+ 删除 PDF（含可选移入回收目录复选框）。
     - 补齐连续虚拟滚动坐标映射、无标题渲染、批注框开关与防误触拖拽单测。
   - **`app_worker`（仅修改 `apps/gloss-app/*`）**：
     - 落地应用级 `app_config.json`（记忆 `last_vault_dir`）与 `<vault_dir>/.glossgraph/` 自包含初始化和热切换工作文件夹。
     - 多页 GPU 纹理缓存（可见页 ± 2 页淘汰）+ 连续滚动多页非阻塞预取与取消令牌管理。
     - 接入 `ScanVaultFolder` 自动发现/指纹自愈/缺失标记，以及删除 PDF 可选移入 `.glossgraph/trash/`。
     - 补齐端到端集成测试（文件夹工作区自动扫描同步、Schema v3 序号持久化、多页虚拟滚动预取、删除 PDF 可选回收）。
4. **Step 2.4 [Phase 3 双重门禁 + Phase 4 闭环交付]**
   - 全 Workspace `cargo fmt` / `cargo clippy -D warnings` / `cargo test`、零 `unsafe` 与 Design Tokens 审计，同步更新 `ARCHITECTURE.md` 与 FCR 至 `Completed`，推送 `origin/main` 并验证 Windows Release 自动发布。

---

## 6. 实际修改文件与验证记录（Verification）

### 6.1 实际修改文件清单（`e49b000`）
- **`crates/gloss-core`**：`src/model.rs`、`src/command.rs`、`src/state.rs`
- **`crates/gloss-storage`**：`src/migrations.rs`、`src/repository.rs`、`tests/storage_integration.rs`
- **`crates/gloss-doc`**：`src/fingerprint.rs`、`src/worker.rs`、`src/lib.rs`、`tests/doc_pipeline.rs`
- **`crates/gloss-graph`**：**0 改动**（严格只读）
- **`crates/gloss-ui`**：`src/view_model.rs`、`src/reader_pane.rs`、`src/mindmap_pane.rs`、`src/lib.rs`、`src/doc_library.rs`、`src/inspector_pane.rs`、`src/command_palette.rs`、`src/shortcuts.rs`、`src/help_overlay.rs`
- **`apps/gloss-app`**：`Cargo.toml`、`src/app_config.rs`（新增）、`src/lib.rs`、`src/main.rs`、`src/controller.rs`、`src/app.rs`、`tests/e2e_closed_loop.rs`
- **`docs`**：`docs/architecture/ARCHITECTURE.md`、`docs/changes/FCR-20261210-folder-vault-and-ux-refinements.md`

### 6.2 快捷键与交互变更速查
| 操作 | 触发方式 / 快捷键 | 行为说明 |
| :--- | :--- | :--- |
| 全局显隐脑图批注小框 | `Ctrl/Cmd + Shift + N` 或脑图底部胶囊 `批注` 按钮 | 一键全局隐藏/显示所有节点下方批注小框 |
| 单卡折叠/展开批注小框 | 批注框右上角 `▾` / 折叠态 `▸ 批注` 徽章 | 仅折叠或展开单张卡片的批注内容 |
| 切换 PDF 工作文件夹 | 顶栏左侧 `📁 <文件夹名>` 按钮 | 后台选择工作文件夹，自动挂载 `<文件夹>/.glossgraph/` 并扫描 PDF |
| 自动刷新工作文件夹 PDF | 点击顶栏 PDF 下拉列表或文档库 `刷新扫描` | 后台非阻塞扫描新 PDF、指纹自愈重命名文件、标注缺失文件 |
| 脑图节点普通左键拖拽 | 左键拖拽节点 | 仅更新自由坐标 `(x, y)`；已移除拖拽改父子/兄弟顺序/脱离的误触逻辑 |
| PDF 连续上下平滑滚动 | 左侧文档区滚轮上下滑动 | 连续垂直虚拟滚动跨页并自动同步页码，仅渲染视口可见页 ±1 页 |

### 6.3 门禁与发布验证
- [x] `cargo fmt --all -- --check`（PASS，0 差异）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（PASS，0 警告）
- [x] `cargo test --workspace`（PASS，共 **118 项测试 100% 通过**：`gloss-core` 24 / `gloss-storage` 16 / `gloss-doc` 19 / `gloss-graph` 17 / `gloss-ui` 29 / `gloss-app` 13）
- [x] Phase 3 双重门禁审计：全 Workspace 零 `unsafe`（6 Crate 均含 `#![forbid(unsafe_code)]`）、`crates/gloss-ui` 零硬编码颜色/圆角、零 `"未命名卡片"` 残留、`crates/gloss-graph` 0 改动
- [x] Windows Release 自动构建与发布验证：GitHub Actions Run `#48529935993` 全绿通过（含 Windows 测试），已发布 `gloss-app-windows-x86_64.exe`、`glossgraph-windows-x86_64.zip`、`SHA256SUMS.txt` 至 [`latest` Release](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)

## 7. 回溯与回滚指引（Rollback）
本变更包含 SQLite Schema `v2 -> v3` 向前兼容迁移（新增列与 `workspace_meta` 表，不破坏原有表数据）。如需回滚，执行 `git revert e49b000` 即可恢复基线（`b88d030`）。
