# [FCR-20261211-inspector-full-card-click] 修复右侧检查器「文档」与「卡片」列表整卡点击切换与悬停反馈

- **日期**：2026-12-11
- **状态**：Completed
- **关联模块**：`gloss-ui`（仅修改 `crates/gloss-ui/src/inspector_pane.rs`，其余 Crate 0 改动）
- **主线提交**：`45df6a3`
- **Windows Release**：[GlossGraph Latest Windows Build (45df6a3)](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)（CI Run `#48754469243`）

---

## 1. 问题根因与修复目标（Why）
- **根因**：[`crates/gloss-ui/src/inspector_pane.rs`](file:///home/antigravity/shouchengcheng/glossgraph/crates/gloss-ui/src/inspector_pane.rs) 中 `render_documents_tab`（L87–L162）与 `render_card_pool_tab`（L275–L370）仅将标题文本包在无边框 `Button` 中，整张圆角卡片（含格式徽章、页数/路径、缩略图与空白区域）不可点击且无悬停视觉反馈。
- **修复目标**：
  1. 将「文档」标签页每项整个圆角卡片设为点击热区，点击任意非按钮区域即可切换并打开该文档；
  2. 隔离卡片内「删除」按钮事件，点击「删除」仅触发删除确认流程，绝不穿透触发文档切换；
  3. 遵循 `theme.rs` Design Tokens，悬停整卡时显示柔和底色（`theme::SURFACE_SECONDARY`）与边框反馈（`theme::BORDER_STRONG`）并切换手型光标（`CursorIcon::PointingHand`）；
  4. 同步修复右侧「卡片」标签页的同类问题，实现整卡点击查看详情，并严格隔离「加入脑图」「彻底删除」按钮事件。

---

## 2. 变更与验证记录（Verification）
- [x] `cargo fmt --all -- --check`（PASS，0 差异）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（PASS，0 警告）
- [x] `cargo test --workspace`（PASS，共 **165 项测试 100% 通过**，含新增 2 项无头单测 `documents_tab_full_card_click_switches_document_and_delete_button_is_isolated` 与 `card_pool_tab_full_card_click_opens_details_and_action_buttons_are_isolated`）
- [x] Windows Release 自动构建与发布验证：CI Run `#48754469243` 全绿（3m18s，含 Windows 测试），已发布至 [`latest` Release](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)

## 3. 回溯与回滚指引（Rollback）
纯 UI 交互修复，不涉及任何数据模型或持久化变更；执行 `git revert 45df6a3` 即可无损回滚。
