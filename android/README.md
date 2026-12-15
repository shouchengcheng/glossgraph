# GlossGraph Android 客户端使用与开发说明

**GlossGraph Android** 是 GlossGraph 精读与知识整理工具的移动端实现，聚焦于「**多格式文档精读 → 纯区域截图卡片 → 无限画布脑图 → 卡片双向链接**」的本地离线（Local-First）闭环工作流，并与桌面端 Rust 版本保持 `<工作文件夹>/.glossgraph/glossgraph.db`（SQLite WAL，Schema v4）与 `.glossgraph/assets/` 数据互通。

> 后续开发均直接在 **`main`** 分支进行；所有 Android 相关源码、配置、架构文档、功能变更记录（FCR）、测试与预览文件均统一收口在 `android/` 目录下，严格隔离且不干扰仓库原有 Rust 桌面端结构（详见 `android/AGENTS.md`）。

---

## 1. 目录结构

```text
android/
├── AGENTS.md                    # Android 端开发边界、沙箱规范与 4 阶段工作流
├── README.md                    # 本文档：Android 功能使用与开发说明
├── docs/
│   ├── architecture/
│   │   └── ARCHITECTURE.md      # Android 端架构设计与桌面端 Schema v4 对齐说明
│   └── changes/
│       ├── TEMPLATE.md          # Android 功能变更记录（FCR）模板
│       └── FCR-AND-*.md         # 历次迭代的功能变更记录
├── app/                         # 原生 Android 工程（Kotlin + Jetpack Compose + Room）
│   ├── build.gradle.kts
│   └── src/
│       ├── main/
│       │   ├── AndroidManifest.xml
│       │   └── java/com/glossgraph/android/
│       │       ├── MainActivity.kt          # 应用入口与 Edge-to-Edge 主题配置
│       │       ├── GlossViewModel.kt        # 单向数据流状态协调、Vault 路径与 300ms 防抖落盘
│       │       ├── core/                    # 领域模型（Model.kt）与纯 Kotlin 状态机（WorkspaceEngine.kt）
│       │       ├── graph/                   # 四遍无重叠森林布局与 O(1) 双向链接索引
│       │       ├── data/                    # Room SQLite WAL 持久化（.glossgraph/glossgraph.db + assets/）
│       │       ├── doc/                     # PdfRenderer 懒加载光栅化与有界 LruCache 瓦片缓存
│       │       └── ui/                      # Material 3 界面、平板自适应双栏与无限画布脑图
│       └── test/                            # JUnit 核心逻辑、Vault 路径与森林排版单元测试
├── gradle/libs.versions.toml    # Gradle 依赖版本目录
├── preview/                     # 交互预览与自动化验证工程（Vite + React + TypeScript）
├── build.gradle.kts
├── gradle.properties
└── settings.gradle.kts
```

---

## 2. 核心功能与使用说明

### 2.1 文档导入与删除管理
- **多格式文档导入（Lazy 加载）**：支持导入 `PDF`、`Markdown (.md)`、`纯文本 (.txt)`、`图片 (.png/.jpg/.webp)` 与 `EPUB` 本地文档。
  - 入口：在「**文档库**」点击「**导入文档**」，或在「**精读器**」顶部标签栏点击 `+` / 空状态点击「**导入本地文档**」。
  - 导入后自动识别格式、生成分页并直接进入精读视图。
- **文档删除与卡片保留策略**：
  - 在「**文档库**」点击文档右侧的删除按钮，系统会检测该文档关联的知识卡片数量并弹出确认框：
    - **保留卡片（移除原文回溯）**：删除原文档及其原文锚点，完整保留卡片编号、自定义标题、Markdown 批注、标签、脑图节点、双向链接以及已截取的区域截图画面；同时自动移除对应卡片在脑图、卡片检查器与卡片库中的「**回溯原文**」入口，并标注「**无原文回溯**」。
    - **同时删除关联卡片**：级联删除仅绑定于该文档的卡片、对应脑图节点（子节点自动上移至父节点防止孤立）及悬空双链。
  - 删除操作支持一键**撤销 / 重做**（Undo / Redo）。

### 2.2 精读视图与纯区域截图卡片
- **纯区域截图摘录**：精读界面默认采用内容优先布局（`>= 90%` 视口留给文档与脑图），不含文本划线/高亮工具。点击「**框选截图**」（原生端直接长按/拖拽框选）即可在文档页面上框选段落、图表、公式或版面区域，实时截取真实画面生成带 `#N` 编号的区域截图卡片并自动入图。
- **截图框移动与缩放调节**：点击文档页内已有截图框将其选中后，四角出现 `>= 48dp` 触控热区的缩放控制柄，支持拖拽任意角点调整大小，或在选中框体内部拖拽整体移动位置（自动钳制在当前页 `[0, 1]` 范围并保证最小宽高 `>= 24dp`）。拖拽期间脑图卡片以 `30–60FPS` 零编码实时预览新画面；松手后立即更新脑图纹理并触发局部防重叠重排，同时后台串行队列以 `<card_id>_v<rev>.png` 版本化原子替换磁盘图片并同步更新数据库。
- **5 色语义色板**：支持琥珀黄、苔藓绿、晴空蓝、柔玫粉、淡紫五种卡片与选框语义色，修改卡片颜色时与原文选框高亮同步。
- **不可变归一化锚点**：所有区域截图坐标均归一化到 `[0, 1] × [0, 1]` 区间，跨手机、平板与桌面端缩放零漂移。
- **Vault 数据互通与自愈清理**：原生端默认读写 `<工作文件夹>/.glossgraph/glossgraph.db`（SQLite WAL，Schema v4）与 `<工作文件夹>/.glossgraph/assets/<hash>.png`（兼容读取旧版 `blobs/`），并与桌面端互认；彻底删除卡片后自动清理磁盘图片与纹理缓存，启动工作区时自动后台清理残留 `.tmp` 及孤儿图片。

### 2.3 60/120FPS 无限画布脑图与大屏桌面端布局
- **大屏 1:1 对齐 Rust 桌面端（`>= 720dp`）**：平板与折叠屏展开态自动启用桌面端三区布局——顶部极简栏（左：多文档标签与 `×` 关闭释放内存；中：`文档 | 分栏 | 脑图` 三段切换；右：撤销/重做、全局搜索、检查器开关与帮助 `?`）；主工作区左文档右脑图，中缝视觉 `1dp` / 热区 `24dp` 支持拖拽 `25%–75%` 与双击复位 `50%/50%`（拖拽及 `220ms` 过渡动画期间暂停 PDF 重绘）；右侧锁死 `340dp` 可折叠检查器提供 `文档 | 卡片 | 详情` 三标签页。手机端（`< 720dp`）自动退化为极简单栏 + Bottom Sheet 检查器。
- **丝滑手势、按住 0.5 秒拖卡与惯性滑行**：零重组 GPU 变换管线，支持单指拖拽平移 + 轻扫惯性滑行（新触摸瞬间打断）、双指中点锚定捏合缩放（`15%–400%`）与双指切单指防跳变；在卡片上移动须**按住停留满 0.5 秒**触发震动与 `1.04x` 浮起高亮态后才可拖拽（`0–200ms` 静默，`200–500ms` 边缘极简蓄力进度提示，松手提交、中断自动回滚），未满 0.5 秒的快速滑动或双指操作会无缝交接给无限画布平移/缩放，彻底消除误拖卡片；画布底部安全区悬浮控制胶囊集成「居中适图 / 缩放%（点击复位 100%）/ 自动排版 / 批注 / 双链 / 标签筛选（非匹配节点压暗至 20%）」。
- **零误触双轨节点关系调整**：
  - **局部单步微调**：单击选中节点后，底部就地微调条（`>= 48dp` 热区）支持 `↑ 上移`、`↓ 下移`、`→ 降级`、`← 升级`、`脱离`、`重挂`、`多选` 一键即时生效并自动防重叠重排。
  - **跨分支点选重挂（`ReparentPicking`）**：点击「重挂」后顶部弹出非阻塞引导条（含 `[设为独立根节点]` 与 `[取消]`），期间画布平移缩放完全可用；源节点及其全部后代自动置灰（`25%` 透明）并禁点防环，点击任意合法目标节点弹出三选一浮层（`作为子节点 / 插在其前 / 插在其后`），自动展开折叠目标节点并弹出带 `[撤销]` 的非阻塞提示条。
  - **多选批量整理与外接键盘**：通过底部就地微调条的「**多选**」按钮（或物理键盘 `Shift+点击`）进入多选态，支持「成组 / 批量重挂 / 批量脱离」；连接物理键盘时静默支持 `Alt+↑/↓`、`Tab`、`Shift+Tab`、`Esc`。
- **四遍无重叠自动排版**：点击「**自动排版**」按每张卡片的真实包围盒（含截图高度与批注小框）计算无重叠树形布局。

### 2.4 卡片详情、标签过滤与双向链接
- **340dp 检查器与 Bottom Sheet**：详情页保留纯区域截图画面，支持默认 `#序号` 点击/双击内联命名、Markdown 批注渲染与编辑、标签胶囊增删、5 色语义切换与彻底级联删除。
- **双向链接与全局检索**：支持任意两张知识卡片建立正链并自动维护 O(1) 正链/反链跳转；顶栏「**搜索**」（或 `Ctrl/Cmd + K`）快速模糊检索文档、卡片与批注。

---

## 3. 设计边界与非目标功能（Non-Goals）

为保持轻量、流畅与数据纯粹性，Android 端严格遵守以下红线：
- ❌ 不引入文本划线 / 文本高亮摘录工具（专注纯区域截图卡片）
- ❌ 不引入手写笔迹引擎 / 压感墨水渲染
- ❌ 不内置词典、在线翻译或内嵌网页浏览器
- ❌ 不构建云同步后端或多端账号系统（坚持 Local-First）

---

## 4. 构建与测试指南

### 4.1 原生 Android 工程（需本地安装 Android Studio / JDK 17+ / Android SDK）
在仓库根目录或 `android/` 目录下使用 Android Studio 打开 `android/` 工程，或运行 Gradle 命令：

```bash
# 运行纯 Kotlin 核心引擎与森林排版单元测试
./gradlew -p android testDebugUnitTest

# 构建 Debug APK
./gradlew -p android assembleDebug
```

### 4.2 交互预览与核心逻辑测试（Node.js 20+）
在仓库根目录执行：

```bash
# 启动交互预览服务（端口 3000，指向 android/preview/）
npm run dev

# 运行核心引擎与导入/删除逻辑单元测试
npx --yes tsx --test android/preview/src/core/engine.test.ts

# 类型检查与生产构建
npm run lint
npm run build
```

### 4.3 GitHub Actions 自动编译与 Release 发布 APK
仓库已配置独立的 Android 发布工作流 `.github/workflows/release-android.yml`（与 Windows 发布流完全隔离，默认发布至独立滚动标签 `android-latest`，不覆盖桌面端 `latest`）：

- **触发方式**：
  - 推送 `main` 分支中 `android/app/**`、`android/gradle/**`、Gradle 构建脚本变更 → 自动构建并更新滚动预发布 `android-latest`。
  - 推送语义化标签 `android-v*`（例如 `git tag android-v0.2.0 && git push origin android-v0.2.0`）→ 自动生成正式 GitHub Release 并自动注入 APK `versionName` 与 `versionCode`。
  - 在 GitHub Actions 页面手动点击 **Run workflow (`workflow_dispatch`)**，可指定自定义 `release_tag` 及是否附带 Debug APK。
- **发布产物**：
  - `glossgraph-android-<tag>-release.apk` 与 `glossgraph-android-release.apk`（R8 混淆压缩并签名的可安装 Release APK）
  - `glossgraph-android-debug.apk`（可选 Debug APK）
  - `SHA256SUMS-android.txt`（SHA-256 校验文件）
- **正式签名密钥配置（可选，推荐用于跨版本覆盖安装）**：
  在 GitHub 仓库 **Settings → Secrets and variables → Actions** 中添加以下 4 个 Secrets（未配置时工作流会自动生成临时 CI 签名密钥以保证 Release APK 可直接安装）：
  1. `ANDROID_KEYSTORE_BASE64`：`.jks` / `.p12` 密钥库文件的 Base64 编码（如 `base64 -w 0 release.jks`）
  2. `ANDROID_KEYSTORE_PASSWORD`：Keystore 密码
  3. `ANDROID_KEY_ALIAS`：Key Alias 名称
  4. `ANDROID_KEY_PASSWORD`：Key 密码

