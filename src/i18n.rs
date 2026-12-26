//! English / Simplified Chinese / Traditional Chinese strings for the interface.
//!
//! Traditional Chinese interface text uses the same OpenCC ruleset as metadata conversion, so
//! the two stay consistent without duplicating every UI string.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use crate::netease::NeteaseError;
use crate::settings::{ColorTheme, Language, LanguagePreference, LookupSource};

/// Cache of OpenCC-converted Traditional Chinese UI strings. Each unique Simplified literal is
/// converted once; converted strings are interned for the lifetime of the process.
static TRADITIONAL_STRINGS: LazyLock<Mutex<HashMap<&'static str, &'static str>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn traditional_static(zh: &'static str) -> &'static str {
    let mut cache = TRADITIONAL_STRINGS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(converted) = cache.get(zh) {
        return converted;
    }
    let converted = crate::chinese::to_traditional(zh);
    let interned: &'static str = if converted == zh {
        zh
    } else {
        Box::leak(converted.into_boxed_str())
    };
    cache.insert(zh, interned);
    interned
}

/// Outcome of the cover-art step of a MusicBrainz lookup, used to phrase the status message.
pub enum CoverOutcome<'a> {
    Added,
    DecodeFailed,
    Error(&'a str),
    NoneFound,
}

/// The text bundle for one [`Language`].
#[derive(Clone, Copy, Debug)]
pub struct Texts {
    pub lang: Language,
}

impl Language {
    pub fn texts(self) -> Texts {
        Texts { lang: self }
    }
}

impl LanguagePreference {
    /// Resolves `System` to the OS language and returns the matching text bundle.
    pub fn texts(self) -> Texts {
        self.resolve().texts()
    }
}

impl Texts {
    fn pick(self, en: &'static str, zh: &'static str) -> &'static str {
        match self.lang {
            Language::En => en,
            Language::Zh => zh,
            Language::ZhHant => traditional_static(zh),
        }
    }

    /// Applies OpenCC Traditional conversion to a formatted Simplified Chinese message.
    fn localized(self, simplified: String) -> String {
        match self.lang {
            Language::ZhHant => crate::chinese::to_traditional(&simplified),
            _ => simplified,
        }
    }

    // ---- Title bar / header ----
    pub fn app_subtitle(self) -> &'static str {
        self.pick("Audio tag editor", "音频标签编辑器")
    }
    pub fn open_audio_ellipsis(self) -> &'static str {
        self.pick("Open audio file…", "打开音频文件…")
    }
    pub fn open_audio(self) -> &'static str {
        self.pick("Open audio file", "打开音频文件")
    }

    // ---- Empty state ----
    pub fn empty_title(self) -> &'static str {
        self.pick("Drop an audio file to edit its tags", "拖入音频文件以编辑标签")
    }
    pub fn empty_hint(self) -> &'static str {
        self.pick(
            "or drag and drop a file anywhere in this window",
            "或将文件拖放到窗口任意位置",
        )
    }

    // ---- Editor headings / status chips ----
    pub fn tags(self) -> &'static str {
        self.pick("Tags", "标签")
    }
    pub fn saved_chip(self) -> &'static str {
        self.pick("Saved", "已保存")
    }
    pub fn unsaved_chip(self) -> &'static str {
        self.pick("Unsaved changes", "未保存的更改")
    }

    // ---- MusicBrainz bar ----
    pub fn mb_title(self) -> &'static str {
        self.pick("Auto-fill from MusicBrainz", "从 MusicBrainz 自动填充")
    }
    pub fn mb_hint(self) -> &'static str {
        self.pick(
            "Uses Title + Artist — type them in below first if the file has none.",
            "使用歌曲名与歌手名——若文件缺少这些信息，请先在下方手动输入。",
        )
    }
    pub fn mb_search(self) -> &'static str {
        self.pick("Search MusicBrainz", "搜索 MusicBrainz")
    }
    pub fn mb_searching(self) -> &'static str {
        self.pick("Searching MusicBrainz…", "正在搜索 MusicBrainz…")
    }
    pub fn ne_title(self) -> &'static str {
        self.pick("Auto-fill from NetEase Cloud Music", "从网易云音乐自动填充")
    }
    pub fn ne_hint(self) -> &'static str {
        self.pick(
            "Searches NetEase Cloud Music by song title — artist is optional.",
            "使用歌曲名在网易云音乐中搜索歌曲——歌手可留空。",
        )
    }
    pub fn ne_search(self) -> &'static str {
        self.pick("Search NetEase", "搜索网易云")
    }
    pub fn ne_searching(self) -> &'static str {
        self.pick("Searching NetEase…", "正在搜索网易云…")
    }
    pub fn source_musicbrainz(self) -> &'static str {
        "MusicBrainz"
    }
    pub fn source_netease(self) -> &'static str {
        self.pick("NetEase", "网易云")
    }
    pub fn netease_signed_in_short(self) -> &'static str {
        self.pick("NetEase signed in", "网易云已登录")
    }
    pub fn netease_signed_out_short(self) -> &'static str {
        self.pick("NetEase not signed in", "网易云未登录")
    }

    // ---- Form labels & placeholders ----
    pub fn title(self) -> &'static str {
        self.pick("Title", "歌曲名")
    }
    pub fn placeholder_title(self) -> &'static str {
        self.pick("Track title", "歌曲名")
    }
    pub fn artist(self) -> &'static str {
        self.pick("Artist", "歌手")
    }
    pub fn placeholder_artist(self) -> &'static str {
        self.pick("Performing artist", "歌手")
    }
    pub fn album(self) -> &'static str {
        self.pick("Album", "专辑")
    }
    pub fn placeholder_album(self) -> &'static str {
        self.pick("Album title", "专辑名称")
    }
    pub fn album_artist(self) -> &'static str {
        self.pick("Album artist", "专辑艺术家")
    }
    pub fn placeholder_album_artist(self) -> &'static str {
        self.pick("Album artist", "专辑艺术家")
    }
    pub fn genre(self) -> &'static str {
        self.pick("Genre", "流派")
    }
    pub fn placeholder_genre(self) -> &'static str {
        self.pick("Genre", "流派")
    }
    pub fn year(self) -> &'static str {
        self.pick("Year", "年份")
    }
    pub fn placeholder_year(self) -> &'static str {
        self.pick("2024", "2024")
    }
    pub fn track(self) -> &'static str {
        self.pick("Track", "音轨")
    }
    pub fn placeholder_track(self) -> &'static str {
        self.pick("3/12", "3/12")
    }
    pub fn disc(self) -> &'static str {
        self.pick("Disc", "碟号")
    }
    pub fn placeholder_disc(self) -> &'static str {
        self.pick("1/2", "1/2")
    }
    pub fn comment(self) -> &'static str {
        self.pick("Comment", "注释")
    }
    pub fn placeholder_comment(self) -> &'static str {
        self.pick("Notes or comment", "备注或注释")
    }
    pub fn input_placeholders(self) -> [&'static str; 9] {
        [
            self.placeholder_title(),
            self.placeholder_artist(),
            self.placeholder_album(),
            self.placeholder_album_artist(),
            self.placeholder_genre(),
            self.placeholder_year(),
            self.placeholder_track(),
            self.placeholder_disc(),
            self.placeholder_comment(),
        ]
    }

    // ---- Cover card / info ----
    pub fn change_cover(self) -> &'static str {
        self.pick("Change cover…", "更换封面…")
    }
    pub fn remove(self) -> &'static str {
        self.pick("Remove", "移除")
    }
    pub fn no_cover(self) -> &'static str {
        self.pick("No cover art", "暂无封面")
    }
    pub fn tip_title(self) -> &'static str {
        self.pick("How tags are written", "标签写入说明")
    }
    pub fn tip_body(self) -> &'static str {
        self.pick(
            "ID3v2 for MP3/WAV, Vorbis comments for FLAC/OGG/Opus and MP4 ilst for M4A. Unknown fields stay intact; audio is never re-encoded.",
            "MP3/WAV 使用 ID3v2，FLAC/OGG/Opus 使用 Vorbis 注释，M4A 使用 MP4 ilst。未知字段保持不变，音频不会被重新编码。",
        )
    }

    // ---- Actions ----
    pub fn revert(self) -> &'static str {
        self.pick("Revert", "还原")
    }
    pub fn save(self) -> &'static str {
        self.pick("Save changes", "保存更改")
    }

    // ---- Demo metadata ----
    pub fn demo_preview(self) -> &'static str {
        self.pick("Previewing demo metadata", "正在预览示例元数据")
    }

    // ---- Footer defaults ----
    pub fn footer_default_open(self) -> &'static str {
        self.pick("Open or drop an audio file to begin.", "打开或拖入音频文件开始编辑。")
    }
    pub fn footer_default_editor(self) -> &'static str {
        self.pick("Edit the fields, then press Save changes.", "编辑字段后点击“保存更改”。")
    }

    // ---- Settings dialog ----
    pub fn settings(self) -> &'static str {
        self.pick("Settings", "设置")
    }
    pub fn settings_title(self) -> &'static str {
        self.pick("Settings", "设置")
    }
    pub fn done(self) -> &'static str {
        self.pick("Done", "完成")
    }
    pub fn settings_size(self) -> &'static str {
        self.pick("Interface size", "界面尺寸")
    }
    pub fn settings_size_desc(self) -> &'static str {
        self.pick(
            "Adjusts text, spacing and control sizes.",
            "调整文字、间距与控件大小。",
        )
    }
    pub fn size_small(self) -> &'static str {
        self.pick("Small", "小")
    }
    pub fn size_medium(self) -> &'static str {
        self.pick("Medium", "中")
    }
    pub fn size_large(self) -> &'static str {
        self.pick("Large", "大")
    }
    pub fn settings_language(self) -> &'static str {
        self.pick("Language", "语言")
    }
    pub fn settings_language_desc(self) -> &'static str {
        self.pick(
            "Language of labels, buttons and messages, and the script used to convert Chinese metadata from lookups with OpenCC. Follow system uses Simplified Chinese on zh-CN/SG systems, Traditional Chinese on zh-TW/HK/MO systems and English otherwise.",
            "界面标签、按钮和提示信息的语言，同时决定用 OpenCC 将查询到的中文元数据转换为简体或繁体（English 不转换）。“跟随系统”在 zh-CN/SG 系统上使用简体中文，在 zh-TW/HK/MO 系统上使用繁体中文，其他系统使用英文。",
        )
    }
    pub fn language_system(self) -> &'static str {
        self.pick("Follow system", "跟随系统")
    }
    pub fn language_english(self) -> &'static str {
        "English"
    }
    pub fn language_simplified(self) -> &'static str {
        match self.lang {
            Language::ZhHant => "簡體中文",
            Language::En | Language::Zh => "简体中文",
        }
    }
    pub fn language_traditional(self) -> &'static str {
        match self.lang {
            Language::En | Language::ZhHant => "繁體中文",
            Language::Zh => "繁体中文",
        }
    }
    pub fn settings_appearance(self) -> &'static str {
        self.pick("Appearance", "外观")
    }
    pub fn settings_appearance_desc(self) -> &'static str {
        self.pick(
            "Switch between light and dark mode, or follow the system setting.",
            "在浅色与深色模式之间切换，或跟随系统设置。",
        )
    }
    pub fn settings_theme(self) -> &'static str {
        self.pick("Color theme", "配色主题")
    }
    pub fn settings_theme_desc(self) -> &'static str {
        self.pick(
            "Choose a color theme. Each theme follows the appearance setting above.",
            "选择配色主题，各主题会随上方的外观设置自动切换浅色或深色版本。",
        )
    }
    pub fn theme_name(self, theme: ColorTheme) -> &'static str {
        match theme {
            ColorTheme::Default => self.pick("Default", "默认"),
            ColorTheme::Ayu => "Ayu",
            ColorTheme::Catppuccin => "Catppuccin",
            ColorTheme::Everforest => "Everforest",
            ColorTheme::Flexoki => "Flexoki",
            ColorTheme::Gruvbox => "Gruvbox",
            ColorTheme::Solarized => "Solarized",
        }
    }
    pub fn appearance_system(self) -> &'static str {
        self.pick("Follow system", "跟随系统")
    }
    pub fn appearance_light(self) -> &'static str {
        self.pick("Light", "浅色")
    }
    pub fn appearance_dark(self) -> &'static str {
        self.pick("Dark", "深色")
    }
    pub fn close_settings(self) -> &'static str {
        self.pick("Close settings", "关闭设置")
    }
    pub fn settings_netease(self) -> &'static str {
        self.pick("NetEase Cloud Music", "网易云音乐")
    }
    pub fn settings_netease_desc(self) -> &'static str {
        self.pick(
            "Scan to sign in before searching. AppID and PrivateKey come from TAG_TUNE_NETEASE_APP_ID / TAG_TUNE_NETEASE_PRIVATE_KEY, settings.json (app_id / private_key), or a local .env file; environment variables and settings.json take precedence.",
            "搜索前请先扫码登录。AppID 与 PrivateKey 从环境变量 TAG_TUNE_NETEASE_APP_ID / TAG_TUNE_NETEASE_PRIVATE_KEY、settings.json（app_id / private_key）或本地 .env 文件读取；环境变量和 settings.json 优先。",
        )
    }
    pub fn netease_account_signed_in(self) -> &'static str {
        self.pick("Signed in — ready to search", "已登录——可以搜索")
    }
    pub fn netease_account_signed_out(self) -> &'static str {
        self.pick("Not signed in — scan the QR code to authorize search", "未登录——请扫码授权后搜索")
    }
    pub fn netease_credentials_short(self) -> &'static str {
        self.pick("No NetEase credentials", "未配置凭证")
    }
    pub fn netease_login(self) -> &'static str {
        self.pick("Scan to sign in", "扫码登录")
    }
    pub fn netease_relogin(self) -> &'static str {
        self.pick("Sign in again", "重新登录")
    }
    pub fn netease_logout(self) -> &'static str {
        self.pick("Sign out", "退出登录")
    }
    pub fn netease_login_title(self) -> &'static str {
        self.pick("Sign in to NetEase Cloud Music", "登录网易云音乐")
    }
    pub fn netease_login_desc(self) -> &'static str {
        self.pick(
            "Scan the QR code with the NetEase Cloud Music mobile app and confirm. Search needs a user-authorized session, valid for about 24 hours.",
            "使用网易云音乐手机 App 扫描二维码并确认登录。搜索需要用户授权，登录有效期约 24 小时。",
        )
    }
    pub fn netease_qr_starting(self) -> &'static str {
        self.pick("Creating QR code…", "正在生成二维码…")
    }
    pub fn netease_qr_waiting(self) -> &'static str {
        self.pick("Waiting for scan…", "等待扫码…")
    }
    pub fn netease_qr_scanned(self) -> &'static str {
        self.pick("Scanned — confirm in the app", "已扫码，请在手机上确认")
    }
    pub fn netease_qr_expired(self) -> &'static str {
        self.pick("This QR code has expired.", "二维码已过期。")
    }
    pub fn netease_qr_refresh(self) -> &'static str {
        self.pick("New QR code", "刷新二维码")
    }
    pub fn netease_qr_retry(self) -> &'static str {
        self.pick("Try again", "重试")
    }
    pub fn netease_qr_cancel(self) -> &'static str {
        self.pick("Cancel", "取消")
    }
    pub fn netease_qr_close(self) -> &'static str {
        self.pick("Close NetEase sign-in", "关闭网易云登录")
    }
    pub fn candidates_title(self) -> &'static str {
        self.pick("Choose a match", "选择匹配结果")
    }
    pub fn candidates_hint(self) -> &'static str {
        self.pick(
            "Select an item to fill into the form. Your current fields stay unchanged until you choose.",
            "选择一项以填充到表单；在选择前不会修改当前内容。",
        )
    }
    pub fn candidates_cancel(self) -> &'static str {
        self.pick("Cancel", "取消")
    }
    pub fn candidates_prev(self) -> &'static str {
        self.pick("Previous", "上页")
    }
    pub fn candidates_next(self) -> &'static str {
        self.pick("Next", "下页")
    }
    pub fn candidates_page(self, current: usize, total: usize) -> String {
        match self.lang {
            Language::En => format!("Page {current} of {total}"),
            Language::Zh | Language::ZhHant => {
                self.localized(format!("第 {current} / {total} 页"))
            }
        }
    }
    pub fn candidates_total(self, total: usize) -> String {
        match self.lang {
            Language::En => format!("{total} total"),
            Language::Zh | Language::ZhHant => self.localized(format!("共 {total} 条")),
        }
    }
    pub fn candidates_jump_label(self) -> &'static str {
        self.pick("Go to page", "跳至页码")
    }
    pub fn candidates_jump_placeholder(self) -> &'static str {
        self.pick("Page", "页码")
    }
    pub fn candidates_jump(self) -> &'static str {
        self.pick("Go", "跳转")
    }
    pub fn candidates_close(self) -> &'static str {
        self.pick("Close matches", "关闭候选列表")
    }
    pub fn candidate_resolving(self) -> &'static str {
        self.pick("Fetching the selected match…", "正在获取所选结果…")
    }
    pub fn candidate_cancelled(self) -> &'static str {
        self.pick("Selection cancelled — fields unchanged.", "已取消选择，字段未修改。")
    }
    pub fn no_matches(self) -> &'static str {
        self.pick(
            "No matches were found. Check the title and artist and try again.",
            "没有找到匹配结果。请检查歌曲名和歌手后重试。",
        )
    }
    pub fn candidates_ready(self, count: usize) -> String {
        match self.lang {
            Language::En => format!(
                "Found {count} match{} — choose one to fill in.",
                if count == 1 { "" } else { "es" }
            ),
            Language::Zh | Language::ZhHant => {
                self.localized(format!("找到 {count} 个匹配结果，请选择要填充的一项。"))
            }
        }
    }
    pub fn netease_login_success(self) -> &'static str {
        self.pick(
            "Signed in to NetEase Cloud Music. You can search now.",
            "网易云音乐登录成功，现在可以搜索了。",
        )
    }
    pub fn netease_logged_out(self) -> &'static str {
        self.pick("Signed out of NetEase Cloud Music.", "已退出网易云音乐账号。")
    }
    pub fn netease_credentials_missing(self) -> &'static str {
        self.pick(
            "NetEase credentials are not configured. Set TAG_TUNE_NETEASE_APP_ID and TAG_TUNE_NETEASE_PRIVATE_KEY, add app_id and private_key to settings.json, or create a .env file.",
            "尚未配置网易云凭证。请设置环境变量 TAG_TUNE_NETEASE_APP_ID 和 TAG_TUNE_NETEASE_PRIVATE_KEY，或在 settings.json 中添加 app_id 和 private_key，或创建 .env 文件。",
        )
    }
    pub fn netease_login_required(self) -> &'static str {
        self.pick(
            "Sign in to NetEase Cloud Music with the QR code before searching.",
            "请先扫码登录网易云音乐账号，再搜索。",
        )
    }

    // ---- Dynamic status messages ----
    pub fn loaded(self, file: &str) -> String {
        match self.lang {
            Language::En => format!("Loaded {file}"),
            Language::Zh | Language::ZhHant => self.localized(format!("已加载 {file}")),
        }
    }
    pub fn saved(self, file: &str) -> String {
        match self.lang {
            Language::En => format!("Saved metadata to {file}"),
            Language::Zh | Language::ZhHant => self.localized(format!("已保存元数据到 {file}")),
        }
    }
    pub fn open_dialog_failed(self, err: &str) -> String {
        match self.lang {
            Language::En => format!("Open dialog failed: {err}"),
            Language::Zh | Language::ZhHant => self.localized(format!("打开文件对话框失败：{err}")),
        }
    }
    pub fn cover_dialog_failed(self, err: &str) -> String {
        match self.lang {
            Language::En => format!("Cover dialog failed: {err}"),
            Language::Zh | Language::ZhHant => {
                self.localized(format!("选择封面对话框失败：{err}"))
            }
        }
    }
    pub fn unsupported_drop(self) -> String {
        match self.lang {
            Language::En => "That file is not a supported audio file. Drop an MP3, FLAC, OGG, Opus, M4A or WAV file.".to_string(),
            Language::Zh | Language::ZhHant => self.localized(
                "该文件不是受支持的音频格式。请拖入 MP3、FLAC、OGG、Opus、M4A 或 WAV 文件。".to_string(),
            ),
        }
    }
    pub fn cover_ready(self) -> String {
        match self.lang {
            Language::En => "New cover ready — press Save changes to embed it.".to_string(),
            Language::Zh | Language::ZhHant => {
                self.localized("新封面已就绪——点击“保存更改”写入文件。".to_string())
            }
        }
    }
    pub fn cover_marked_removed(self) -> String {
        match self.lang {
            Language::En => "Cover marked for removal — press Save changes to apply.".to_string(),
            Language::Zh | Language::ZhHant => {
                self.localized("封面已标记为移除——点击“保存更改”生效。".to_string())
            }
        }
    }
    pub fn cover_decode_error(self) -> String {
        match self.lang {
            Language::En => "That image could not be decoded for preview. Choose a PNG, JPEG, GIF or BMP image.".to_string(),
            Language::Zh | Language::ZhHant => self.localized(
                "该图片无法解码预览，请选择 PNG、JPEG、GIF 或 BMP 图片。".to_string(),
            ),
        }
    }
    pub fn reverted(self) -> String {
        match self.lang {
            Language::En => "Reverted to the saved tags".to_string(),
            Language::Zh | Language::ZhHant => {
                self.localized("已还原为上次保存的标签".to_string())
            }
        }
    }
    pub fn lookup_needs_file(self, source: LookupSource) -> String {
        match source {
            LookupSource::MusicBrainz => match self.lang {
                Language::En => "Open an audio file before searching MusicBrainz.".to_string(),
                Language::Zh | Language::ZhHant => {
                    self.localized("请先打开音频文件，再搜索 MusicBrainz。".to_string())
                }
            },
            LookupSource::Netease => match self.lang {
                Language::En => {
                    "Open an audio file before searching NetEase Cloud Music.".to_string()
                }
                Language::Zh | Language::ZhHant => {
                    self.localized("请先打开音频文件，再搜索网易云音乐。".to_string())
                }
            },
        }
    }
    pub fn lookup_missing_fields(self, source: LookupSource, title_missing: bool, artist_missing: bool) -> String {
        let missing = match self.lang {
            Language::En => match (title_missing, artist_missing) {
                (true, true) => "song title and artist",
                (true, false) => "song title",
                _ => "artist",
            },
            Language::Zh | Language::ZhHant => match (title_missing, artist_missing) {
                (true, true) => "歌曲名和歌手",
                (true, false) => "歌曲名",
                _ => "歌手",
            },
        };
        let source_name = match (self.lang, source) {
            (Language::En, LookupSource::MusicBrainz) => "MusicBrainz",
            (Language::En, LookupSource::Netease) => "NetEase Cloud Music",
            (Language::Zh | Language::ZhHant, LookupSource::MusicBrainz) => "MusicBrainz",
            (Language::Zh | Language::ZhHant, LookupSource::Netease) => "网易云音乐",
        };
        match self.lang {
            Language::En => format!(
                "This file has no {missing}. Type it into the field(s) below, then search {source_name} again."
            ),
            Language::Zh | Language::ZhHant => self.localized(format!(
                "当前文件缺少{missing}。请在下方输入后重新搜索{source_name}。"
            )),
        }
    }
    pub fn searching(self, source: LookupSource, title: &str, artist: &str) -> String {
        match (self.lang, source) {
            (Language::En, LookupSource::MusicBrainz) => {
                format!("Searching MusicBrainz for “{title}” by {artist}…")
            }
            (Language::Zh | Language::ZhHant, LookupSource::MusicBrainz) => {
                self.localized(format!("正在 MusicBrainz 搜索“{title}” - {artist}…"))
            }
            (Language::En, LookupSource::Netease) => {
                format!("Searching NetEase Cloud Music for “{title}” by {artist}…")
            }
            (Language::Zh | Language::ZhHant, LookupSource::Netease) => {
                self.localized(format!("正在网易云音乐搜索“{title}” - {artist}…"))
            }
        }
    }
    pub fn filled(
        self,
        title: &str,
        artist: &str,
        album: &str,
        score: u32,
        cover: CoverOutcome<'_>,
    ) -> String {
        let cover_note = match self.lang {
            Language::En => match cover {
                CoverOutcome::Added => "Cover art added. ".to_string(),
                CoverOutcome::DecodeFailed => {
                    "Cover art could not be decoded; existing cover kept. ".to_string()
                }
                CoverOutcome::Error(err) => format!("Cover not updated: {err} "),
                CoverOutcome::NoneFound => {
                    "No cover art found on Cover Art Archive. ".to_string()
                }
            },
            Language::Zh | Language::ZhHant => {
                let note = match cover {
                    CoverOutcome::Added => "已添加封面。".to_string(),
                    CoverOutcome::DecodeFailed => "封面无法解码，已保留原封面。".to_string(),
                    CoverOutcome::Error(err) => format!("封面未更新：{err} "),
                    CoverOutcome::NoneFound => "Cover Art Archive 上没有找到封面。".to_string(),
                };
                self.localized(note)
            }
        };
        match self.lang {
            Language::En => {
                let mut message = format!("Filled from MusicBrainz: “{title}” by {artist}");
                if !album.is_empty() {
                    message.push_str(&format!(" — album “{album}”"));
                }
                message.push_str(&format!(" ({score}% match). {cover_note}"));
                message.push_str("Review the fields, then press Save changes.");
                message
            }
            Language::Zh | Language::ZhHant => {
                let mut message = format!("已从 MusicBrainz 填充：“{title}” - {artist}");
                if !album.is_empty() {
                    message.push_str(&format!("，专辑《{album}》"));
                }
                message.push_str(&format!("（匹配度 {score}%）。{cover_note}"));
                message.push_str("请检查字段后点击“保存更改”。");
                self.localized(message)
            }
        }
    }

    /// Status message after filling fields from a NetEase Cloud Music search result.
    pub fn filled_netease(
        self,
        title: &str,
        artist: &str,
        album: &str,
        cover: CoverOutcome<'_>,
    ) -> String {
        let cover_note = match self.lang {
            Language::En => match cover {
                CoverOutcome::Added => "Cover art added. ".to_string(),
                CoverOutcome::DecodeFailed => {
                    "Cover art could not be decoded; existing cover kept. ".to_string()
                }
                CoverOutcome::Error(err) => format!("Cover not updated: {err} "),
                CoverOutcome::NoneFound => "No cover art found on NetEase Cloud Music. ".to_string(),
            },
            Language::Zh | Language::ZhHant => {
                let note = match cover {
                    CoverOutcome::Added => "已添加封面。".to_string(),
                    CoverOutcome::DecodeFailed => "封面无法解码，已保留原封面。".to_string(),
                    CoverOutcome::Error(err) => format!("封面未更新：{err} "),
                    CoverOutcome::NoneFound => "网易云音乐没有提供封面。".to_string(),
                };
                self.localized(note)
            }
        };
        match self.lang {
            Language::En => {
                let mut message = format!("Filled from NetEase Cloud Music: “{title}” by {artist}");
                if !album.is_empty() {
                    message.push_str(&format!(" — album “{album}”"));
                }
                message.push_str(&format!(". {cover_note}"));
                message.push_str("Review the fields, then press Save changes.");
                message
            }
            Language::Zh | Language::ZhHant => {
                let mut message = format!("已从网易云音乐填充：“{title}” - {artist}");
                if !album.is_empty() {
                    message.push_str(&format!("，专辑《{album}》"));
                }
                message.push_str(&format!("。{cover_note}"));
                message.push_str("请检查字段后点击“保存更改”。");
                self.localized(message)
            }
        }
    }

    /// Localized error text for a NetEase request failure.
    pub fn netease_error(self, err: &NeteaseError) -> String {
        match err {
            NeteaseError::LoginRequired => self.netease_login_required().to_string(),
            NeteaseError::NotAuthorized(detail) => match self.lang {
                Language::En => format!("This NetEase app is not authorized for the search API: {detail}"),
                Language::Zh | Language::ZhHant => {
                    self.localized(format!("当前网易云应用未获搜索接口授权：{detail}"))
                }
            },
            NeteaseError::Api { code, message } => match self.lang {
                Language::En => format!("NetEase API error ({code}): {message}"),
                Language::Zh | Language::ZhHant => {
                    self.localized(format!("网易云接口错误（{code}）：{message}"))
                }
            },
            NeteaseError::InvalidConfig(detail) => match self.lang {
                Language::En => detail.clone(),
                Language::Zh | Language::ZhHant => {
                    self.localized(format!("网易云配置有误：{detail}"))
                }
            },
            NeteaseError::InvalidResponse(detail) => match self.lang {
                Language::En => format!("Unexpected NetEase response: {detail}"),
                Language::Zh | Language::ZhHant => {
                    self.localized(format!("网易云返回了无法解析的数据：{detail}"))
                }
            },
            NeteaseError::Network(detail) => match self.lang {
                Language::En => format!("Network error contacting NetEase: {detail}"),
                Language::Zh | Language::ZhHant => {
                    self.localized(format!("连接网易云失败：{detail}"))
                }
            },
            NeteaseError::NoMatch(detail) => match self.lang {
                Language::En => detail.clone(),
                Language::Zh | Language::ZhHant => self.localized(
                    "网易云音乐没有找到匹配的歌曲，请检查歌曲名和歌手后重试。".to_string(),
                ),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_and_chinese_strings_differ() {
        let en = Language::En.texts();
        let zh = Language::Zh.texts();
        assert_eq!(en.settings(), "Settings");
        assert_eq!(zh.settings(), "设置");
        assert_eq!(zh.title(), "歌曲名");
        assert_eq!(zh.save(), "保存更改");
        assert_eq!(en.language_simplified(), "简体中文");
        assert_eq!(zh.language_simplified(), "简体中文");
        assert_eq!(zh.language_traditional(), "繁体中文");
        assert_eq!(en.language_traditional(), "繁體中文");
        assert_eq!(zh.loaded("a.flac"), "已加载 a.flac");
        assert_eq!(en.saved("a.flac"), "Saved metadata to a.flac");
        assert_ne!(en.mb_hint(), zh.mb_hint());
        let filled_zh = zh.filled("乌鸦", "许嵩", "呼吸之野", 100, CoverOutcome::Added);
        assert!(filled_zh.contains("已从 MusicBrainz 填充"), "{filled_zh}");
        assert!(filled_zh.contains("呼吸之野"), "{filled_zh}");
        assert!(filled_zh.contains("已添加封面"), "{filled_zh}");
        let filled_en = en.filled("乌鸦", "许嵩", "", 90, CoverOutcome::NoneFound);
        assert!(filled_en.contains("90% match"), "{filled_en}");
        assert!(filled_en.contains("No cover art found"), "{filled_en}");
    }

    #[test]
    fn netease_and_source_strings_are_localized() {
        let en = Language::En.texts();
        let zh = Language::Zh.texts();

        let filled_zh = zh.filled_netease("乌鸦", "许嵩", "呼吸之野", CoverOutcome::Added);
        assert!(filled_zh.contains("已从网易云音乐填充"), "{filled_zh}");
        assert!(filled_zh.contains("呼吸之野"), "{filled_zh}");
        assert!(filled_zh.contains("已添加封面"), "{filled_zh}");
        let filled_en = en.filled_netease("乌鸦", "许嵩", "", CoverOutcome::NoneFound);
        assert!(filled_en.contains("Filled from NetEase Cloud Music"), "{filled_en}");
        assert!(filled_en.contains("No cover art found on NetEase Cloud Music"), "{filled_en}");
        assert!(!filled_en.contains("% match"), "{filled_en}");

        assert_ne!(en.ne_title(), zh.ne_title());
        assert_ne!(en.ne_hint(), zh.ne_hint());
        assert_ne!(en.ne_search(), zh.ne_search());
        assert_ne!(en.settings_netease_desc(), zh.settings_netease_desc());
        assert_ne!(en.netease_login_desc(), zh.netease_login_desc());
        assert_ne!(en.netease_credentials_missing(), zh.netease_credentials_missing());
        assert_ne!(en.netease_login_required(), zh.netease_login_required());
        assert_eq!(en.source_musicbrainz(), "MusicBrainz");
        assert_eq!(zh.source_netease(), "网易云");
        assert_eq!(en.candidates_title(), "Choose a match");
        assert_eq!(zh.candidates_title(), "选择匹配结果");
        assert_eq!(en.candidates_prev(), "Previous");
        assert_eq!(zh.candidates_prev(), "上页");
        assert_eq!(en.candidates_next(), "Next");
        assert_eq!(zh.candidates_next(), "下页");
        assert_eq!(en.candidates_page(1, 2), "Page 1 of 2");
        assert_eq!(zh.candidates_page(1, 2), "第 1 / 2 页");
        assert_eq!(en.candidates_total(321), "321 total");
        assert_eq!(zh.candidates_total(321), "共 321 条");
        assert_eq!(en.candidates_jump_label(), "Go to page");
        assert_eq!(zh.candidates_jump_label(), "跳至页码");
        assert_eq!(zh.candidates_jump_placeholder(), "页码");
        assert_eq!(en.candidates_jump(), "Go");
        assert_eq!(zh.candidates_jump(), "跳转");
        assert!(en.ne_hint().contains("song title"), "{}", en.ne_hint());
        assert!(zh.ne_hint().contains("歌曲名"), "{}", zh.ne_hint());
        assert_eq!(en.settings_theme(), "Color theme");
        assert_eq!(zh.settings_theme(), "配色主题");
        assert_ne!(en.settings_theme_desc(), zh.settings_theme_desc());
        assert_eq!(en.theme_name(ColorTheme::Default), "Default");
        assert_eq!(zh.theme_name(ColorTheme::Default), "默认");
        assert_eq!(en.theme_name(ColorTheme::Gruvbox), "Gruvbox");
        assert_eq!(zh.theme_name(ColorTheme::Solarized), "Solarized");
        assert_eq!(en.candidates_ready(1), "Found 1 match — choose one to fill in.");
        assert_eq!(en.candidates_ready(2), "Found 2 matches — choose one to fill in.");
        assert!(zh.candidates_ready(3).contains("3 个匹配结果"));
        assert_ne!(en.candidates_hint(), zh.candidates_hint());
        assert_ne!(en.candidate_cancelled(), zh.candidate_cancelled());
        assert_ne!(en.candidate_resolving(), zh.candidate_resolving());
        assert_ne!(en.no_matches(), zh.no_matches());
        assert_eq!(en.language_system(), "Follow system");
        assert_eq!(zh.language_system(), "跟随系统");
        assert_eq!(en.appearance_system(), "Follow system");
        assert_eq!(zh.appearance_system(), "跟随系统");
        assert_ne!(en.settings_language_desc(), zh.settings_language_desc());
        assert_ne!(en.settings_appearance_desc(), zh.settings_appearance_desc());
        assert!(en.netease_credentials_missing().contains("TAG_TUNE_NETEASE_APP_ID"));
        assert!(zh.netease_credentials_missing().contains("settings.json"));
        assert!(en.settings_netease_desc().contains("TAG_TUNE_NETEASE_PRIVATE_KEY"));
        assert!(zh.settings_netease_desc().contains("TAG_TUNE_NETEASE_PRIVATE_KEY"));
        assert_eq!(
            LanguagePreference::System
                .resolve_for_locale(Some("zh-CN"))
                .texts()
                .settings(),
            "设置"
        );
        assert_eq!(
            LanguagePreference::System
                .resolve_for_locale(Some("en-US"))
                .texts()
                .settings(),
            "Settings"
        );
        assert_eq!(LanguagePreference::En.texts().settings(), "Settings");
        assert_eq!(LanguagePreference::Zh.texts().settings(), "设置");
        assert_eq!(
            LanguagePreference::System
                .resolve_for_locale(Some("zh-TW"))
                .texts()
                .settings(),
            "設置"
        );
        assert_eq!(
            LanguagePreference::System
                .resolve_for_locale(Some("zh-HK"))
                .texts()
                .settings(),
            "設置"
        );
        assert_eq!(LanguagePreference::ZhHant.texts().settings(), "設置");

        // Traditional Chinese is localized through the OpenCC ruleset.
        let hant = Language::ZhHant.texts();
        assert_eq!(hant.title(), "歌曲名");
        assert_eq!(hant.language_system(), "跟隨系統");
        assert_eq!(hant.language_simplified(), "簡體中文");
        assert_eq!(hant.language_traditional(), "繁體中文");
        assert_eq!(hant.loaded("a.flac"), "已加載 a.flac");
        assert_eq!(hant.candidates_total(321), "共 321 條");
        assert_eq!(hant.candidates_page(1, 2), "第 1 / 2 頁");
        assert_eq!(hant.candidates_jump_label(), "跳至頁碼");
        assert_eq!(hant.candidates_jump_placeholder(), "頁碼");
        assert_eq!(hant.candidates_jump(), "跳轉");
        let filled_hant = hant.filled("烏鴉", "許嵩", "呼吸之野", 100, CoverOutcome::Added);
        assert!(filled_hant.contains("已從 MusicBrainz 填充"), "{filled_hant}");
        assert!(filled_hant.contains("已添加封面"), "{filled_hant}");
        let netease_hant = hant.filled_netease("烏鴉", "許嵩", "呼吸之野", CoverOutcome::Added);
        assert!(netease_hant.contains("已從網易雲音樂填充"), "{netease_hant}");
        let login_hant = hant.netease_error(&NeteaseError::LoginRequired);
        assert!(login_hant.contains("掃碼") && login_hant.contains("網易雲音樂"), "{login_hant}");

        assert!(en.lookup_needs_file(LookupSource::Netease).contains("NetEase Cloud Music"));
        assert!(zh.lookup_needs_file(LookupSource::Netease).contains("网易云音乐"));
        assert!(en.lookup_missing_fields(LookupSource::Netease, true, true).contains("NetEase Cloud Music"));
        assert!(zh.lookup_missing_fields(LookupSource::Netease, false, true).contains("歌手"));
        assert!(en.searching(LookupSource::Netease, "乌鸦", "许嵩").contains("NetEase Cloud Music"));
        assert!(zh.searching(LookupSource::Netease, "乌鸦", "许嵩").contains("网易云音乐"));

        let api = NeteaseError::Api { code: 1402, message: "非法sign参数".into() };
        assert!(en.netease_error(&api).contains("(1402)"));
        assert!(zh.netease_error(&api).contains("网易云接口错误"));
        assert!(zh.netease_error(&NeteaseError::LoginRequired).contains("扫码登录"));
        assert!(en.netease_error(&NeteaseError::NotAuthorized("denied".into())).contains("not authorized"));
        assert!(zh.netease_error(&NeteaseError::NoMatch("x".into())).contains("没有找到匹配的歌曲"));
        assert!(en.netease_error(&NeteaseError::InvalidConfig("bad key".into())).contains("bad key"));
    }
}
