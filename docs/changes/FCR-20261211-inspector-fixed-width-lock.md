# [FCR-20261211-inspector-fixed-width-lock] 锁死右侧检查器固定宽度，根治逐帧向左膨胀覆盖主视图

- **日期**：2026-12-11
- **状态**：Completed
- **关联模块**：`gloss-ui`（仅修改 `crates/gloss-ui/src/{theme,lib,inspector_pane}.rs`，其余 Crate 0 改动）
- **主线提交**：`5dd5578`
- **Windows Release**：[GlossGraph Latest Windows Build (5dd5578)](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)（CI Run `#48762910958`）

---

## 1. 故障根因与修复方案（Why & Fix）
- **根因**：
  1. [`crates/gloss-ui/src/lib.rs#L445-L457`](file:///home/antigravity/shouchengcheng/glossgraph/crates/gloss-ui/src/lib.rs#L445-L457) 中 `egui::Panel::right("gloss_inspector_pane")` 配置了 `.resizable(true).default_size(340.0).min_size(240.0)`，缺少固定宽度锁定与上限约束；
  2. [`crates/gloss-ui/src/inspector_pane.rs`](file:///home/antigravity/shouchengcheng/glossgraph/crates/gloss-ui/src/inspector_pane.rs) 内卡片容器在 `Frame` 内直接使用外层 `ui.available_width()` 设置宽度，叠加 `Frame` 的 `inner_margin` 与 `stroke` 后向父级 `ScrollArea` / `Panel::right` 反馈更大宽度，形成逐帧向左膨胀的正反馈循环，最终覆盖左侧阅读区与中间脑图。
- **修复方案**：
  1. 在 `crates/gloss-ui/src/theme.rs` 中定义 `pub const INSPECTOR_WIDTH: f32 = 340.0;`；
  2. 对 `egui::Panel::right("gloss_inspector_pane")` 强制配置 `.resizable(false).exact_size(theme::INSPECTOR_WIDTH).min_size(theme::INSPECTOR_WIDTH).max_size(theme::INSPECTOR_WIDTH)`，并在面板内部显式限制 `set_min_width` / `set_max_width`；
  3. 全面排查「文档」「卡片」「详情」三个标签页内的 `Frame`、`ScrollArea` 与文本控件：新增 `card_frame_inner_width` 扣除 `Frame` 内边距、边框与安全余量后再分配子元素宽度，`TextEdit::multiline` 绑定 `wrap_width`，并对长文件名、相对路径、卡片标题与双链按钮开启单行截断（`.truncate()`）；
  4. 新增 30 帧多标签页无头回归测试 `inspector_panel_width_stays_strictly_fixed_across_frames_and_tab_switches`，断言检查器左边界像素坐标与宽度在 30 帧内恒定为 `INSPECTOR_WIDTH`（零像素漂移）。

---

## 2. 验证记录（Verification）
- [x] `cargo fmt --all -- --check`（PASS，0 差异）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（PASS，0 警告）
- [x] `cargo test --workspace`（PASS，共 **166 项测试 100% 通过**，含 30 帧检查器宽度恒定回归测试）
- [x] Windows Release 自动构建与发布验证：CI Run `#48762910958` 全绿（2m43s，含 Windows 测试），已发布至 [`latest` Release](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)

## 3. 回溯与回滚指引（Rollback）
纯 UI 布局与宽度约束修复，不涉及任何数据模型或持久化变更；执行 `git revert 5dd5578` 即可无损回滚。
