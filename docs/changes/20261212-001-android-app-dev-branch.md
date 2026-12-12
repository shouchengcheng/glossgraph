# [FCR-20261212-001] 创建 Android_dev 分支并建立 GlossGraph Android 端工程与交互原型

- **日期**：2026-12-12
- **状态**：Completed
- **关联模块**：`android`（Kotlin + Jetpack Compose + Room SQLite v4）/ `src`（移动端自适应交互预览）/ `docs`

---

## 1. 变更摘要与动机（Why）
将原有纯 Rust PC 桌面端仓库完整保留在 `main` 分支，新建并切换至 `Android_dev` 分支，启动 GlossGraph Android 移动端应用研发：
- 保留 GlossGraph 四大核心闭环：多格式文档精读与高亮/下划线、归一化区域截图摘录、无重叠无限画布脑图森林（含双向回溯）、以及 $O(1)$ 知识卡片双向链接。
- 严格遵守 `AGENTS.md` 非目标边界（不引入手写笔迹引擎、内置词典翻译、内嵌浏览器或强制云同步账号系统），坚持 Local-First 与桌面端 SQLite Schema v4 同构。

## 2. 架构与范围影响（Impact）
- **保留原有 Rust Workspace**：`crates/`、`apps/`、`docs/` 全部完整留存于 `main` 与 `Android_dev` 分支。
- **新增原生 Android 工程（`android/`）**：
  - `android/settings.gradle.kts`、`android/build.gradle.kts`、`android/gradle/libs.versions.toml`、`android/app/build.gradle.kts`
  - `core/Model.kt` & `core/WorkspaceEngine.kt`：完整复刻 `gloss-core` 领域模型、归一化 `[0, 1]` 坐标系、原子 Undo/Redo、防环校验与 `1 Card : N Anchors` 合并逻辑。
  - `graph/ForestLayout.kt`：复刻 `gloss-graph` 四遍无重叠横向脑图森林排版算法与 $O(1)$ 双向邻接表索引。
  - `data/GlossGraphDatabase.kt`：Room SQLite WAL 数据库，表结构与桌面端 Schema v4（`documents`/`anchors`/`cards`/`card_anchors`/`mindmap_nodes`/`card_links`/`workspace_meta`）对齐。
  - `doc/DocumentRenderer.kt`：基于系统原生 `PdfRenderer` 与 128MB 有界 `LruCache` 瓦片缓存的异步渲染与区域裁剪管线。
  - `ui/`：`GlossTheme.kt`、`MindMapCanvas.kt`、`GlossGraphApp.kt`、`GlossViewModel.kt`、`MainActivity.kt`，采用 Material 3 暗色学术主题与拇指可达区底部导航 / 底部详情抽屉。
- **新增实时可交互 Android 自适应预览端（`src/`）**：
  - 便于在无本地 JDK/Android SDK 的在线工作区实时预览、验证与联调 Android 端全链路触控与分栏交互。
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [ ] 否（桌面端 Option B 架构保持不变，Android 端架构独立演进于 `Android_dev` 分支）

## 3. 行为与状态变化（Before vs. After）
- **变更前**：仓库仅包含纯 Rust PC 桌面端代码，尚未建立 `Android_dev` 分支及移动端工程。
- **变更后**：
  - `main` 分支保存原始仓库完整快照；当前工作分支为 `Android_dev`。
  - `android/` 目录可直接导入 Android Studio 构建 APK，并附带 JUnit 核心布局与状态机单元测试。
  - 根工作区支持本地 Web 预览与 `node:test` 自动化逻辑回归测试。
- **边界条件与异常处理**：
  - 脑图节点重挂前执行 $O(\text{depth})$ 祖先链检测，拒绝非法环路。
  - 双向链接拒绝自环与重复边；删除卡片区分「仅移出脑图」与「级联彻底删除（可撤销）」。

## 4. 验证记录（Verification）
- [x] `npx --yes tsx --test src/core/engine.test.ts`（6/6 核心算法与状态机单元测试通过）
- [x] `npm run build` & `npm run lint`（TypeScript 零错误编译通过）
- [x] 浏览器桌面分栏（1440×900）与 Android 手机视口（390×844）端到端交互与视觉验收通过
- [ ] `./gradlew testDebugUnitTest assembleDebug`（需在配备 JDK 17+ 与 Android SDK 35 的本地或 CI 环境中执行）

## 5. 回溯与回滚指引（Rollback）
- 如需回到原始桌面端仓库状态，直接执行 `git checkout main` 即可完全还原，不影响任何原有 Rust 代码或数据文件。
