# [FCR-20261210-003] 存量 UI 极简化、全中文界面与 PC 键鼠人体工程学重构（Apple HIG Retrofit）

- **日期**：2026-12-10
- **状态**：Completed
- **关联模块**：`gloss-ui` / `gloss-app` / `Cargo.toml`（底层 `gloss-core` / `gloss-storage` / `gloss-doc` / `gloss-graph` 严格只读不改）

---

## 1. 变更摘要与动机（Why）
当前 GlossGraph 已实现完整核心闭环，但初版 UI 采用英文工程验证式三栏布局，存在以下问题：
1. 顶部与左侧多层常驻工具栏挤占正文视野，右侧检查器常驻占用 ~24% 宽度，每个脑图节点内嵌 3 个常驻按钮造成视觉噪点。
2. 颜色、圆角与间距未统一成 Design Tokens，文本/截图摘录需长距离往返顶部工具栏，全局快捷键仅覆盖 Undo/Redo，状态提示常驻顶栏。
3. 界面全部文案为英文，且 `eframe` 未开启 `system_fonts` 回退特性，在中文桌面端（尤其是 Windows Release 环境）下直接渲染全中文 UI 会面临缺字方框（`□□□`）风险。

本次存量重构以 **Apple Human Interface Guidelines（Deference / Clarity / Progressive Disclosure）** 与 **PC 键鼠人体工程学（Fitts's Law / 单手键盘流 / 直接操纵）** 为基准，并将桌面端界面**100% 全面中文化（简体中文）**，在不触碰任何底层领域逻辑的前提下，重构为高视野占比、低视觉噪点、零往返就地交互且中文清晰可用的精读工作区。

> **说明**：当前会话环境未安装外部 `apple-design-skill` 文件，本规约严格对齐 Orchestrator 指令中锁定的 Apple HIG + PC 人体工程学红线与可验证指标。

## 2. 架构与范围影响（Impact）
- **底层 Crate 只读声明**：
  - `crates/gloss-core`、`crates/gloss-storage`、`crates/gloss-doc`、`crates/gloss-graph`：**零修改（100% 只读）**。经核对，现有 `Command` / `WorkspaceState` / `ForestIndex` / `LinkIndex` 已完整覆盖本次全部 UI 交互（含 `Enter` 新建同级兄弟节点，直接复用 `Command::CreateStandaloneCard` 传入选中节点的 `parent_id`）。
- **涉及的配置文件与 Crate（规划）**：
  - 根 `Cargo.toml`（仅 1 行特性增量）：为 `eframe` 启用 `system_fonts` 与 `clipboard` 特性（仍维持 `default-features = false`、`wgpu` 纯原生后端、禁用 `glow`），保障跨平台（Windows/macOS/Linux）CJK 字符按需加载系统字体与剪贴板中文粘贴。
  - `crates/gloss-ui`（保持 `#![forbid(unsafe_code)]`，严禁引入 DB/IO/storage/doc 依赖）：
    - `src/theme.rs`（新增）：固化 Design Tokens（4pt/8pt 间距刻度、4/8/12pt 圆角层级、低饱和中性 Surface 色板、唯一语义强调色 `#0A84FF`、柔和批注色板、字号层级、`apply_theme(&egui::Context)` 与基于 `cosmic-text` `fontdb` 的 `install_cjk_fallback_fonts`）。
    - `src/shortcuts.rs`（新增）：集中式键鼠快捷键解析与分发（中文输入框聚焦时自动让渡），输出纯 `UiIntent` 与本地瞬态视图控制。
    - `src/command_palette.rs`（新增）：`Cmd/Ctrl + K` 全中文极简悬浮命令与卡片/双链快搜浮层（基于内存中 `WorkspaceSnapshot` 与 `LinkIndex`，**不涉及 FTS5 或跨书检索**）。
    - `src/toast.rs`（新增）：底部全中文非阻塞自动消退 Toast 悬浮胶囊（支持单点击 `撤销` 快捷触发 `UiIntent::Undo`）。
    - `src/view_model.rs`（重构）：扩展瞬态 `UiLocalState`（就地选区 Popover 状态、渐进式披露检查器开关、`Cmd+K` 面板状态、锚点脉冲计时 `focus_pulse`、`Space` 抓手平移态、Toast 队列）与新增 `UiIntent`（如 `CreateSiblingCard` / `FocusMindMapNode` 等视图意图）。
    - `src/reader_pane.rs`（重构）：移除 6 层固定头部工具栏，改为全中文纯净正文画布 + 底部微浮胶囊（页码/缩放/模式）+ **选区就地上下文浮层（Contextual Popover）** + `Cmd/Ctrl + 滚轮` 缩放 + 1.2s 柔和锚点脉冲高亮。
    - `src/mindmap_pane.rs`（重构）：移除顶部重工具栏与节点内常驻 3 按钮，改为全中文纯净无限画布 + 极简悬浮微动作胶囊（选中/悬停节点时就地展示 `回溯` / `重挂` / `移出`）+ `Space + 拖拽` 平移 + `Cmd/Ctrl + 滚轮` 光标缩放 + `Tab`/`Enter`/`Delete`/`G` 键盘流。
    - `src/inspector_pane.rs`（重构）：改为**默认收起的渐进式披露全中文右侧抽屉**（`Cmd/Ctrl + I`、点击锚点或顶栏按钮按需展开，`Esc` 收起），完整保留原文快照、区域截图预览、Markdown 批注（附 `cosmic-text` 排版指标）、标签与正反链双向链接面板。
    - `src/lib.rs`（重构）：全中文极简 `≤32px` 细顶栏（> 90% 画面留给双栏正文与脑图）+ 统一装配双栏主区、渐进式检查器抽屉、就地 Popover、`Cmd+K` 浮层与非阻塞 Toast。
  - `apps/gloss-app`（保持 `#![forbid(unsafe_code)]`）：
    - `src/app.rs`（增量修改）：初始化时调用 `gloss_ui::apply_theme(&cc.egui_ctx)` 与 `gloss_ui::install_cjk_fallback_fonts(&cc.egui_ctx, &shaper)`；将原分散在 `app.rs` 的快捷键处理统一交由 `gloss_ui` 快捷键模块；接入锚点跳转脉冲触发、全中文文件对话框标题与非阻塞 Toast 消息投递（移除启动常驻 `Renderer:` 顶栏占用）；确保 60FPS 零主线程阻塞。
    - `src/controller.rs`（增量修改）：补充对新 `UiIntent`（如 `CreateSiblingCard`、跳转脉冲信号、全中文状态/错误 Toast 提示）的薄路由映射，不改变任何业务状态机逻辑。
- **数据模型 / SQLite Schema 变更**：
  - 无。
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [ ] 是
  - [x] 否（Crate 依赖方向与核心数据流保持不变）

## 3. UI、全中文文案与交互规约（Apple HIG + PC Ergonomics）

### 3.1 全中文界面与 CJK 字体保障
- **100% 简体中文界面**：顶栏、文档切换与操作菜单、PDF 阅读区提示与空状态、选区就地浮层、脑图节点微动作与空状态提示、卡片与双向链接检查器、命令/双链快搜面板（`Cmd/Ctrl + K`）、非阻塞 Toast 与撤销按钮、系统文件/目录选择弹窗标题（`打开 PDF 文档` / `选择重定位 PDF 所在文件夹`）全部统一为自然简洁的简体中文。
- **跨平台 CJK 字体渲染保障**：
  1. `eframe` 开启 `system_fonts`（内置 `egui_system_font_provider::SystemFontProvider`）与 `clipboard`。
  2. `crates/gloss-ui/src/theme.rs` 提供 `install_cjk_fallback_fonts(ctx: &egui::Context, shaper: &TextShaper)`，从 `cosmic-text` 的系统字体库（`fontdb`）按优先级检索常用中文字体（`Microsoft YaHei UI` / `Microsoft YaHei` / `PingFang SC` / `Noto Sans CJK SC` / `Source Han Sans SC` / `WenQuanYi Micro Hei` / `SimHei`），并将首款命中字体注册到 `egui::FontDefinitions` 的 `Proportional` 与 `Monospace` 回退链中，确保 Windows 打包版及 Linux/macOS 均不出现中文缺字方框。

### 3.2 Design Tokens（`crates/gloss-ui/src/theme.rs`）
- **间距刻度（4pt / 8pt Grid）**：`SPACE_XS=4`, `SPACE_SM=8`, `SPACE_MD=12`, `SPACE_LG=16`, `SPACE_XL=24`, `SPACE_2XL=32`。
- **圆角层级**：`RADIUS_SM=4`（标签/高亮块）、`RADIUS_MD=8`（按钮/输入框/脑图节点）、`RADIUS_LG=12`（悬浮胶囊/Popover/命令面板/Toast）。
- **中性表面与单一语义强调色**：
  - `SURFACE_CANVAS = #16171A`、`SURFACE_PRIMARY = #1D1F23`、`SURFACE_ELEVATED = #25282E`、`SURFACE_HOVER = #2E323A`
  - 发丝线描边：`BORDER_SUBTLE = rgba(255,255,255,18)`、`BORDER_STRONG = rgba(255,255,255,36)`
  - 文本层级：`TEXT_PRIMARY = #ECEEF2`、`TEXT_SECONDARY = #9CA3AF`、`TEXT_TERTIARY = #6B7280`
  - 唯一强调色：`ACCENT = #0A84FF`、`ACCENT_SOFT = rgba(10,132,255,42)`
  - 低饱和学术批注色：琥珀黄 `#E6C24C`、苔藓绿 `#5EB87A`、晴空蓝 `#5AA2E6`、柔玫粉 `#D97A9E`、淡紫 `#A484D9`（高亮填充 `alpha=68`）。
- **字号层级**：`FONT_CAPTION=11`, `FONT_BODY=13`, `FONT_SUBHEAD=14`, `FONT_TITLE=16`。

### 3.3 布局与渐进式披露（≥ 90% 内容视野）
- 顶栏压缩至 `≤ 32px` 极简细栏：文档切换胶囊（`选择文档…` / `打开 PDF` / `重定位路径`）+ `命令 ⌘K` + `自动排版` + `检查器 ⌘I`（含 `撤销`/`重做` 微按钮）。
- 默认双栏工作区：左侧 PDF 阅读区（~45%，可调）+ 右侧无限脑图画布（~55%），总主内容占比 `> 90%`。
- 次级面板（卡片属性、Markdown 批注、标签、双向链接与反链）默认隐藏，经 `Cmd/Ctrl + I`、点击文档锚点或点击顶栏 `检查器` 按钮按需滑出，`Esc` 一键收起。

### 3.4 就地交互与单手快捷键映射
- **选区就地上下文浮层（In-Place Popover）**：在 PDF 拖拽框选松手后，光标附近直接浮出极简中文操作条（5 色圆点 + `高亮` / `下划线` / `区域截图` + `入脑图` 开关），消除往返顶部工具栏。
- **节点悬浮微操作**：脑图节点正文仅呈现标题 + 批注微点 + 折叠箭头；选中/悬停时就地悬浮 `回溯原文` / `重挂` / `移出`（移出节点保留底层卡片与锚点），双击节点直接回溯。
- **快捷键速查**：
  - `Cmd/Ctrl + Z` / `Cmd/Ctrl + Shift + Z`（`Ctrl+Y`）：撤销 / 重做
  - `Cmd/Ctrl + K`：全局命令与卡片/双链快搜浮层
  - `Cmd/Ctrl + I`：展开/收起右侧卡片与反链检查器
  - `Cmd/Ctrl + O`：打开 PDF 文档
  - `Cmd/Ctrl + 0`：重置当前视图缩放
  - `Space + 左键拖拽`：脑图画布抓手平移
  - `Cmd/Ctrl + 滚轮`：阅读区/脑图区统一以光标为中心缩放
  - `Tab` / `Enter`：脑图快速建子节点 / 兄弟（或根）节点
  - `Backspace` / `Delete`：从脑图移除选中节点（保留底层卡片与锚点，附 Toast 撤销）
  - `G`：脑图选中节点一键回溯原文页帧并触发 `1.2s` 柔和锚点脉冲
  - `[` / `]` 或 `PageUp` / `PageDown`：文档翻页
  - `Esc`：分层无损取消（关闭 `Cmd+K` → 取消选区浮层 → 退出重挂模式 → 收起检查器）

### 3.5 行为与状态变化（Before vs. After）
- **变更前**：英文三栏常驻 + 顶栏/左栏/中栏多层固定工具栏 + 节点常驻按钮 + 仅支持 Undo/Redo 快捷键 + 静态硬橙色跳转框 + 顶栏常驻黄色状态文字 + 未注册系统 CJK 字体回退。
- **变更后**：全中文极简双栏（>90% 内容区）+ 统一 `theme.rs` Design Tokens + 跨平台 CJK 字体回退 + 渐进式披露检查器 + 选区就地上下文浮层 + 完整单手快捷键流与 `Cmd+K` 快搜 + 平滑锚点脉冲 + 非阻塞自动消退中文 Toast（带撤销）。
- **边界条件与异常处理**：
  - 文本输入框（批注、标签、`Cmd+K` 搜索框）获得焦点时，单键快捷键（`Space`、`Tab`、`Enter`、`Backspace`、`G`、`[`、`]`）自动让渡，仅保留 `Esc` 退出。
  - Popover 靠近画布边缘时自动夹紧在可视区域内，不裁切出界。
  - 无系统 CJK 字体文件（如纯最小化无头 CI 容器）时，`install_cjk_fallback_fonts` 优雅跳过不报错，继续稳定运行全部测试。
  - 现有全部功能零回归。

## 4. 验证记录（Verification）
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] Phase 3 双重门禁审计（工程红线 + Apple HIG/人体工程学指标 + 全中文 UI 与 CJK 字体检查）
- **核心测试用例（待 Phase 2/3 执行填报）**：
  1. `theme.rs` Design Tokens 4pt/8pt 网格、`apply_theme` 及 `install_cjk_fallback_fonts` 单元测试。
  2. `shortcuts.rs` 快捷键映射、输入框聚焦让渡及 `Esc` 分层退出单元测试。
  3. `reader_pane.rs` 选区拖拽触发就地 Popover（非直接盲提交）及点选高亮/下划线/截图输出正确 `UiIntent` 的无头测试。
  4. `command_palette.rs` 卡片模糊过滤与快速建双链单元测试。
  5. `toast.rs` 非阻塞自动消退计时与撤销按钮意图单元测试。
  6. 中文界面文案核查：确认 `crates/gloss-ui` 与 `apps/gloss-app` 用户可见文案全部为简体中文。
  7. `gloss-app` 全部现有 5 项测试（含 11 步 E2E 闭环）与新交互路径 100% 通过。

## 5. 回溯与回滚指引（Rollback）
本次变更仅限根 `Cargo.toml` 中 `eframe` 的 2 个特性标记及 `crates/gloss-ui`、`apps/gloss-app` 视图/交互层，零数据模型与 SQLite Schema 变更。如需回滚，直接 `git revert` 对应提交即可完整恢复至基线（`045d379`），用户本地数据库与截图文件完全兼容不受影响。
