# [FCR-AND-YYYYMMDD-<slug>] Android 功能变更标题

- **日期**：YYYY-MM-DD
- **状态**：Draft / In Progress / Completed / Reverted
- **分支**：`Android_dev`
- **影响目录（严格限定在 `android/` 内）**：`android/app/...`、`android/preview/...`

---

## 1. 变更摘要与动机（Why）
说明本次迭代在 Android 端新增或修改的功能、对齐的桌面端能力及移动端触控体验目标。

## 2. 架构与目录影响范围（Impact）
- **预计/实际修改文件清单（必须全部以 `android/` 开头）**：
  - `android/...`
- **Vault 数据互通影响（`.glossgraph/glossgraph.db` & `.glossgraph/assets/`）**：
  - 无变更 / 说明兼容策略
- **是否需要同步更新 `android/docs/architecture/ARCHITECTURE.md` 与 `android/README.md`**：
  - [ ] 是
  - [ ] 否

## 3. 子任务派发计划与接口契约（Task Plan）
- **Step 2.1 [Core/Bridge Worker]**（权限：`android/app/.../core/`, `android/app/.../data/`, `android/preview/src/core/`）
- **Step 2.2 [Feature/UI Worker]**（权限：`android/app/.../ui/`, `android/preview/src/components/`）

## 4. 行为与状态变化（Before vs. After）
- **变更前**：
- **变更后**：
- **触控与边界条件**：（`>= 48dp` 热区、60 FPS 主线程零阻塞、平板/手机自适应等）

## 5. 双重门禁与验证记录（Verification）
- [ ] 目录沙箱检查：`git status --porcelain` 与 `git diff --name-only` 100% 路径以 `android/` 开头
- [ ] 核心逻辑单元测试（`android/preview/src/core/engine.test.ts` / `./gradlew -p android testDebugUnitTest`）
- [ ] 静态检查与构建（`npm run lint` / `npm run build` / Gradle Lint）
- [ ] 交互验证与控制台零报错

## 6. 回滚指引（Rollback）
说明如何安全回退本次 Android 迭代而不影响桌面端及现有 Vault 数据。
