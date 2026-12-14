# GlossGraph 整体架构设计文档（Option B：纯 Rust 原生方案）

> **文档路径**：`docs/architecture/ARCHITECTURE.md`  
> **架构路线**：纯 Rust 原生桌面应用（Native GUI + `wgpu` + `cosmic-text` + `hayro` + SQLite WAL，全 Workspace 零 `unsafe` / 零外部 DLL）  
> **目标平台**：Windows / Linux / macOS（专注 PC 键鼠精读场景）

---

## 1. 架构目标与核心原则

GlossGraph 的本质是一个**双视图空间索引与有向属性图（Directed Property Graph）的实时同步引擎**。选择纯 Rust 原生方案旨在实现：
- **极低内存驻留**：空闲内存控制在 $30\text{–}60\text{ MB}$，无 WebView 多进程开销。
- **零 IPC 渲染管线**：PDF 渲染帧与脑图画布均由 Rust 直接通过 `wgpu` 上传至 GPU 显存，交互延迟 $< 1\text{ ms}$，大文档翻页与千级节点脑图缩放稳定维持 60 FPS（$\le 16.6\text{ ms/frame}$）。
- **单一事实来源（SSOT）**：所有文档锚点、知识卡片、脑图节点与双链关系均由 `gloss-core` 统一管理，确保持久化与视图状态强一致。

---

## 2. 仓库与 Workspace 目录结构

```text
glossgraph/
├── AGENTS.md                        # 开发边界、架构红线与强制变更回溯规范
├── Cargo.toml                       # Workspace 根配置
├── docs/
│   ├── architecture/                # 【架构文档专属目录】
│   │   ├── ARCHITECTURE.md          # 本文档：整体架构设计
│   │   └── adr/                     # 架构决策记录 (Architecture Decision Records)
│   └── changes/                     # 【功能变更回溯目录】
│       ├── TEMPLATE.md              # 标准功能变更文档模板
│       └── YYYYMMDD-NNN-*.md        # 按时间线归档的每次功能变更记录
├── crates/
│   ├── gloss-core/                  # 核心领域模型、Command/Event、Undo/Redo 栈（零 UI/IO 依赖）
│   ├── gloss-storage/               # SQLite WAL 持久化、FTS5 全文检索、Schema 迁移
│   ├── gloss-doc/                   # 纯 Rust hayro PDF 解析与光栅化、坐标归一化、LRU 瓦片缓存、区域截图（零 unsafe）
│   ├── gloss-graph/                 # 脑图森林布局算法、双链邻接表索引、DAG 防环校验
│   └── gloss-ui/                    # 原生 GUI (egui/iced) + wgpu 自定义渲染管线 + cosmic-text 排版
└── apps/
    └── gloss-app/                   # 桌面端可执行入口、窗口事件循环、多线程 Runtime 装配
```

---

## 3. 核心领域模型与数学抽象（`gloss-core`）

为彻底解耦“原文阅读”、“知识卡片”与“脑图排版”，核心实体采用 `UUIDv7` 标识，构成三层关系拓扑：

```text
Document (1) ──< (N) Anchor (N) >── (1) Card (1) ──< (N) MindMapNode
                                          │
                                          └── (M:N) BidirectionalLink (有向边集合)
```

### 3.1 归一化文档坐标系（`Anchor`）
- 每页文档抽象为离散页帧 $P_i$，页内坐标全部归一化至 $[0, 1] \times [0, 1]$，彻底消除跨设备 DPI 与缩放比例漂移。
- **文本摘录锚点**：`(doc_id, page_idx, char_start, char_end, quad_points: Vec<NormQuad>)`。
- **区域摘录锚点**：`(doc_id, page_idx, norm_rect: NormRect, image_blob_hash)`。

### 3.2 知识卡片与双链（`Card` & `Edge`）
- **Card**：承载持久化递增顺序编号（`seq_no`，从 `1` 起单调递增且删除不复用，未命名时在侧边栏/命令面板/双链选择器显示 `#1`、`#2`）、按需自定义标题（`custom_title: Option<String>`，为 `None` 时脑图节点不渲染顶部标题栏，消除“未命名卡片”噪点）、5 组语义色板（`color`，与原文摘录高亮色双向同步）、摘录原文（只读快照）、用户 Markdown 批注（非空时支持在脑图节点正下方直接展示批注小框并一键显隐）、标签及 **`1 Card : N Anchors`** 锚点集合（主 `anchor_id` + 合并后的 `extra_anchor_ids`，持久化于 Schema v2 `card_anchors` 表）。
- **BidirectionalLink**：在内存中维护双向邻接表（`outgoing: HashMap<CardId, Vec<Edge>>` 与 `incoming: HashMap<CardId, Vec<Edge>>`），实现 $O(1)$ 复杂度的正链与反链查询，并在脑图画布以跨分支虚线贝塞尔曲线可视化与拖拽建链。

### 3.3 脑图森林与无限画布（`MindMapNode` & `camera`）
- 脑图本质为**森林（Forest）**数据结构（多棵有根树），节点仅持有 `CardId` 引用、`parent_id`、局部坐标 $(x, y)$ 及持久化折叠状态 `collapsed`；支持框选批处理（移动/改色/成组/批量移出）、卡片合并（原子撤销）、分支专注（Hoist）与跨分支折叠路径自动展开。
- **无界无限二维画布与「定位脑图」自愈**：支持任意方向无限平移与以光标为中心的 `0.15x–4.0x` 无级缩放、屏幕空间取模程序化点阵背景（零额外显存）以及节点与贝塞尔连线视锥剔除（`rect_intersects_world_viewport` / `cubic_bezier_aabb_intersects_viewport`）；从文档摘录框点击「定位脑图」时，通过 `compute_locate_node_plan` 自动展开折叠祖先、退出异分支 Hoist、在缩放 `< 0.8` 时恢复 `1.0` 并居中触发 `1200ms` 脉冲高亮（若卡片已移出脑图则 Toast 提示并在侧边栏卡片库高亮定位）。
- `gloss-graph` 自动排布（`compute_forest_layout_with_sizes`）与子节点落点计算（`suggest_child_position_with_sizes`）接收每个节点的真实渲染包围盒 `(width, height)`（综合自定义标题、等比缩放区域截图、文本摘录折行与展开态批注小框），自底向上计算真实子树垂直跨度并动态按层宽推进列坐标，确保同级卡片严格保持最小间距（$\ge 16\text{pt}$）零重叠；当截图尺寸更新、批注变更或批注显隐切换时触发静默增量重排（不污染 Undo 栈）。
- 为防止日常排版误触，普通鼠标拖拽节点仅调整自由坐标 $(x, y)$，结构调整统一通过微胶囊「重挂」「脱离」按钮与键盘快捷键完成。
- 删除脑图节点默认仅移除拓扑引用，不销毁底层 `Card` 与原文 `Anchor`；同时支持从侧边栏卡片库执行单事务级联彻底删除（接入原子 Undo/Redo，并在事务提交后同步清理无引用磁盘截图文件）。

---

## 4. 渲染与并发管线（`gloss-doc` & `gloss-ui`）

### 4.1 线程模型、10x 内存硬预算（≤ 50MB）、两阶段多核渲染与零拷贝数据流
- **PDF 零堆常驻映射与热解析池（`gloss-doc`）**：
  - 通过 `memmap2` 只读内存映射（唯一 `unsafe` 严格隔离在 `crates/gloss-doc/src/mmap_source.rs` 并附完整 `// SAFETY:` 不变量注释，其余 5 Crate 维持 `#![forbid(unsafe_code)]`）替代整文件 `Vec<u8>` 常驻；
  - Hot `hayro::Pdf` 解析池硬上限 **`MAX_HOT_OPEN_DOCS = 2`**，后台闲置标签自动降级释放解析树（不关闭标签、不丢滚动位置），切回时按需瞬时重新 mmap 恢复。
- **两阶段渐进渲染、多核 Worker 池与 `viewport_gen` 抢占（`gloss-doc` & `gloss-ui`）**：
  - `Pass 1` 以 `0.35x` 极速上屏（`< 25ms`），滚动静止 `60ms` 后由 `2–4` 线程多核 Worker 池异步渲染 `Pass 2` 高清帧无缝替换；放大超过 `1.5x` 时强制通过 `hayro::render_into` 仅渲染可见视口局部瓦片（Sub-Tile）；
  - 每次滚动/翻页递增全局 `viewport_gen: AtomicU64` 抢占丢弃过期任务；`ScratchPool` 复用临时 RGBA 缓冲区消除堆碎片。
- **RAM / VRAM 硬配额与 `SpatialGrid` 空间索引（`gloss-graph` & `gloss-app`）**：
  - `TileCache` 硬预算 **`24 MB` + 3 页滑窗**；UI 主线程 `cached_page_rgba` 严格仅保留**当前主视口 1 页**（供 `< 1.5ms` 零重绘截图裁剪），其余页面上传 GPU 后立即释放 RAM 像素；
  - 脑图卡片截图统一在后台降采样至 `max_width = 480px`，由 `SpatialGrid`（Uniform Grid `O(1)` 空间索引）驱动视锥淘汰：移出相机 `0.5` 屏外的节点立即释放 `TextureHandle`，VRAM 严格封顶 **`16 MB`**。
- **分栏防卡顿、Markdown 批注缓存与 `M-x` 模糊搜索（`gloss-core` & `gloss-ui`）**：
  - 文档/脑图分栏保持 `1px` 视觉线 + `10pt` 交互热区（`[20%, 80%]`，双击重置 `50%/50%`），支持三态全屏（`文档` / `分栏` / `脑图`）`220ms` Cubic Ease-Out 动画切换与自动回弹；拖拽与动画期间仅实时缩放已有 GPU 纹理预览，结束当帧触发高清重渲染；
  - 批注渲染通过 `pulldown-cmark` + `(内容哈希, 4pt 量化宽度)` 缓存（容量 256 项），60FPS 零每帧重解析；
  - `M-x`（兼容 `Ctrl/Cmd + K`）命令面板基于纯 Rust `nucleo-matcher` 支持多词跳字模糊匹配、按得分排序、命中字符高亮与全宽左对齐行容器，面板高度按结果数动态计算并受限于视口 `60%` 上限 + 内部滚动。
- **截图摘录零重渲染与 `< 2ms` 乐观直通显存（`gloss-doc` & `gloss-app`）**：
  - 框选松手瞬间在主线程从当前 1 页 `cached_page_rgba` 执行 `crop_rgba_raw`（行级 `memcpy` + `BLAKE3` 内容寻址），原始 `Arc<[u8]>` 直通 `ColorImage::from_rgba_unmultiplied` 上传 GPU 显存（零 PNG 编解码往返），乐观同帧建卡出图；
  - 后台独立 `gloss-doc-blob-persist` 线程以 `CompressionType::Fast` + `FilterType::NoFilter` 异步原子落盘 `<hash>.png`，正常退出与切换工作区时依次 `flush_blobs()` + `storage.flush()` 排空防丢数，并通过 `tracing::info!` / `tracing::debug!` 记录微秒/毫秒级量化指标。

```text
[UI 主线程 (winit + wgpu + egui)]
   │  1. Pass 1 (0.35x) 立即上屏 + 60ms 静止后 Pass 2 高清（>1.5x 局部视口瓦片）
   │  2. 递增 viewport_gen: AtomicU64 抢占过期任务 -> 有界队列 (cap=16)
   │     （UI RAM 仅保留当前 1 页；GPU 页纹理 3 页滑窗；脑图纹理 480px + 16MB 视锥淘汰）
   ▼
[Document Worker 多核池 (2–4 线程 / memmap2 + Hot Pool ≤ 2 + ScratchPool)]
   │  3. 按需映射并渲染 RGBA 瓦片至内存缓冲区，封装为 Arc<[u8]>
   │  4. 写入受控 LRU 缓存 (硬上限 24 MB + 3 页滑窗；CloseDocument 立即销毁后端并全量驱逐)
   ▼
[UI 主线程纹理上传队列]
   │  5. 直接通过 wgpu::Queue::write_texture 上传至显存（零序列化）
   │  6. 同一 RenderPass 内合成：连续虚拟页/局部瓦片 + 区域选区矢量层 + SpatialGrid O(1) 无限画布脑图
```

### 4.2 文本排版与 CJK/IME 处理
- 借助 `cosmic-text` 处理跨平台 CJK 字体回退、复杂断行与富文本渲染。
- 在 `gloss-ui` 中集中封装平台 IME（输入法候选框位置同步）与剪贴板交互，确保 Windows/Linux/macOS 下的中文批注输入体验一致。

---

## 5. 文件夹工作区持久化、增量索引与 SQLite 4MB 封顶（`gloss-storage` & `gloss-app`）

- **文件夹工作区（Folder-First Vault）自包含布局**：
  - 应用级轻配置（`%LOCALAPPDATA%\glossgraph\app_config.json` / `$XDG_DATA_HOME/glossgraph/app_config.json`）仅记忆 `last_vault_dir`。
  - 每个工作文件夹 `<vault_dir>` 在 `<vault_dir>/.glossgraph/` 下自包含存储：`glossgraph.db`（SQLite WAL）、`blobs/`（区域截图 PNG）及可选 `trash/`（删除文档时可选安全回收目录）。
  - **增量元数据扫描（`ScanVaultMetadata`）**：仅比对 `(rel_path, file_size, mtime_ns)` 元数据，未变更文件零打开、零 `BLAKE3`（500 份文件 `< 5ms`），仅在缺失文档重定位自愈或首次打开时按需计算指纹。
  - **拷贝导入（`ImportDocumentsToVault`）**：支持文件对话框与窗口拖拽外部文档，后台拷贝至 `<vault_dir>`；同名冲突通过全文件 `BLAKE3` 哈希判定，相同内容直接复用，不同内容自动追加 `-1`/`-2` 序号防覆盖，完成后自动刷新索引并打开。
- **存储引擎与 Schema v5**：单文件 SQLite 数据库，强制开启 `PRAGMA journal_mode = WAL;`、`PRAGMA synchronous = NORMAL;`、`PRAGMA foreign_keys = ON;` 与 **`PRAGMA cache_size = -4000;`（4MB 页缓存硬上限）**；Schema v5 包含 `idx_anchors_doc_page(doc_id, page_idx)` 与 `idx_nodes_parent_order(parent_id, order_index)` 复合索引，支持 `v1 -> v2 -> v3 -> v4 -> v5` 事务性幂等迁移；彻底删除卡片或文档时在单事务内显式级联清理 `card_links`、`mindmap_nodes`、`card_anchors`、`cards` 与无引用 `anchors`，并在 `tx.commit()` 成功后同步删除 `blobs/` 与 `assets/` 下无引用的孤儿 PNG 截图文件。
- **防抖落盘**：脑图拖拽等高频写操作先更新内存状态，通过后台异步通道聚合，经 $300\text{ ms}$ 防抖窗口后以单次事务批量刷盘。

---

## 6. 失效模式与防御边界（FMEA）

| 潜在故障点 | 触发条件 | 防御机制 |
| :--- | :--- | :--- |
| **渲染队列堆积 / OOM** | 用户高频滚轮快速翻阅千页扫描版 PDF | 有界通道（cap=16）+ 视口外任务 `CancellationToken` 自动丢弃 + $256\text{ MB}$ LRU 硬淘汰 |
| **脑图非法环路** | 拖拽节点挂载至自身子树下 | `gloss-graph` 在提交事务前执行 O(depth) 祖先链检测，发现环路直接拒绝并回滚 |
| **SQLite 写锁争用** | 高频拖拽节点同时触发自动保存 | 单一写者协程（Single-Writer Actor）串行化写事务 + 300ms 批量防抖 |
| **畸形或零页 PDF** | 打开损坏、加密或 `page_count == 0` 的 PDF 文件 | 纯 Rust `hayro` 内存安全解析（零 `unsafe`），前置 `%PDF-` 魔数校验与 `page_count == 0` 硬拒绝，直接返回 `DocError::InvalidPdf` 且不注册空文档 |