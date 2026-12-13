# GlossGraph Android 客户端架构设计文档

> **文档路径**：`android/docs/architecture/ARCHITECTURE.md`  
> **开发分支**：`main`（原 `Android_dev` 已合并，后续开发统一在 `main` 进行）  
> **技术栈**：原生 Kotlin + Jetpack Compose (Material 3) + Room SQLite WAL (Schema v4) + Android `PdfRenderer`  
> **隔离原则**：全部 Android 源码、测试、预览与文档严格收口于 `android/` 目录内，绝不修改桌面端 Rust Workspace。

---

## 1. 架构目标与跨端对齐

GlossGraph Android 与桌面端（只读参考 `crates/gloss-core` 与 `crates/gloss-storage`）共享同一套数学抽象与本地 Vault 数据格式，针对移动触控场景优化为单进程低延迟架构：

- **数据完全互通**：兼容 `<工作文件夹>/.glossgraph/glossgraph.db`（SQLite WAL，Schema v4）与 `<工作文件夹>/.glossgraph/assets/`（读取时同时回退兼容 `blobs/`），支持同一工作文件夹在 Windows/Linux/macOS 与 Android 间无缝切换。
- **纯区域截图卡片范式**：聚焦区域截图摘录（`AnchorPayload.Region`），不引入文本划线/高亮、手写笔迹或内置浏览器/词典，保持界面极简。
- **触控优先与 60 FPS 流畅度**：内容区域占据 `>= 90%` 视口，核心操作触控热区 `>= 48dp`，所有磁盘 IO、SQLite 事务与 PDF 光栅化在 `Dispatchers.IO` 后台执行。

---

## 2. 目录与模块分层

```text
android/
├── AGENTS.md                        # Android 端沙箱边界与四阶段执行规范
├── README.md                        # Android 客户端功能使用说明
├── docs/
│   ├── architecture/
│   │   └── ARCHITECTURE.md          # 本文档：Android 架构设计
│   └── changes/
│       ├── TEMPLATE.md              # Android FCR 变更文档模板
│       └── FCR-AND-YYYYMMDD-*.md    # Android 迭代变更记录
├── app/
│   └── src/
│       ├── main/java/com/glossgraph/android/
│       │   ├── core/                # 纯 Kotlin 领域模型 (Model.kt) 与状态机 (WorkspaceEngine.kt)
│       │   ├── graph/               # 四遍无重叠森林布局 (ForestLayout.kt) 与 O(1) LinkIndex
│       │   ├── data/                # Vault 路径解析 + Room SQLite WAL Schema v4 持久化
│       │   ├── doc/                 # Lazy 文档元数据扫描 + PdfRenderer + 有界 LruCache 瓦片缓存
│       │   ├── ui/                  # Jetpack Compose Material 3 视图与无限脑图画布
│       │   ├── GlossViewModel.kt    # 单向数据流编排 + 300ms 防抖异步落盘
│       │   └── MainActivity.kt      # Edge-to-Edge 窗口宿主
│       └── test/                    # 纯 Kotlin JUnit 单元测试
├── preview/                         # 交互预览与逻辑回归验证（Vite + React + TypeScript）
└── rust-bridge/                     # [可选] 若启用 Rust FFI，必须声明独立 [workspace]
```

### 单向依赖边界
```text
ui (Compose) ──> GlossViewModel ──> core (Model + WorkspaceEngine)
                       │                  ▲
                       ├──> graph ────────┤
                       ├──> doc           │
                       └──> data (Room) ──┘
```
- `core/` 严禁依赖 `android.*`、`androidx.room.*` 或 Compose，保证所有图谱不变量与 Undo/Redo 可在 JVM 单元测试中毫秒级验证。
- `ui/` 严禁直接访问数据库或变更底层状态，所有交互动作均通过 `GlossViewModel` 派发。

---

## 3. 核心数据模型与 Vault 互通（对齐 Schema v4）

三层实体拓扑与桌面端保持完全一致：
```text
Document (1) ──< (N) Anchor (N) >── (1) Card (1) ──< (N) MindMapNode
                                          │
                                          └── (M:N) CardLink (有向边)
```

### 3.1 SQLite Schema v4 表结构对齐（只读对齐 `crates/gloss-storage/src/migrations.rs`）
- `documents (id, title, file_path, relative_path, format, page_count, file_size, head_tail_blake3, created_at_ms)`
- `anchors (id, doc_id, page_idx, kind, payload_json, created_at_ms)` — `ON DELETE CASCADE`
- `cards (id, seq_no, anchor_id, title, custom_title, color, excerpt_text, note_markdown, tags_json, created_at_ms, updated_at_ms)` — `anchor_id ON DELETE SET NULL`
- `card_anchors (card_id, anchor_id, sort_order)` — 支持 `1 Card : N Anchors`
- `mindmap_nodes (id, card_id, parent_id, x, y, collapsed, order_index)`
- `card_links (id, source_id, target_id, label, created_at_ms)` — `UNIQUE(source_id, target_id)`、`CHECK(source_id != target_id)`
- `workspace_meta (key, value)` — 持久化 `next_card_seq_no`
- `schema_migrations (version, applied_at_ms)` — 版本 `4`

### 3.2 Vault 目录布局与区域截图资源
```text
<vault_dir>/
├── <documents>                      # PDF / IMG / MD / TXT / EPUB（支持子目录 relative_path）
└── .glossgraph/
    ├── glossgraph.db                # SQLite WAL（busy_timeout=5000, WAL, NORMAL, foreign_keys=ON）
    └── assets/                      # 区域截图 PNG（<blake3_hash>.png；读取时兼容旧版 blobs/）
```

### 3.3 文档删除与保留卡片语义
- **保留卡片（`keepCards = true`）**：删除 `Document` 与其所属 `Anchor`，将关联卡片的 `anchorId` / `extraAnchorIds` 中被删文档锚点剥离，使 `resolvableSourceAnchor(card)` 返回 `null`，UI 自动隐藏所有「回溯原文」按钮并保留截图预览、批注、标签、脑图节点与双链。
- **级联删除（`keepCards = false`）**：删除 `Document`、`Anchor` 以及仅绑定于该文档的 `Card`、对应 `MindMapNode`（子节点自动重挂到祖父节点防孤立）与关联 `CardLink`。

---

## 4. 移动端渲染、并发与触控交互

1. **Lazy 文档加载与有界缓存**：
   - 文档列表仅读取文件元信息（`pageCount = 0`），点击打开时按需打开 `PdfRenderer` / 图片解码 / 文本虚拟分页。
   - 瓦片缓存使用有界 `LruCache`（默认上限 `128 MB`），关闭文档或低内存回调（`onTrimMemory`）立即释放。
2. **纯区域截图摘录与选区调节（Move / Resize）**：
   - **新建截图**：在文档页面上长按或拖拽框选归一化矩形 `NormRect([0, 1])`，松手后在 `Dispatchers.IO` 裁剪当前页位图并写入 `.glossgraph/assets/<hash>.png`，同时生成带 `#N` 编号的区域截图卡片入图。
   - **选中调节与手势 Z-Order**：点击已有截图框将其选中，四角呈现隐形触控热区 `>= 48dp × 48dp` 的缩放控制柄，选中框内部支持拖拽整体平移。手势优先级严格遵守：`四角缩放手柄 (>= 48dp) > 已选中框体移动 > 文档滚动`（`RegionGeometry` + `RegionBoxOverlay`）。所有坐标严格钳制在当前页 `[0.0, 1.0]`，最小宽高 `>= 24dp`。
   - **脑图零编码实时联动与增量重排**：拖拽调节期间严禁写盘或编解码 PNG，直接从内存页位图缓存通过 UV 局部裁剪以 `30–60FPS` 节流刷新脑图卡片预览（`MindMapCanvas`）；松手（`PointerUp`）后立即乐观写入 GPU 纹理缓存（`RegionBitmapTextureCache`）并按新宽高比执行局部增量防重叠重排（`ForestLayout.resolveLocalOverlapAfterResize`），避免变高卡片覆盖同级节点。
   - **版本化原子写盘与异常防御（`RegionAssetStore`）**：后台持久化采用单线程串行队列，按 `cardId` 合并高频调节任务并附带递增版本号 `rev`，执行 `.tmp` 写入 + `fsync` -> 原子重命名为 `<card_id>_v<rev>.png` -> SQLite WAL 事务更新 `anchors.payload_json`（`normRect` 与 `imageBlobHash = "<card_id>_v<rev>"`，完全兼容桌面端）-> 事务提交后删除旧图。彻底删除卡片时在 DB 提交后同步清理磁盘 PNG 与 GPU 纹理缓存；启动工作区时后台异步扫描清理残留 `*.tmp` 及未引用孤儿 PNG；写盘失败则回滚内存态并通过 `Snackbar` 提示用户。
3. **60/120FPS 零重组无限画布脑图与双轨节点关系调整**：
   - **零重组渲染与物理手势（`ui/mindmap/MindMapCamera.kt` + `MindMapGestureModifier.kt`）**：相机状态 `(panX, panY, zoom)` 严禁在父容器或节点列表的 Composition 阶段读取，统一在 `Modifier.graphicsLayer` 与 `Canvas` Draw 阶段应用变换矩阵；基于 `awaitEachGesture` 统一处理单指平移、双指中点锚定捏合缩放（`0.15x–4.0x`）、双指切单指防跳变保护以及 `VelocityTracker` + `splineBasedDecay` 惯性滑行（新触摸瞬间打断）；配合世界坐标视锥剔除、屏幕空间取模无限点阵背景与 `ImageBitmap` 纹理缓存，手势期间零磁盘/SQLite 写入。
   - **卡片按住 1 秒激活拖拽状态机（`ui/mindmap/CardHoldDragStateMachine.kt` + `CardHoldDragModifier.kt`）**：卡片拖拽采用 `CARD_DRAG_HOLD_TIMEOUT_MS = 1000L` 按住解锁机制，等待期允许 `touchSlop`（`10–12dp`）半径内手部微抖不中断计时且不消费事件：`0–200ms` 保持静默，`200–1000ms` 卡片顶部边缘绘制极简低饱和度蓄力进度条；未满 1 秒抬手执行单击选中，未满 1 秒单指移动超 `touchSlop` 无缝交接给无限画布单指平移，未满 1 秒双指按下无缝交接给双指捏合缩放；到达 1 秒触发 `HapticFeedbackType.LongPress` 震动与 `scale = 1.04f` 浮起高亮态，拖拽期全程 GPU 零重组位移，`PointerUp` 一次性提交并异步落盘，`PointerCancel` 无损回滚至原坐标。
   - **底部悬浮控制胶囊（`MindMapFloatingControls.kt`）**：内含居中适图、缩放百分比（点击复位 `100%`）、自动排版、批注切换、双链虚线切换与标签筛选（非匹配节点压暗至 `~20%` 透明度）。
   - **零误触双轨节点关系调整（`core/MindMapRelationOps.kt` + `ui/mindmap/MindMapRelationUi.kt`）**：
     - **底层 DAG 引擎与单事务 SQLite WAL**：支持 `moveNode`、`detachNode`、`indentNode`、`outdentNode`、`groupNodes`、`batchMoveNodes`，严格执行祖先链防环校验，并在单事务 `@Transaction commitMindMapRelationChange` 内原子写入 `mindmap_nodes` 的 `parent_id`、`order_index`、`collapsed` 及坐标，附带原子 Undo（完整还原父节点、排序与目标折叠态）。
     - **局部单步微调 + 跨分支点选重挂 + 多选成组**：选中节点提供 `>= 48dp` 就地微调条（`↑ 上移 / ↓ 下移 / → 降级 / ← 升级 / 脱离 / 重挂 / 多选`）；点击「重挂」进入 `ReparentPicking` 状态（顶部非阻塞引导条含 `[设为独立根节点]`/`[取消]`，画布平移缩放保持可用，源节点及其全部后代置灰至 `~25%` 透明并禁点前置防环，点击合法目标节点弹出视口钳制三选一浮层：`作为子节点 / 插在其前 / 插在其后`，自动展开折叠目标并弹 `[撤销]` Snackbar）；通过就地微调条「多选」按钮（及外接键盘 `Shift+点击`）进入多选态支持批量「成组 / 批量重挂 / 批量脱离」，平板外接物理键盘静默支持 `Alt+↑/↓`、`Tab`、`Shift+Tab`、`Esc`。
4. **大屏（`>= 720dp`）1:1 对齐 Rust 桌面端布局与手机自适应（`ui/workspace/*`）**：
   - **大屏桌面端布局（`width >= 720dp`）**：顶部极简栏（左：已打开文档标签与 `×` 关闭释放内存；中：三段式视图切换 `文档 | 分栏 | 脑图`；右：撤销/重做、全局搜索、检查器开关、帮助）；主工作区左右分栏中间分割线视觉 `1dp`、触控热区 `24dp`（拖拽 `25%–75%`、双击复位 `50%/50%`，拖拽及 `220ms` 全屏回弹动画期间冻结 PDF 重绘）；右侧锁死 `340dp` 可折叠检查器含 `文档 | 卡片 | 详情` 三标签页（整卡点击切换、纯截图详情、`#序号` 点击/双击内联命名、Markdown 渲染/编辑、标签胶囊与级联删除）。
   - **手机端（`< 720dp`）**：保持单栏快速切换 + Modal Bottom Sheet 检查器，与大屏端共享同一套 `GlossViewModel` 状态流，核心触控目标均 `>= 48dp`。
   - `ForestLayout` 执行四遍无重叠排版（测量真实卡片包围盒、保留 `>= 24dp` 垂直间距、居中父节点、动态列宽）。
