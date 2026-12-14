# [FCR-20261212-screenshot-only-cards-and-tag-filter] 纯截图卡片收敛、详情面板重构、#N 标题双击编辑修复与脑图标签过滤

- **日期**：2026-12-12
- **状态**：Completed
- **关联模块**：`gloss-graph` / `gloss-ui` / `gloss-app`（`gloss-core` / `gloss-storage` / `gloss-doc` 保持旧库只读兼容、0 改动）

---

## 1. 变更摘要与动机（Why）

为彻底收敛核心精读心智、消除冗余文本划线路径并强化知识卡片的标签可视化筛选能力，本次迭代完成 3 项架构与交互重构，严格遵守 `AGENTS.md` 分层红线、全 Workspace 零 `unsafe`、右侧检查器固定 `340pt` 宽度（严禁宽度膨胀回归）与 Apple HIG 极简美学：

1. **卡片类型收敛为纯截图卡片**：移除文档划线、文本高亮摘录的全部交互入口、工具栏状态、快捷键与渲染分支；文档区左键框选唯一对应「生成区域截图卡片」；脑图卡片与侧边栏卡片列表统一采用纯截图卡片视觉样式（无自定义标题时不渲染顶部标题区，直接呈现页码微标与截图预览）。*（注：`gloss-core` / `gloss-storage` 底层保留对历史旧数据库中 `AnchorPayload::Text` 的只读反序列化兼容，避免存量 `.glossgraph/glossgraph.db` 升级报错。）*
2. **重构右侧「详情」面板并修复 `#6` 无法双击编辑**：
   - 顶部标题行改造为全宽可交互区：未命名时显示 `#N` + 柔和提示 `双击命名...`，双击整行（或按 `F2`）立即切换为聚焦的 `TextEdit` 输入框，`Enter`/失焦保存自定义标题（清空则恢复默认 `None` 仅显示 `#N`），`C-g`/`Esc` 无损取消；
   - 彻底删除「原文摘录（只读）」区块，改为在标题下方直接展示清晰自适应的卡片截图预览（严格遵循 `card_frame_inner_width` 防膨胀），点击截图或「回溯原文」按钮一键回溯定位；
   - 标签区重构为紧凑胶囊（Chips）交互：输入后按 `Enter` 直接添加标签、点击每个胶囊上的 `×` 即时移除。
3. **脑图按标签过滤显示与强视觉区分**：
   - 在脑图底部悬浮控制栏增加极简「标签」过滤入口（默认全部正常显示；点击展开紧凑浮层，支持对工作区已有标签单选/多选过滤及一键「全部显示」重置）；
   - **强对比视觉层级**（拓扑位置严格不变）：符合筛选条件的卡片保持 `100%` 不透明度 + 醒目 `2pt` `theme::ACCENT` 外框、全彩清晰截图；不符合条件的卡片（底色、边框、文字、内部截图纹理、批注小框及关联连线）整体降至 `~20%` 不透明度退居背景层。

---

## 2. 实际修改文件与验证记录（Verification）

### 2.1 实际修改文件清单
- **`crates/gloss-graph`**：`src/filter.rs`（新增）、`src/lib.rs`
- **`crates/gloss-ui`**：`src/theme.rs`、`src/view_model.rs`、`src/reader_pane.rs`、`src/inspector_pane.rs`、`src/mindmap_pane.rs`、`src/shortcuts.rs`、`src/help_overlay.rs`、`src/lib.rs`
- **`apps/gloss-app`**：`src/controller.rs`、`tests/e2e_closed_loop.rs`
- **`docs`**：`docs/changes/FCR-20261212-screenshot-only-cards-and-tag-filter.md`

### 2.2 门禁与测试验证
- [x] `cargo fmt --all -- --check`（PASS，0 差异）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（PASS，0 警告）
- [x] `cargo test --workspace`（PASS，共 **180 项测试 100% 通过**：`gloss-core` 36 / `gloss-doc` 29 / `gloss-graph` 24 / `gloss-storage` 21 / `gloss-ui` 51 / `gloss-app` 19）
- [x] 新增单测全绿：`collect_workspace_tags_deduplicates_trims_ignores_empty_and_sorts_deterministically`、`card_matches_tag_filter_handles_empty_single_multi_and_untagged_cards`、`details_panel_double_click_default_seq_title_edits_saves_and_clears_back_to_seq`、`details_panel_tag_chips_add_on_enter_and_remove_on_cross_without_readonly_excerpt`、`mindmap_tag_filter_popover_toggles_tags_and_resets_to_all`
- [x] Phase 3 双重门禁审计：全 Workspace 零 `unsafe`、`crates/gloss-ui` 零硬编码颜色/圆角、右侧检查器 30 帧宽度恒定 `340pt` 回归测试通过

## 3. 回溯与回滚指引（Rollback）
本变更保留 `gloss-core` 与 `gloss-storage` 对历史旧数据库中文本锚点的只读兼容反序列化，零破坏性 Schema 变更；如需回滚，执行 `git revert` 对应提交即可无损恢复。
