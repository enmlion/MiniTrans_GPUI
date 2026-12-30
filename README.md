# MiniTrans_GPUI

MiniTrans_GPUI 是一款使用 Rust 和 GPUI 构建的桌面词典与翻译应用。桌面工作区把本地词典查询、模型翻译、解释缓存和句子工具放在一个窗口中。设置页面负责管理翻译服务、提示词、常规偏好、外观与动效以及缓存。

Windows 版本还包含选中文本工具栏、独立翻译窗口、系统托盘、单实例协调和系统语音播放等桌面集成。应用的界面和业务状态主要由 `src/main.rs` 组织，其余模块负责词典、网络、语音、缓存和平台功能。

## v1.3.0 更新

- 「关于」页优先读取本地更新日志。缺少当前版本的正文时，应用会从对应的 GitHub Release 获取并保存。当前版本默认展开，本地保留的旧版本默认折叠，点击版本行可单独展开或收起。
- 点击「检查更新」查看新版摘要。新版提供合适的 EXE 安装包时，可点击「立即更新」并查看下载进度。下载或校验失败时可重试，也可通过「前往下载」手动安装。
- Windows 安装程序确认就绪后，MiniTrans 会正常退出。安装程序等待旧进程结束，安装完成后自动重启 MiniTrans。
- 主窗口和划词弹窗共享词条的「第几次偶遇」计数，朗读时按钮会显示蓝色声波图标。

## v1.1.1 更新

- 翻译弹窗可完整显示和复制含词性标记或音标的句子。词条原文较长时可单独滚动，操作按钮始终可见。跨行拖选时，选中的文字会连续高亮。
- 流式译文仍在更新时，再次点击朗读按钮即可停止播放。主窗口和弹窗都用蓝色标示朗读状态。
- 中文查词时，缓存按完整英文词头匹配，支持超过 24 个字符的词头，避免将 `can` 误匹配到 `canister`。即使系统凭据读取失败，仍可查看已缓存的讲解。

## 功能

### 词典与翻译

- 输入单词、短语或句子并查看结果。
- 英文短词查询可使用本地 ECDICT 词典。中文单词或短语会由所选翻译服务反查英文词头，并显示音标、中文对应和基础词性释义。
- 在「英汉互译」模式下，中文输入翻译为英文，英文输入翻译为简体中文。中文词条的 AI 讲解以中文原词查询，同时围绕反查出的英文词头展开。
- 句子查询可显示翻译结果，部分英文句子场景还提供语法分析和写作润色工具。
- 结果区域提供翻译风格切换、语音播放和按输入类型显示的句子工具。
- 英汉互译时，中文词条朗读英文词头，中文句子朗读英文译文，英文输入朗读英文原文。
- 欢迎页提供推荐词入口，点选推荐项即可开始查询。

### 服务与提示词

- 源码包含 OpenAI Chat、OpenAI Responses、Claude、Gemini 和 Youdao 等服务模式。
- 翻译服务设置包括模式、主机、路径、模型和相关选项。
- 提示词设置允许维护系统提示词。句子解释的缓存键会考虑提示词内容。
- 翻译请求以流式事件更新结果。网络错误、服务端错误和格式错误会进入相应的错误处理路径。

### 缓存与词典数据

- 本地 SQLite 解释缓存按服务配置和查询上下文区分记录。
- 缓存管理支持统计、清理、JSON 导入导出和批量生成。
- 批量生成支持并发度设置、暂停、继续、停止、失败项查看及重试词项提取。
- 词典数据库可从设置流程导入或安装，安装前会校验数据库结构。

### 语音和 Windows 集成

- TTS 支持 HTTP 合成和 DashScope WebSocket 合成路径，生成的 MP3 可本地缓存。
- Windows 上可使用原生音频播放和系统语音功能。
- Windows 选中文本工具栏支持翻译、复制和展开到主窗口。
- Windows 系统托盘支持恢复窗口、打开设置、切换划词状态和退出。

## 技术栈

- Rust 2024 edition
- GPUI、GPUI Component 和 GPUI Kit Assets
- SQLite，使用 `rusqlite` 的 bundled 特性
- Reqwest、Tokio、Tokio Tungstenite
- Serde、Serde JSON、SHA-2
- 本地 Cargo path patch `vendor/gpui-base` 和 `vendor/gpui-component`

`Cargo.toml` 固定依赖版本，`Cargo.lock` 保存解析后的依赖版本。Windows 专属依赖放在 Windows target section，包括 `keyring`、`windows` 和 `windows-sys`。

## 构建与运行

先安装支持 Rust 2024 edition 的 Rust 工具链，并准备 GPUI 当前平台所需的原生构建环境。

Windows 构建还需要 MinGW-w64 工具链中 GNU Binutils 提供的 `windres.exe` 来编译图标和版本资源。将其所在目录加入 `PATH`，或在当前 PowerShell 会话中设置 `$env:WINDRES = 'C:\msys64\mingw64\bin\windres.exe'`（请替换为实际完整路径）。

在仓库根目录运行以下命令。

```powershell
cargo check
cargo run
```

`cargo check` 用于编译检查。`cargo run` 会构建并启动桌面应用。当前仓库没有单独声明 `[[bin]]`，Cargo 默认从 `src/main.rs` 启动应用。

### Windows 安装包

先构建 release 版本，再使用 Inno Setup 6 编译安装脚本：

```powershell
cargo build --release --manifest-path .\Cargo.toml --target-dir .\target
& "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" .\installer\minitrans.iss
```

脚本将生成 `dist\MiniTrans-Setup-1.3.0.exe`，安装主程序和图标。`dist/` 被 Git 忽略。发布时，在 GitHub Release `v1.3.0` 的正文中填写更新日志，并将安装包单独上传为附件。后续版本也需使用支持应用内更新的新版 `installer/minitrans.iss` 构建安装包，才能协调旧进程退出和安装后重启。

## 界面操作

主窗口左侧有七个区域，分别为词典翻译、翻译服务、提示词、常规偏好、外观与动效、缓存管理、关于。点击侧边栏切换页面，键盘支持 Up、Down、Home 和 End 导航。侧边栏可以折叠，折叠状态会保存到本地设置。

在查询输入框中按 Enter 提交，Shift+Enter 插入换行。空白查询不会启动任务。开始新查询或编辑现有查询时，旧结果和句子工具状态会失效，避免过期请求覆盖新内容。若启用了成功结果后的自动语音设置，结果完成后会触发语音播放。

Windows 划词工具栏在启用时响应选中文本。工具栏提供翻译、复制和展开操作。主窗口关闭时，如果托盘已经安装且应用没有执行退出操作，窗口会隐藏到托盘。

## 数据与设置

设置由 `src/settings_store.rs` 管理。设置文档在 Windows 上解析到 `%LOCALAPPDATA%/MiniTrans/config.json`。API 密钥和 TTS 密钥通过 Windows Credential Manager 的 `keyring` 后端访问，设置文档保存服务参数和凭据配置状态，不保存可直接用于认证的密钥值。

词典数据和解释缓存使用 SQLite。TTS 音频缓存位于应用缓存目录。缓存根目录可受已保存偏好、`MINITRANS_CACHE_DIR`、旧版自定义缓存设置、可写的便携目录和平台应用数据目录影响。实际路径应以目标机器上的设置和环境变量为准。

词典目录可通过 `MINITRANS_DICTIONARY_DIR` 指定为词典目录或 `ecdict.db` 文件路径。安装词典时，程序将候选数据库复制到目标旁的临时位置并校验结构，再持久化到目标位置。

## 仓库结构

```text
src/       应用入口、UI、词典、设置、缓存、请求、语音和平台集成
assets/    主窗口、托盘和侧边栏图标
vendor/    Cargo path patch 使用的两个 GPUI crate 源码
```

详细模块边界、数据流、网络限制和缓存格式见 [TECHNICAL.md](TECHNICAL.md)。完整 Git 文件树见 [FILE_TREE.md](FILE_TREE.md)。

## 安全与版本控制

不要把个人配置、数据库、凭据、缓存或构建产物加入版本控制。仓库根目录的 `.gitignore` 已忽略 `target/`、`.cargo-home/`、`.tmp/`、`dist/`、缓存目录、数据库文件、敏感配置文件、日志和临时文件。`vendor/` 是 Cargo 明确引用的依赖源码目录，按项目依赖需要纳入版本控制。
