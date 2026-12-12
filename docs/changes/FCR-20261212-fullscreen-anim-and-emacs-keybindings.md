# [FCR-20261212-fullscreen-anim-and-emacs-keybindings] 命令面板滚动条贴边修复、全屏视图动画切换与 Emacs 风格快捷键重构

- **日期**：2026-12-12
- **状态**：Completed
- **关联模块**：`gloss-ui` / `gloss-app`（底层 `gloss-core` / `gloss-storage` / `gloss-doc` / `gloss-graph` 严格 0 改动）
- **主线提交**：`004e97a`
- **Windows Release**：[GlossGraph Latest Windows Build (004e97a)](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)（CI Run `#48915617065`）

---

## 1. 变更摘要与动机（Why）

围绕桌面键盘流与专注阅读体验，本次迭代完成 3 项 UI/交互升级，严格遵守 `AGENTS.md` 分层红线、零 `unsafe`、100% 简体中文界面与 Apple HIG 克制美学准则：
1. **修复命令面板滚动条未贴合最右侧**：将命令面板 `ScrollArea::vertical()` 显式配置 `.auto_shrink([false, false])`，并让每行结果占满 `ui.available_width()`，使滚动条紧贴面板右边缘。
2. **一键全屏文档 / 全屏脑图与平滑动画切回分栏**：引入三态视图模式 `WorkspaceLayoutMode { Split, DocumentOnly, MindMapOnly }` 与 `220ms` 三次缓出（Cubic Ease-Out）分栏动画，支持摘录/「定位脑图」/「回溯原文」自动动画回弹至分栏，且动画期间严禁逐帧触发 PDF 重新光栅化。
3. **Emacs 风格快捷键体系全面重构**：落地轻量前缀键状态机（`C-x` / `C-c` / `C-h`，`2s` 超时或 `C-g` 立即取消，左下角极简回显胶囊），全面重构全局/窗口/文档/导航/脑图快捷键，并同步更新 `F1` / `C-h ?` 速查面板与 UI 提示文案。

---

## 2. 核心设计：动画插值与 Emacs 前缀键状态机

### 2.1 三态视图模式与 `220ms` Ease-Out 动画插值（`crates/gloss-ui/src/view_model.rs` & `lib.rs`）
- **状态定义**：
  ```rust
  pub enum WorkspaceLayoutMode { Split, DocumentOnly, MindMapOnly }
  pub enum WorkspaceFocusPane { Document, MindMap }
  pub struct SplitAnimation {
      pub from: f32,
      pub to: f32,
      pub started_at: Instant,
      pub duration_ms: u64, // 220ms
  }
  ```
- **插值公式（`sample_split_animation`）**：
  - 归一化进度 $t = \mathrm{clamp}(\text{elapsed\_ms} / 220.0,\ 0.0,\ 1.0)$；
  - 三次缓出曲线 $e(t) = 1 - (1 - t)^3$；
  - 当前渲染分栏比例 $r(t) = \text{from} + (\text{to} - \text{from}) \cdot e(t)$；
  - 目标比例映射：`DocumentOnly -> 1.0`、`MindMapOnly -> 0.0`、`Split -> last_split_ratio.clamp(0.20, 0.80)`。
- **性能与防抖约束**：
  - 动画进行期间（`local.split_anim.is_some()`），`reader_pane.rs` 暂停发射 `UiIntent::SyncVisiblePages`（仅实时缩放已有 GPU 纹理维持 60FPS），`gloss-app` 驱动持续重绘直至动画完成；
  - 动画抵达 `t >= 1.0` 的首帧清除 `split_anim`，立即放行一次高清瓦片重渲染。
- **自动回弹联动**：
  - `DocumentOnly` 模式下发出 `CreateTextExcerpt` / `CreateRegionExcerpt` / `LocateAnchorInMindMap` 时，自动调用 `transition_layout_mode(Split)` 带动画切回分栏；
  - `MindMapOnly` 模式下发出 `JumpToCardSource` / `JumpToAnchor` 时，自动调用 `transition_layout_mode(Split)` 带动画切回分栏。
- **顶栏三段式极简控件**：顶栏提供紧凑三段式按钮 `文档` | `分栏` | `脑图`（使用 `theme.rs` Design Tokens）。

### 2.2 Emacs 前缀键状态机（`crates/gloss-ui/src/shortcuts.rs`）
- **状态模型**：
  ```rust
  pub enum KeyPrefix { CtrlX, CtrlC, CtrlH }
  pub struct PendingKeyPrefix {
      pub prefix: KeyPrefix,
      pub started_at: Instant, // 2000ms 超时自动失效
  }
  ```
- **状态转移规则**：
  1. 任意时刻（含输入框聚焦态）按下 **`C-g`**（或 `Esc`）：若存在 `pending_key_prefix` 则立刻清空并返回；否则执行分层无损取消（关闭帮助/文档库/删除确认/命令面板/行内编辑/选区/专注模式/多选/检查器）。
  2. 超过 `2000ms` 无后续按键时，`pending_key_prefix` 自动失效清零。
  3. 非输入框聚焦态下按下 `C-x` / `C-c` / `C-h`：进入对应前缀等待态，并在画布左下角渲染极简回显胶囊（`C-x -` / `C-c -` / `C-h -`）。
  4. 前缀等待态下收到第二个按键：命中映射则执行动作并清空前缀；未命中则直接清空前缀且不向单键逻辑泄漏。
  5. **输入框焦点隔离**：在批注 `TextEdit`、行内标题编辑或命令面板搜索框聚焦时，屏蔽所有无修饰键及冲突单键；但 `C-g` 全局生效，且命令面板聚焦时 `C-n` / `C-p` 正常上下移动选中项。

### 2.3 Emacs 快捷键映射全表

| 类别 | 快捷键 | 动作说明 |
| :--- | :--- | :--- |
| **全局** | `M-x`（兼容 `Ctrl/Cmd+K`） | 打开 / 关闭命令面板 |
| | `C-g`（兼容 `Esc`） | 万能取消（前缀 / 浮层 / 选区 / 专注模式） |
| | `C-/`（兼容 `Ctrl/Cmd+Z`） | 撤销 |
| | `C-S-/`（兼容 `Ctrl/Cmd+Shift+Z`） | 重做 |
| | `C-h ?` / `F1` | 打开 / 关闭快捷键速查面板 |
| **窗口与视图** | `C-x 1` | 当前焦点面板（文档或脑图）动画全屏 |
| | `C-x 2` / `C-x 3` | 动画恢复左右分栏 |
| | `C-x o` | 切换文档 / 脑图焦点（全屏态自动切回分栏） |
| | `C-x 0` | 切换右侧检查器显示 / 隐藏 |
| | `M-1` / `M-2` / `M-3` | 动画直达 全屏文档 / 左右分栏 / 全屏脑图 |
| **文档** | `C-x C-f` | 导入文档至当前工作文件夹 |
| | `C-x b` | 打开命令面板快速切换文档 |
| | `C-x k` | 关闭当前文档标签并释放 CPU/GPU 内存 |
| | `C-x →` / `C-x ←` | 切换下一个 / 上一个已打开文档标签 |
| **导航** | `C-v` / `M-v` | 文档下一页 / 上一页 |
| | `M-<` / `M->` | 文档首页 / 末页 |
| | `C-n` / `C-p` / `C-f` / `C-b` | 命令面板上下选择 / 脑图节点下、上、右、左漫游 |
| | `C-l` | 脑图一键居中适图 |
| **脑图** | `C-c g` | 双向回溯（文档选中摘录框 -> 定位脑图；脑图选中卡片 -> 回溯原文） |
| | `C-c f` | 切换当前分支专注模式（Hoist） |
| | `C-c l` | 切换跨分支双链虚线显隐 |
| | `C-c a` | 切换全局脑图卡片批注小框显隐 |
| | `C-c r` | 脑图自适应包围盒自动排版 |
| | `C-c k` | 从脑图移出当前选中节点 |

---

## 3. Phase 2 分 Crate 任务派发计划（Task Plan）

1. **Step 2.1 [`ui_worker` — 仅修改 `crates/gloss-ui/src/*`]**
   - **`command_palette.rs`**：`ScrollArea::vertical().auto_shrink([false, false])` + 每行占满 `ui.available_width()`；支持 `C-n` / `C-p` 上下选择与 `C-g` 关闭；更新命令面板内快捷键提示文案为 Emacs 风格。
   - **`view_model.rs`**：新增 `WorkspaceLayoutMode`、`WorkspaceFocusPane`、`SplitAnimation`、`KeyPrefix`、`PendingKeyPrefix`、`sample_split_animation` 与 `transition_layout_mode`。
   - **`lib.rs`**：顶栏新增极简三段式 `文档 | 分栏 | 脑图` 切换按钮与 `M-x` 提示文案；驱动 `220ms` Ease-Out 分栏动画与自动回弹联动（`DocumentOnly` 摘录/定位脑图 -> `Split`；`MindMapOnly` 回溯原文 -> `Split`）；渲染左下角前缀键回显胶囊。
   - **`reader_pane.rs` & `mindmap_pane.rs`**：动画期间抑制 `SyncVisiblePages` 防止逐帧光栅化；点击面板自动更新 `active_focus_pane`。
   - **`shortcuts.rs` & `help_overlay.rs`**：完整落地 Emacs 前缀键状态机与上表全部快捷键，严格输入框焦点隔离，并同步更新 `F1` / `C-h ?` 速查面板。
   - **单元测试**：补齐 `sample_split_animation` 缓动与边界测试、自动回弹联动测试、Emacs 前缀状态机（`C-x`/`C-c`/`C-h`、2s 超时、`C-g` 取消、输入框隔离与命令面板 `C-n`/`C-p`）测试、命令面板滚动条贴边布局测试。
2. **Step 2.2 [`app_worker` — 仅修改 `apps/gloss-app/src/app.rs`]**
   - 在 `GlossDesktopApp::ui` 的重绘判定中加入 `self.local.split_anim.is_some() || self.local.pending_key_prefix.is_some()`，确保 `220ms` 动画流畅 60FPS 播放与 `2s` 前缀超时自动收起。
3. **Step 2.3 [Phase 3 双重门禁 + Phase 4 交付与 Windows Release]**
   - 全 Workspace `cargo fmt`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、零 `unsafe` 与 UI Design Tokens 审计；提交推送 `origin/main` 并验证 GitHub Actions Windows Release 自动构建发布；同步更新 `README.md` 与本 FCR 为 `Completed`。

---

## 4. 实际修改文件与验证记录（Verification）

### 4.1 实际修改文件清单（`004e97a`）
- **`crates/gloss-ui`**：`src/view_model.rs`、`src/command_palette.rs`、`src/reader_pane.rs`、`src/shortcuts.rs`、`src/help_overlay.rs`、`src/lib.rs`
- **`apps/gloss-app`**：`src/app.rs`
- **`gloss-core` / `gloss-storage` / `gloss-doc` / `gloss-graph`**：**0 改动**
- **文档**：`README.md`、`docs/changes/FCR-20261212-fullscreen-anim-and-emacs-keybindings.md`

### 4.2 门禁与发布验证
- [x] `cargo fmt --all -- --check`（PASS，0 差异）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（PASS，0 警告）
- [x] `cargo test --workspace`（PASS，共 **170 项测试 100% 通过**：`gloss-core` 36 / `gloss-doc` 26 / `gloss-graph` 22 / `gloss-storage` 21 / `gloss-ui` 47 / `gloss-app` 18）
- [x] Phase 3 双重门禁审计：全 Workspace 零 `unsafe`、`crates/gloss-ui` 零硬编码颜色/圆角、底层 4 Crate 严格 0 改动
- [x] Windows Release 自动构建与发布验证：CI Run `#48915617065` 全绿（3m13s，含 Windows 测试），已发布 `gloss-app-windows-x86_64.exe`、`glossgraph-windows-x86_64.zip`、`SHA256SUMS.txt` 至 [`latest` Release](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)

## 5. 回溯与回滚指引（Rollback）
纯 UI 交互、动画与快捷键重构，零数据模型与持久化变更；如需回滚，执行 `git revert 004e97a` 即可无损恢复至基线（`57c936b`）。
