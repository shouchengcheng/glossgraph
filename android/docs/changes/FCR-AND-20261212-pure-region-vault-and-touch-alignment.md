# [FCR-AND-20261212-pure-region-vault-and-touch-alignment] Android 端纯区域截图对齐、Vault 路径互通与触控人体工程学升级

- **日期**：2026-12-12
- **状态**：Completed
- **分支**：`Android_dev`
- **影响目录（严格限定在 `android/` 内）**：`android/AGENTS.md`、`android/README.md`、`android/docs/`、`android/app/`、`android/preview/`

---

## 1. 变更摘要与动机（Why）
按照 `android/AGENTS.md`（GlossGraph Android Development Orchestrator 规范）对当前 Android 客户端进行全面对齐，补齐以下三类核心差距：
1. **纯区域截图卡片范式对齐**：移除精读工具栏中的「文本高亮 / 下划线」入口，聚焦纯区域截图卡片摘录（无划线/高亮、无手写、无内置词典/浏览器），保持与桌面端精简截图卡工作流一致。
2. **Vault 数据目录互通**：将原生 Android 端持久化路径与截图资源目录对齐桌面端 `<vault_dir>/.glossgraph/glossgraph.db`（SQLite WAL，Schema v4）与 `<vault_dir>/.glossgraph/assets/`（读取时兼容旧版 `blobs/`），补齐 `cards.title` 列兼容及 `schema_migrations` 对齐。
3. **移动端触控人体工程学与完整能力补齐**：
   - 在原生 Android `CardsTabView` 中补充**标签过滤（Tag Filter）**与无回溯状态提示；
   - 在原生 Android `ReaderTabView` 中提供拖拽框选截图摘录手势，替代原示例文本高亮按钮；
   - 保证所有主要触控操作热区 `>= 48dp`，支持手机单栏快速切换与平板横屏（`>= 600dp`）双栏自适应（文档 + 脑图），并将主内容视口占比保持在 `>= 90%`；
   - 修复预览端新增区域截图卡片入图时未传入已有节点真实包围盒导致与相邻截图卡片重叠的布局缺陷。

## 2. 架构与目录影响范围（Impact）
- **实际新建/修改文件清单（100% 限定在 `android/` 内）**：
  - `android/AGENTS.md`（新建：Android 端沙箱规范、产品约束与 4 阶段工作流）
  - `android/README.md`（新建并同步：Android 端目录结构、纯区域截图工作流、`.glossgraph/` Vault 互通与构建指南）
  - `android/docs/architecture/ARCHITECTURE.md`（新建：与桌面端 `gloss-core` / Schema v4 对齐的架构设计文档）
  - `android/docs/changes/TEMPLATE.md`（新建：Android FCR 模板）
  - `android/docs/changes/FCR-AND-20261212-pure-region-vault-and-touch-alignment.md`（本 FCR，状态 `Completed`）
  - `android/app/src/main/java/com/glossgraph/android/data/GlossGraphDatabase.kt`（新增 `VaultPaths` 工厂：`.glossgraph/glossgraph.db` + `.glossgraph/assets/` 解析与旧 `blobs/` 回退）
  - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`（接入 `VaultPaths`、后台 `Dispatchers.IO` 资产目录准备、`createRegionExcerptFromReader`、`selectedTagFilter` 与 `activeRegionColor`）
  - `android/app/src/main/java/com/glossgraph/android/ui/MindMapCanvas.kt`（异步 `Dispatchers.IO` 截图解码加载、`resolveAssetFile` 资源回退与 `>= 48dp` 触控热区）
  - `android/app/src/main/java/com/glossgraph/android/ui/GlossGraphApp.kt`（`BoxWithConstraints` 平板横屏 `>= 600dp` 双栏自适应、拖拽框选区域截图摘录、卡片库标签筛选行与 `>= 48dp` 触控目标）
  - `android/app/src/test/java/com/glossgraph/android/ForestLayoutAndEngineTest.kt`（新增 `vaultPathsMatchDesktopDotGlossgraphLayoutAndResolveAssetsFirst` 单元测试）
  - `android/preview/src/components/ReaderPane.tsx`（移除文本高亮/下划线工具按钮，保留纯「框选截图」模式与 5 色语义色板）
  - `android/preview/src/App.tsx`（移除文本摘录回调与 `AnnotationStyleKind` 依赖，升级本地存储键至 `glossgraph_android_workspace_v3`）
  - `android/preview/src/core/seedData.ts`（默认 5 张示例卡片统一为纯区域截图卡片，Vault 说明对齐 `.glossgraph/assets/`）
  - `android/preview/src/core/engine.ts`（新增 `estimateSnapshotNodeSizes` 并传入 `suggestChildPositionWithSizes`，保证新增截图卡入图零重叠）
  - `android/preview/src/core/engine.test.ts`（新增区域截图卡片入图零重叠回归测试，共 12 项用例）
- **Vault 数据互通影响**：
  - 严格对齐桌面端 `<vault_dir>/.glossgraph/glossgraph.db`（Schema v4）与 `.glossgraph/assets/<hash>.png`，未改动桌面端任何文件或表结构。
- **是否已同步更新 `android/docs/architecture/ARCHITECTURE.md` 与 `android/README.md`**：
  - [x] 是（已全部同步完成）
  - [ ] 否

## 3. 子任务派发计划与执行结果（Task Plan）

### Step 2.1 [Core/Data Worker] — Completed
- **目录权限**：`android/app/src/main/java/com/glossgraph/android/data/**`、`android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`、`android/app/src/test/**`、`android/preview/src/core/**`
- **交付成果**：完成 `VaultPaths`（`.glossgraph/glossgraph.db` + `.glossgraph/assets/` + `blobs/` 回退）、`createRegionExcerptFromReader`（IO 线程安全）、标签筛选状态、纯区域种子数据及新增节点真实包围盒无重叠布局修复。

### Step 2.2 [Feature/UI Worker] — Completed
- **目录权限**：`android/app/src/main/java/com/glossgraph/android/ui/**`、`android/preview/src/components/**`、`android/preview/src/App.tsx`、`android/README.md`
- **交付成果**：完成精读视图去划线/高亮化（纯区域框选截图）、原生平板 `>= 600dp` 双栏自适应与手机单栏切换、卡片库标签筛选行、`>= 48dp` 触控热区及异步 `Dispatchers.IO` 截图解码。

## 4. 行为与状态变化（Before vs. After）
- **变更前**：
  - 精读工具栏仍包含「文本高亮 / 下划线」按钮；原生 `ReaderTabView` 底部按钮仅创建模拟文本摘录。
  - 原生 Room 数据库打开内部默认路径，截图资源仅查找 `filesDir/blobs/`，尚未对接 `<vault_dir>/.glossgraph/assets/`。
  - 原生 `GlossGraphApp` 仅提供单栏底部导航，缺少平板横屏双栏自适应与卡片库标签过滤。
  - 预览端新增截图卡片时 `suggestChildPositionWithSizes` 未传入已有截图卡真实高度，导致 `#6` 卡片与 `#3` 重叠。
- **变更后**：
  - 精读视图聚焦纯区域截图摘录（拖拽框选即生成真实区域截图卡片入图），零文本划线/高亮入口。
  - 原生持久化与截图加载统一走 `.glossgraph/glossgraph.db` + `.glossgraph/assets/`（向后兼容旧 `blobs/`）。
  - 手机单栏极简切换 + 平板横屏自动双栏 + 卡片库标签过滤 + `>= 48dp` 触控热区，且新增截图卡片与全森林节点零重叠。

## 5. 双重门禁与验证记录（Verification — Phase 3）
- [x] **目录沙箱检查（PASS）**：`git status --porcelain` 与 `git diff --name-only` 全部变更路径均以 `android/` 开头，根目录与桌面端 Rust 代码零修改。
- [x] **预览端单元测试（PASS）**：`npx --yes tsx --test android/preview/src/core/engine.test.ts` 全部 **12/12 通过**（含新增区域截图卡片入图零重叠回归测试）。
- [x] **预览端静态检查与构建（PASS）**：`tsc --noEmit -p android/preview/tsconfig.json` 零报错；`vite build` 生产构建通过。
- [x] **无头浏览器端到端验证（PASS）**：
  - 桌面端（`1440×900`）：验证精读工具栏无「文本高亮/下划线」按钮（`highlightCount: 0`）、拖拽框选创建真实区域截图卡 `#6` 与 `#1~#5` 零重叠、点击 `#5` 回溯按钮正确切换至第二篇文档、控制台零 Error/Warning；
  - 移动端（`390×844`）：验证无横向溢出（`mobileOverflow: false`）、触控按钮与底部四栏导航正常。
- [ ] **原生 Gradle 单测（受环境限制待本地/CI 运行）**：当前容器无 JDK / Android SDK，未在容器内直接执行 `./gradlew -p android testDebugUnitTest`，需在本地 Android Studio 或 CI 环境运行验证。

## 6. 回滚指引（Rollback）
全部改动均严格隔离在 `android/` 目录内且不修改桌面端 Schema v4 结构；若需回退，在 `Android_dev` 分支上直接 `git revert <commit-hash>` 即可，不影响桌面端 Rust 代码与已有 `.glossgraph/` 数据。
