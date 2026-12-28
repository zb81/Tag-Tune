<div align="center">

<img src="assets/TagTune.png" width="112" alt="Tag Tune 图标" />

# Tag Tune

**基于 [GPUI](https://gpui.rs) + [GPUI Kit](https://gpui-kit.com) 的桌面音频标签编辑器。**

[![Version](https://img.shields.io/badge/version-0.1.0-blue.svg)](Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey.svg)](#构建与运行)
[![Rust](https://img.shields.io/badge/Rust-2024-orange.svg?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![GPUI](https://img.shields.io/badge/UI-GPUI%20%2B%20GPUI%20Kit-purple.svg)](https://gpui.rs)

[English](README.md) · [简体中文](README.zh-CN.md)

</div>

## 截图

| 启动界面 | 主界面 | 设置界面 |
| :---: | :---: | :---: |
| <img src="screenshots/start.png" width="280" alt="启动界面" /> | <img src="screenshots/editor.png" width="280" alt="主界面" /> | <img src="screenshots/settings.png" width="280" alt="设置界面" /> |

## 用法

- **打开文件 / 文件夹**：点击*打开音频文件* / *打开文件夹*，或将音频文件、文件夹拖放到窗口。
  打开文件夹后，歌曲会列在左侧栏中，点击条目即可编辑；列表支持搜索以及*无封面* / *无歌词*筛选。
- **编辑标签**：可编辑歌曲名、歌手、专辑、专辑艺术家、流派、年份、音轨、碟号和注释，可更换或
  移除内嵌封面。点击*保存更改*写入文件，点击*还原*放弃未保存的修改。
- **歌曲信息查询**：在查询栏选择 **MusicBrainz** 或 **网易云** 后点击搜索，选择候选项即可填充
  表单和封面。MusicBrainz 使用歌曲名和歌手；网易云使用歌曲名，需要先扫码登录网易云音乐账号。
- **歌词查询**：在歌词栏选择 **LRCLIB**（默认）或 **网易云**（需先扫码登录）后点击*搜索歌词*。
  可预览候选项歌词，点击*下载*将歌词保存为音频文件同目录下的 `<歌曲文件名>.lrc`。专辑和/或
  时长匹配的候选项会排在前面。
- **设置**：可调整界面尺寸、语言、外观、配色主题以及网易云账号登录状态。

## 查询来源

| 来源 | 用途 | 接口 / 说明 |
| --- | --- | --- |
| **MusicBrainz** | 歌曲信息 | `https://musicbrainz.org/ws/2/recording`（封面来自 Cover Art Archive） |
| **网易云音乐** | 歌曲信息 | 网易云音乐开放平台搜索接口 |
| **网易云音乐** | 歌词 | 开放平台歌曲搜索与 `/openapi/music/basic/song/lyric/get/v2`；需要配置凭证并扫码登录；会去除开头和结尾的 JSON 元数据行 |
| **LRCLIB** | 歌词 | `https://lrclib.net/api/search`（优先逐行同步歌词，没有时使用纯文本歌词） |

## 网易云 AppID / PrivateKey 配置

网易云歌曲信息查询和网易云歌词查询需要网易云音乐开放平台的 AppID 和 PrivateKey，可按以下方式
配置（优先级从高到低）：

1. **环境变量**
   ```sh
   TAG_TUNE_NETEASE_APP_ID=your-app-id
   TAG_TUNE_NETEASE_PRIVATE_KEY=your-private-key
   ```
2. **用户配置目录中的 `settings.json`**（Windows 为 `%APPDATA%\tag-tune\settings.json`，macOS 为
   `~/Library/Application Support/tag-tune/settings.json`，Linux 为
   `~/.config/tag-tune/settings.json`；可用 `TAG_TUNE_CONFIG_DIR` 指定其他目录）：
   ```json
   {
     "app_id": "your-app-id",
     "private_key": "your-private-key"
   }
   ```
3. **配置目录、当前工作目录或可执行文件目录下的 `.env` 文件**（参考 `.env.example`）：
   ```sh
   TAG_TUNE_NETEASE_APP_ID=your-app-id
   TAG_TUNE_NETEASE_PRIVATE_KEY=your-private-key
   ```

配置完成后，在查询栏或设置中点击*扫码登录*，使用网易云音乐手机 App 扫码授权。LRCLIB 歌词查询
不需要配置凭证或登录。

## 构建与运行

```sh
cargo run                          # 打开空编辑器
cargo run -- path/to/track.flac    # 启动时打开音频文件
cargo test                         # 运行测试
```

## 许可证

[MIT](LICENSE)
