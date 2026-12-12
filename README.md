# GlossGraph

**GlossGraph** 是一款基于 **纯 Rust 原生架构（Option B）** 打造的跨平台（Windows / Linux / macOS）PC 桌面端精读与知识图谱整理工具，专注于高效键鼠工作流、极低内存驻留与 60 FPS 流畅交互。

- **纯 Rust 零外部 DLL**：使用 `eframe / egui` + `wgpu` + `cosmic-text` + 纯 Rust PDF 引擎 [`hayro`](https://crates.io/crates/hayro)（内置字体与 CMap）+ SQLite WAL（`rusqlite` bundled），全 Workspace 强制 `#![forbid(unsafe_code)]`，无 Electron / Tauri / WebView / JS 运行时，也无需附带任何外部动态库。
- **文件夹即工作区（Folder-First Vault）**：选择一个本地 PDF 文件夹即可自包含管理，所有数据库、区域截图与可选回收目录统一存放在 `<工作文件夹>/.glossgraph/` 中。

---

## 核心功能闭环

1. **多格式连续平滑滚动阅读与基础批注**
   - 纯 Rust 零 DLL 支持 **PDF**（`hayro`）、**图片**（`.png/.jpg/.jpeg/.webp`）、**Markdown**（`.md`）、**纯文本**（`.txt`）与 **EPUB**（`.epub`）；流式文档采用固定逻辑页宽（`595 × 842 pt`）虚拟分页，窗口缩放时页帧与锚点坐标零漂移。
   - 连续垂直虚拟滚动（Continuous Virtual Scroll），默认适应左侧面板宽度（Fit-to-Width），仅渲染视口可见页及上下各 1 页缓存；双栏分割线支持 `10pt` 热区平滑拖拽（`20%–80%`、双击重置 `50%/50%`、拖拽期防抖不卡顿）。
   - 支持文本高亮、下划线、矩形区域截图摘录（8 个控制柄可随时调整选区并异步重新裁剪），空白处单击立即取消选中，紧凑浮层定位在选区外侧不遮挡正文。
2. **知识卡片、Markdown 批注与脑图森林联动**
   - 无限画布脑图（森林结构），支持摘录直接入图、节点内实时显示区域截图预览、卡片下方 **Markdown 渲染批注小框**（标题/粗体/斜体/列表/引用/代码块，按 `(哈希, 宽度)` 缓存零每帧重解析，支持单卡折叠与全局一键显隐）、未自定义标题时隐藏标题区（以 `#1`、`#2` 递增编号标识）。
   - 支持框选多选批处理（批量移动/改色/成组/移出）、卡片合并（`1 Card : N Anchors`，原子撤销）、分支折叠与分支专注（Hoist）、自适应真实包围盒自动排版（同级截图/文本/批注卡片零重叠），以及点击节点 1 帧内精准回溯并脉冲高亮原文锚点。
3. **快捷命令面板、双链与独立文档/卡片库**
   - `Ctrl/Cmd + K` 全局命令面板按「文档」「卡片」「命令」分组展示，支持按格式徽章（`PDF`/`IMG`/`MD`/`TXT`/`EPUB`）与标题快搜并按 `Enter` 直接打开。
   - $O(1)$ 内存双向邻接表索引，支持在脑图画布以跨分支虚线贝塞尔曲线可视化与 `Alt + 拖拽` 快速建链；侧边栏提供独立 `文档` | `卡片` | `详情` 标签页，区分**移出脑图**与**彻底删除**（单事务级联清理数据库并同步删除无引用磁盘截图）。
4. **文件夹工作区拷贝导入与指纹自愈**
   - 支持对话框或直接拖拽外部文档到窗口拷贝至当前工作文件夹，同名文件按 `BLAKE3` 哈希自动去重复用或追加序号防覆盖，导入后自动刷新索引并打开；同时支持指纹自愈重命名/移动文档与可选移入 `.glossgraph/trash/` 安全删除。

---

## 非目标功能（Non-Goals）

为保持极致轻量、低内存占用与代码纯粹性，GlossGraph 明确**不包含**：
- 手写笔迹引擎 / 压感墨水渲染
- 内置词典、在线翻译、内嵌网页浏览器（WebView / Browser）
- 云同步后端服务与多端账号系统（严格保持 Local-First）
- 任何基于 Web 技术栈（Electron / Tauri / Node.js / JS / TS）的 UI 方案

---

## 仓库与 Workspace 目录结构

```text
glossgraph/
├── AGENTS.md                        # 开发边界、Crate 分层红线与 FCR 强制回溯规范
├── Cargo.toml                       # Cargo Workspace 根配置
├── LICENSE                          # MIT License (2026)
├── README.md                        # 本说明文档
├── docs/
│   ├── architecture/ARCHITECTURE.md # Option B 纯原生整体架构设计文档
│   └── changes/                     # 功能变更记录（Feature Change Records, FCR）
├── crates/
│   ├── gloss-core/                  # 唯一事实来源：领域模型、Command/Event、Undo/Redo 栈（零 UI/DB/IO 依赖）
│   ├── gloss-storage/               # SQLite WAL 持久化、Schema v3 迁移、防抖单写者与磁盘截图清理
│   ├── gloss-doc/                   # 纯 Rust hayro PDF 渲染、区域截图、LRU 瓦片缓存、工作文件夹扫描
│   ├── gloss-graph/                 # 自适应包围盒脑图森林布局、防环校验、双向邻接表索引
│   └── gloss-ui/                    # 原生 GUI (egui + wgpu + cosmic-text)、Design Tokens 与交互投影层
└── apps/
    └── gloss-app/                   # 桌面端二进制入口、工作文件夹配置与多线程 Runtime 装配
```

### Folder-First 工作区数据布局

```text
<你的 PDF 文件夹>/
├── paper-a.pdf
├── sub/paper-b.pdf
└── .glossgraph/
    ├── glossgraph.db                # SQLite WAL 数据库（文档索引、锚点、卡片、脑图、双链）
    ├── blobs/                       # 区域截图 PNG 资产（BLAKE3 内容寻址）
    └── trash/                       # 可选安全回收目录（仅在删除文档勾选回收时生成）
```

---

## 核心快捷键概览（Emacs 风格）

| 类别 | 快捷键 | 功能说明 |
| :--- | :--- | :--- |
| **全局** | `M-x`（兼容 `Ctrl/Cmd + K`） | 打开全局命令面板（`nucleo-matcher` 多词跳字模糊搜索文档/卡片/命令） |
| | `C-g`（兼容 `Esc`） | 万能分层取消（取消前缀键 → 关闭浮层 → 退出专注 → 清空选区） |
| | `C-/` / `C-S-/` | 撤销 / 重做（兼容 `Ctrl/Cmd + Z` / `Ctrl/Cmd + Shift + Z`） |
| | `C-h ?` 或 `F1` | 打开快捷键与操作速查面板 |
| **窗口与视图** | `C-x 1` | 当前焦点面板（文档或脑图）220ms 动画全屏 |
| | `C-x 2` / `C-x 3` | 动画恢复左右分栏 |
| | `C-x o` | 切换文档 / 脑图焦点（全屏态自动动画切回分栏） |
| | `C-x 0` | 切换右侧检查器显示 / 隐藏 |
| | `M-1` / `M-2` / `M-3` | 动画直达 全屏文档 / 左右分栏 / 全屏脑图 |
| **文档** | `C-x C-f` | 导入文档至当前工作文件夹 |
| | `C-x b` | 打开命令面板快速切换文档 |
| | `C-x k`（兼容 `Ctrl/Cmd + W`） | 关闭当前文档标签并立即销毁解析实例与 CPU/GPU 缓存 |
| | `C-x →` / `C-x ←`（兼容 `Ctrl + Tab`） | 切换下一个 / 上一个已打开文档标签 |
| **导航** | `C-v` / `M-v`（兼容 `PageDown`/`PageUp`） | 文档下一页 / 上一页 |
| | `M-<` / `M->`（兼容 `Home`/`End`） | 跳转至文档首页 / 末页 |
| | `C-n` / `C-p` / `C-f` / `C-b` | 命令面板上下选择 / 脑图节点下、上、右、左漫游 |
| | `C-l`（兼容 `Ctrl/Cmd + 0`） | 脑图一键居中适图 |
| **脑图** | `C-c g` | 双向回溯（文档选中摘录框 → 定位脑图；脑图选中卡片 → 回溯原文；全屏态自动动画切回分栏） |
| | `C-c f` | 切换当前分支专注模式（Hoist） |
| | `C-c l` | 切换跨分支双链虚线显隐 |
| | `C-c a` | 全局一键显隐所有脑图卡片下方 Markdown 批注小框 |
| | `C-c r` | 脑图自适应包围盒自动排版 |
| | `C-c k` | 从脑图移出当前选中节点 |
| | `Tab` / `Enter` / `F2` / `1`–`5` / `Space` | 建子节点 / 建兄弟节点 / 就地编辑标题 / 5 组语义色 / 折叠分支 |
| | `Shift + 拖拽` / `Alt + 拖拽` | 合并卡片（`1 Card : N Anchors`） / 拖拽创建跨分支双链 |

---

## 本地构建与运行

### 环境要求
- Rust `stable` 工具链（建议 `1.85+`）
- 支持 `wgpu` 的系统图形后端（Windows DX12/Vulkan、macOS Metal、Linux Vulkan）

### 构建、测试与启动

```bash
# 1. 运行格式、静态检查与全 Workspace 单元测试 / 集成测试
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 2. 启动桌面端（自动记忆上次打开的 PDF 工作文件夹）
cargo run --release -p gloss-app

# 3. 或直接指定 PDF 工作文件夹启动
cargo run --release -p gloss-app -- --vault-dir /path/to/your/pdfs
```

### 预编译 Windows 版本
每次向 `main` 分支合入代码后，GitHub Actions 会自动编译零外部 DLL 的 Windows `x86_64` 原生版本并发布至 [GitHub Releases](https://github.com/shouchengcheng/glossgraph/releases/tag/latest)。

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
