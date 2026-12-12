# [FCR-20261212-screenshot-only-cards-and-tag-filter] 纯截图卡片收敛、详情面板重构、#N 标题双击编辑修复与脑图标签过滤

- **日期**：2026-12-12
- **状态**：Draft
- **关联模块**：`gloss-core` / `gloss-doc` / `gloss-storage` / `gloss-graph` / `gloss-ui` / `gloss-app`

---

## 1. 变更摘要与动机（Why）

为彻底收敛核心精读心智、消除冗余文本划线路径并强化知识卡片的标签可视化筛选能力，本次迭代完成 3 项架构与交互重构，严格遵守 `AGENTS.md` 分层红线、全 Workspace 零 `unsafe`、右侧检查器固定 `340pt` 宽度（严禁宽度膨胀回归）与 Apple HIG 极简美学：

1. **卡片类型收敛为纯截图卡片**：移除文档划线、文本高亮摘录的全部交互入口、工具栏状态、快捷键与渲染分支；文档区左键框选唯一对应「生成区域截图卡片」；脑图卡片与侧边栏卡片列表统一采用纯截图卡片视觉样式（无自定义标题时不渲染顶部标题区，直接呈现页码微标与截图预览）。*（注：`gloss-core` / `gloss-storage` 底层保留对历史旧数据库中 `AnchorPayload::Text` 的只读反序列化兼容，避免存量 `.glossgraph/glossgraph.db` 升级报错，但不再提供任何新建或高亮/下划线渲染路径。）*
2. **重构右侧「详情」面板并修复 `#6` 无法双击编辑**：
   - 顶部标题行改造为全宽可交互区：未命名时显示 `#N` + 柔和提示 `双击命名...`，双击整行（或按 `F2`）立即切换为聚焦的 `TextEdit` 输入框，`Enter`/失焦保存自定义标题（清空则恢复默认 `None` 仅显示 `#N`），`C-g`/`Esc` 无损取消；
   - 彻底删除「原文摘录（只读）」区块，改为在标题下方直接展示清晰自适应的卡片截图预览（严格遵循 `card_frame_inner_width` 防膨胀），点击截图或「回溯原文」按钮一键回溯定位；
   - 标签区重构为紧凑胶囊（Chips）交互：输入后按 `Enter` 直接添加标签、点击每个胶囊上的 `×` 即时移除。
3. **脑图按标签过滤显示与强视觉区分**：
   - 在脑图底部悬浮控制栏增加极简「标签」过滤入口（默认全部正常显示；点击展开紧凑浮层，支持对工作区已有标签单选/多选过滤及一键「全部显示」重置）；
   - **强对比视觉层级**（拓扑位置严格不变）：符合筛选条件的卡片保持 `100%` 不透明度 + 醒目 `2pt` `theme::ACCENT` 外框、全彩清晰截图；不符合条件的卡片（底色、边框、文字、内部截图纹理、批注小框及关联连线）整体降至 `~20%` 不透明度退居背景层。

---

## 2. 清理范围审计与详细设计

### 2.1 待清理的划线 / 文本高亮死代码范围
| 模块 / 文件 | 清理内容 |
| :--- | :--- |
| `crates/gloss-ui/src/view_model.rs` | 移除 `ReaderToolMode::SelectHighlight`、`ReaderToolMode::SelectUnderline`（收敛为 `{ RegionCrop, PanInspect }`，默认 `RegionCrop`）；移除 `UiIntent::ExtractTextExcerpt` |
| `crates/gloss-ui/src/reader_pane.rs` | 移除 `AnnotationStyle::Highlight` / `Underline` 渲染分支；移除选区浮层中的「高亮」「下划线」「设为标题」文本摘录按钮，左键框选唯一对应区域截图摘录（5 语义色点 + 「截图入图」） |
| `crates/gloss-ui/src/shortcuts.rs` & `help_overlay.rs` | 移除浮层 `H`（高亮）/ `U`（下划线）快捷键；更新 `F1`/`C-h ?` 速查文案为纯区域截图摘录 |
| `crates/gloss-ui/src/mindmap_pane.rs` & `inspector_pane.rs` | 脑图节点与侧边栏卡片列表统一按截图卡片样式渲染：无自定义标题时直接展示页码微标（如 `P.3`）+ 区域截图预览；彻底移除详情页「原文摘录（只读）」区块 |
| `apps/gloss-app/src/controller.rs` | 移除 `UiIntent::ExtractTextExcerpt` 与 `UiIntent::SetTitleFromSelection` 路径，统一走 `< 2ms` 乐观区域截图链路 |
| `crates/gloss-doc` / `crates/gloss-core` / `crates/gloss-storage` | 保留底层数据结构与历史数据兼容反序列化，不破坏已有数据库，新增纯截图模式说明与单测校验 |

### 2.2 右侧「详情」面板新布局（严格锁死 `INSPECTOR_WIDTH = 340.0`）
自上而下依次为（所有容器严格通过 `card_frame_inner_width` 扣除边距与边框，杜绝宽度膨胀回归）：
1. **可双击编辑的标题行（顶部全宽热区）**：
   - **展示态**：左侧显示 `#N`（`theme::ACCENT` 加粗）+ 自定义标题（若 `custom_title == None` 则显示低对比度 `双击命名...`），整行宽 `inner_w` 可双击，悬停柔和底色 + 文本提示；
   - **编辑态**（双击整行或按 `F2` 进入，`local.inspector_title_editing = true`）：聚焦的单行 `TextEdit`（宽度严格限制为 `inner_w`），`Enter` 或失焦提交 `UiIntent::SetCardTitle`（若输入为空白则提交 `None` 恢复默认 `#N`），`C-g`/`Esc` 取消并还原草稿。
2. **清晰截图预览与来源定位卡**（取代原「原文摘录（只读）」）：
   - 标题下方直接渲染该卡片的自适应清晰截图预览（宽 `<= inner_w`，等比缩放，支持点击图片或右上角「回溯原文」按钮触发 `JumpToCardSource`）；下方一行展示来源文档名与页码（超长 `.truncate()`）。
3. **紧凑胶囊（Chips）标签编辑器**：
   - `horizontal_wrapped` 渲染所有已有标签胶囊（圆角微胶囊 + 标签文本 + 内联 `×` 删除按钮，点击 `×` 立即发出 `UiIntent::UpdateCardTags`）；
   - 下方单行紧凑输入框（提示 `输入标签后按 Enter 添加...`），按 `Enter` 去重后立即添加并清空输入框。
4. **Markdown 批注区（渲染态 / 编辑态切换）**、**双向链接区**与**操作区**（移出脑图 / 彻底删除）。

### 2.3 脑图标签过滤与强视觉区分规则（`gloss-graph` + `gloss-ui`）
- **`crates/gloss-graph`**（新增纯函数，零 UI 依赖）：
  - `pub fn collect_workspace_tags(snapshot: &WorkspaceSnapshot) -> Vec<String>`：汇总并按字典序去重返回工作区全部非空标签。
  - `pub fn card_matches_tag_filter(card: &Card, active_tags: &BTreeSet<String>) -> bool`：当 `active_tags` 为空时恒返回 `true`；非空时当卡片包含任意一个选中标签（OR 匹配，便于多选同时对比多类主题标签）返回 `true`。
- **`crates/gloss-ui/src/theme.rs`**：
  - 新增 `pub const FILTER_DIM_ALPHA: f32 = 0.20;`、`pub const FILTER_MATCH_STROKE_WIDTH: f32 = 2.0;` 及颜色透明度派生辅助函数 `pub fn with_alpha(color: egui::Color32, factor: f32) -> egui::Color32`（`color.gamma_multiply(factor)`），保证 `mindmap_pane.rs` 全程零硬编码 `Color32`。
- **`crates/gloss-ui/src/mindmap_pane.rs`**：
  - 脑图底部悬浮胶囊新增「标签」/「标签 (N)」按钮，点击弹出紧凑标签筛选浮层（`clamp_to_viewport`，多选标签胶囊 + 「全部显示」一键重置）。
  - 渲染时当 `!local.active_tag_filter.is_empty()`：
    - **连线（父子线 & 双链虚线）**：若两端任一节点不符合过滤标签，线色按 `theme::with_alpha(stroke_color, theme::FILTER_DIM_ALPHA)` 降至 `20%` 不透明度；
    - **不符合标签的节点**：先于符合节点绘制（退居背景层），卡片底色、边框、文字、页码微标、批注小框全部乘以 `theme::FILTER_DIM_ALPHA`（`20%`），内部截图 `egui::Image::tint(theme::with_alpha(theme::TINT_WHITE, theme::FILTER_DIM_ALPHA))` 同样降至 `20%`；
    - **符合标签的节点**：后绘制于前景层，`100%` 不透明度 + `2.0pt` `theme::ACCENT` 醒目高亮外框，截图与文字全彩清晰。

---

## 3. Phase 2 分 Crate 派发计划（Task Plan）

1. **Step 2.1 [`graph_worker` — 仅修改 `crates/gloss-graph/*`]**
   - 新增 `collect_workspace_tags` 与 `card_matches_tag_filter` 并从 `lib.rs` 导出，补充单元测试。
2. **Step 2.2 [`ui_worker` — 仅修改 `crates/gloss-ui/src/*`]**
   - `theme.rs` 新增 `FILTER_DIM_ALPHA`、`FILTER_MATCH_STROKE_WIDTH`、`TINT_WHITE`、`with_alpha`。
   - `view_model.rs` / `reader_pane.rs` / `shortcuts.rs` / `help_overlay.rs` / `lib.rs`：收敛为纯截图卡片，清理全部文本高亮/下划线工具状态与 UI 入口。
   - `inspector_pane.rs`：重构详情页——修复 `#N` 全宽标题双击/`F2` 编辑（`Enter`/失焦保存、清空恢复 `#N`、`C-g`/`Esc` 取消）、彻底移除「原文摘录（只读）」替换为顶部清晰截图预览（支持点击回溯）、标签区重构为 Chips + `Enter` 添加 + `×` 删除；全程严守 `INSPECTOR_WIDTH = 340.0` 防膨胀约束。
   - `mindmap_pane.rs`：统一纯截图卡片样式（无自定义标题时展示页码微标 + 截图预览），新增底部悬浮「标签」过滤入口与 `100%` vs `20%` 强视觉对比渲染。
   - 补充单元测试：详情页 `#6` 双击编辑与清空还原、标签 Chips 添加/删除、脑图标签过滤强对比区分、以及 30 帧检查器宽度无漂移回归验证。
3. **Step 2.3 [`app_worker` — 仅修改 `apps/gloss-app/*`]**
   - 清理 `controller.rs` 中已移除的 `UiIntent::ExtractTextExcerpt` 分支与相关测试，确保全部 E2E 测试通过纯截图链路。
4. **Step 2.4 [Phase 3 双重门禁 + Phase 4 交付]**
   - 全 Workspace `cargo fmt`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、零 `unsafe` 与 UI Design Tokens 审计；提交推送 `origin/main`（触发后台 Windows Release），随即同步更新 `ARCHITECTURE.md`、`README.md` 与本 FCR 为 `Completed` 并直接交付。

---

## 4. 验证记录（Verification）
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] Phase 3 双重门禁审计（零 `unsafe`、零硬编码颜色/圆角、右侧检查器 30 帧宽度恒定 `340pt`）

## 5. 回溯与回滚指引（Rollback）
本变更保留 `gloss-core` 与 `gloss-storage` 对历史旧数据库中文本锚点的只读兼容反序列化，零破坏性 Schema 变更；如需回滚，执行 `git revert` 对应提交即可无损恢复至基线（`0ab1f68`）。
