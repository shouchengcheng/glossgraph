# AGENTS.md — GlossGraph 开发边界与协作规范

本文件定义了 **GlossGraph** 项目的架构边界、代码红线以及强制性的文档回溯流程。所有人类开发者与 AI 编程助手（Agent）在编写、修改或重构任何代码前，必须严格遵守本规范。

> **Android 开发入口**：如进行 Android 端开发，**强制将工作目录切换至 `android/` 文件夹**，并仅以 `android/AGENTS.md` 中的规则为准。

---

## 1. 项目定位与范围边界（Scope Boundaries）

**GlossGraph** 是一款基于 **纯 Rust（Option B）** 打造的跨平台（Windows / Linux / macOS）PC 桌面端精读与知识整理工具，专注于键鼠工作流。

### 必须聚焦的核心闭环（In-Scope）
1. **文档阅读与基础批注**：PDF（初期核心）渲染、文本高亮、下划线、基础批注。
2. **多形式摘录**：文本摘录、矩形区域截图摘录，所有摘录必须绑定不可变原文锚点（Anchor）。
3. **脑图联动**：无限画布思维导图（森林结构），支持摘录直接入图、节点拖拽重排、点击节点一键回溯原文页帧。
4. **卡片双向链接**：知识卡片之间的任意有向/双向关联（Bidirectional Links）与反链面板查询。

### 严禁引入的非目标功能（Non-Goals / Hard Exclusions）
为保持极致的轻量、低内存占用与代码纯粹性，**严禁**开发或引入以下功能：
- ❌ 手写笔迹引擎 / 压感墨水渲染（Stylus / Handwriting Ink）
- ❌ 内置词典、在线翻译、内嵌网页浏览器（WebView / Browser）
- ❌ 云同步后端服务、多端账号系统（初期严格保持 Local-First）
- ❌ 任何基于 Web 技术栈的 UI 方案（严禁引入 Electron、Tauri、WebView、Node.js 或 JS/TS 运行时）

---

## 2. 技术栈与 Crate 分层红线

本项目采用 **Cargo Workspace** 管理，严格执行**单向依赖原则**。

### Crate 职责与依赖边界
```text
gloss-app (二进制入口 / 窗口生命周期 / 线程池装配)
  ├── gloss-ui      (纯 Rust GUI: egui/iced + wgpu 渲染管线 + cosmic-text 排版)
  ├── gloss-doc     (PDFium FFI 封装 + 归一化坐标提取 + LRU 瓦片缓存)
  ├── gloss-graph   (脑图树布局算法 + 双向邻接表索引 + 防环校验)
  └── gloss-storage (SQLite WAL 持久化 + FTS5 全文检索 + 数据库迁移)
        └── gloss-core (唯一事实来源: 领域模型 + Command/Event + Undo/Redo 栈)
```

### 强制分层规则
1. **`gloss-core` 纯净性**：`gloss-core` 严禁依赖任何 UI 库（`wgpu`、`egui`/`iced`）、数据库驱动（`rusqlite`）或 PDF FFI 库。它只包含纯 Rust 数据结构、状态机逻辑、命令定义与单元测试。
2. **UI 层无业务逻辑**：`gloss-ui` 仅作为视图投影与输入采集层，严禁直接读写 SQLite 或直接修改核心图谱状态；所有状态变更必须封装为 `Command` 发送至核心层处理。
3. **FFI 隔离**：所有 `unsafe` 代码必须严格隔离在 `gloss-doc` 的 PDFium FFI 边界模块内。每一处 `unsafe` 块上方**必须**附带 `// SAFETY: ...` 注释说明内存安全不变量。业务 Crate 中严禁出现 `unsafe`。

---

## 3. 性能、并发与资源红线

1. **主线程零阻塞**：UI 主线程帧预算为 $16.6\text{ ms}$（60 FPS）。严禁在主线程执行磁盘文件读取、SQLite 事务刷盘、PDF 页面光栅化或大文件哈希计算。
2. **有界队列与背压**：所有后台 Worker（PDF 渲染、缩略图裁剪）必须使用有界通道（Bounded Channel）配合取消令牌（CancellationToken），快速翻页时自动丢弃视口外的过期渲染任务。
3. **内存硬配额**：PDF 瓦片缓存必须受控于 LRU 内存上限（默认 $\le 256\text{ MB}$），禁止全量缓存文档页面位图。
4. **防抖落盘**：高频交互（如拖拽脑图节点坐标）必须采用“内存乐观更新 + 防抖（300ms）批量 SQLite 事务写入”，禁止每次鼠标移动触发磁盘写操作。

---

## 4. 文档目录与强制功能变更回溯规范（CRITICAL）

本项目将架构文档与功能变更记录作为一等公民进行管理，目录规划如下：
- `docs/architecture/`：存放系统整体架构文档、子模块设计文档与 ADR（架构决策记录）。
- `docs/changes/`：存放每一次功能新增、功能修改、数据结构变更的**功能变更文档（Feature Change Record, FCR）**。

### 强制要求：任何功能变更必须同步维护 FCR
**无论变更大小，凡涉及新增功能、修改现有交互行为、调整数据模型/SQLite Schema 或修改核心架构，必须执行以下闭环，否则视为任务未完成：**

1. **创建/更新变更文档**：
   - 在 `docs/changes/` 目录下，基于 `docs/changes/TEMPLATE.md` 创建独立的变更文档。
   - 文件命名规范：`YYYYMMDD-NNN-<kebab-case-slug>.md`（例如：`20261210-001-pdf-region-excerpt.md`）。
2. **必须包含的核心回溯信息**：
   - **变更摘要与动机（Why）**：解决什么问题，关联哪个需求或 Bug。
   - **架构与模块影响范围（Impact）**：涉及哪些 Crate、哪些核心结构体或 SQLite 表结构变更。
   - **状态与数据流变化（Before / After）**：明确变更前后的行为差异与边界条件。
   - **验证与测试记录（Verification）**：单元测试、集成测试或手动验证步骤。
   - **回溯与回滚指引（Rollback）**：若该变更引发回归，如何安全回退（特别是涉及 Schema 迁移时）。
3. **同步更新架构文档**：
   - 若变更影响了模块边界、核心数据模型或状态机，必须同步更新 `docs/architecture/ARCHITECTURE.md` 中对应的章节。

---

## 5. 代码交付门禁（Definition of Done）

在提交代码或向用户报告任务完成前，必须依次通过以下检查：
1. `cargo fmt --all -- --check` 通过（无格式差异）。
2. `cargo clippy --workspace --all-targets -- -D warnings` 通过（零警告）。
3. `cargo test --workspace` 全部通过（新增核心逻辑必须附带单元测试）。
4. 已按第 4 节要求在 `docs/changes/` 中创建/更新对应的功能变更文档。