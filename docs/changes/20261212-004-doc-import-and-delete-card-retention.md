# [FCR-20261212-004] 支持多格式文档导入与文档删除（可选择保留卡片并移除原文回溯）

- **日期**：2026-12-12
- **状态**：Completed
- **关联模块**：`src/core` / `src/components` / `android/app`（核心引擎、文档库、精读器、脑图画布与卡片检查器）

---

## 1. 变更摘要与动机（Why）
在 Android 精读与知识整理工作流中，用户需要能够随时导入本地文档（PDF / Markdown / TXT / 图片 / EPUB）并清理不再需要的文档。此前应用仅在文档库提供简化的单文件导入，且缺少文档删除与卡片保留策略选择。

本次变更新增完整的文档导入与文档删除闭环：
1. **文档导入**：在文档库与精读器标签栏/空状态均支持导入多格式本地文档，自动识别格式、分页排版并直接打开阅读。
2. **文档删除与卡片保留策略**：删除文档时，若该文档有关联卡片，弹窗提示用户选择：
   - **保留卡片（`keepCards: true`）**：删除文档与原文锚点，保留卡片内容（含摘录、Markdown 批注、标签、脑图节点、双链以及区域截图位图快照），并彻底移除/禁用对应卡片的「回溯原文」功能。
   - **同时删除卡片（`keepCards: false`）**：级联删除仅绑定于该文档的卡片、对应脑图节点（子节点上移至父节点防孤立）及悬空双链。
   - 以上删除操作均进入 Undo/Redo 历史栈，支持一键撤销。

## 2. 架构与范围影响（Impact）
- **涉及的关键文件**：
  - Web 交互预览端：
    - `src/core/types.ts`（新增 `Card.detachedImageDataUrl`、`Card.detachedImageLabel` 与 `cardResolvableSourceAnchor`）
    - `src/core/documentImport.ts`（提取复用的多格式文档导入与文本分页解析模块）
    - `src/core/engine.ts`（新增 `getCardsBoundToDocument`、`deleteDocument`）
    - `src/core/engine.test.ts`（补充文档删除保留/级联删除及文本导入单元测试）
    - `src/components/DeleteDocumentDialog.tsx`（新增删除文档确认对话框）
    - `src/components/LibraryPane.tsx`、`src/components/ReaderPane.tsx`、`src/components/MindMapPane.tsx`、`src/components/CardInspectorSheet.tsx`、`src/App.tsx`
  - 原生 Android Kotlin/Compose 工程：
    - `android/app/src/main/java/com/glossgraph/android/core/Model.kt`（新增 `WorkspaceSnapshot.resolvableSourceAnchor`）
    - `android/app/src/main/java/com/glossgraph/android/core/WorkspaceEngine.kt`（新增 `getCardsBoundToDocument`、`deleteDocument`）
    - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`（新增 `importDocumentFromUri`、`countCardsForDocument`、`deleteDocument`）
    - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`、`android/app/src/main/java/com/glossgraph/android/ui/GlossGraphApp.kt`
    - `android/app/src/test/java/com/glossgraph/android/ForestLayoutAndEngineTest.kt`
- **数据模型 / SQLite Schema 变更**：
  - 原生 Android Room Schema（v4）中 `cards.anchor_id` 已具备 `ON DELETE SET NULL`、`anchors.doc_id` 具备 `ON DELETE CASCADE`，无需升级数据库版本号。
  - Web 预览端在 `Card` 上新增可选字段 `detachedImageDataUrl` / `detachedImageLabel`，向后兼容已有 `localStorage` 快照。
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [ ] 是（已同步更新对应章节）
  - [x] 否（遵循现有核心引擎与视图单向数据流架构，不涉及顶层模块边界调整）

## 3. 行为与状态变化（Before vs. After）
- **变更前**：
  - 仅文档库支持单文件简易导入；精读器空状态与标签栏无法直接导入新文档。
  - 不支持删除文档；卡片回溯仅检查 `anchorIds.length > 0`，未验证锚点对应文档是否仍存在。
- **变更后**：
  - 文档库与精读器均支持导入 PDF / MD / TXT / 图片 / EPUB；支持多选导入。
  - 文档库每份文档均提供删除按钮并弹出确认框：
    - 存在关联卡片时，明确告知关联卡片数并提供「删除文档，保留卡片（移除原文回溯）」与「删除文档并同时删除 N 张卡片」两个操作。
    - 选择保留卡片后，脑图卡片底栏、脑图底部悬浮操作栏、卡片检查器以及卡片库均隐藏「回溯原文」入口并标注「无原文回溯」，且 `handleJumpToSource` / `jumpToCardSource` 通过 `cardResolvableSourceAnchor` 兜底拦截。
- **边界条件与异常处理**：
  - 若某张合并卡片同时绑定多个文档的锚点，删除其中一个文档时仅剥离被删文档的锚点，保留剩余有效文档的回溯能力。
  - 删除当前打开的文档后，精读器自动切换至剩余打开的标签页或文档库中的下一份文档；若已无文档，展示带「导入本地文档」按钮的空状态。
  - 区域截图卡片在原文档删除且选择保留卡片时，将其 `cropImageDataUrl` 迁移至 `detachedImageDataUrl`，保证截图画面不会因锚点清空而丢失。

## 4. 验证记录（Verification）
- [x] `npx --yes tsx --test src/core/engine.test.ts`（单元测试全部通过）
- [x] `compile_applet` 与 `lint_applet`（TypeScript 类型检查与构建零错误）
- [x] 无头浏览器（Playwright）端到端验证：导入 `.md` 文档 -> 摘录入图 -> 删除文档并保留卡片（验证卡片保留且所有回溯入口消失）-> 删除文档并级联删除关联卡片 -> 控制台零报错。
- [ ] 原生 Android Gradle 单元与编译测试（当前容器未安装 JDK/Android SDK，需在本地 Android Studio 或 CI 中运行 `./gradlew testDebugUnitTest` 验证）。

## 5. 回溯与回滚指引（Rollback）
若需回退本次功能变更，可在 `Android_dev` 分支上直接 `git revert <commit-hash>`。因原生 Room Schema 版本号与表结构未发生变化，且 Web 端新增字段均为可选字段，回滚无数据迁移破坏性风险。
