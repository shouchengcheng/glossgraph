# android/AGENTS.md — GlossGraph Android 端开发边界与协作规范

本文件定义了 `glossgraph` 仓库中 **Android 客户端（`android/`）** 的绝对目录沙箱、产品对齐边界、触控交互红线以及独立的四阶段执行与 FCR 回溯流程。所有涉及 Android 版本的开发者与 AI Agent 必须严格遵守本规范。

---

## 1. 绝对目录沙箱红线（Strict Directory Sandbox — 违反即失败）

- **开发主干分支**：原 `Android_dev` 已并入 **`main`**，后续所有 Android 端开发、迭代与 FCR 记录均直接在 `main` 分支进行（仍严格遵守下方 `android/` 目录沙箱边界，绝不干扰桌面端 Rust 开发）。
- **唯一可写目录**：所有 Android 开发、测试、配置、预览与文档变更，**只能创建、修改或删除 `android/` 目录下的文件**（若涉及 GitHub Actions 工作流，仅允许维护独立的 `.github/workflows/release-android.yml`）。
- **绝对禁区（严格只读）**：
  - 严禁修改仓库根目录的 `Cargo.toml`、`Cargo.lock`、`AGENTS.md`、`README.md`、`.gitignore`。
  - 严禁修改 `apps/**`、`crates/**`、`docs/**`。
  - 允许**只读**查阅 `crates/gloss-core`、`crates/gloss-storage` 等桌面端代码以对齐领域模型与 SQLite Schema，但**严禁写入任何一行修改**；若确实需要跨端修改共享 Rust Crate，必须停止执行并在汇报中向用户提交跨端变更申请。
- **独立文档与 FCR 闭环**：Android 的规范、架构与功能变更文档全部收口于 `android/` 内：
  1. `android/AGENTS.md`（本文件）
  2. `android/README.md`（Android 功能使用与构建说明）
  3. `android/docs/architecture/ARCHITECTURE.md`（Android 架构设计文档）
  4. `android/docs/changes/TEMPLATE.md` 与 `android/docs/changes/FCR-AND-YYYYMMDD-<slug>.md`

---

## 2. 产品与技术对齐约束

1. **核心精读闭环（In-Scope）**：
   - **多格式文档阅读（Lazy 加载）**：支持 PDF、图片（PNG/JPG/WEBP）、Markdown、TXT、EPUB；列表扫描仅注册元数据，打开文档时按需解析，关闭即释放缓存。
   - **纯区域截图卡片**：严格对齐桌面端截图卡工作流——通过长按/拖拽框选矩形区域生成截图卡片并绑定归一化 `[0, 1] × [0, 1]` 不可变原文锚点。
   - **无限画布脑图森林**：支持双指捏合缩放、单指拖拽平移与节点重排、四遍无重叠自动排版、折叠/展开、一键回溯原文页帧。
   - **知识卡片与双链**：持久化顺序编号（`#1`、`#2`…）、按需自定义标题、Markdown 批注、标签过滤与 O(1) 双向链接（正链/反链）。
   - **文档导入与删除**：支持多格式导入；删除文档时提示是否保留关联卡片，选择保留卡片则剥离锚点并移除原文回溯功能。
2. **严禁引入的非目标功能（Non-Goals）**：
   - ❌ 文本划线 / 文本高亮（坚持纯区域截图卡片范式）
   - ❌ 手写笔迹引擎 / 压感墨水渲染（Stylus / Ink）
   - ❌ 内置词典、在线翻译、内嵌网页浏览器（WebView）
   - ❌ 云同步后端服务与多端账号系统（严格保持 Local-First）
3. **Vault 数据互通**：
   - 严格兼容桌面端 `<工作文件夹>/.glossgraph/glossgraph.db`（SQLite WAL，Schema v4）与 `<工作文件夹>/.glossgraph/assets/`（兼容旧版 `blobs/`）目录布局。
4. **移动端极简与触控人体工程学**：
   - 内容优先：主阅读/脑图内容区占据 `>= 90%` 视口，次级面板通过 Bottom Sheet / 可折叠抽屉渐进式披露。
   - 触控目标 `>= 48dp`；支持双指捏合缩放、单指拖拽平移无限画布、长按/拖拽框选截图；支持手机单栏快速切换与平板横屏双栏自适应。
   - UI 主线程零阻塞：严禁在主线程执行磁盘 IO、SQLite 事务刷盘或 PDF 页面光栅化；高频节点拖拽采用内存乐观更新 + `300ms` 防抖异步落盘。
5. **Rust 桥接隔离（若启用 `android/rust-bridge/`）**：
   - 必须在 `android/rust-bridge/Cargo.toml` 声明独立的 `[workspace]`，严禁接入仓库根目录 Cargo Workspace。

---

## 3. 标准 4 阶段执行工作流

1. **Phase 1：架构对齐与立项（Plan & FCR Draft）**
   - 读取 `android/AGENTS.md`、`android/docs/architecture/ARCHITECTURE.md`、`android/docs/changes/TEMPLATE.md`（必要时只读参考 `crates/gloss-core`、`crates/gloss-storage`）。
   - 在 `android/docs/changes/` 生成 `FCR-AND-YYYYMMDD-<slug>.md`（状态为 `Draft`）。
   - 输出子任务派发计划（限定 `android/**` 写权限）并**强制暂停等待用户批准**。
2. **Phase 2：分层派发执行（Delegate）**
   - Step 2.1 [Core/Bridge Worker]：仅修改 `android/rust-bridge/`（若启用）或 `android/app/` 下的核心数据模型与 Vault 存储层（以及 `android/preview/src/core/` 同步逻辑）。
   - Step 2.2 [Feature/UI Worker]：仅修改 `android/app/`（以及 `android/preview/src/components/`）下的文档视图、无限脑图画布与触控交互组件，确保 60 FPS 无主线程阻塞。
3. **Phase 3：沙箱与工程双重门禁（Gatekeeping）**
   - 执行 `git status --porcelain` 与 `git diff --name-only`，确认 **100% 变更路径以 `android/` 开头**；出现任何越界路径直接判 FAIL。
   - 执行 `android/` 内的单元测试与静态检查（本地/CI 执行 `./gradlew -p android testDebugUnitTest`；预览端执行 `npx --yes tsx --test android/preview/src/core/engine.test.ts` 与类型检查/构建）。
4. **Phase 4：FCR 闭环与交付（Finalize）**
   - 更新 `android/docs/changes/FCR-AND-YYYYMMDD-<slug>.md` 的实际修改文件清单与验证结果，状态改为 `Completed`，同步更新 `android/README.md`。
   - 输出简明交付报告与建议的 `feat(android): ...` 提交信息。
