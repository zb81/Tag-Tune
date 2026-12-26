# tag-tune

[English](README.md) | 简体中文

一个基于 [GPUI](https://gpui.rs) + [GPUI Kit](https://gpui-kit.com) 的桌面应用，用于编辑音频
文件元数据：歌曲名、艺术家、专辑、专辑艺术家、流派、年份、音轨/碟号、注释以及内嵌专辑封面。

## 截图

| 启动界面 | 主界面 | 设置界面 |
| --- | --- | --- |
| ![启动界面](screenshots/start.png) | ![主界面](screenshots/editor.png) | ![设置界面](screenshots/settings.png) |

## 功能

- **读写标签**：通过 [`lofty`](https://crates.io/crates/lofty) 支持 MP3、FLAC、OGG Vorbis、Opus、
  M4A/MP4、WAV、AIFF、APE、WavPack、Musepack、AAC 和 DSF。
- **专辑封面**：预览内嵌封面、选择新的 PNG/JPEG/GIF/BMP 图片，或移除封面。
- **感知标签格式**：MP3/WAV/AIFF 使用 ID3v2，FLAC/OGG/Opus 使用 Vorbis 注释，M4A 使用 MP4
  `ilst`。编辑器不管理的已有字段（作曲、ISRC、ReplayGain 等）会保留，音频流不会被重新编码。
- **拖放**：将音频文件拖到窗口任意位置，或使用原生文件对话框（*打开音频文件…*）。
- **MusicBrainz 自动填充**：*搜索 MusicBrainz* 使用表单中的歌曲名和艺术家（来自文件标签；
  若文件缺少这些信息则使用手动输入的值），携带 `User-Agent` 请求头查询
  `https://musicbrainz.org/ws/2/recording?query=recording:"<title>" AND artist:"<artist>"&fmt=json&limit=10&offset=<offset>`。
  搜索在服务端分页：响应的 `count` 是匹配的 recording 总数，`limit` 是每页大小（10），
  `offset` 是从 0 开始的 recording 偏移量。当前页的每个 recording 只生成一个候选项，使用其
  排名最高的发行版（官方录音室专辑优先，之后是单曲/合辑/现场等）；第一页要求相关度分数至少
  为 60。选择某个候选后，会填充歌曲名、艺术家、专辑、专辑艺术家、发行日期、音轨/碟号和流派，
  并从 Cover Art Archive 下载该发行版的 1200 px 正面封面
  （`https://coverartarchive.org/release/<release-mbid>/front-1200`，会重定向到
  `..._thumb1200.jpg`）。查询在 UI 线程之外运行，遇到 HTTP 429/503 会短暂重试，并保留你的
  注释以及匹配结果缺少的字段。MusicBrainz 候选项不再按艺术家别名做语言本地化；简体/繁体中文
  转换由界面语言决定（见下方*候选项选择弹窗*与*设置*）。
- **可切换的元数据源**：查询栏提供 **MusicBrainz / 网易云** 切换：
  - **网易云音乐**：调用开放平台歌曲搜索接口
    （`https://openapi.music.163.com/openapi/music/basic/search/song/get/v3`），
    `keyword = "<Title>"`（仅使用歌曲名；艺术家可留空），`limit = 10`，
    `offset = page * 10`。接口返回的总数（`data.recordCount`，并兼容 `total` / `songCount`）
    用于服务端分页，后续页会请求各自的 `offset`。请求遵循官方 CLI 模型：包含 `appId`、
    `signType=RSA_SHA256`、毫秒时间戳 `timestamp`、`device`、`bizContent` 和 `accessToken`；
    除 `sign` 外的参数按键名排序，并以原始 `key=value&…` 拼接，使用你的 PrivateKey 进行
    **RSA PKCS#1 v1.5 + SHA-256** 签名，再以 base64 编码的 `sign` 发送。搜索结果在候选弹窗中
    每页显示 10 条，可通过*上页* / *下页*（或页码跳转输入框）向服务端请求对应页，底部显示
    总数。选择候选项后，会在返回的元数据可用时填充歌曲名、艺术家、专辑、专辑艺术家、年份、
    音轨、碟号、流派和封面；专辑封面从网易云图片 CDN 下载（若所选结果没有封面，会通过
    `song/detail/get/v2` 再查询）。你的注释和结果缺少的字段会保留。
  - **网易云登录**：搜索接口需要用户授权令牌（匿名令牌只能调用登录接口，搜索会返回
    `301 用户未授权当前接口`）。在查询栏或设置中点击*扫码登录*，使用网易云音乐手机 App
    扫描二维码并确认。应用会自行渲染二维码，并轮询直到确认/过期，同时将用户令牌（约 24 小时
    有效）和持久的 `ncmcli_…` 设备 ID 保存到配置目录下的 `netease-session.json`。会话过期后，
    再次搜索会重新打开登录弹窗。*退出登录*会清除已保存的令牌。
  - **凭证来自 `.env` / 环境变量 / `settings.json`**：AppID 和 PrivateKey 不会嵌入源码或二进制。
    默认从本地被 git 忽略的 `.env` 文件读取，键为 `TAG_TUNE_NETEASE_APP_ID` 和
    `TAG_TUNE_NETEASE_PRIVATE_KEY`（见 `.env.example`）。也可以用真实环境变量或
    `settings.json` 中的 `app_id` / `private_key` 覆盖（原始 base64 PKCS#8 DER 或 PEM 文本）。
    优先级为 **环境变量 → `settings.json` → `.env`**；空值会被忽略。`.env` 依次在配置目录、
    当前工作目录（运行 `cargo run` 时为仓库根目录）、可执行文件目录中查找。设置弹窗只显示
    网易云账号状态和登录操作，不显示凭证。
  - API 错误、二维码过期和网络失败会在状态栏 / 登录弹窗中以中文或英文提示。
- **候选项选择弹窗**：每次成功搜索都会打开一个模态弹窗，列出返回的候选项（左侧为专辑封面
  缩略图，同时显示歌曲名、艺术家、专辑、年份和音轨号），在选择前不会修改表单。缩略图在后台
  延迟加载，尺寸为 500×500（MusicBrainz 使用 Cover Art Archive `front-500`，网易云使用
  `param=500y500`）；没有封面 URL 的候选项显示占位图。选中候选项后则改为下载完整的 1200 px
  封面（`front-1200` / `param=1200y1200`）。

  两个来源都在服务端分页：列表每页最多显示 **10 个候选项**，点击*上页* / *下页*，或在
  **跳至页码**输入框中输入从 1 开始的页码（按回车或点击*跳转*，超出范围会自动限制到可用页数），
  都会携带该来源的 `offset` 和每页大小 10 重新请求接口。底部显示页码和总条数；列表区域有固定
  最大高度，10 行显示不下时会显示垂直滚动条。选择候选项后只在后台获取该候选项的完整封面/详情，
  然后填充表单；*取消*、关闭按钮或点击遮罩会关闭弹窗并保持当前字段不变。弹窗会跟随界面尺寸、
  语言、外观和配色主题设置。

  MusicBrainz 和网易云的候选元数据都会根据界面语言使用 **OpenCC**（`s2t` / `t2s`）转换：
  简体中文界面把中文文本转为简体，繁體中文界面转为繁体，English 界面保持来源返回的原文。
  同样的转换也会应用到填入表单的文本字段（歌曲名、艺术家、专辑、专辑艺术家和流派；年份、
  音轨/碟号、封面和已有注释不会转换）。英文歌名、艺术家名等拉丁字母文本经过 OpenCC 后保持
  不变。
- **保存 / 还原与脏状态跟踪**：空字段会从标签中移除；*音轨* / *碟号* 接受 `3` 或 `3/12`；
  只有点击*保存更改*（或在字段中按回车）才会写回文件。
- **自定义窗口标题栏**（`gpui_kit::component::TitleBar`）：用简洁的集成标题栏替代原生标题栏，
  包含应用图标、副标题、*设置*按钮、拖动移动、双击最大化，以及原生最小化 / 最大化-还原 /
  关闭控件（支持 Windows 贴靠布局命中测试）。窗口通过 `TitleBar::window_options()` 创建。
- **设置弹窗**（标题栏齿轮按钮）：
  - **界面尺寸**：小 / 中 / 大，用于缩放字体、基于 rem 的间距、控件高度以及卡片/封面/侧栏的
    显式尺寸。新安装默认使用**中**。
  - **语言**：跟随系统 / English / 简体中文 / 繁體中文。默认是*跟随系统*：当系统区域设置为
    `zh`、`zh-CN`、`zh-SG` 或其他简体中文标签时使用简体中文；`zh-TW`、`zh-HK`、`zh-MO` 和
    `zh-Hant` 使用繁体中文；其他情况使用英文。切换语言会立即更新标签、占位符、按钮、提示和
    状态消息（繁體中文界面文本由简体中文文本通过 OpenCC 转换而来）。该语言设置同时决定两个
    查询来源的元数据 OpenCC 转换目标：简体中文 → 简体，繁體中文 → 繁体，English → 不转换；
    *跟随系统*按上述区域规则解析。
  - **外观**：跟随系统 / 深色 / 浅色，默认*跟随系统*：跟随操作系统浅色/深色外观，并在系统
    外观变化时重绘。Default 配色主题通过 GPUI Kit 主题系统使用 Tag Tune 的显式调色板以保证
    对比度：浅色模式使用白色背景上的柔和 `#f5f5f5` 卡片、白色按钮（悬停为 `#e4e4e7`）；
    深色模式使用 `#262626` 卡片、`#2e2e33` 按钮（悬停为 `#3f3f46`），主按钮有更明显的悬停
    变化。表单输入框更高（高度为 42 × 界面缩放），上下内边距为 10 × 界面缩放 px；输入框的
    focus 边框和焦点环跟随当前主题的主色。
  - **配色主题**：**Default**、**Ayu**、**Catppuccin**、**Everforest**、**Flexoki**、
    **Gruvbox**、**Solarized**。六个命名主题家族是官方 gpui-component 主题文件
    （v1.1.0，打包在 `assets/themes/` 下），会根据外观设置自动切换浅色或深色变体（例如
    Catppuccin Latte / Mocha、Gruvbox Light / Dark）。设置弹窗的标题栏和*完成*按钮保持固定，
    中间设置区域可滚动。
  - **网易云音乐**：显示账号状态以及*扫码登录* / *重新登录* / *退出登录*。AppID 和 PrivateKey
    从环境变量、`settings.json` 或本地 `.env` 读取，不会显示在弹窗中。
  - 设置修改立即生效并保存到用户配置目录的 `settings.json`：Windows 为
    `%APPDATA%\tag-tune\`，macOS 为 `~/Library/Application Support/tag-tune/`，Linux 为
    `~/.config/tag-tune/`。可设置 `TAG_TUNE_CONFIG_DIR` 使用其他目录。网易云令牌/设备状态
    单独保存在同一目录的 `netease-session.json` 中。

## 运行

```sh
cargo run                          # 打开空编辑器
cargo run -- path/to/track.flac    # 启动时打开音频文件
cargo run -- --demo                # 使用示例元数据和封面打开编辑器
```

首次构建需要编译 GPUI 及其依赖，可能需要几分钟。

### Windows 安装包

Windows x64 安装包使用 [Inno Setup 6](https://jrsoftware.org/isinfo.php) 构建：

```sh
cargo build --release
iscc installer\tag-tune.iss
```

生成的安装包位于 `dist\tag-tune-0.1.0-x64-setup.exe`。安装向导提供 **仅为我安装**（默认，无需
管理员权限）和 **为所有用户安装**（需要管理员授权）两种模式，始终显示目标位置页面以便修改
安装目录，创建开始菜单快捷方式和卸载程序，提供默认不勾选的桌面快捷方式任务，以及安装完成后
可选的立即启动复选框。安装界面包含英文、简体中文和繁体中文。`tag-tune.exe` 通过 `build.rs` /
`winresource` 从 `assets/TagTune.ico` 嵌入 Tag Tune 图标和版本资源；安装程序使用同一图标。

### 网易云凭证（`.env`）

要使用网易云元数据源，请在 `Cargo.toml` 旁边（供 `cargo run` 使用）或应用配置目录
（Windows 为 `%APPDATA%\tag-tune\.env`）创建 `.env` 文件，并填写：

```dotenv
TAG_TUNE_NETEASE_APP_ID=your-app-id
TAG_TUNE_NETEASE_PRIVATE_KEY=your-private-key
```

`.env.example` 是纳入版本控制的模板；`.env` 和 `.env.*` 会被 git 忽略。对于打包后的构建，
可以把 `.env` 放在配置目录或可执行文件旁边，也可以设置环境变量或在 `settings.json` 中填写
`app_id` + `private_key`。每个值的优先级均为：进程环境变量 → `settings.json` → `.env`。

## 验证

```sh
cargo test
# 可选的线上冒烟测试（需要访问 MusicBrainz 和 Cover Art Archive）：
cargo test musicbrainz::tests::live_musicbrainz_lookup_smoke -- --ignored --nocapture
cargo test musicbrainz::tests::live_musicbrainz_paged_search_smoke -- --ignored --nocapture

# 可选的网易云线上测试（通过环境变量传入凭证；会覆盖 .env/settings）：
$env:TAG_TUNE_NETEASE_APP_ID = "..."; $env:TAG_TUNE_NETEASE_PRIVATE_KEY = "..."
cargo test netease::tests::live_qr_login_smoke -- --ignored --nocapture
# 搜索还需要通过扫码登录获取的用户令牌（或应用内已完成登录）：
$env:TAG_TUNE_NETEASE_ACCESS_TOKEN = "..."; $env:TAG_TUNE_NETEASE_DEVICE_ID = "ncmcli_..."  # 设备 ID 可选
cargo test netease::tests::live_search_smoke -- --ignored --nocapture
```

测试套件覆盖：MP3/FLAC/OGG/Opus/M4A/WAV 标签往返、MusicBrainz 查询构造、JSON 解析、每个
recording 一个候选的发行版排序、`limit=10` / `offset` / `count` 分页、封面下载和
`User-Agent` 请求头（使用本地 mock HTTP 服务）、网易云请求签名（使用临时测试密钥验证）、
基于本地 mock 服务的签名搜索/二维码登录流程、搜索结果解析、发行日期转换、会话持久化与有效性、
设置持久化（包括 `zh-hant` 和简体/繁体区域解析）、英文/简体中文/繁体中文文案、OpenCC
元数据转换（包括拉丁文本保持不变）、系统语言和系统外观解析、`.env` 解析和凭证优先级
（环境变量 → settings → `.env`）、候选搜索/选择、MusicBrainz 与网易云的 `limit=10` /
`offset` 分页以及候选缩略图（500×500 缩略图，仅选中封面时下载 1200 px 完整图片），以及
无头 GPUI UI 测试：打开文件、应用查询结果、操作候选弹窗（渲染、选择/取消、封面填充、每页
10 条、滚动列表、页码跳转解析与控件、总数）、保存元数据到磁盘、切换元数据来源、渲染二维码
登录遮罩、操作设置弹窗（尺寸、包含繁體中文的语言、外观、配色主题与主题主色 focus 环、*跟随
系统*选项和默认尺寸）。网易云线上测试默认带有 `#[ignore]`，只在显式请求时运行，并从环境变量
读取凭证。本地 `.env` 文件被 git 忽略，源码和二进制中不嵌入任何凭证。

## 开源协议

本项目基于 [MIT 许可证](LICENSE) 开源。Copyright (c) 2026 Zhu Bei。

## 目录结构

| 路径 | 用途 |
| --- | --- |
| `README.md`, `README.zh-CN.md` | 英文与简体中文文档 |
| `LICENSE` | MIT 开源许可证 |
| `screenshots/` | README 中展示的截图（启动界面、主界面、设置界面） |
| `build.rs` | 在 Windows 上通过 `winresource` 将应用图标和版本资源嵌入 `tag-tune.exe` |
| `installer/tag-tune.iss` | Inno Setup 6 安装脚本（安装模式选择、可修改的目标目录、快捷方式、卸载程序、可选启动） |
| `installer/Chinese*.isl` | Inno Setup 简体中文和繁体中文向导翻译 |
| `dist/` | 构建生成的安装包输出目录（`tag-tune-0.1.0-x64-setup.exe`） |
| `src/main.rs` | GPUI 应用入口：加载设置、应用主题、通过 `TitleBar::window_options()` 打开窗口 |
| `src/app.rs` | 使用 GPUI + GPUI Kit 组件（`TitleBar`、`Button`、`Input`、`Label`）构建的 `TagTuneApp` 视图/状态，包括设置弹窗、元数据源切换、带滚动条和页码跳转的服务端分页候选弹窗，以及二维码登录遮罩 |
| `src/settings.rs` | `Settings` 模型（支持跟随系统的尺寸、语言和外观偏好、元数据源、网易云 AppID/PrivateKey）、`.env`/环境变量/settings 凭证解析、JSON 持久化和配置目录解析 |
| `src/chinese.rs` | 使用 OpenCC（`ferrous-opencc`）进行简体/繁体转换，用于元数据和繁体中文界面文本 |
| `src/i18n.rs` | 英文 / 简体中文文案、经 OpenCC 转换的繁体中文文案以及状态消息格式化 |
| `src/tags.rs` | 与格式无关的标签读写（`load`、`write`、`CoverArt`、`TagFields`） |
| `src/musicbrainz.rs` | MusicBrainz 服务端分页 recording 搜索（`limit=10`、`offset`、`count`）、JSON 解析、每个 recording 一个候选的发行版选择、封面下载 |
| `src/netease.rs` | 网易云开放平台客户端：RSA-SHA256 请求签名、匿名登录、二维码登录创建/轮询、搜索与详情补全、封面下载、会话持久化 |
| `assets/TagTune.jpg`, `assets/TagTune.png`, `assets/TagTune.ico` | 原始 Logo 图稿、界面使用的圆角透明 PNG，以及嵌入应用和安装程序的多尺寸 Windows 图标 |
| `assets/themes/*.json` | 打包的官方 gpui-component v1.1.0 配色主题（Ayu、Catppuccin、Everforest、Flexoki、Gruvbox、Solarized） |
| `tests/fixtures/` | 测试用的小型音频文件和示例 MusicBrainz 响应 |
