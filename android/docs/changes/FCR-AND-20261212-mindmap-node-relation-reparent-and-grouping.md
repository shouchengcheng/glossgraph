# [FCR-AND-20261212-mindmap-node-relation-reparent-and-grouping] Android 脑图节点关系调整策略（单步微调 + 跨分支点选重挂 + 批量成组）

- **日期**：2026-12-12
- **状态**：Completed
- **分支**：`Android_dev`
- **影响目录（严格限定在 `android/` 内）**：`android/app/`、`android/preview/`、`android/docs/`、`android/README.md`

---

## 1. 变更摘要与动机（Why）
在移动端触控场景下，通过「拖拽节点直接覆盖到另一个节点上」来修改父子/同级关系极易与「画布平移」及「节点自由摆位」手势冲突，造成高频误挂、误成环或手指遮挡目标落点。

本次迭代严格限定在 `android/` 目录沙箱内，落地**零误触双轨脑图节点关系调整策略**：
1. **底层原子图谱变更与单事务持久化**：实现 `moveNode(nodeId, newParentId, targetIndex)`、`detachNode(nodeId)`、`indentNode(nodeId)`、`outdentNode(nodeId)` 与 `groupNodes(nodeIds)`，具备 DAG 祖先链防环校验、折叠目标父节点自动展开、受影响同级 `order_index` 连续重排、SQLite WAL 单事务落盘以及原子 Command 撤销（完整还原 `oldParentId`、`oldOrderIndex` 与目标折叠态）。
2. **双轨零误触交互**：
   - **局部单步微调**：单击选中节点弹出就地操作条（热区 `>= 48dp`），提供 `↑ 上移`、`↓ 下移`、`→ 降级`、`← 升级`、`脱离`，即时生效并触发局部防重叠增量重排；
   - **跨分支「点选重挂」状态机（`ReparentPicking`）**：替代拖拽改关系，顶部呈现极简非阻塞引导条（含 `[设为独立根节点]` 与 `[取消]`），期间 60/120FPS 单指平移/双指捏合完全可用；源节点及全部后代自动置灰至 `~25%` 透明度且禁止点击（前置防环）；点击任意合法目标节点 B 即在视口安全区内弹出三选一浮层（`作为子节点` / `插在其前` / `插在其后`），挂入折叠父节点时自动展开并高亮移入节点，完成后弹出含 `[撤销]` 的非阻塞 Snackbar；
   - **多选批量整理与外接物理键盘**：长按进入多选态，底部批量栏支持 `成组`、`批量重挂`、`批量脱离`；外接物理键盘静默支持 `Alt+↑/↓`、`Tab`、`Shift+Tab` 与 `Esc`。

---

## 2. 架构与目录影响范围（Impact）

### 2.1 预计新建/修改文件清单（100% 以 `android/` 开头）
- **核心图谱关系引擎与原子撤销 Command（Core / Graph）**：
  - `android/app/src/main/java/com/glossgraph/android/core/MindMapRelationOps.kt`（新建：封装 `MindMapRelationCommand` 撤销记录——含 `oldParentId`、`oldOrderIndex`、目标原 `collapsed` 态、受影响同级快照与新创建分组节点 ID；实现 DAG 防环校验 `collectSubtreeNodeIds` / `wouldCreateCycle`、`moveNode`、`detachNode`、`indentNode`、`outdentNode`、`groupNodes`、`moveNodesBatch` 纯函数与增量重排衔接）
  - `android/app/src/main/java/com/glossgraph/android/core/WorkspaceEngine.kt`（接入 `moveNode(nodeId, newParentId, targetIndex)`、`detachNode(nodeId)`、`indentNode(nodeId)`、`outdentNode(nodeId)`、`groupNodes(nodeIds)`、`batchReparentNodes(nodeIds, newParentId, targetIndex)` 与 `batchDetachNodes(nodeIds)`，并集成原子 Undo/Redo 还原）
- **SQLite WAL 单事务持久化（Data / ViewModel）**：
  - `android/app/src/main/java/com/glossgraph/android/data/GlossGraphDatabase.kt`（新增 `@Transaction suspend fun commitMindMapRelationChange(updatedNodes: List<MindMapNodeEntity>, insertedCards: List<CardEntity>, nextSeqNo: Long?)` 与 `WorkspaceRepository.commitMindMapRelationChange(...)`，在单 SQLite WAL 事务内原子更新受影响 `mindmap_nodes` 的 `parent_id`、`order_index`、`collapsed` 及坐标，严格兼容 `.glossgraph/glossgraph.db` Schema v4）
  - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`（新增 `ReparentPicking` 状态机字段 `reparentState`、多选集合 `multiSelectedNodeIds`、最近高亮节点 `highlightedNodeId`、含 `[撤销]` 动作的 Snackbar 事件流 `undoSnackbarEvent`，以及上述单步/点选重挂/批量成组/键盘快捷键协调方法）
- **双轨触控 UI、点选重挂状态机与外接键盘支持（UI / MindMap）**：
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapRelationUi.kt`（新建：
    1. 选中节点就地操作条：`↑ 上移`、`↓ 下移`、`→ 降级`、`← 升级`、`脱离`、`重挂`（所有触控热区 `>= 48dp`）；
    2. `ReparentPicking` 顶部非阻塞引导条（含 `[设为独立根节点]` 与 `[取消]`）；
    3. 目标节点视口钳制三选一浮层：`作为子节点` / `插在其前` / `插在其后`；
    4. 多选态底部批量整理栏：`成组`、`批量重挂`、`批量脱离`、`取消多选`）
  - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`（集成 `ReparentPicking` 状态下源子树 `~25%` 置灰与点击屏蔽、保持 60/120FPS 相机平移/捏合畅通、长按节点进入/切换多选态、高亮新移入节点脉冲描边、外接物理键盘 `onPreviewKeyEvent` 静默支持 `Alt+↑/↓`、`Tab`、`Shift+Tab`、`Esc`）
  - `android/app/src/main/java/com/glossgraph/android/ui/GlossGraphApp.kt`（接入含 `[撤销]` 按钮的非阻塞 `Snackbar` 反馈与状态透传）
- **交互预览端同步实现（Preview）**：
  - `android/preview/src/core/mindmapRelations.ts`（新建：与 Kotlin 完全同构的 `moveNode`、`detachNode`、`indentNode`、`outdentNode`、`groupNodes`、`collectSubtreeNodeIds`、`batchReparentNodes`、`batchDetachNodes` 与原子 Undo）
  - `android/preview/src/core/engine.ts`、`android/preview/src/components/MindMapPane.tsx`、`android/preview/src/App.tsx`（同步就地微调操作条、`ReparentPicking` 点选重挂引导条 + 源子树 `25%` 置灰禁用 + 视口钳制三选一浮层、多选批量栏、物理键盘快捷键与带 `[撤销]` 的 Toast/Snackbar）
- **单元测试与文档**：
  - `android/app/src/test/java/com/glossgraph/android/MindMapRelationOpsTest.kt`（新建：覆盖同级调序、跨分支换父、脱离根节点、防环拦截（挂入自身/直接子节点/孙节点）、折叠父节点自动展开、`indent/outdent`、`groupNodes` 批量成组及 Undo 完整还原）
  - `android/preview/src/core/engine.test.ts`（新增对应 TypeScript 回归测试套件）
  - `android/docs/architecture/ARCHITECTURE.md`、`android/README.md`（Phase 4 同步更新）

### 2.2 Vault 数据互通影响（`.glossgraph/glossgraph.db` & `.glossgraph/assets/`）
- **零 Schema 变更**：严格复用 Schema v4 `mindmap_nodes (id, card_id, parent_id, x, y, collapsed, order_index)` 与 `cards`、`workspace_meta` 表，桌面端可直接读取调整后的树结构与连续 `order_index`。

### 2.3 是否需要同步更新 `android/docs/architecture/ARCHITECTURE.md` 与 `android/README.md`
- [x] 是（将在 Phase 4 同步完成）
- [ ] 否

---

## 3. 子任务派发计划与接口契约（Task Plan）

### Step 2.1 [Core / Graph / Data Worker]
- **目录写权限（严格限定）**：
  - `android/app/src/main/java/com/glossgraph/android/core/MindMapRelationOps.kt`
  - `android/app/src/main/java/com/glossgraph/android/core/WorkspaceEngine.kt`
  - `android/app/src/main/java/com/glossgraph/android/data/GlossGraphDatabase.kt`
  - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`
  - `android/app/src/test/java/com/glossgraph/android/MindMapRelationOpsTest.kt`
  - `android/preview/src/core/mindmapRelations.ts`
  - `android/preview/src/core/engine.ts`
  - `android/preview/src/core/engine.test.ts`
- **接口契约**：
  1. **原子关系操作与返回结构**：
     - `data class RelationMutationResult(val affectedNodeIds: List<String>, val expandedParentId: String?, val createdGroupCardId: String?, val createdGroupNodeId: String?, val command: MindMapRelationCommand)`
     - `moveNode(nodeId: String, newParentId: String?, targetIndex: Int?): RelationMutationResult`：
       - **DAG 防环**：沿 `newParentId` 祖先链向上遍历，若命中 `nodeId`（自身或任意后代/孙节点）抛出 `CoreException.CycleDetected()` 且不污染状态；
       - **同级有序重排**：先从原父节点同级列表移除并压缩为 `0..k-1`，再按 `targetIndex.coerceIn(0, newSiblings.size)` 插入目标父节点同级列表并重编连续 `orderIndex`；
       - **折叠父节点自动展开**：若 `newParentId` 原为 `collapsed = true`，置为 `collapsed = false` 并在 `MindMapRelationCommand` 中记录 `previousTargetCollapsed = true` 供 Undo 完整恢复；
       - **增量重排**：更新受影响分支坐标防止重叠。
     - `detachNode(nodeId: String)`：等价于 `moveNode(nodeId, newParentId = null, targetIndex = rootCount)`，提升为独立根节点。
     - `indentNode(nodeId: String)`：查找同父节点下紧邻前一个兄弟节点 `prevSibling`，若存在则调用 `moveNode(nodeId, prevSibling.id, targetIndex = prevSiblingChildren.size)`（并自动展开折叠的前兄弟）；若已是首位兄弟则安全无操作。
     - `outdentNode(nodeId: String)`：若当前存在父节点 `parent`，调用 `moveNode(nodeId, parent.parentId, targetIndex = parentOrderIndex + 1)` 升级为父节点的紧邻后兄弟；若已是根节点则安全无操作。
     - `groupNodes(nodeIds: List<String>, groupTitle: String? = null)`：过滤掉已被另一选中节点包含的冗余后代节点，取首个节点原父节点与插入位置，新建一个空白/分组卡片（带 `#N` 顺序号）与分组节点，再将所有顶层选中节点按原序挂入该分组节点下，整体封装为单步原子 Undo Command 与单 SQLite WAL 事务。
  2. **SQLite WAL 单事务落盘**：
     - `GlossGraphDao.commitMindMapRelationChange(updatedNodes, insertedCards, nextSeqNo)`：使用 `@Transaction` 仅持久化变更后的 `mindmap_nodes` 与新增分组 `cards`/`workspace_meta`，不清空整库。
- **测试要求**：
  - `MindMapRelationOpsTest.kt` + `engine.test.ts` 均覆盖：同级上移/下移调序、跨分支换父指定 `targetIndex`、脱离为根节点、防环拦截（自身/子节点/孙节点）、折叠目标父节点自动展开、`indentNode` / `outdentNode`、`groupNodes` 批量成组及一键 Undo 完整还原（含 `parentId`、`orderIndex` 与原 `collapsed` 态）。

### Step 2.2 [Feature / UI / Interaction Worker]
- **目录写权限（严格限定）**：
  - `android/app/src/main/java/com/glossgraph/android/ui/mindmap/MindMapRelationUi.kt`
  - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`
  - `android/app/src/main/java/com/glossgraph/android/ui/GlossGraphApp.kt`
  - `android/preview/src/components/MindMapPane.tsx`
  - `android/preview/src/App.tsx`
  - `android/docs/architecture/ARCHITECTURE.md`
  - `android/README.md`
- **接口契约与触控规约**：
  1. **就地微调操作条**：单击选中单节点时展示，包含 `↑ 上移`、`↓ 下移`、`→ 降级`、`← 升级`、`脱离`、`重挂`，每个按钮热区 `>= 48dp × 48dp`，不可执行项（如根节点不可升级/脱离、首位不可上移/降级）清晰呈现禁用态。
  2. **跨分支点选重挂状态机（`ReparentPicking`）**：
     - 状态数据：`data class ReparentPickState(val sourceNodeIds: Set<String>, val forbiddenNodeIds: Set<String>, val candidateTargetNodeId: String? = null, val candidateAnchorScreenOffset: Offset? = null)`；
     - 进入后顶部展示极简非阻塞引导条（提示「点击目标节点以重挂」+ `[设为独立根节点]` + `[取消]`），画布 60/120FPS 单指平移与双指缩放完全不阻塞；
     - `forbiddenNodeIds`（源节点及其全部后代）自动置灰至 `0.25f` 透明度并拦截点击；
     - 点击合法目标节点 B 时，在视口安全区内钳制弹出三选一浮层：`作为子节点` / `插在其前` / `插在其后`；
     - 确认后立即更新关系、若目标原为折叠则展开并高亮新移入节点，同时弹出含 `[撤销]` 按钮的非阻塞 Snackbar。
  3. **多选批量整理与外接键盘**：
     - 长按任意节点进入多选态（再次点按卡片增删多选），底部栏切换为批量操作条：`成组`、`批量重挂`、`批量脱离`、`取消`；
     - 平板外接物理键盘时通过 `onPreviewKeyEvent` / `keydown` 静默支持：`Alt+↑`（上移）、`Alt+↓`（下移）、`Tab`（降级）、`Shift+Tab`（升级）、`Esc`（退出 `ReparentPicking` 或清除多选）。

---

## 4. 行为与状态变化（Before vs. After）
- **变更前**：
  - 仅存在基础 `reparentMindMapNode(nodeId, newParentId)`，缺少同级 `targetIndex` 排序、单步 `indent`/`outdent`/`detach`、批量 `groupNodes`、折叠父节点自动展开及单事务增量落盘；
  - 移动端 UI 缺少零误触单步微调操作条、跨分支点选重挂状态机（`ReparentPicking`）、长按多选批量整理栏与外接键盘快捷键。
- **变更后**：
  - 全链路支持零误触双轨关系调整：单步微调（`↑/↓/→/←/脱离`）+ 跨分支点选重挂（源子树 `25%` 置灰前置防环 + 60/120FPS 自由平移缩放 + 视口钳制三选一落点浮层 + 折叠父节点自动展开高亮 + 撤销 Snackbar）+ 长按多选批量成组/重挂/脱离 + 外接键盘快捷键；
  - 底层单 SQLite WAL 事务持久化受影响 `mindmap_nodes`，所有关系调整均支持一键原子 Undo 完整还原。

---

## 5. 双重门禁与验证记录（Verification — 已完成）
- [x] 目录沙箱检查：核验根目录及 `crates/`、`apps/`、`docs/` 文件修改时间戳，确认本次源码与文档变更 100% 位于 `android/` 目录内（未触碰任何桌面端 Rust Crate 或根目录文件）
- [x] 单元测试：`npx --yes tsx --test android/preview/src/core/engine.test.ts` — **24/24 PASS**（覆盖同级调序、跨分支换父、脱离根节点、自身/子/孙节点 DAG 防环拦截、折叠目标父节点自动展开、`indent/outdent/groupNodes/batchMove` 及一键 Undo 完整还原）
- [x] 静态检查与构建：`compile_applet` 与 `lint_applet`（`tsc --noEmit -p android/preview/tsconfig.json`）均通过，0 错误
- [x] 无头浏览器端到端验证（Headless Chromium，0 console error / 0 warning）：
  - 验证选中节点单步微调（`上移` `1 -> 0` + `[撤销]` 完整还原 `0 -> 1`，Undo Snackbar 悬浮于顶栏下方不遮挡操作条）；
  - 验证 `ReparentPicking` 状态机（顶部非阻塞引导条、源节点及后代自动 `25%` 置灰禁用、点击合法目标节点弹出视口钳制三选一浮层并完成跨分支重挂 + `[撤销]` 还原）；
  - 验证多选批量 `成组`（节点数 `5 -> 6`，`[撤销]` 还原 `6 -> 5`）与外接键盘快捷键。
- [ ] 原生 Gradle 单测：容器未安装 JDK / Android SDK，已补充 `MindMapRelationOpsTest.kt`，需在本地 Android 环境执行 `./gradlew -p android testDebugUnitTest` 复验。

---

## 6. 回滚指引（Rollback）
本次变更不修改桌面端 Schema v4 表结构，所有文件严格限定在 `android/` 目录内；若出现回归可直接 `git revert <commit-hash>` 回退。
