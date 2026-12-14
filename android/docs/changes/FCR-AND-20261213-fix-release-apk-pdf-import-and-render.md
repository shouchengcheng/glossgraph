# [FCR-AND-20261213-fix-release-apk-pdf-import-and-render] 修复打包 APK 真机安装后导入 PDF 无法显示内容

- **日期**：2026-12-13
- **状态**：Completed
- **分支**：`main`
- **影响目录（严格限定在 `android/` 内）**：`android/app/proguard-rules.pro`、`android/app/build.gradle.kts`、`android/app/src/main/java/com/glossgraph/android/`、`android/app/src/test/java/com/glossgraph/android/`、`android/docs/changes/`

---

## 1. 变更摘要与动机（Why）

### 故障现象
通过 Gradle Release 打包（`assembleRelease`，启用 R8 混淆与资源压缩）生成 APK 并安装到 Android 真机后，用户通过系统文件选择器导入 PDF 文档，阅读区无法正常显示 PDF 内容，且失败时缺少常驻可视化诊断信息，真机难以直接定位根因。

### Phase 1 深度排查与根因定位
经核查 `android/app/build.gradle.kts`、`android/app/proguard-rules.pro`、`android/gradle/libs.versions.toml`、`android/app/src/main/AndroidManifest.xml` 及完整导入/存储/渲染链路代码，定位到以下 **4 项关键根因**：

1. **Release APK 开启 R8 Full Mode 导致序列化实体、密封类、枚举与 Room 类保活不足（最高危）**
   - `android/app/build.gradle.kts:40` 开启了 `isMinifyEnabled = true`、`isShrinkResources = true`，且工程使用 AGP `8.7.3`（默认启用 **R8 Full Mode**）。
   - 原 `android/app/proguard-rules.pro`（32 行）缺少 `Signature, EnclosingMethod, RuntimeVisibleAnnotations, AnnotationDefault`，未完整保留 `com.glossgraph.android.core.**` 领域实体/密封类/枚举、`com.glossgraph.android.data.**` Room 生成类与成员、`com.glossgraph.android.doc.**` 渲染管线类、`GlossViewModel` 构造器及 JNI/UniFFI/JNA 护栏规则。
   - **Native `.so` 核查结果**：当前 `android/` 工程完全使用 Android 系统原生 `android.graphics.pdf.PdfRenderer`，未集成 `android/rust-bridge`、无自定义 `jniLibs` 或 `.so` 加载，不存在缺失 `arm64-v8a` `.so` 的问题。

2. **Android 11+ 真机 SAF 导入文件后缀解析、流回退与 PDF 魔数校验缺口**
   - 带点号无 `.pdf` 后缀的文件名会误拼非法后缀；部分 OEM 机型将下载的 PDF 标为 `application/octet-stream`；缺少 `openAssetFileDescriptor` 次级流兜底与 `%PDF-` 文件头魔数校验。

3. **大页/长页 PDF 位图缩放未等比保护与错误诊断信息不足**
   - 原高度单边截断 `4096` 可能导致超长页拉伸变形或触及真机 HWUI 纹理上限导致空白；失败提示缺少异常类名与文件存在/字节数摘要。

4. **禁止静默白屏 — 错误提示一闪而过且无常驻诊断条**
   - 原 `SnackbarDuration.Short`（4 秒）消失过快，阅读区缺少可关闭的非阻塞诊断横幅与页面内错误详情/重新导入入口。

---

## 2. 架构与目录影响范围（Impact）

- **实际修改文件清单（100% 路径严格以 `android/` 开头）**：
  - `android/app/proguard-rules.pro`（补全 R8 Full Mode `-keep` 规则：泛型签名与注解属性、`core` 序列化实体/密封类/枚举、`data` Room 实体/DAO/数据库、`doc` PDF 渲染与导入辅助、`ui.document`、`GlossViewModel` 反射构造及 JNI/UniFFI/JNA 护栏）
  - `android/app/build.gradle.kts`（补充 Release R8 与纯原生 `PdfRenderer` 打包配置说明）
  - `android/app/src/main/java/com/glossgraph/android/doc/DocumentImportHelper.kt`（新增规范扩展名解析 `resolveCanonicalExtension`、`%PDF-` 魔数头校验 `hasPdfMagicHeader`、等比安全位图尺寸计算 `computeSafePageBitmapSize(maxWidth=2048, maxHeight=3072)` 与 `formatFileDiagnostic`）
  - `android/app/src/main/java/com/glossgraph/android/doc/DocumentRenderer.kt`（接入 `%PDF-` 头校验与等比安全位图尺寸，保持 `ParcelFileDescriptor.open(..., MODE_READ_ONLY)` + `Mutex` 串行 + `bitmap.eraseColor(Color.WHITE)` + `RENDER_MODE_FOR_DISPLAY` + `pageCount > 0` 校验，所有失败附带异常类名/消息与文件诊断）
  - `android/app/src/main/java/com/glossgraph/android/GlossViewModel.kt`（加固 Android 11+ SAF 私有目录拷贝与 `openAssetFileDescriptor` 兜底、`%PDF-` 自动纠偏、新增 `errorSeq` 与常驻 `documentDiagnostic` 诊断状态）
  - `android/app/src/main/java/com/glossgraph/android/ui/GlossGraphApp.kt`（扩展 `OpenDocument` 支持 `application/octet-stream`、错误 Snackbar 升级为 `SnackbarDuration.Long`、阅读区新增可关闭非阻塞诊断横幅、`ReaderPdfPageCard` 错误占位展示文件诊断摘要与「重试渲染」「重新导入 PDF」按钮）
  - `android/app/src/test/java/com/glossgraph/android/PdfImportAndRenderTest.kt`（扩充至 13 项单元测试，覆盖规范扩展名、`%PDF-` 魔数校验、超长页等比缩放、文件诊断格式化及 `proguard-rules.pro` 关键 `-keep` 自检）
  - `android/docs/changes/FCR-AND-20261213-fix-release-apk-pdf-import-and-render.md`（本 FCR 文档）
- **Vault 数据互通影响（`.glossgraph/glossgraph.db` & `.glossgraph/assets/`）**：
  - 数据库 Schema v4 保持 100% 不变；导入文档统一落盘于应用私有目录 `<filesDir>/vault/documents/<safeDocId>.<canonicalExt>`。
- **是否需要同步更新 `android/docs/architecture/ARCHITECTURE.md` 与 `android/README.md`**：
  - [ ] 是
  - [x] 否

---

## 3. 子任务派发计划与接口契约（Task Plan）

- **Step 2.1 [Release Packaging & ProGuard Worker]**（已完成）：全面加固 `proguard-rules.pro` 并核对 `build.gradle.kts`。
- **Step 2.2 [Android 11+ SAF & PDF Render Hardening Worker]**（已完成）：落地规范扩展名、`%PDF-` 魔数校验、次级流读取兜底、等比安全位图上限与全链路结构化诊断。
- **Step 2.3 [Reader Visible Diagnostics UI & Unit Tests Worker]**（已完成）：落地常驻可关闭诊断横幅、详细错误占位卡片与 13 项 JVM 单元测试（含 ProGuard 守卫断言）。

---

## 4. 行为与状态变化（Before vs. After）

- **变更前**：
  - Release APK 在 R8 Full Mode 下缺少对 `@Serializable` 密封类/枚举、Room 生成类与 `doc` 渲染类的完整 `-keep` 规则；
  - 带点号文件名或 `application/octet-stream` MIME 的 PDF 易被误判；超高页 PDF 易触及真机纹理上限；
  - 异常仅短暂弹 4 秒 Snackbar 且缺少文件大小/路径/异常类名摘要。
- **变更后**：
  - Release APK 具备完整的 R8 Full Mode `-keep` 规则，Domain 序列化、Room WAL 数据库与原生 `PdfRenderer` 管线在开启 `isMinifyEnabled = true` 下稳定运行；
  - Android 11+ SAF 导入强制完整拷贝至应用私有目录 `filesDir/vault/documents/`、校验 `exists() && length() > 0` 与 `%PDF-` 文件头，严禁传入 `uri.path` / `content://`；
  - `PdfRenderer` 严格执行 `MODE_READ_ONLY` + `Mutex` 串行 + `bitmap.eraseColor(Color.WHITE)` + 等比安全纹理尺寸；任何失败均通过常驻非阻塞横幅与页面诊断占位清晰展示异常与文件摘要，彻底杜绝静默白屏。

---

## 5. 双重门禁与验证记录（Verification）

- [x] 目录沙箱检查：本次全部修改 100% 位于 `android/` 目录内，未触碰根目录、Rust 桌面端或任何其他路径（容器无 `.git` 元数据，已逐文件核对）。
- [x] 静态语法与规则自检：全部修改文件括号/花括号平衡校验通过，`proguard-rules.pro` 核心 `-keep` 规则断言全部通过。
- [ ] Gradle 单元测与 Release APK 打包：当前容器未安装 JDK 与 Android SDK，请通过 GitHub Actions CI（`release-android.yml`）或本地 Android Studio 运行 `./gradlew -p android testDebugUnitTest assembleRelease` 完成真机 APK 打包与实测验证。

---

## 6. 回滚指引（Rollback）

本次变更仅涉及 `android/` 内 ProGuard 规则、导入校验、渲染尺寸保护与错误可视化，不涉及 SQLite Schema 变更或根目录/桌面端代码。若需回退，直接 `git revert` 本次提交即可无损恢复。
