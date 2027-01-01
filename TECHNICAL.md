# MiniTrans_GPUI 技术说明

本文档记录源码中可核对的应用架构、主要状态流、存储模型、网络行为和平台边界。描述来自 Rust 源码与 Cargo manifest。外部服务兼容性、系统权限和目标机器上的运行结果仍需在对应环境验证。

## 1. 构建单元与依赖结构

仓库根目录的 `Cargo.toml` 定义包 `minitrans-gpui`，版本为 `1.4.0`，edition 为 2024。项目没有显式 `[[bin]]`，Cargo 默认将 `src/main.rs` 作为二进制入口。`Cargo.lock` 记录同一包版本并固定当前依赖解析结果。「关于」页与更新检查分别在 `about.rs` 和 `update_check.rs` 中读取 Cargo 编译时提供的 `CARGO_PKG_VERSION`。

构建 Windows 目标时，`build.rs` 调用 MinGW binutils 的 `windres` 编译应用图标和版本资源。默认从 PATH 查找 `windres`，也可用环境变量 `WINDRES` 指定可执行文件路径。PE 文件版本和产品版本的数值字段均为 `1,4,0,0`，字符串均为 `1.4.0`。

主要依赖分层如下：

| 类别 | 依赖或实现 |
| --- | --- |
| 桌面 UI | GPUI、GPUI Component、GPUI Kit Assets |
| 本地数据 | `rusqlite`，启用 bundled SQLite |
| HTTP 与流 | `reqwest`、Tokio、Tokio Tungstenite、`futures-util` |
| 序列化与校验 | Serde、Serde JSON、SHA-2、UUID |
| Windows 桌面功能 | `keyring`、`windows`、`windows-sys`、`rodio`、WASAPI、COM/SAPI |
| 本地 GPUI 补丁 | `vendor/gpui-base`、`vendor/gpui-component`、`vendor/gpui_renderer_d3d11` |

`gpui-base`、`gpui-component` 和 `gpui_renderer_d3d11` 通过 `[patch.crates-io]` 指向 `vendor/`。这些源码与应用编译依赖绑定，更新或移除它们需要同步检查 Cargo patch 和调用方 API。

常用命令如下：

```powershell
cargo check
cargo run
```

`cargo check` 检查编译，`cargo run` 构建并运行 GUI。

Windows 安装包由 `installer/minitrans.iss` 定义。在仓库根目录运行 `cargo build --release --target-dir .\target`，再调用 Inno Setup 6 的 `ISCC.exe` 编译脚本。脚本按 `AppVersion` 命名安装包，把 `target/release/minitrans-gpui.exe` 和 `assets/minitrans.ico` 打入 `dist/MiniTrans-Setup-1.4.0.exe`。安装包的 `VersionInfoVersion` 为 `1.4.0.0`。`dist/` 由 `.gitignore` 排除，发布时单独上传安装包。

## 2. 应用入口与窗口生命周期

`src/main.rs` 是模块根和主界面实现位置。它初始化 GPUI 与组件主题，构造 `MiniTrans` 根视图及其应用状态，并创建标题为 MiniTrans 的窗口。窗口初始尺寸为 800×620，最小尺寸为 760×560。主页面、设置页面、查询状态、请求状态、结果状态和多个设置草稿都由这个根视图协调。

`main` 先安装 Rust panic hook，再协调 Windows 单实例。`src/single_instance.rs` 使用 Windows 平台机制判断实例，并将后续恢复请求传递给已有应用。应用初始化托盘后，托盘流程由 `src/tray.rs` 管理。托盘左键恢复主窗口，右键菜单提供划词开关、窗口恢复/设置和退出等操作。

主窗口的关闭处理会检查托盘是否可用以及应用是否处于显式退出流程。托盘可用且应用没有退出时，关闭操作隐藏窗口。托盘不可用或应用明确退出时，关闭流程允许结束应用。

### Windows 简洁模式

`mini_mode.rs` 在主窗口的同一个根视图中切换布局，保留当前查询与结果。简洁模式使用单行输入、基础词典卡片或完整译文，并复用主窗口的提交、缓存和手动朗读入口。深度讲解由主窗口负责，简洁模式优先使用已有基础结果。

`mini_window.rs` 保存并还原原窗口位置与样式，按 DPI 换算 375 px 宽度、110 px 空状态高度和 400 px 最大高度。内容过长时结果区内部滚动。Windows 焦点和鼠标进入/离开消息驱动窗口不透明度在 55% 与 100% 之间切换，置顶时沿用相同规则。

## 3. 根视图状态和页面切换

`MiniTrans` 持有的 UI 状态可归纳为以下几类：

- 页面选择与侧边栏状态。
- 查询输入、当前结果、结果模式和请求代次。
- 设置页面的编辑草稿和保存状态。
- 语音播放状态、欢迎卡片交互状态及句子工具面板状态。
- 后台任务的事件队列、取消标记和错误/进度状态。

`render` 按当前页选择词典翻译工作区、设置内容或关于页，并与侧边栏组合。七个侧边栏页面分别对应词典翻译、翻译服务、提示词、常规偏好、外观与动效、缓存管理、关于。缓存管理页面的实现位于 `cache_page.rs`，侧边栏交互位于 `sidebar.rs`，主滚动区域位于 `main_scroll.rs`。

`navigate_to` 在切换页面时调用 `clear_pending_speech`，清除待触发的悬停朗读、自动朗读和语音提示。已有朗读任务继续执行，后续错误提示随原页面一起清除。切页时还会重置相关设置草稿和菜单。服务、提示词、常规偏好和外观页面使用各自的保存流程。侧边栏折叠状态由设置存储层持久化。

### 关于页与 Windows 更新

首次进入「关于」页时，后台读取 `%LOCALAPPDATA%\MiniTrans\release_history.json`。若缺少当前版本正文，应用按该版本的 GitHub Release 标签自动尝试获取一次。失败时保留本地旧版日志，可点击「检查更新」重试。已有当前版本正文时，该按钮只查询最新 Release。版本行的展开状态和下载进度随根视图保留，切页后仍可查看。

新版 Release 提供合适的 EXE 附件时，应用优先选择与版本号匹配的 `MiniTrans-Setup-<版本>.exe`。下载器检查来源、文件大小和 `MZ` 文件头，GitHub 提供 SHA-256 摘要时还会核对摘要。校验通过后，应用将进程 ID 和命名事件标识传给安装程序。新版 `installer/minitrans.iss` 在 `PrepareToInstall` 阶段发出就绪信号，应用收到信号后通过托盘退出。安装程序等待旧进程结束，完成安装后以原用户身份重新启动 MiniTrans。

## 4. 查询与结果状态流

`dictionary_composer.rs` 在三种布局间复用同一个输入状态。欢迎态（`!self.result`）在提交前始终保留翻译方向胶囊、输入区、底部操作栏三行。结果态用 14 px 字号测量文本，单行能放入紧凑布局时，方向、输入和操作同排。显式换行或文本宽度超过紧凑输入区时，布局展开为三行。展开后底栏两端对齐，图标组靠左，「翻译」固定在最右侧。输入区按实际折行数增高，最多显示四行。

Enter 或「翻译」提交去除两端空白的文本，Shift+Enter 插入换行。空白输入跳过提交。主窗口将当前草稿和上次提交的 `result_query` 分开保存。输入法组合结束后，非空草稿与上次提交内容不同时关闭句子工具面板，保留已有结果。清空输入会调用 `reset_search` 取消请求、重置工具和纠错状态，返回欢迎页。

一次查询的主要阶段如下：

1. 根视图读取查询文本、当前 API 配置、方向和解释模式。
2. 主窗口与简洁模式共用提交入口，划词弹窗也调用 `query_routing.rs`。句末标点、换行和长文本走整句翻译。纯汉字 1～2 字按词处理，5 字及以上按句处理。无精确命中的 3～4 字纯汉字和其他待判输入由模型返回 `kind`（`word` 或 `sentence`），判定失败或格式无效时走整句翻译。在「英汉互译」中，汉字输入确定目标语言为英语，英文输入确定目标语言为简体中文，保存的目标语言偏好不会覆盖该方向规则。
3. 创建新结果代次并更新界面。主窗口等待词句判断时与等待译文时共用「正在翻译…」骨架。旧代次到达的事件会被丢弃。
4. 确认为词后才进入词典结果、英文词头反查、单词讲解缓存和偶遇计数流程。句子走独立缓存路径，输出完整译文。
5. 在 GPUI 后台执行器启动网络/缓存工作。模型响应通过流式回调写入线程安全事件队列。
6. 前台 GPUI 任务轮询队列并更新视图。完成、错误、取消和进度事件都在根视图对应的 UI 状态中呈现。句子译文可以划选复制，也提供全文复制按钮。
7. 查询成功后，词或固定短语按设置决定是否自动朗读，句子需手动触发朗读。

```mermaid
flowchart TD
    A[查询输入] --> B{query_routing 判定词句}
    B -->|词或固定短语| C[词典与单词讲解缓存]
    B -->|句子| D[译文缓存]
    C --> E[通过缓存或模型更新词条卡片]
    D --> F[通过缓存或模型更新完整译文]
    E --> G[按规则统计偶遇及自动朗读]
    F --> H[手动朗读与复制]
```

图中省略了错误、取消和进度分支。每个新查询会产生新代次，前台只接受当前代次对应的事件。

英文句子输入可能显示语法分析和写作润色工具。中文句子使用翻译路径。中文词头反查返回英文词头、短释义、英美音标、词性释义和词形，解析成功后由结果卡片显示。中文词条的解释请求仍以原始中文为用户查询，系统提示词接收反查出的英文词头并要求核心小节以目标英文表达开头、高亮该英文表达。词头反查结果不复用解释缓存键。

词条解释缓存按原始查询文本和方向兼容旧键。主窗口反查中文词条时，即使凭据缺失或读取失败，普通查询仍可使用本地解释缓存。缓存未命中或强制刷新需要调用模型时，才报告相应的凭据错误。

反查得到非空英文词头后，`cached_chinese_explanation_matches_headword` 取核心小节正文中首个显式标记的完整词头，在界面缩短或推断高亮前比较。两端去除空白，忽略 ASCII 大小写，要求全文相等（例如 `can` 与 `canister` 不匹配）。标记缺失或不匹配时重新生成解释。句子缓存键包含目标语言与系统提示词，中文到英文和英文到中文不会共用同一缓存项。

## 5. 表达纠错与句子工具

### 表达纠错

主窗口 `submit_explanation` 将输入判定为句子后，`check_expression` 独立启动后台纠错请求。输入须包含 ASCII 字母、按空白切分后至少有两段且不含汉字。Youdao 模式跳过纠错。`expression_correction::run` 读取当前服务配置与凭据，通过 `stream_translation_with_cancel` 发送专用校对提示词和原文。纠错与主翻译并行，独立于翻译缓存，命中译文缓存时仍可能产生一次模型请求。

主窗口用独立的取消标记和 `Arc::ptr_eq` 校验纠错任务身份。重新提交或清空时取消旧任务，同一句切换翻译风格时复用纠错任务或结果。请求失败、凭据缺失、响应无效或模型判断无错误时静默跳过纠错，主翻译照常进行。

当句子已有译文，且 JSON 返回 `has_error: true`、非空建议句 `corrected` 和说明 `reason` 时，`correction_card.rs` 在译文下方显示原句、建议句和中文说明。`problematic_text` 去除两端空白后，在原句中取首个精确匹配的连续片段，按 UTF-8 字节范围逐行绘制浅橙色高亮。片段缺失或匹配失败时显示完整原句。建议句支持复制和朗读。

### 语法分析与写作升级

`sentence_tools.rs` 负责语法分析和写作升级任务，`sentence_tool_view.rs` 负责呈现结果。工具任务会检查输入并通过模型客户端请求结构化结果，再校验结果形状并尽量规范化后写入解释缓存。

面板状态覆盖加载中、成功、失败/重试和关闭等情况。改变查询或关闭面板会设置取消标记，防止过期任务继续更新当前结果。Youdao 模式不支持这条 AI 句子工具路径。

## 6. 侧边栏与动效

`sidebar.rs` 管理七个页面按钮、焦点和可访问性语义。键盘导航支持 Up、Down、Home、End。折叠/展开会驱动宽度动效，并通过 `settings_store.rs` 保存折叠偏好。

`appearance_motion.rs` 集中处理字体、页面显示过渡和加载视觉。页面切换、欢迎卡片及侧栏动效会考虑减少动态效果偏好。资产图标位于 `assets/sidebar/`，主窗口和托盘图标位于 `assets/`。

输入栏由 `ComposerLayout::frame` 驱动。展开时先拉开各行间距，再将操作图标向左移动。收起时按相反顺序过渡。动画途中改变目标时，从当前插值继续。动效强度为「弱」时过渡用时 180 ms，「标准」和「强」为 380 ms。「关闭」或系统启用减少动态效果时直接切换布局。

## 7. Windows 选中文本与托盘

选中文本流程分布在 `selection.rs`、`selection_windows.rs` 和 `selection_translation.rs`。Windows 集成安装选区监测/覆盖层并创建紧凑工具栏及独立翻译窗口。选区事件经异步通道送至 UI 侧处理。工具栏动作包括翻译、复制和展开到主查询。独立翻译窗口有固定、复制、重试/刷新和语音等操作。Escape 或窗口外点击会隐藏临时工具窗口。

弹窗接收新选区时，`selection_translation.rs` 通过共享分流模块取得最终类型，再在流式更新前通知弹窗。句子使用完整译文布局，词条布局和偶遇计数由词类结果触发。词条和整句的原文区高度上限均为 88 px，超出时可纵向滚动。

`TranslationText::from_word_markdown` 解析词条的音标、词性和释义。`from_sentence` 按纯文本显示整句译文，保留词典标签、Markdown 符号、缩进和空行。复制按钮取完整译文，拖选复制按原始 UTF-8 字节偏移截取选区，保留跨行的 CRLF。多行选区高亮按实际布局行高绘制。

托盘由独立 Windows 消息循环线程处理通知图标和菜单事件。托盘左键请求恢复主窗口。右键菜单包含划词启停、主窗口/设置恢复和退出动作。单实例模块把恢复请求交给已有实例的窗口或托盘流程。

这些路径依赖 Windows API 和平台条件编译。无 Windows 环境时，部分语音接口提供不可用错误回退，不能据此推断划词和托盘功能在其他平台可用。

## 8. 词典数据库

`dictionary.rs` 中的 `Dictionary` 持有 SQLite 连接和数据库路径。默认打开流程先探测配置的词典位置与兼容位置，`open_at()` 可针对给定路径打开。数据库以只读标志访问。预期的 ECDICT schema 包含 `stardict` 表，以及 `word`、`phonetic`、`translation`、`pos`、`exchange`、`tag` 等列。查询将数据库记录映射为 `WordEntry`，预设词表还会根据 tag、词频或 Oxford 标记生成。

`validate_and_install()` 接受 `.db` 与 `.sqlite` 文件。安装步骤将源数据复制到目标旁边的临时文件，对临时数据库执行 schema 校验，再持久化替换目标。复制和替换前后会检查取消状态。实现对旧数据路径设置写入保护。

词典位置可通过 `MINITRANS_DICTIONARY_DIR` 指向一个目录或 `ecdict.db` 文件。没有该环境变量时，词典位于所选缓存根目录下的 `dictionary/` 子目录。

## 9. 解释缓存结构与兼容

`explanation_cache.rs` 使用 `minitrans-cache.sqlite` 保存解释记录。核心表 `ai_explanations` 包含 `cache_key`、`query`、`response`、`created_at` 字段，`cache_key` 是主键。SQLite 启用 WAL，设置五秒 busy timeout，缓存访问由进程内互斥锁串行化。

新缓存键通过哈希得到，包含命名空间/版本、API 模式、翻译方向、缓存模式、模型、endpoint 和规范化查询。句子解释还将系统提示词纳入查询哈希输入。词典查询兼容旧的目标语言键。当前键未命中时可探测旧键，命中后会按当前方向键写入。

缓存导出 JSON 使用版本 1 和类型 `minitrans_word_cache`，每条记录包含 key、query、response 和 timestamp。导出先写临时文件，再持久化到目标文件。导入在事务中应用变更，优先完整校验文件和记录边界。新键插入、相同记录跳过、冲突记录仅在导入时间更新时替换。可选旧配置迁移会重新映射匹配的旧词典键。

源码限制导入 JSON 文件不超过 128 MiB、最多 100,000 条记录、查询不超过 256 KiB、响应不超过 2 MiB。统计接口返回记录数和估算字节数，清理在事务中完成。

## 10. 批量解释生成

`cache_generation.rs` 接受 UTF-8 `.txt` 词表，最大 8 MiB。逗号、中文逗号、回车和换行作为分隔符。预览时去除首尾空白和包围引号，按不区分大小写的规则去重，并保留首次拼写。单次最多处理 100,000 个词项，每个词项最多 128 字节。

批量任务使用 `CacheProfile` 绑定服务设置、方向、目标语言和 endpoint。预览结果区分重复项、已缓存项和待生成项。任务并发数范围为 1 到 5，界面可暂停、继续、停止，显示进度并预览失败词项。失败项可以提取用于重试。Youdao 不提供此处需要的 AI 批量解释能力，相关模式会被拒绝。

## 11. 设置文档与凭据

`settings_store.rs` 管理 API 连接、通用偏好、外观、侧栏状态、系统提示词和 TTS 设置。API profile 保存模式、host、path、model、reasoning 选项和模型列表。支持的 API 模式包括 OpenAI Chat、OpenAI Responses、Claude、Gemini 和 Youdao。设置 JSON 使用 `apiProfiles` 保存各模式 profile，同时保留活动 `apiMode` 和兼容根字段。

Windows 设置文档解析到 `%LOCALAPPDATA%/MiniTrans/config.json`。外观与常规偏好作为该设置文档中的字段管理，侧栏折叠状态使用相邻的独立状态文件。

API key 按 API 模式隔离保存在 Windows Credential Manager，TTS key 使用单独凭据项。JSON 配置保存服务 host/model 和 TTS key 是否已配置等状态，不持久化可直接用于认证的密钥值。Windows 之外的凭据操作在源码中返回平台不支持错误。

保存逻辑会拒绝非空的旧版明文 key 字段。设置写入通过临时文件暂存，并比较写入前的原始字节以检测并发修改。凭据更新与设置写入组合时，若设置提交失败，代码会尝试恢复旧凭据值。

## 12. 数据目录与迁移

设置文档和缓存根目录分开解析。缓存根目录的候选优先级为：

1. 已保存的缓存位置偏好。
2. `MINITRANS_CACHE_DIR` 环境变量。
3. 旧版自定义缓存设置。
4. 可写时使用可执行文件旁的便携 `cache/` 目录。
5. Windows `%LOCALAPPDATA%/MiniTrans`。

缓存根目录下使用 `dictionary/` 和 `tts/` 子目录。缓存根目录选择偏好保存在系统 MiniTrans 设置区域。首次便携启动时会迁移旧 TTS 文件。缓存位置切换会复制 TTS 数据，在目标没有 ECDICT 时复制词典文件，并通过事务合并解释记录。词典查询还保留旧位置回退；写保护逻辑防止对受保护旧数据路径进行缓存或词典写入。

具体位置受环境变量、保存偏好、可执行文件位置和目录可写状态影响。开发排错时应先确认当前进程解析出的路径来源，再检查对应用户数据目录。

## 13. 翻译请求协议

`model_client.rs` 通过 Reqwest 访问选定服务，并将提示词和用户文本发送到模型 endpoint。OpenAI Chat、OpenAI Responses、Claude 和 Gemini 的 SSE 响应由相应解析路径处理。Gemini endpoint 会按模型展开并转换为 SSE 格式。Youdao 不支持流式 AI 解释路径。

endpoint 校验要求 HTTP 或 HTTPS，拒绝 URL 内嵌用户名/密码及 fragment。除 Gemini 路径外，翻译 endpoint 还拒绝 query string。重定向被禁用。连接超时为 8 秒，请求/读取超时为 60 秒。响应必须成功且 content type 为 `text/event-stream`。

事件解析单条 SSE 事件上限为 1 MiB，累计翻译文本上限为 512 KiB。无效事件、服务端错误、截断或被阻断的输出、缺少文本和流过早结束都会作为错误返回。文本增量经 callback 交给 UI，界面不必等待完整响应字符串再显示。

可取消入口会在发送前、同步发送返回后，以及响应读取/事件解析阶段检查取消标记。同步网络调用进行期间不能立即中断，通常等调用返回或超时后由后续检查观察取消状态。该请求流没有自动重试循环。

`fetch_models()` 使用 GET 请求，连接超时为 8 秒、请求超时为 20 秒，JSON 响应上限为 16 MiB。Youdao 在此实现中没有模型列表 endpoint。

| 模式 | 翻译流式路径 | 模型列表路径 | 句子 AI 工具 |
| --- | --- | --- | --- |
| OpenAI Chat | SSE | 支持 | 支持 |
| OpenAI Responses | SSE | 支持 | 支持 |
| Claude | SSE | 支持 | 支持 |
| Gemini | SSE，按模型规范化 endpoint | 支持 | 支持 |
| Youdao | 不能用于流式 AI 解释 | 无模型列表 endpoint | 拒绝 |

该表反映当前源码支持分支。endpoint 可用性、账号权限和 provider 对具体请求格式的兼容性需通过目标账号实测。

## 14. TTS 合成和播放

`tts::synthesize` 校验文本非空、语速为 0.5/1.0/1.5，以及模型与音色配置。缓存文件名由文本、模型、音色、语速和 endpoint 的哈希形成。读取缓存时要求目标为普通文件、大小不超过 32 MiB 且有 MP3 签名。缓存写入失败不会阻断返回已生成音频。

非 DashScope provider 使用 HTTP 合成。base URL 会规范化到语音 endpoint。HTTPS 为默认要求，localhost/loopback 允许 HTTP。URL 不可包含内嵌凭据、query 或 fragment。HTTP 客户端连接超时 8 秒，总超时 30 秒，禁用重定向并请求 MP3。成功响应体上限为 32 MiB。

匹配 DashScope host 时走 WebSocket。连接、发送和读取使用 15 秒超时。实现启动任务、发送文本、结束任务并收集二进制音频帧。provider task 错误、连接过早关闭、空输出和超过 32 MiB 都会失败。取消标记通过与异步网络 future 竞争的方式终止当前请求。返回和缓存前会检查 MP3 framing。

应用在 Windows 上启动时，`speech_playback::start_output` 创建 `tts-output` 线程，用 `rodio` 打开默认 WASAPI 输出设备。混音器持续接收独立的零值音源以静音保活。每次请求输出时重新检查默认设备和流状态，设备变化或流失效时重建。退出应用时 `OutputGuard` 关闭请求通道并等待线程释放设备。

MP3 直接从内存解码。若发起朗读时输出流刚打开不足 1 秒，播放器会在语音前加入 400 ms 静音。每段 MP3 末尾附加 120 ms 静音。声波动画在读取首个语音样本后启动，播放完成取决于本次朗读的有限队列。输出流报错或连续 5 秒没有播放进度时返回错误。

系统离线语音经 COM/SAPI 独立输出，按文本语言和英语口音选择音色。共享输出可用时沿用冷启动等待，打开失败时仍可调用 SAPI。两条播放路径共用互斥锁并支持取消。非 Windows 播放接口返回不可用错误。

主窗口、简洁模式和划词弹窗只对已经确定为词或固定短语的结果按设置自动朗读。主窗口自动朗读中文词条时使用反查出的英文词头，英文词条使用英文原文。句子翻译仅支持手动朗读。输入栏朗读当前草稿，只有草稿与已提交的中文句子一致且英文译文有效时才朗读译文。`tts.rs` 的音频缓存键基于传入文本、模型、音色、语速和 endpoint，因此不同语言的朗读文本自然分开缓存。DashScope 请求沿用配置音色并发送纯文本，不单独设置语言字段。

朗读按钮的高亮和再次点击停止共用 `speech_playback::toggle_playback` 的判定。仅句子模式下的 `SpeechSource::Dictionary` 会记录 `ai_generation`。当前播放和新请求都带有代次时按代次匹配。输入栏、纠错建议句、划词弹窗等其他组合按去除两端空白后的实际朗读文本匹配。切页、隐藏划词弹窗或在弹窗重新翻译时，当前朗读继续。手动选择其他朗读内容会替换当前任务，自动朗读仅在空闲时触发。

TTS 主要边界如下：

| 阶段 | 校验或限制 |
| --- | --- |
| 输入 | 文本非空，语速限定为 0.5、1.0、1.5 |
| endpoint | 禁止 URL 内嵌凭据、query 和 fragment |
| 网络 | HTTPS 为默认要求，loopback 允许 HTTP，关闭重定向 |
| HTTP | connect 8 秒，总超时 30 秒，MP3 响应最大 32 MiB |
| WebSocket | 连接、发送、读取各阶段使用 15 秒超时 |
| 缓存 | 以文本、模型、音色、语速和 endpoint 哈希命名，读回时检查文件类型、大小和 MP3 签名 |
| 取消 | 异步请求与取消 future 竞争，取消时丢弃活动请求 |

## 15. 文件与模块地图

| 文件 | 主要职责 |
| --- | --- |
| `src/main.rs` | 应用根视图、页面、查询方向、词头卡片、TTS 目标选择、请求协调、窗口生命周期 |
| `src/mini_mode.rs` | 简洁模式布局、输入、结果卡片和切换入口 |
| `src/mini_window.rs` | Windows 简洁模式窗口尺寸、窗口还原和事件驱动透明度 |
| `src/query_routing.rs` | 主窗口、简洁模式和划词弹窗共享的词句分类、模型判定与回退 |
| `src/sidebar.rs` | 导航、键盘焦点、折叠状态及动效 |
| `src/about.rs` | 版本信息、更新日志、下载进度和重试操作 |
| `src/update_check.rs` | GitHub Release 查询、版本比较和日志持久化 |
| `src/update_check/download.rs` | 安装包筛选、流式下载和校验 |
| `src/update_install.rs` | 启动安装程序，确认就绪后请求退出 |
| `src/main_scroll.rs` | 主内容滚动布局 |
| `src/appearance_motion.rs` | 字体、显示过渡和加载效果 |
| `src/cache_page.rs` | 缓存管理界面、操作状态和进度呈现 |
| `src/dictionary.rs` | ECDICT SQLite 读取、中文词头 JSON 解析、词典提示词和安装校验 |
| `src/dictionary_composer.rs` | 词典翻译输入栏三态布局、测量、过渡和操作按钮 |
| `src/dictionary_manager.rs` | 词典导入/下载管理 |
| `src/model_client.rs` | 模型列表与翻译 SSE 请求 |
| `src/explanation_cache.rs` | 解释缓存 schema、键、导入导出和统计 |
| `src/lookup_counts.rs` | 在 `lookup_counts.sqlite` 中按词头累计主窗口和划词弹窗共享的偶遇次数，渲染计数标签 |
| `src/cache_storage.rs` | 缓存位置与文件存储辅助 |
| `src/cache_generation.rs` | 文本列表预览、批量生成、取消和重试辅助 |
| `src/sentence_tools.rs` | 语法/写作工具的请求和结果校验 |
| `src/sentence_tool_view.rs` | 句子工具的加载、错误及成功视图 |
| `src/expression_correction.rs` | 表达纠错请求、响应校验和原句错误片段定位 |
| `src/correction_card.rs` | 纠错卡片、跨行高亮、建议句复制和朗读 |
| `src/settings_store.rs` | 设置文档读写和 credential store 协作 |
| `src/tts.rs` | TTS 配置校验、HTTP/WebSocket 合成、音频缓存 |
| `src/speech_playback.rs` | Windows 音频输出静音保活、MP3 播放和系统语音 |
| `src/speech_wave.rs` | 朗读按钮的声波动画，关闭动效时显示静态声波图标 |
| `src/selection.rs` | 选中文本处理入口 |
| `src/selection_windows.rs` | 划词工具条与翻译弹窗、窗口消息和译文渲染 |
| `src/selection_translation.rs` | 划词翻译查询、目标语言提示词和缓存读取 |
| `src/tray.rs` | Windows 托盘与菜单生命周期 |
| `src/single_instance.rs` | Windows 单实例和恢复请求 |
| `src/main_window_icon.rs` | Windows 主窗口图标 |
| `build.rs` | Windows 可执行文件图标和版本资源嵌入 |
| `installer/minitrans.iss` | Inno Setup 安装包配置 |

## 16. 调试与变更边界

- 修改查询分流或代次保护时，检查新查询、编辑查询、取消请求和旧响应到达的交错顺序。
- 修改缓存键时，保留旧方向键兼容行为，并检查 API mode、model、endpoint、查询和句子提示词对键的影响。
- 修改缓存导入时，保留边界验证、完整文件校验和事务应用语义，避免部分记录写入后留下半成品状态。
- 修改设置和凭据时，保留 Windows Credential Manager 的边界、旧明文 key 拒绝逻辑、并发修改检测和失败回滚路径。
- 修改网络解析时，检查 SSE 内容类型、事件大小、累计文本大小、超时、provider error 和取消语义。
- 修改 TTS 时，分别覆盖 HTTP 与 WebSocket 路径、MP3 framing、缓存大小、loopback HTTP 例外和取消逻辑。
- 修改平台模块时，验证 `cfg(windows)` 边界以及非 Windows 回退实现。

### Windows 划词弹窗闪退

Release 构建的 Rust panic 日志追加写入 `%LOCALAPPDATA%\MiniTrans_GPUI\crash.log`，记录 Unix 时间戳、源码位置和强制回溯。日志保留静态字符串 payload，遮蔽动态字符串和自定义 payload。原生访问违规或直接终止可能没有这份日志。

若堆栈指向 GPUI 0.3.0 的 `direct_write.rs:633`，检查弹窗传给 `StyledText` 的高亮区间。DirectWrite 按 `FontRun.len` 累计 UTF-8 字节偏移，重叠区间会导致 GPUI 重复计数。`selection_windows.rs` 的 `normalize_translation_highlights` 会在交给 GPUI 前验证字符边界并拆分重叠区间，确保区间有序且互不重叠。修改核心词义、Markdown 或例句高亮时，应保持这个约束。

### 推荐排查顺序

1. 确认当前页面状态和请求代次，判断结果是否被新查询淘汰。
2. 检查本地词典/缓存命中及缓存键维度，再判断是否实际走到网络请求。
3. 核对服务模式、endpoint 校验、认证凭据来源和 provider 返回的 SSE 内容类型。
4. 检查界面错误对应的请求阶段，例如连接、响应状态、SSE 解析或结构化结果校验。
5. 对 TTS 分别确认 provider 分流、MP3 上限、取消状态和 Windows 播放路径。
6. 排查本地数据时先从设置、缓存偏好和环境变量还原路径选择，不要假设数据固定在仓库目录。

这一顺序用于区分界面代次、缓存、网络协议和平台播放问题。访问用户的配置或数据库时，只读取排错所需的非敏感元数据，密钥值保留在系统凭据存储中。

`.gitignore` 排除本地缓存、数据库、凭据配置、临时文件和构建输出。`vendor/` 属于 Cargo patch 明确依赖的源码，正常随项目版本控制。文档中没有包含真实凭据或本机缓存内容。
