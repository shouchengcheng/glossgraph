# [FCR-20261210-mn-mindmap-interactions] MarginNote 核心脑图交互全量补全

- **日期**：2026-12-10
- **状态**：Completed
- **关联模块**：`gloss-core` / `gloss-storage` / `gloss-graph` / `gloss-ui` / `gloss-app`（`gloss-doc` 严格只读不改）

---

## 1. 变更摘要与动机（Why）
在 GlossGraph 已完成的纯 Rust `hayro` PDF 阅读、摘录、脑图与双向链接闭环基础上，补全 MarginNote PC 端最核心的 6 项高频脑图交互能力，同时严守 Apple HIG 极简视觉（`theme.rs` Design Tokens、渐进式披露、全中文界面、无常驻冗余工具栏）与 60FPS 键鼠人体工程学（不包含手写、复习卡片、词典与网页查询）：
1. **卡片合并与多选框选批处理**：画布空白处左键拉框多选（Marquee Selection）、批量拖拽、批量改色、批量级联删除、`Ctrl/Cmd + G` 一键成组；`Shift + 拖拽` 悬停目标节点中心（或微菜单）触发卡片合并（`1 Card : N Anchors`），全复合操作支持单步 `Ctrl/Cmd + Z` 原子撤销。
2. **分支折叠、展开与专注模式（Hoist）**：节点旁极简圆点或短按 `Space` 折叠/展开子树，折叠态展示 `+N` 子节点计数徽章并持久化至 SQLite；`Ctrl/Cmd + Shift + F` 开启分支专注（Hoist）并展示极简面包屑一键返回全局脑图。
3. **语义色板与文档双向同步**：沿用 `theme.rs` 5 组低饱和学术语义色，选中脑图节点按 `1`–`5` 快捷改色，并实时同步更新左侧 PDF 对应摘录框的高亮/下划线颜色。
4. **跨分支双链虚线渲染与拖拽建链**：脑图画布以虚线贝塞尔曲线绘制卡片间双链（与父子实线清晰区分），`Ctrl/Cmd + L` 切换显隐；按住 `Alt` 从节点边缘拖向目标节点直接建链；点击虚线平滑居中定位至另一端节点。
5. **就地编辑、标题摘录与节点脱离**：选中节点按 `F2` 或双击标题区就地编辑（`Enter` 保存、`Esc` 取消）；PDF 选区上下文浮层新增“设为节点标题”；`Ctrl/Cmd + Shift + D` 将子节点脱离父级成为独立根节点。
6. **完整键盘漫游、画布相机与折叠路径自动展开**：`↑ ↓ ← →` 焦点漫游、`Enter` 兄弟节点、`Tab` 子节点、`Space + 拖拽`/中键平移、`Ctrl/Cmd + 滚轮` 光标缩放、`Ctrl/Cmd + 0` 适应全图、`Ctrl/Cmd + 1` 重置 100%；点击左侧 PDF 摘录框定位脑图时，若目标节点位于已折叠分支内，自动展开祖先路径并平滑居中高亮。

---

## 2. 数据结构增量与架构影响（Impact）

### 2.1 `crates/gloss-core`（零 UI/DB/IO 依赖，`#![forbid(unsafe_code)]`）
- **实体模型增量（`src/model.rs`）**：
  - `Card` 增量字段（向后兼容既有 JSON 与单测）：
    - `#[serde(default)] pub title: Option<String>`：节点显式标题（用于 `F2` 就地编辑与“设为节点标题”，不破坏只读 `excerpt_text`）。
    - `#[serde(default)] pub color: Option<AnnotationColor>`：5 色语义色板（与绑定 `Anchor` 高亮/下划线颜色双向同步）。
    - `#[serde(default)] pub extra_anchor_ids: Vec<AnchorId>`：合并卡片后承载的附加原文锚点，连同主 `anchor_id: Option<AnchorId>` 构成完整的 **`1 Card : N Anchors`** 拓扑；新增 `Card::all_anchor_ids(&self)` 与 `Card::has_anchor(&self, AnchorId)` 辅助方法。
- **原子复合 `Command` 增量（`src/command.rs` & `src/state.rs`，全部单步接入 `UndoRedoStack`）**：
  - `SetCardTitle { card_id, title, now_ms }`
  - `SetCardsColor { card_ids, color, now_ms }`（同步更新卡片 `color` 与其绑定的全部 `AnchorPayload::Text` 颜色，原子撤销）
  - `BatchMoveMindMapNodes { moves: Vec<(MindMapNodeId, f32, f32)> }`（多选拖拽内存乐观更新 + 300ms 防抖，不入 Undo 栈）
  - `CommitBatchMindMapNodeMove { deltas: Vec<(MindMapNodeId, f32, f32, f32, f32)> }`（多选拖拽松手后单步原子入 Undo 栈）
  - `BatchRemoveMindMapNodes { node_ids, cascade }`（批量移除节点，单步原子 Undo，保留底层 `Card` 与 `Anchor`）
  - `GroupMindMapNodes { node_ids, group_title, now_ms }`（`Ctrl/Cmd + G`：新建父卡片与父节点收纳选中节点，单步原子 Undo）
  - `MergeCards { source_node_id, target_node_id, now_ms }`（合并摘录文本/批注/标签/全部 `Anchor`，迁移并去重 `CardLink` 防自环，重挂子节点并移除源节点与源卡片，单步原子 Undo）
  - `DetachMindMapNode { node_id }`（`Ctrl/Cmd + Shift + D`：脱离父节点成为独立根节点，单步原子 Undo）
  - `ExpandMindMapPath { node_id }`（展开目标节点的全部已折叠祖先路径，发出 `MindMapNodeUpdated` 持久化）
- **领域事件增量（`DomainEvent`）**：
  - 新增 `AnchorUpdated(Anchor)`（同步卡片改色至 PDF 摘录锚点及 Undo 恢复）。
- **查询同步**：`WorkspaceState::card_for_anchor(anchor_id)` 同步检索 `card.anchor_id` 与 `card.extra_anchor_ids`。

### 2.2 `crates/gloss-storage`（SQLite WAL + Schema v2 迁移，`#![forbid(unsafe_code)]`）
- `CURRENT_SCHEMA_VERSION` 升级为 **`2`**，提供事务性幂等 `v1 -> v2` 迁移：
  - `ALTER TABLE cards ADD COLUMN title TEXT;`
  - `ALTER TABLE cards ADD COLUMN color TEXT;`
  - 新增关联表 `card_anchors (card_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE, anchor_id TEXT NOT NULL REFERENCES anchors(id) ON DELETE CASCADE, sort_order INTEGER NOT NULL, PRIMARY KEY (card_id, anchor_id))` 及索引 `idx_card_anchors_anchor`（持久化 `1 Card : N Anchors`）。
- `repository.rs`：
  - `apply_events_sync` 完整支持 `DomainEvent::AnchorUpdated(anchor)`，并在 `CardCreated` / `CardUpdated` / `CardRemoved` 中同步 `title`、`color` 与 `card_anchors`。
  - `load_snapshot` 恢复 `title`、`color` 与 `extra_anchor_ids`（以及 `mindmap_nodes.collapsed`）。
- `writer.rs`：多选防抖 `BatchMoveMindMapNodes` 沿用现有 300ms 单写者合并刷盘通道，无新增磁盘写压力。

### 2.3 `crates/gloss-graph`（仅依赖 `gloss-core`，`#![forbid(unsafe_code)]`）
- `src/forest.rs`：
  - `descendant_count(&self, node_id) -> usize`（供折叠态 `+N` 徽章展示）。
  - `ancestor_chain(&self, node_id) -> Vec<MindMapNodeId>`（根到父级链路，供 Hoist 面包屑与折叠路径自动展开）。
  - `visible_node_ids_scoped(&self, snapshot, hoist_root: Option<MindMapNodeId>)` 与 `visible_edges_scoped(...)`（支持分支专注 Hoist 裁剪）。
  - `NavDirection { Up, Down, Left, Right }` 与 `navigate_direction(...)`（支持方向键 `↑ ↓ ← →` 树拓扑与空间焦点漫游）。

### 2.4 `crates/gloss-ui` & `apps/gloss-app`（全中文、Apple HIG、60FPS、`#![forbid(unsafe_code)]`）
- `crates/gloss-ui`：
  - `src/view_model.rs`：扩展多选集合 `selected_node_ids: BTreeSet<MindMapNodeId>`、框选状态 `marquee_rect`、专注根节点 `hoist_root_node_id: Option<MindMapNodeId>`、双链虚线开关 `show_mindmap_links: bool`、`Alt` 拖拽建链状态 `active_link_drag`、`Shift` 合并目标悬停态 `merge_target_node_id`、就地标题编辑态 `inline_edit_node_id` / `inline_edit_draft`、相机平滑居中目标 `camera_focus_target` 与节点定位脉冲 `node_focus_pulse`；补充对应 `UiIntent`。
  - `src/mindmap_pane.rs`：
    - 空白处左键框选（Marquee）+ 多选高亮框 + 批量拖拽 + 多选底部极简批处理胶囊（`成组 ⌘G` · 5 色圆点 · `批量移出`）。
    - `Shift + 拖拽` 悬停目标节点中心高亮合并提示（`"松开合并至该卡片"`）+ 节点微菜单补齐“合并”/“脱离父级”/“专注分支”。
    - 节点右侧极简折叠圆点 + 折叠态 `+N` 徽章；分支专注 Hoist 顶部极简面包屑条（`全局脑图 › … › 当前分支` + `退出专注`）。
    - 跨分支双链虚线贝塞尔曲线绘制（`show_mindmap_links` 控制）、`Alt + 节点边缘拖拽` 实时虚线建链、点击虚线平滑定位对端节点。
    - 节点标题双击 / `F2` 就地编辑框（`Enter` 保存、`Esc` 取消）；节点左侧 3pt 语义色条。
    - 相机 `Ctrl/Cmd + 0` 适应全图、`Ctrl/Cmd + 1` 重置 100%、平滑居中动画（60FPS 插值）。
  - `src/reader_pane.rs`：
    - 选区上下文浮层新增“设为标题”操作；点击 PDF 摘录框时发出 `SelectAnchor` 并驱动脑图自动展开折叠祖先路径 + 平滑居中脉冲高亮。
  - `src/shortcuts.rs`：补齐全部新增快捷键（见第 3 节完整映射表），严守文本输入/就地编辑聚焦让渡守卫。
- `apps/gloss-app`：
  - `src/controller.rs`：将新增 `UiIntent` 薄路由至 `gloss-core` 对应原子 `Command`（含 `SetCardTitle`、`SetCardsColor`、`BatchMoveMindMapNodes`、`CommitBatchMindMapNodeMove`、`BatchRemoveMindMapNodes`、`GroupMindMapNodes`、`MergeCards`、`DetachMindMapNode`、`ExpandMindMapPath`），点击 PDF 锚点自动检测并展开目标脑图节点的折叠祖先路径，所有复合操作附带可点击“撤销”的非阻塞中文 Toast。
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [x] 是（Phase 4 同步记录 `1 Card : N Anchors` 合并模型、SQLite Schema v2 `card_anchors` 与脑图跨分支双链/专注交互）
  - [ ] 否

---

## 3. 完整快捷键映射表（单手键盘流 + 鼠标精控）

| 分类 | 快捷键 / 键鼠操作 | 行为说明 | 文本输入/就地编辑聚焦时 |
| :--- | :--- | :--- | :--- |
| **多选与批处理** | 空白处 `左键拖拽` | 拉框多选节点（Marquee Selection） | 不适用 |
| | `Shift + 左键点击节点` | 增减多选集合 | 不适用 |
| | `Ctrl/Cmd + G` | 将选中节点一键成组（新建父节点收纳） | 让渡 |
| | `Backspace` / `Delete` | 移出选中节点（多选时批量移出；按住 `Shift` 级联移出子树） | 让渡 |
| **卡片合并** | `Shift + 拖拽节点` 至目标中心 | 合并源卡片摘录/批注/锚点至目标卡片（原子可撤销） | 不适用 |
| **折叠与专注** | `Space`（短按） / 点击节点旁圆点 | 折叠 / 展开选中节点子树（持久化至 SQLite） | 让渡 |
| | `Ctrl/Cmd + Shift + F` | 进入 / 退出当前节点分支专注模式（Hoist） | 让渡 |
| **语义色同步** | `1` / `2` / `3` / `4` / `5` | 为选中节点（单选/多选）设置 5 组低饱和语义色，同步左侧 PDF 高亮色 | 让渡 |
| **双链与拖拽建链** | `Ctrl/Cmd + L` | 切换脑图跨分支双链虚线显隐 | 让渡 |
| | `Alt + 从节点拖拽` 至目标节点 | 直接创建卡片双向链接（点击双链虚线平滑定位对端节点） | 不适用 |
| **就地编辑与脱离** | `F2` / 双击节点标题区 | 开启节点标题就地编辑（`Enter` 保存、`Esc` 取消） | 就地编辑时 `Enter` 保存、`Esc` 取消 |
| | `Ctrl/Cmd + Shift + D` | 将选中子节点脱离父级变为独立根节点 | 让渡 |
| **键盘漫游与建点** | `↑` / `↓` / `←` / `→` | 脑图节点焦点漫游（父/子/兄弟节点切换） | 让渡 |
| | `Tab` / `Enter` | 快速新建子节点 / 同级兄弟节点（无选中时建根节点） | 让渡 |
| | `G` | 脑图选中节点一键回溯原文页帧并脉冲高亮 | 让渡 |
| **画布相机与阅读** | `Space + 左键拖拽` / `中键拖拽` | 平移脑图画布（短按 `Space` 折叠，拖拽平移，互不冲突） | 让渡 |
| | `Ctrl/Cmd + 滚轮` | 阅读区 / 脑图区统一以光标为中心缩放 | 生效 |
| | `Ctrl/Cmd + 0` | 脑图适应全图（Fit-to-View）+ 阅读区恢复适宽 | 让渡 |
| | `Ctrl/Cmd + 1` | 重置脑图缩放为 100% | 让渡 |
| | `[` / `]` 或 `PageUp` / `PageDown` | PDF 翻页 | 让渡 |
| **全局通用** | `Ctrl/Cmd + K` / `Ctrl/Cmd + I` / `Ctrl/Cmd + O` | 命令与双链快搜 / 切换右侧检查器 / 打开 PDF | `Ctrl/Cmd + K` 生效 |
| | `Ctrl/Cmd + Z` / `Ctrl/Cmd + Shift + Z`（`Ctrl+Y`） | 原子撤销 / 重做（完整覆盖合并、成组、改色、批量删/移） | 交由输入框原生处理 |
| | `Esc` | 分层无损取消（退出就地编辑 → 关闭命令面板 → 取消选区浮层 → 退出重挂/专注 → 清空多选 → 收起检查器） | 始终生效 |

---

## 4. 验证记录（Verification）
- [x] `cargo fmt --all -- --check`（本地 & Windows CI 通过）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（本地 & Windows CI 零警告通过）
- [x] `cargo test --workspace`（本地 & Windows CI 全部通过：**96 passed, 0 failed, 0 ignored**）
- [x] Phase 3 双重门禁审计（全库零 `unsafe`、`crates/gloss-ui` 零硬编码色/圆角、`crates/gloss-doc` 0 改动）
- **各 Crate 测试结果**：
  1. `gloss-core`（19 passed）：覆盖 `1 Card : N Anchors` 合并、链接重定向去重、`SetCardTitle`、`SetCardsColor` 同步 `AnchorUpdated`、成组、批量移/删、节点脱离、路径展开与全部原子 Undo/Redo。
  2. `gloss-storage`（13 passed：3 unit + 10 integration）：覆盖 Schema `v1 -> v2` 磁盘幂等升级、`title`/`color`/`card_anchors`/`collapsed` 与 `AnchorUpdated` 持久化往返。
  3. `gloss-doc`（16 passed：13 unit + 3 integration，0 改动零回归）。
  4. `gloss-graph`（16 passed）：覆盖 `descendant_count`、`ancestor_chain`、Hoist 作用域裁剪与 `↑ ↓ ← →` 焦点漫游。
  5. `gloss-ui`（23 passed）：覆盖 Marquee 框选命中、Fit-to-View 相机计算、三次贝塞尔虚线点击命中、全套快捷键（`1`–`5`、`Ctrl+G`、`Ctrl+Shift+F`、`Ctrl+L`、`Ctrl+Shift+D`、`F2`、`↑↓←→`、`Ctrl+0`/`Ctrl+1`、`Space` 短按折叠 vs 拖拽平移、分层 `Esc` 与输入聚焦让渡）。
  6. `gloss-app`（9 passed：6 unit + 3 E2E integration）：覆盖端到端合并/成组/改色同步/折叠后点击 PDF 锚点自动展开祖先路径并聚焦/脱离/Schema v2 SQLite 重启恢复完整闭环。
- **Windows 自动构建与 Releases 验证**：
  - **Workflow Run**：https://github.com/shouchengcheng/glossgraph/actions/runs/48508344716 （`windows-latest` / `x86_64-pc-windows-msvc`，耗时 `3m9s`，全步骤通过）
  - **Published Release**：https://github.com/shouchengcheng/glossgraph/releases/tag/latest （Tag: `latest`，基于提交 `6b76de3`）
  - **产物**：`glossgraph-windows-x86_64.zip`（`10,516,148` bytes，纯 Rust 零 DLL）、`gloss-app-windows-x86_64.exe`（`24,413,696` bytes）、`SHA256SUMS.txt`（`193` bytes）。

## 5. 回溯与回滚指引（Rollback）
本变更包含 SQLite Schema `v1 -> v2` 向前兼容迁移（新增可空列 `cards.title`/`cards.color` 与附加表 `card_anchors`）。如需回滚：
1. `git revert` 对应提交恢复代码。
2. 如需将已升级至 `v2` 的本地测试库降级回 `v1`，备份后删除 `card_anchors` 表并将 `schema_migrations` 中 `version = 2` 记录移除即可（原有 `v1` 核心表字段未被破坏）。
