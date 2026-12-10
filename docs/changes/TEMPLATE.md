# [FCR-YYYYMMDD-NNN] 功能变更标题

- **日期**：YYYY-MM-DD
- **状态**：Draft / In Progress / Completed / Reverted
- **关联模块**：`gloss-core` / `gloss-doc` / `gloss-graph` / `gloss-storage` / `gloss-ui` / `gloss-app`

---

## 1. 变更摘要与动机（Why）
简要说明本次新增或修改了什么功能，解决了什么具体痛点，以及为什么采用当前实现方式。

## 2. 架构与范围影响（Impact）
- **涉及的 Crate 与关键文件**：
  - `crates/...`
- **数据模型 / SQLite Schema 变更**：
  - 无 / 列出新增表、字段及迁移版本号
- **是否需要同步更新 `docs/architecture/ARCHITECTURE.md`**：
  - [ ] 是（已同步更新对应章节）
  - [ ] 否（不涉及架构级变更）

## 3. 行为与状态变化（Before vs. After）
- **变更前**：
- **变更后**：
- **边界条件与异常处理**：

## 4. 验证记录（Verification）
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- **核心测试用例 / 手动验证步骤**：
  1. ...

## 5. 回溯与回滚指引（Rollback）
若该功能在后续版本引发回归或性能退化，说明安全回滚的步骤（包含数据库 Schema 降级或数据兼容说明）。