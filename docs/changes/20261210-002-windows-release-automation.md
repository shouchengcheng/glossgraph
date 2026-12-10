# [FCR-20261210-002] Windows x86_64 自动编译与 GitHub Releases 自动发布

- **日期**：2026-12-10
- **状态**：Completed
- **关联模块**：`gloss-app` / `.github/workflows`

---

## 1. 变更摘要与动机（Why）
为 GlossGraph 建立端到端的 Windows 原生版本自动化构建与发布流水线，确保每次代码提交合并至 `main`（自动刷新滚动 `latest` Release）以及每次推送 `v*` 版本标签（发布不可变版本 Release）时，均能在 GitHub Actions `windows-latest` Runner 上自动完成测试门禁、MSVC Release 编译、便携包与单文件产物打包，并自动发布到 `https://github.com/shouchengcheng/glossgraph/releases`。同时完善 Windows 桌面端入口兼容性（隐藏 Release 后台控制台窗口、支持 `%LOCALAPPDATA%` / `%USERPROFILE%` 默认数据目录）。

## 2. 架构与范围影响（Impact）
- **涉及的 Crate 与关键文件**：
  - `.github/workflows/release-windows.yml`（新增）：GitHub Actions Windows Release 自动化流水线（`x86_64-pc-windows-msvc`）。
  - `apps/gloss-app/src/main.rs`（修改）：新增 `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` 及 `%LOCALAPPDATA%` / `%USERPROFILE%` 数据目录解析与单测。
- **数据模型 / SQLite Schema 变更**：
  - 无。
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [ ] 是
  - [x] 否（不涉及架构级变更）

## 3. 行为与状态变化（Before vs. After）
- **变更前**：仓库仅可在本地通过 Cargo 编译，未配置 GitHub Actions 自动编译与 Releases 产物发布流程；Windows 入口未设置 `windows_subsystem = "windows"`，且默认数据目录未优先适配 `%LOCALAPPDATA%`。
- **变更后**：
  - 每次向 `main` 推送代码改动（忽略纯 `docs/**` 与 `*.md` 文档变更）或推送 `v*` 标签，均自动触发 `Release Windows` 工作流：在 `windows-latest` 上通过 `cargo fmt`、`cargo clippy -D warnings`、`cargo test --workspace --locked`，编译 `x86_64-pc-windows-msvc` Release 二进制，打包 `glossgraph-windows-x86_64.zip`（含 `gloss-app.exe` + 自动随包附带的 `pdfium.dll` + `LICENSE-PDFIUM.txt` + `README-WINDOWS.txt`）、`gloss-app-windows-x86_64.exe` 及 `SHA256SUMS.txt`，并自动创建或更新 GitHub Release。
  - Release 模式运行于 Windows 时不弹出额外控制台黑窗，数据目录按 `--data-dir` > `XDG_DATA_HOME` > `LOCALAPPDATA` > `HOME` > `USERPROFILE` > `./glossgraph-data` 顺序解析。
- **边界条件与异常处理**：
  - 若打包阶段拉取外部 `pdfium.dll` 失败，记录警告但不阻断发布，二进制仍可通过内置 `FallbackPdfBackend` 或用户自行放置的 `pdfium.dll` / `GLOSS_PDFIUM_PATH` 正常启动运行。

## 4. 验证记录（Verification）
- [x] `cargo fmt --all -- --check`（本地 & GitHub Actions `windows-latest` 均通过）
- [x] `cargo clippy --workspace --all-targets -- -D warnings`（本地 & GitHub Actions `windows-latest` 均通过）
- [x] `cargo test --workspace`（本地 & GitHub Actions `windows-latest` 全部通过）
- **GitHub Actions 与 Releases 验证记录**：
  - **Workflow Run**：https://github.com/shouchengcheng/glossgraph/actions/runs/48462179954 （`windows-latest`，MSVC `rustc 1.100.1`，耗时 12m47s，全部步骤成功）
  - **Published Release**：https://github.com/shouchengcheng/glossgraph/releases/tag/latest （Tag: `latest`，基于提交 `1406314`）
  - **已上传 Windows 产物**：
    - `glossgraph-windows-x86_64.zip`（`11,566,634` bytes，已验证含 `gloss-app.exe` 与随包 `pdfium.dll`）
    - `gloss-app-windows-x86_64.exe`（`17,629,184` bytes，独立单文件可执行程序）
    - `SHA256SUMS.txt`（`193` bytes）

## 5. 回溯与回滚指引（Rollback）
1. 执行 `git revert` 回退本变更提交即可停止自动触发并恢复原有 `apps/gloss-app/src/main.rs`。
2. 如需撤回生成的滚动 Release，可执行 `gh release delete latest --yes`（或删除对应远端标签）。
