# [FCR-AND-20261212-android-apk-github-release] 配置 Android APK 编译输出与 GitHub Release 自动发布工作流

- **日期**：2026-12-12
- **状态**：Completed
- **分支**：`Android_dev`
- **影响目录**：`.github/workflows/release-android.yml`（因 GitHub Actions 机制要求，由用户明确指令新增独立 Android 工作流，未触碰既有 `release-windows.yml` 或任何桌面端代码）、`android/app/`、`android/README.md`、`android/docs/changes/`

---

## 1. 变更摘要与动机（Why）
当前仓库仅在 `.github/workflows/release-windows.yml` 配置了 Windows 桌面端自动编译与 GitHub Release 发布，缺少 Android APK 的 CI 编译、测试与 GitHub Release 自动化流水线；同时经审计发现原生 Android 构建存在 3 处发布阻塞点：
1. `android/app/build.gradle.kts` 引用了 `proguard-rules.pro`，但文件尚未创建，执行 `assembleRelease`（R8 混淆压缩）时缺少 `kotlinx.serialization`、Room 与 Coroutines 保留规则；
2. `android/` 目录未提交二进制 `gradlew` Wrapper，CI 需通过官方 `gradle/actions/setup-gradle@v4`（Gradle `8.9`）构建；
3. `release` 构建类型缺少环境变量驱动的 `signingConfig` 与 `versionName/versionCode` 注入，直接输出的未签名 APK 无法在 Android 真机安装。

---

## 2. 架构与目录影响范围（Impact）
- **新建/修改文件清单**：
  - `.github/workflows/release-android.yml`（新建：独立 Android APK GitHub Release 工作流，触发条件为 `Android_dev`/`main` 的 Android 构建路径变更、`android-v*` 标签推送或 `workflow_dispatch`）
  - `android/app/build.gradle.kts`（修改：支持 `ANDROID_VERSION_CODE`/`ANDROID_VERSION_NAME` 环境变量覆盖、新增环境变量驱动的 `signingConfigs.release`（V1/V2/V3 签名）与 `isShrinkResources = true`）
  - `android/app/proguard-rules.pro`（新建：为 `kotlinx.serialization`、Room Entity/DAO 及 Kotlin Coroutines 添加 R8 保留规则）
  - `android/README.md`（修改：新增 4.3 节说明触发方式、产物清单及可选签名 Secrets 配置）
- **桌面端隔离性**：
  - 未修改 `.github/workflows/release-windows.yml`、根目录 `Cargo.toml`/`AGENTS.md`/`README.md`、`crates/**`、`apps/**`、`docs/**`；
  - 滚动发布使用独立标签 `android-latest`（预发布），语义标签使用 `android-v*`，不与 Windows 的 `latest` / `v*` 互相覆盖。
- **Vault 数据互通影响**：无 Schema 变更。

---

## 3. 核心流水线设计
1. **环境装配**：`ubuntu-latest` + `JDK 17 (Temurin)` + `android-actions/setup-android@v3` + `gradle/actions/setup-gradle@v4 (Gradle 8.9)`。
2. **签名密钥策略（零硬编码密钥 + 开箱可装）**：
   - 若仓库配置了 `ANDROID_KEYSTORE_BASE64`、`ANDROID_KEYSTORE_PASSWORD`、`ANDROID_KEY_ALIAS`、`ANDROID_KEY_PASSWORD`，自动解码正式 Keystore 签名；
   - 若尚未配置 Secrets，则在 `${RUNNER_TEMP}` 动态生成临时 PKCS12 密钥签名并在 Release Notes 中明确标注，确保首次推送即可产出可安装 Release APK。
3. **测试与构建**：先执行 `gradle -p android testDebugUnitTest`，通过后执行 `gradle -p android assembleRelease`（及可选 `assembleDebug`）。
4. **打包与发布**：生成 `glossgraph-android-<tag>-release.apk`、`glossgraph-android-release.apk`、`glossgraph-android-debug.apk` 与 `SHA256SUMS-android.txt`，同时上传至 Workflow Artifacts（保留 14 天）并发布到 GitHub Releases。

---

## 4. 验证记录（Verification）
- [x] YAML 语法与工作流结构校验（校验 `.github/workflows/release-android.yml` 无语法错误与非法字段）
- [x] 核验未修改 `release-windows.yml` 及任何 Rust 桌面端源码
- [x] 交互预览端回归构建与类型检查（`compile_applet` + `lint_applet`）
- [ ] GitHub Actions 实际编译运行（需推送至 GitHub 仓库后由 `ubuntu-latest` Runner 执行 `gradle -p android testDebugUnitTest assembleRelease` 最终验证）

---

## 5. 回滚指引（Rollback）
直接删除 `.github/workflows/release-android.yml`、`android/app/proguard-rules.pro` 并还原 `android/app/build.gradle.kts` 即可完全回退，不影响现有桌面端构建与数据文件。
