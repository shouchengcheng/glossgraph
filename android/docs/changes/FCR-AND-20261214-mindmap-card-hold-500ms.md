# FCR-AND-20261214-mindmap-card-hold-500ms

- **Status**: Completed
- **Date**: 2026-12-14
- **Scope**: 100% confined to `android/` (`android/app/`, `android/preview/`, `android/README.md`, `android/docs/changes/`)

## 1. 变更摘要与动机（Why）
将脑图卡片「按住停留触发拖拽」的停留阈值由 `1.0s`（`1000ms`）缩短为 `0.5s`（`500ms`），在保持防误触（`0–200ms` 静默、未满阈值快速滑动/双指无缝交接画布平移缩放）的前提下显著提升卡片整理响应速度。

## 2. 影响范围（Impact）
- `android/app/src/main/java/com/glossgraph/android/ui/mindmap/CardHoldDragStateMachine.kt`：`CARD_DRAG_HOLD_TIMEOUT_MS` 从 `1000L` 调整为 `500L`。
- `android/app/src/main/java/com/glossgraph/android/ui/mindmap/CardHoldDragModifier.kt` & `MindMapCanvas.kt`：同步注释。
- `android/app/src/test/java/com/glossgraph/android/CardHoldDragStateMachineTest.kt`：更新 `500ms` 阈值与 `200..500ms` 蓄力进度单元测试。
- `android/preview/src/core/cardHoldDrag.ts`、`MindMapPane.tsx`、`App.tsx`、`engine.test.ts` & `android/README.md`：同步预览端同构状态机阈值（`500ms`）、提示文案与单元测试。

## 3. Before / After
- **Before**：按住停留 `1000ms` 解锁浮起拖拽（`0–200ms` 静默，`200–1000ms` 蓄力进度）。
- **After**：按住停留 `500ms` 解锁浮起拖拽（`0–200ms` 静默，`200–500ms` 蓄力进度，中点 `350ms` 为 `50%`）。

## 4. 验证记录（Verification）
- `npx --yes tsx --test android/preview/src/core/engine.test.ts`：全部通过（含 `500ms` 状态机用例）。
- Kotlin `CardHoldDragStateMachine.kt` 与 `CardHoldDragStateMachineTest.kt` 静态语法核查通过；`compile_applet` 与 `lint_applet` 均通过。

## 5. 回滚指引（Rollback）
将 `CARD_DRAG_HOLD_TIMEOUT_MS` 改回 `1000L` / `1000` 并恢复对应测试断言即可无损回退。
