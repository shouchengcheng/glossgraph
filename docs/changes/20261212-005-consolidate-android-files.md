# [FCR-20261212-005] 统一整理 Android 相关文件至 `android/` 目录

- **日期**：2026-12-12
- **状态**：Completed
- **关联模块**：`android/`、`android/preview/`、根目录构建入口

---

## 1. 变更摘要与动机（Why）
此前为了在当前开发环境中实时交互预览 Android 端界面与核心交互，预览源码（`src/`）及入口配置文件（`index.html`、`tsconfig.json`、`vite.config.ts`）散落在仓库根目录，与原有的 Rust 桌面端 Cargo Workspace（`Cargo.toml`、`apps/`、`crates/`）混在一起，影响目录清晰度。

本次变更使用 `git mv` 将所有可迁移的 Android 交互预览源码与配置文件统一收敛到 `android/preview/` 目录下，保留原有 Rust 仓库根目录整洁，同时确保开发服务器与构建链路正常运行。

## 2. 架构与范围影响（Impact）
- **文件迁移范围**：
  - `src/**` → `android/preview/src/**`
  - `index.html` → `android/preview/index.html`
  - `tsconfig.json` → `android/preview/tsconfig.json`
  - `vite.config.ts` → `android/preview/vite.config.ts`
- **构建入口调整**：
  - `android/preview/vite.config.ts`：显式指定 `root` 为 `android/preview`，并将构建产物输出到忽略目录 `dist/`。
  - `package.json`：更新 `dev`、`build`、`lint`、`preview` 脚本指向 `android/preview/` 下的配置文件（`package.json` 与 `metadata.json` 因 AI Studio 运行环境构建协议限制需保留在根目录）。
  - 原生 Android Gradle 配置（`android/settings.gradle.kts`）仅包含 `:app`，不受 `android/preview/` 子目录影响。
- **数据模型 / SQLite Schema 变更**：
  - 无。
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [ ] 是
  - [x] 否（仅目录归档整理，不改变模块依赖关系）

## 3. 行为与状态变化（Before vs. After）
- **变更前**：根目录存在 `src/`、`index.html`、`tsconfig.json`、`vite.config.ts` 等 Android 预览文件。
- **变更后**：上述所有文件统一归档至 `android/preview/`；根目录仅保留原 Rust 仓库文件以及平台运行所需的 `package.json` 和 `metadata.json`。
- **边界条件与异常处理**：无功能逻辑变更，原有 `localStorage` 键名、单元测试与页面交互行为保持完全一致。

## 4. 验证记录（Verification）
- [x] `npx --yes tsx --test android/preview/src/core/engine.test.ts`（11/11 全部通过）
- [x] `compile_applet` 与 `lint_applet`（构建与类型检查零错误）
- [x] 重启开发服务器后通过无头浏览器验证首页加载、样式与交互正常，控制台零报错。

## 5. 回溯与回滚指引（Rollback）
若需恢复原目录结构，可在 `Android_dev` 分支上直接 `git revert <commit-hash>`。
