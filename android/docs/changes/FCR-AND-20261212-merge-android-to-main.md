# [FCR-AND-20261212-merge-android-to-main] Android 开发主干切换至 main 分支并同步文档与 CI 触发配置

- **日期**：2026-12-12
- **状态**：Completed
- **分支**：`main`
- **影响目录**：`android/`、`.github/workflows/release-android.yml`

---

## 1. 变更摘要与动机（Why）
将原 `Android_dev` 分支并入 `main` 主干后，后续 Android 端研发统一在 `main` 分支推进（继续保持 `android/` 目录物理隔离，不干扰桌面端 Rust Workspace）。同步更新规范文档、FCR 模板、默认版本号与 Android GitHub Release 工作流触发分支，避免残留 `Android_dev` 分支引用。

---

## 2. 架构与目录影响范围（Impact）
- **实际修改文件清单**：
  - `.github/workflows/release-android.yml`：移除 `Android_dev` 触发分支，统一由 `main` 分支（及 `android-v*` 标签 / `workflow_dispatch`）触发。
  - `android/AGENTS.md`：明确声明后续 Android 开发、迭代与 FCR 均在 `main` 分支进行。
  - `android/docs/changes/TEMPLATE.md`：默认分支模板由 `Android_dev` 更新为 `main`。
  - `android/docs/architecture/ARCHITECTURE.md`：页眉补充 `开发分支：main` 说明。
  - `android/README.md`：同步说明在 `main` 分支开发以及 4.3 节 `main` 分支 CI 触发规则。
  - `android/app/build.gradle.kts`：默认回退 `versionName` 由 `"0.1.0-android-dev"` 更新为 `"0.1.0"`。
  - `android/preview/src/core/seedData.ts`：同步预览内置文档中的分支文案为 `main 分支 android/ 目录`。
- **历史 FCR 保留**：既有已完成的历史 FCR 文档保持其原始开发分支记录以维持审计准确性。
- **Vault 数据互通影响**：无变更。

---

## 3. 验证记录（Verification）
- [x] `npx --yes js-yaml .github/workflows/release-android.yml` 严格 YAML 语法校验通过
- [x] `npx --yes tsx --test android/preview/src/core/engine.test.ts` 核心单元测试通过（29/29）
- [x] `compile_applet` 与 `lint_applet` 静态类型检查与构建通过
- [ ] Git 仓库合并操作：当前运行容器不含 `.git` 目录与远程仓库凭据，需在本地 Git 仓库或 GitHub Pull Request 执行分支合并（`git checkout main && git merge Android_dev && git push origin main`）。

---

## 4. 回滚指引（Rollback）
若需恢复独立 `Android_dev` 分支配置，回退本次修改文件并在 `.github/workflows/release-android.yml` 重新加入 `Android_dev` 分支即可。
