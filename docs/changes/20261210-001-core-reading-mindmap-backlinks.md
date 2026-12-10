# [FCR-20261210-001] GlossGraph 核心闭环功能完整实现

- **日期**：2026-12-10
- **状态**：Draft
- **关联模块**：`gloss-core` / `gloss-doc` / `gloss-graph` / `gloss-storage` / `gloss-ui` / `gloss-app`

---

## 1. 变更摘要与动机（Why）
从零初始化 GlossGraph Cargo Workspace（纯 Rust Option B 原生架构），完整落地 `AGENTS.md` 第 1 节定义的四大核心闭环功能，使桌面端应用形成端到端可用且可测试的精读与知识整理闭环：
1. **PDF 文档阅读与基础批注**：PDF 打开/翻页/缩放、文件头校验与降级提示、文件指纹（大小 + 头尾 64KB BLAKE3）自愈重定位、文本高亮、下划线、基础 Markdown 批注。
2. **多形式摘录**：文本摘录、矩形区域截图摘录（PNG + BLAKE3 内容寻址落盘），全部绑定不可变归一化 `[0, 1] × [0, 1]` 原文锚点（`Anchor`）。
3. **脑图联动**：无限画布思维导图（森林结构），支持摘录直接入图、拖拽平移坐标（内存乐观更新 + 300ms 防抖批量刷盘）、拖拽/操作重排父子关系（$O(\text{depth})$ 祖先链防环校验）、子树折叠/展开、树形自动排版、删除节点不销毁底层 `Card`/`Anchor`、点击节点一键回溯原文页帧并定位锚点。
4. **卡片双向链接**：卡片间任意有向/双向关联（禁止自环与重复边）、基于双向邻接表的 $O(1)$ 正链与反链面板查询与一键跳转。
5. **基础架构闭环**：`gloss-core` 单一事实来源（SSOT）+ `Command`/`DomainEvent` + Undo/Redo 栈；`gloss-doc` PDFium 动态 FFI 隔离 + 有界通道（`cap=16`）+ `CancellationToken` + `256 MB` 硬配额 LRU 瓦片缓存；`gloss-storage` SQLite WAL 单一写者线程（Single-Writer Actor）；`gloss-ui`（`egui` + `wgpu` + `cosmic-text`）纯视图投影与输入采集。

### 明确边界（本次不做）
- ❌ **不做 UI 视觉美化 / 主题换肤 / 复杂动效**：仅保证功能区划分清晰、键鼠交互顺畅可用。
- ❌ **不做跨书全文检索 / SQLite FTS5 检索接口与面板**：留待后续独立 FCR 与 Schema v2 实现。
- ❌ **严禁引入 `AGENTS.md` 非目标功能**：手写笔迹、内置词典/翻译/WebView、云同步/账号、任何 Web/JS 技术栈。

## 2. 架构与范围影响（Impact）
- **涉及的 Crate 与关键文件（规划）**：
  - 根配置：`Cargo.toml`（Workspace 定义）、`.gitignore`
  - `crates/gloss-core`（`#![forbid(unsafe_code)]`，零 UI/IO/DB 依赖）：
    - `src/id.rs`（UUIDv7 实体 ID：`DocumentId`, `AnchorId`, `CardId`, `MindMapNodeId`, `LinkId`）
    - `src/model.rs`（`Document`, `DocumentFingerprint`, `NormPoint`, `NormRect`, `NormQuad`, `Anchor`, `AnchorPayload`, `AnnotationStyle`, `Card`, `MindMapNode`, `CardLink`）
    - `src/command.rs`（`Command`, `DomainEvent`, `MindMapInsertSpec`, `CoreError`）
    - `src/state.rs`（`WorkspaceState`, `UndoRedoStack`, 命令执行与防环/不可变性校验）
  - `crates/gloss-storage`（`#![forbid(unsafe_code)]`）：
    - `src/migrations.rs`（SQLite WAL + NORMAL + Foreign Keys + Schema v1 迁移）
    - `src/repository.rs`（`WorkspaceState` 全量加载、单事务批量写操作）
    - `src/writer.rs`（Single-Writer Actor 后台线程 + 节点坐标 300ms 防抖聚合落盘）
  - `crates/gloss-doc`（`unsafe` 严格隔离于 `src/pdfium_ffi.rs`，全部附带 `// SAFETY:` 注释）：
    - `src/pdfium_ffi.rs`（PDFium 动态库 `libloading` FFI 绑定、单线程互斥封装、魔数与结构前置校验）
    - `src/backend.rs`（`PdfBackend` 抽象、PDFium 主实现与无本地 `libpdfium` 时的纯 Rust 降级解析器/测试替身）
    - `src/coords.rs`（PDF 页面点坐标 ↔ 归一化 `[0,1]` 坐标双向转换、选区文字框命中提取）
    - `src/tile_cache.rs`（默认 `256 MB` 内存硬配额字节级 LRU 瓦片缓存）
    - `src/worker.rs`（有界队列 `cap=16` + `CancellationToken` 后台渲染与文档加载 Worker）
    - `src/crop.rs`（矩形区域截图裁剪、PNG 编码、BLAKE3 内容寻址持久化）
    - `src/fingerprint.rs`（文件大小 + 头尾 64KB BLAKE3 指纹计算与目录扫描自愈重定位）
  - `crates/gloss-graph`（`#![forbid(unsafe_code)]`）：
    - `src/link_index.rs`（双向邻接表 `outgoing`/`incoming`，$O(1)$ 正链与反链查询）
    - `src/forest.rs`（脑图森林父子索引、$O(\text{depth})$ 祖先链防环检测、折叠子树可见性裁剪）
    - `src/layout.rs`（确定性森林树形自动布局算法，支持多棵有根树且保留手动拖拽坐标）
  - `crates/gloss-ui`（`#![forbid(unsafe_code)]`，纯投影与输入采集，零 DB/FFI 依赖）：
    - `src/view_model.rs`（只读 `UiViewModel`、`UiIntent` 枚举、工具模式与状态投影）
    - `src/text_shaper.rs`（`cosmic-text` 跨平台 CJK 断行与文本排版度量封装）
    - `src/reader_pane.rs`（PDF 页帧纹理显示、归一化高亮/下划线/框选矢量覆盖层、键鼠选区与截图采集）
    - `src/mindmap_pane.rs`（无限画布平移缩放、贝塞尔连线、节点拖拽移动/重挂/折叠、点击回溯原文）
    - `src/inspector_pane.rs`（卡片只读摘录快照、区域截图预览、Markdown 批注编辑、正链/反链双向链接面板）
  - `apps/gloss-app`（`#![forbid(unsafe_code)]`）：
    - `src/controller.rs`（`AppController`：装配 `WorkspaceState`、`gloss-graph`、`gloss-storage`、`gloss-doc`，可无头集成测试）
    - `src/app.rs` & `src/main.rs`（`eframe` + `wgpu` 原生窗口生命周期、零阻塞主线程事件循环、非阻塞纹理上传）
- **数据模型 / SQLite Schema 变更**：
  - 新增 Schema `v1`（`schema_migrations` 版本表 + `documents`, `anchors`, `cards`, `mindmap_nodes`, `card_links` 5 张核心表，开启 `WAL`、`synchronous=NORMAL`、`foreign_keys=ON`）。
  - 本次不建 FTS5 检索虚拟表（留待跨书检索 FCR 升级至 `v2`）。
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [ ] 是（若实现中细化具体技术选型如 `eframe`/`egui` + `wgpu` 或 PDFium 动态加载策略，将在 Phase 4 同步更新对应章节）
  - [ ] 否（不涉及架构级变更）

## 3. 行为与状态变化（Before vs. After）
- **变更前**：仓库仅包含 `AGENTS.md`、`docs/architecture/ARCHITECTURE.md` 与 `docs/changes/TEMPLATE.md`，尚未初始化 Cargo Workspace 与任何业务代码。
- **变更后**：
  - 建立完整的 6-Crate 纯 Rust Cargo Workspace，单向依赖由 Cargo 依赖图强制保证，非 FFI Crate 启用 `#![forbid(unsafe_code)]`。
  - 启动 `gloss-app` 后可打开本地 PDF、翻页缩放、执行文本高亮/下划线摘录与矩形区域截图摘录、自动或手动入脑图、无限画布拖拽重排与一键回溯原文页帧、编辑批注并维护卡片双向链接与反链查询，支持 Undo/Redo 与 SQLite WAL 持久化重启恢复及文件移动后的指纹自愈重定位。
- **边界条件与异常处理**：
  - 损坏/非 `%PDF-` 魔数文件：前置校验拦截并返回 `DocError::InvalidPdf`，不进入 FFI 崩溃。
  - 运行环境缺少 `libpdfium` 动态库：显式报告可理解状态并优雅降级，保证单元测试与核心流程不崩溃。
  - 脑图拖拽形成环路（节点挂入自身或其子树）：`gloss-core` 与 `gloss-graph` 双重 $O(\text{depth})$ 检测直接拒绝并返回 `CoreError::CycleDetected`，状态无脏写。
  - 卡片自链或重复链接：拒绝并返回 `CoreError::SelfLinkNotAllowed` / `CoreError::DuplicateLink`。
  - 快速连续翻页：有界通道（cap=16）配合 `CancellationToken` 丢弃过期视口渲染任务，LRU 瓦片缓存严控 $\le 256\text{ MB}$。
  - 高频拖拽脑图节点：内存乐观更新，后台单写者线程经 `300ms` 防抖后以单事务批量落盘，关闭前强制刷盘。

## 4. 验证记录（Verification）
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- **核心测试用例 / 手动验证步骤（待 Phase 3 执行填报）**：
  1. `gloss-core` 单元测试：归一化坐标校验、不可变锚点、文本/区域摘录、脑图防环、删除节点保留卡片与锚点、双链防自环/去重、Undo/Redo 栈。
  2. `gloss-storage` 集成测试：WAL 模式验证、Schema v1 迁移幂等性、单写者 300ms 防抖合并写入、重启全量反序列化一致性。
  3. `gloss-doc` 单元测试：PDF 魔数校验与畸形文件报错、坐标系双向转换、256MB LRU 字节淘汰上限、有界通道 + `CancellationToken` 过期任务丢弃、区域截图 PNG + BLAKE3 落盘、头尾 64KB BLAKE3 指纹与移动文件自愈匹配。
  4. `gloss-graph` 单元测试：$O(1)$ 正/反链邻接表增量同步、森林防环校验、折叠子树裁剪、多根树自动布局无重叠。
  5. `gloss-ui` 单元测试：`cosmic-text` CJK 混排度量、`UiViewModel` 投影与选区/画布坐标映射、零 DB 依赖编译检查。
  6. `gloss-app` 端到端无头集成测试：覆盖“注册 PDF → 文本/区域摘录 → 入脑图 → 拖拽防抖落盘 → 重挂与防环拒绝 → 点击节点回溯原文 → 双向链接与反链查询 → Undo/Redo → 重启 SQLite 恢复 → 文件指纹重定位”完整闭环。

## 5. 回溯与回滚指引（Rollback）
本变更为初始 Workspace 与核心 MVP 落地，无前置生产数据兼容性包袱。如需整体回滚：
1. `git revert` 对应提交即可完整恢复至仅含架构文档的初始基线（commit `eea23a9`）。
2. 本地测试产生的 SQLite 数据文件与截图 `blobs/` 目录可直接清理删除，无外部云端状态残留。
