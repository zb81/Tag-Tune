//! English / Simplified Chinese / Traditional Chinese strings for the interface.
//!
//! Traditional Chinese interface text uses the same OpenCC ruleset as metadata conversion, so
//! the two stay consistent without duplicating every UI string.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use crate::auth::{AuthStatus, QrStatus};
#[cfg(test)]
use crate::lrclib::LrclibError;
#[cfg(test)]
use crate::netease::NeteaseError;
use crate::settings::{ColorTheme, Language, LanguagePreference};
use crate::sources::{SourceError, SourceErrorKind, SourceId};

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
    pub fn open_folder(self) -> &'static str {
        self.pick("Open folder", "打开文件夹")
    }
    pub fn open_folder_tooltip(self) -> &'static str {
        self.pick(
            "Choose a folder and list its songs",
            "选择文件夹并列出其中的歌曲",
        )
    }

    // ---- Empty state ----
    pub fn empty_title(self) -> &'static str {
        self.pick(
            "Drop an audio file or folder to edit tags",
            "拖入音频文件或文件夹以编辑标签",
        )
    }
    pub fn empty_hint(self) -> &'static str {
        self.pick(
            "or drag and drop files and folders anywhere in this window",
            "或将音频文件或文件夹拖放到窗口任意位置",
        )
    }

    // ---- Song list (left sidebar) ----
    pub fn playlist_title(self) -> &'static str {
        self.pick("Songs", "歌曲列表")
    }
    pub fn playlist_count(self, count: usize) -> String {
        match self.lang {
            Language::En => {
                if count == 1 {
                    "1 song".to_string()
                } else {
                    format!("{count} songs")
                }
            }
            Language::Zh | Language::ZhHant => self.localized(format!("{count} 首歌曲")),
        }
    }
    pub fn folder_scanning(self) -> &'static str {
        self.pick("Scanning folder…", "正在扫描文件夹…")
    }
    pub fn playlist_search_placeholder(self) -> &'static str {
        self.pick("Search title, artist or file…", "搜索歌曲名、歌手或文件名…")
    }
    pub fn playlist_search_label(self) -> &'static str {
        self.pick("Search songs", "搜索歌曲")
    }
    pub fn playlist_clear_search(self) -> &'static str {
        self.pick("Clear search", "清除搜索")
    }
    pub fn filter_no_cover(self) -> &'static str {
        self.pick("No cover", "无封面")
    }
    pub fn filter_no_cover_tooltip(self) -> &'static str {
        self.pick(
            "Show songs without embedded cover art",
            "只显示没有内嵌封面的歌曲",
        )
    }
    pub fn filter_no_lyrics(self) -> &'static str {
        self.pick("No lyrics", "无歌词")
    }
    pub fn filter_no_lyrics_tooltip(self) -> &'static str {
        self.pick(
            "Show songs without a lyric file of the same name next to the audio file (.lrc or .txt)",
            "只显示没有同名歌词文件的歌曲（歌词文件与音频同级，扩展名为 .lrc 或 .txt）",
        )
    }
    pub fn playlist_empty(self) -> &'static str {
        self.pick("No songs loaded", "尚未加载歌曲")
    }
    pub fn playlist_no_results(self) -> &'static str {
        self.pick(
            "No songs match the current search or filters.",
            "没有符合搜索或筛选条件的歌曲。",
        )
    }
    /// Count shown in the song list header while a search query or filter is active.
    pub fn playlist_filtered_count(self, shown: usize, total: usize) -> String {
        match self.lang {
            Language::En => format!("{shown} of {total} songs"),
            Language::Zh | Language::ZhHant => {
                self.localized(format!("显示 {shown} / {total} 首歌曲"))
            }
        }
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
    #[cfg(test)]
    pub fn source_musicbrainz(self) -> &'static str {
        "MusicBrainz"
    }
    #[cfg(test)]
    pub fn source_netease(self) -> &'static str {
        self.pick("NetEase", "网易云")
    }
    #[cfg(test)]
    pub fn source_lrclib(self) -> &'static str {
        "LRCLIB"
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
        self.pick(
            "Open or drop an audio file or folder to begin.",
            "打开或拖入音频文件或文件夹开始编辑。",
        )
    }
    pub fn footer_default_editor(self) -> &'static str {
        self.pick(
            "Edit the fields, then press Save changes.",
            "编辑字段后点击“保存更改”。",
        )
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
    pub fn settings_theme(self) -> &'static str {
        self.pick("Color theme", "配色主题")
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
    pub fn netease_account_signed_in(self) -> &'static str {
        self.pick("Signed in — ready to search", "已登录——可以搜索")
    }
    pub fn netease_account_signed_out(self) -> &'static str {
        self.pick(
            "Not signed in — scan the QR code to authorize search",
            "未登录——请扫码授权后搜索",
        )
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
            Language::Zh | Language::ZhHant => self.localized(format!("第 {current} / {total} 页")),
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
        self.pick(
            "Selection cancelled — fields unchanged.",
            "已取消选择，字段未修改。",
        )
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
    // ---- Generic source registry labels ----
    pub fn source_short_name(self, source: &SourceId) -> String {
        match source.as_str() {
            "musicbrainz" => "MusicBrainz".to_string(),
            "netease" => self.pick("NetEase", "网易云").to_string(),
            "lrclib" => "LRCLIB".to_string(),
            other => other.to_string(),
        }
    }

    pub fn source_name(self, source: &SourceId) -> String {
        match source.as_str() {
            "musicbrainz" => "MusicBrainz".to_string(),
            "netease" => self.pick("NetEase Cloud Music", "网易云音乐").to_string(),
            "lrclib" => "LRCLIB".to_string(),
            other => other.to_string(),
        }
    }

    pub fn source_metadata_title(self, source: &SourceId) -> String {
        match source.as_str() {
            "musicbrainz" => self.mb_title().to_string(),
            "netease" => self.ne_title().to_string(),
            _ => self.localized(format!("Auto-fill from {}", self.source_name(source))),
        }
    }

    pub fn source_metadata_hint(self, source: &SourceId) -> String {
        match source.as_str() {
            "musicbrainz" => self.mb_hint().to_string(),
            "netease" => self.ne_hint().to_string(),
            _ => self.source_name(source),
        }
    }

    pub fn source_metadata_search_label(self, source: &SourceId, pending: bool) -> String {
        match source.as_str() {
            "musicbrainz" => if pending {
                self.mb_searching()
            } else {
                self.mb_search()
            }
            .to_string(),
            "netease" => if pending {
                self.ne_searching()
            } else {
                self.ne_search()
            }
            .to_string(),
            _ => {
                if pending {
                    self.localized(format!("Searching {}…", self.source_name(source)))
                } else {
                    self.localized(format!("Search {}", self.source_name(source)))
                }
            }
        }
    }

    pub fn source_lyrics_title(self, source: &SourceId) -> String {
        match source.as_str() {
            "lrclib" => self.lyrics_lrclib_title().to_string(),
            "netease" => self.lyrics_netease_title().to_string(),
            _ => self.localized(format!("Lyrics from {}", self.source_name(source))),
        }
    }

    pub fn source_lyrics_hint(self, source: &SourceId) -> String {
        match source.as_str() {
            "lrclib" => self.lyrics_lrclib_hint().to_string(),
            "netease" => self.lyrics_netease_hint().to_string(),
            _ => self.source_name(source),
        }
    }

    pub fn auth_status_label(self, source: &SourceId, status: &AuthStatus) -> String {
        match status {
            AuthStatus::NotRequired => String::new(),
            AuthStatus::MissingConfig => match source.as_str() {
                "netease" => self.netease_credentials_short().to_string(),
                _ => self.localized(format!("{} not configured", self.source_name(source))),
            },
            AuthStatus::Ready => match source.as_str() {
                "netease" => self.netease_signed_in_short().to_string(),
                _ => self.localized(format!("{} signed in", self.source_name(source))),
            },
            AuthStatus::NeedsLogin => match source.as_str() {
                "netease" => self.netease_signed_out_short().to_string(),
                _ => self.localized(format!("{} not signed in", self.source_name(source))),
            },
            AuthStatus::Failed { kind } => {
                self.source_error(&SourceError::new(source.clone(), kind.clone()))
            }
        }
    }

    pub fn auth_action_label(self, source: &SourceId, ready: bool) -> String {
        if source.as_str() == "netease" {
            return if ready {
                self.netease_relogin()
            } else {
                self.netease_login()
            }
            .to_string();
        }
        let name = self.source_name(source);
        match self.lang {
            Language::En => {
                if ready {
                    format!("Sign in again to {name}")
                } else {
                    format!("Sign in to {name}")
                }
            }
            Language::Zh | Language::ZhHant => {
                if ready {
                    self.localized(format!("重新登录{name}"))
                } else {
                    self.localized(format!("登录{name}"))
                }
            }
        }
    }

    pub fn auth_login_success(self, source: &SourceId) -> String {
        if source.as_str() == "netease" {
            return self.netease_login_success().to_string();
        }
        let name = self.source_name(source);
        match self.lang {
            Language::En => format!("Signed in to {name}. You can search now."),
            Language::Zh | Language::ZhHant => {
                self.localized(format!("{name}登录成功，现在可以搜索了。"))
            }
        }
    }

    pub fn auth_logout(self, source: &SourceId) -> String {
        if source.as_str() == "netease" {
            return self.netease_logged_out().to_string();
        }
        let name = self.source_name(source);
        match self.lang {
            Language::En => format!("Signed out of {name}."),
            Language::Zh | Language::ZhHant => self.localized(format!("已退出{name}。")),
        }
    }

    pub fn auth_login_title(self, source: &SourceId) -> String {
        if source.as_str() == "netease" {
            return self.netease_login_title().to_string();
        }
        let name = self.source_name(source);
        match self.lang {
            Language::En => format!("Sign in to {name}"),
            Language::Zh | Language::ZhHant => self.localized(format!("登录{name}")),
        }
    }

    pub fn auth_login_desc(self, source: &SourceId) -> String {
        if source.as_str() == "netease" {
            return self.netease_login_desc().to_string();
        }
        let name = self.source_name(source);
        match self.lang {
            Language::En => {
                format!("Scan the QR code with the {name} mobile app and confirm to sign in.")
            }
            Language::Zh | Language::ZhHant => {
                self.localized(format!("使用{name}手机 App 扫描二维码并确认登录。"))
            }
        }
    }

    pub fn auth_qr_close(self, source: &SourceId) -> String {
        if source.as_str() == "netease" {
            return self.netease_qr_close().to_string();
        }
        let name = self.source_name(source);
        match self.lang {
            Language::En => format!("Close {name} sign-in"),
            Language::Zh | Language::ZhHant => self.localized(format!("关闭{name}登录")),
        }
    }

    pub fn auth_qr_refresh(self, source: &SourceId) -> String {
        if source.as_str() == "netease" {
            return self.netease_qr_refresh().to_string();
        }
        match self.lang {
            Language::En => "New QR code".to_string(),
            Language::Zh | Language::ZhHant => self.localized("刷新二维码".to_string()),
        }
    }

    pub fn auth_qr_retry(self, source: &SourceId) -> String {
        if source.as_str() == "netease" {
            return self.netease_qr_retry().to_string();
        }
        match self.lang {
            Language::En => "Try again".to_string(),
            Language::Zh | Language::ZhHant => self.localized("重试".to_string()),
        }
    }

    pub fn auth_qr_cancel(self, source: &SourceId) -> String {
        if source.as_str() == "netease" {
            return self.netease_qr_cancel().to_string();
        }
        match self.lang {
            Language::En => "Cancel".to_string(),
            Language::Zh | Language::ZhHant => self.localized("取消".to_string()),
        }
    }

    pub fn qr_status_label(self, status: &QrStatus) -> String {
        match status {
            QrStatus::Starting => self.netease_qr_starting().to_string(),
            QrStatus::Waiting => self.netease_qr_waiting().to_string(),
            QrStatus::Scanned => self.netease_qr_scanned().to_string(),
            QrStatus::Expired => self.netease_qr_expired().to_string(),
            QrStatus::Failed(error) => self.source_error(error),
        }
    }

    pub fn source_error(self, error: &SourceError) -> String {
        let source = self.source_name(&error.source);
        match &error.kind {
            SourceErrorKind::MissingConfig => {
                if error.source.as_str() == "netease" && error.detail.trim().is_empty() {
                    self.netease_credentials_missing().to_string()
                } else if error.detail.trim().is_empty() {
                    self.localized(format!("{source} is not configured."))
                } else if error.source.as_str() == "netease" {
                    match self.lang {
                        Language::En => format!("NetEase configuration error: {}", error.detail),
                        Language::Zh | Language::ZhHant => {
                            self.localized(format!("网易云配置有误：{}", error.detail))
                        }
                    }
                } else {
                    self.localized(format!("{source} is not configured: {}", error.detail))
                }
            }
            SourceErrorKind::LoginRequired => {
                if error.source.as_str() == "netease" {
                    self.netease_login_required().to_string()
                } else {
                    self.localized(format!("Sign in to {source} before searching."))
                }
            }
            SourceErrorKind::NotAuthorized => {
                let detail = if error.detail.is_empty() {
                    "unknown".to_string()
                } else {
                    error.detail.clone()
                };
                match self.lang {
                    Language::En => {
                        format!("This {source} app is not authorized for the API: {detail}")
                    }
                    Language::Zh | Language::ZhHant => {
                        self.localized(format!("当前{source}应用未获接口授权：{detail}"))
                    }
                }
            }
            SourceErrorKind::RateLimited => match self.lang {
                Language::En => {
                    format!("{source} rate limit reached. Wait a moment and try again.")
                }
                Language::Zh | Language::ZhHant => {
                    self.localized(format!("{source} 请求过于频繁，请稍后重试。"))
                }
            },
            SourceErrorKind::Http(code) => match self.lang {
                Language::En => format!("{source} request failed (HTTP {code})."),
                Language::Zh | Language::ZhHant => {
                    self.localized(format!("{source} 请求失败（HTTP {code}）。"))
                }
            },
            SourceErrorKind::Network => match self.lang {
                Language::En => format!("Network error contacting {source}: {}", error.detail),
                Language::Zh | Language::ZhHant => {
                    self.localized(format!("连接{source}失败：{}", error.detail))
                }
            },
            SourceErrorKind::InvalidResponse => match self.lang {
                Language::En => format!("Unexpected {source} response: {}", error.detail),
                Language::Zh | Language::ZhHant => {
                    self.localized(format!("{source} 返回了无法解析的数据：{}", error.detail))
                }
            },
            SourceErrorKind::NoMatch => {
                if error.source.as_str() == "netease" {
                    match self.lang {
                        Language::En => error.detail.clone(),
                        Language::Zh | Language::ZhHant => self.localized(
                            "网易云音乐没有找到匹配的歌曲，请检查歌曲名和歌手后重试。".to_string(),
                        ),
                    }
                } else if error.detail.is_empty() {
                    self.localized(format!("No match found on {source}."))
                } else {
                    error.detail.clone()
                }
            }
            SourceErrorKind::InvalidQuery => {
                if error.detail.is_empty() {
                    self.localized("Check the song title and artist and try again.".to_string())
                } else {
                    error.detail.clone()
                }
            }
            SourceErrorKind::InvalidCandidate => self.localized(format!(
                "The selected {source} match could not be resolved."
            )),
            SourceErrorKind::Unsupported => {
                self.localized(format!("{source} does not support this operation."))
            }
            SourceErrorKind::Other => {
                if error.source.as_str() == "netease" && !error.detail.is_empty() {
                    match self.lang {
                        Language::En => format!("NetEase API error: {}", error.detail),
                        Language::Zh | Language::ZhHant => {
                            self.localized(format!("网易云接口错误：{}", error.detail))
                        }
                    }
                } else if error.detail.is_empty() {
                    source
                } else {
                    self.localized(format!("{source}: {}", error.detail))
                }
            }
        }
    }

    // ---- Lyrics lookup (NetEase Cloud Music / LRCLIB) ----
    pub fn lyrics_netease_title(self) -> &'static str {
        self.pick("Lyrics from NetEase Cloud Music", "从网易云音乐查询歌词")
    }
    pub fn lyrics_netease_hint(self) -> &'static str {
        self.pick(
            "Searches NetEase Cloud Music by song title and artist (requires QR sign-in); downloads are saved as <song name>.lrc next to the audio file.",
            "使用歌曲名和歌手在网易云音乐搜索歌词（需先扫码登录）；下载后以 <歌曲文件名>.lrc 保存到音频文件所在目录。",
        )
    }
    pub fn lyrics_lrclib_title(self) -> &'static str {
        self.pick("Lyrics from LRCLIB", "从 LRCLIB 查询歌词")
    }
    pub fn lyrics_lrclib_hint(self) -> &'static str {
        self.pick(
            "Searches LRCLIB by song title and artist; downloads are saved as <song name>.lrc next to the audio file.",
            "使用歌曲名和歌手在 LRCLIB 搜索歌词；下载后以 <歌曲文件名>.lrc 保存到音频文件所在目录。",
        )
    }
    pub fn lyrics_search(self) -> &'static str {
        self.pick("Search lyrics", "搜索歌词")
    }
    pub fn lyrics_searching(self) -> &'static str {
        self.pick("Searching lyrics…", "正在搜索歌词…")
    }
    pub fn lyrics_popup_title(self) -> &'static str {
        self.pick("Choose lyrics", "选择歌词")
    }
    pub fn lyrics_popup_hint(self) -> &'static str {
        self.pick(
            "Preview a candidate or click Download to save its lyrics as a same-named .lrc file next to the song.",
            "可预览候选歌词；点击【下载】将其保存为与歌曲同名的 .lrc 文件并放到歌曲所在目录。",
        )
    }
    pub fn lyrics_preview(self) -> &'static str {
        self.pick("Preview", "预览")
    }
    pub fn lyrics_hide_preview(self) -> &'static str {
        self.pick("Hide preview", "收起预览")
    }
    pub fn lyrics_download(self) -> &'static str {
        self.pick("Download", "下载")
    }
    pub fn lyrics_close(self) -> &'static str {
        self.pick("Close lyrics", "关闭歌词")
    }
    pub fn lyrics_cancel(self) -> &'static str {
        self.pick("Cancel", "取消")
    }
    pub fn lyrics_synced_badge(self) -> &'static str {
        self.pick("Synced", "逐行")
    }
    pub fn lyrics_plain_badge(self) -> &'static str {
        self.pick("Plain", "纯文本")
    }
    pub fn lyrics_instrumental_badge(self) -> &'static str {
        self.pick("Instrumental", "纯音乐")
    }
    pub fn lyrics_no_lyrics_badge(self) -> &'static str {
        self.pick("No lyrics", "无歌词")
    }
    pub fn lyrics_preview_label(self) -> &'static str {
        self.pick("Lyrics preview", "歌词预览")
    }
    pub fn lyrics_match_album(self) -> &'static str {
        self.pick("Album match", "专辑匹配")
    }
    pub fn lyrics_match_duration(self) -> &'static str {
        self.pick("Duration match", "时长匹配")
    }
    pub fn lyrics_needs_file(self) -> &'static str {
        self.pick(
            "Open an audio file before searching lyrics.",
            "请先打开音频文件，再搜索歌词。",
        )
    }
    pub fn lyrics_missing_title(self) -> &'static str {
        self.pick(
            "Enter a song title before searching lyrics.",
            "请先填写歌曲名，再搜索歌词。",
        )
    }
    pub fn lyrics_searching_for(self, title: &str, artist: &str) -> String {
        let artist = artist.trim();
        match self.lang {
            Language::En => {
                if artist.is_empty() {
                    format!("Searching lyrics for “{title}”…")
                } else {
                    format!("Searching lyrics for “{title}” by {artist}…")
                }
            }
            Language::Zh | Language::ZhHant => {
                if artist.is_empty() {
                    self.localized(format!("正在搜索“{title}”的歌词…"))
                } else {
                    self.localized(format!("正在搜索“{title}” - {artist} 的歌词…"))
                }
            }
        }
    }
    #[cfg(test)]
    pub fn lyrics_found(self, count: usize) -> String {
        match self.lang {
            Language::En => format!(
                "Found {count} lyric result{} — preview or download one.",
                if count == 1 { "" } else { "s" }
            ),
            Language::Zh | Language::ZhHant => {
                self.localized(format!("找到 {count} 个歌词结果，可预览或下载。"))
            }
        }
    }
    pub fn lyrics_found_source(self, source: &SourceId, count: usize) -> String {
        if source.as_str() == "netease" {
            return self.lyrics_found_netease(count);
        }
        let name = self.source_name(source);
        match self.lang {
            Language::En => format!(
                "Found {count} lyric result{} from {name} — preview or download one.",
                if count == 1 { "" } else { "s" }
            ),
            Language::Zh | Language::ZhHant => {
                self.localized(format!("从{name}找到 {count} 个歌词结果，可预览或下载。"))
            }
        }
    }

    pub fn lyrics_found_netease(self, count: usize) -> String {
        match self.lang {
            Language::En => format!(
                "Found {count} lyric result{} on NetEase Cloud Music — preview or download one.",
                if count == 1 { "" } else { "s" }
            ),
            Language::Zh | Language::ZhHant => self.localized(format!(
                "已从网易云音乐找到 {count} 个歌词结果，可预览或下载。"
            )),
        }
    }
    pub fn lyrics_source_lrclib(self) -> &'static str {
        "LRCLIB"
    }
    #[cfg(test)]
    pub fn lyrics_source_netease(self) -> &'static str {
        self.pick("NetEase Cloud Music", "网易云音乐")
    }
    pub fn lyrics_no_matches(self) -> &'static str {
        self.pick(
            "No lyrics were found from the selected source. Check the title and artist and try again.",
            "所选歌词来源没有找到歌词，请检查歌曲名和歌手后重试。",
        )
    }
    pub fn lyrics_no_text(self) -> &'static str {
        self.pick(
            "The selected result has no lyrics to download.",
            "所选结果没有可下载的歌词。",
        )
    }
    pub fn lyrics_downloaded(self, path: &str) -> String {
        match self.lang {
            Language::En => format!("Saved lyrics to {path}"),
            Language::Zh | Language::ZhHant => self.localized(format!("歌词已保存到 {path}")),
        }
    }
    pub fn lyrics_save_failed(self, err: &str) -> String {
        match self.lang {
            Language::En => format!("Could not save lyrics: {err}"),
            Language::Zh | Language::ZhHant => self.localized(format!("保存歌词失败：{err}")),
        }
    }
    pub fn lyrics_cancelled(self) -> &'static str {
        self.pick("Lyrics selection cancelled.", "已取消选择歌词。")
    }
    /// Localized error text for an LRCLIB request failure.
    #[cfg(test)]
    pub fn lrclib_error(self, err: &LrclibError) -> String {
        match err {
            LrclibError::EmptyQuery => self.lyrics_missing_title().to_string(),
            LrclibError::Http(code) => match self.lang {
                Language::En => format!("LRCLIB request failed (HTTP {code})."),
                Language::Zh | Language::ZhHant => {
                    self.localized(format!("LRCLIB 请求失败（HTTP {code}）。"))
                }
            },
            LrclibError::Network(detail) => match self.lang {
                Language::En => format!("Network error contacting LRCLIB: {detail}"),
                Language::Zh | Language::ZhHant => {
                    self.localized(format!("连接 LRCLIB 失败：{detail}"))
                }
            },
            LrclibError::InvalidResponse(detail) => match self.lang {
                Language::En => format!("Unexpected LRCLIB response: {detail}"),
                Language::Zh | Language::ZhHant => {
                    self.localized(format!("LRCLIB 返回了无法解析的数据：{detail}"))
                }
            },
        }
    }
    pub fn netease_login_success(self) -> &'static str {
        self.pick(
            "Signed in to NetEase Cloud Music. You can search now.",
            "网易云音乐登录成功，现在可以搜索了。",
        )
    }
    pub fn netease_logged_out(self) -> &'static str {
        self.pick(
            "Signed out of NetEase Cloud Music.",
            "已退出网易云音乐账号。",
        )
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
    pub fn folder_dialog_failed(self, err: &str) -> String {
        match self.lang {
            Language::En => format!("Folder dialog failed: {err}"),
            Language::Zh | Language::ZhHant => {
                self.localized(format!("打开文件夹对话框失败：{err}"))
            }
        }
    }
    /// Status message after a folder was scanned and its songs were added to the list.
    pub fn folder_loaded(self, folder: &str, count: usize) -> String {
        match self.lang {
            Language::En => {
                if count == 1 {
                    format!("Loaded 1 song from {folder}")
                } else {
                    format!("Loaded {count} songs from {folder}")
                }
            }
            Language::Zh | Language::ZhHant => {
                self.localized(format!("已从 {folder} 加载 {count} 首歌曲"))
            }
        }
    }
    /// Status message when a folder contains no supported audio files.
    pub fn folder_empty(self, folder: &str) -> String {
        match self.lang {
            Language::En => format!("No supported audio files found in {folder}"),
            Language::Zh | Language::ZhHant => {
                self.localized(format!("在 {folder} 中没有找到受支持的音频文件"))
            }
        }
    }
    pub fn folder_not_found(self, folder: &str) -> String {
        match self.lang {
            Language::En => format!("Folder not found: {folder}"),
            Language::Zh | Language::ZhHant => self.localized(format!("找不到文件夹：{folder}")),
        }
    }
    pub fn cover_dialog_failed(self, err: &str) -> String {
        match self.lang {
            Language::En => format!("Cover dialog failed: {err}"),
            Language::Zh | Language::ZhHant => self.localized(format!("选择封面对话框失败：{err}")),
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
            Language::En => {
                "That image could not be decoded for preview. Choose a PNG, JPEG, GIF or BMP image."
                    .to_string()
            }
            Language::Zh | Language::ZhHant => self
                .localized("该图片无法解码预览，请选择 PNG、JPEG、GIF 或 BMP 图片。".to_string()),
        }
    }
    pub fn reverted(self) -> String {
        match self.lang {
            Language::En => "Reverted to the saved tags".to_string(),
            Language::Zh | Language::ZhHant => self.localized("已还原为上次保存的标签".to_string()),
        }
    }
    pub fn lookup_needs_file(self, source: &SourceId) -> String {
        let name = self.source_name(source);
        match self.lang {
            Language::En => format!("Open an audio file before searching {name}."),
            Language::Zh | Language::ZhHant => {
                self.localized(format!("请先打开音频文件，再搜索{name}。"))
            }
        }
    }
    pub fn lookup_missing_fields(
        self,
        source: &SourceId,
        title_missing: bool,
        artist_missing: bool,
    ) -> String {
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
        let source_name = self.source_name(source);
        match self.lang {
            Language::En => format!(
                "This file has no {missing}. Type it into the field(s) below, then search {source_name} again."
            ),
            Language::Zh | Language::ZhHant => self.localized(format!(
                "当前文件缺少{missing}。请在下方输入后重新搜索{source_name}。"
            )),
        }
    }
    pub fn searching(self, source: &SourceId, title: &str, artist: &str) -> String {
        let name = self.source_name(source);
        match self.lang {
            Language::En => format!("Searching {name} for “{title}” by {artist}…"),
            Language::Zh | Language::ZhHant => {
                self.localized(format!("正在{name}搜索“{title}” - {artist}…"))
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
                CoverOutcome::NoneFound => "No cover art found on Cover Art Archive. ".to_string(),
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
                CoverOutcome::NoneFound => {
                    "No cover art found on NetEase Cloud Music. ".to_string()
                }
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

    /// Status message after filling fields from any metadata source.
    pub fn filled_source(
        self,
        source: &SourceId,
        title: &str,
        artist: &str,
        album: &str,
        score: u32,
        cover: CoverOutcome<'_>,
    ) -> String {
        match source.as_str() {
            "musicbrainz" => self.filled(title, artist, album, score, cover),
            "netease" => self.filled_netease(title, artist, album, cover),
            _ => {
                let name = self.source_name(source);
                let cover_note = match self.lang {
                    Language::En => match cover {
                        CoverOutcome::Added => "Cover art added. ".to_string(),
                        CoverOutcome::DecodeFailed => {
                            "Cover art could not be decoded; existing cover kept. ".to_string()
                        }
                        CoverOutcome::Error(err) => format!("Cover not updated: {err} "),
                        CoverOutcome::NoneFound => "No cover art found. ".to_string(),
                    },
                    Language::Zh | Language::ZhHant => {
                        let note = match cover {
                            CoverOutcome::Added => "已添加封面。".to_string(),
                            CoverOutcome::DecodeFailed => {
                                "封面无法解码，已保留原封面。".to_string()
                            }
                            CoverOutcome::Error(err) => format!("封面未更新：{err} "),
                            CoverOutcome::NoneFound => "没有找到封面。".to_string(),
                        };
                        self.localized(note)
                    }
                };
                match self.lang {
                    Language::En => {
                        let mut message = format!("Filled from {name}: “{title}” by {artist}");
                        if !album.is_empty() {
                            message.push_str(&format!(" — album “{album}”"));
                        }
                        message.push_str(&format!(". {cover_note}"));
                        message.push_str("Review the fields, then press Save changes.");
                        message
                    }
                    Language::Zh | Language::ZhHant => {
                        let mut message = format!("已从{name}填充：“{title}” - {artist}");
                        if !album.is_empty() {
                            message.push_str(&format!("，专辑《{album}》"));
                        }
                        message.push_str(&format!("。{cover_note}"));
                        message.push_str("请检查字段后点击“保存更改”。");
                        self.localized(message)
                    }
                }
            }
        }
    }

    /// Localized error text for a NetEase request failure.
    #[cfg(test)]
    pub fn netease_error(self, err: &NeteaseError) -> String {
        match err {
            NeteaseError::LoginRequired => self.netease_login_required().to_string(),
            NeteaseError::NotAuthorized(detail) => match self.lang {
                Language::En => {
                    format!("This NetEase app is not authorized for the search API: {detail}")
                }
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
        assert_eq!(en.open_folder(), "Open folder");
        assert_eq!(zh.open_folder(), "打开文件夹");
        assert_eq!(en.playlist_title(), "Songs");
        assert_eq!(zh.playlist_title(), "歌曲列表");
        assert_eq!(en.playlist_count(1), "1 song");
        assert_eq!(en.playlist_count(3), "3 songs");
        assert_eq!(zh.playlist_count(3), "3 首歌曲");
        assert_eq!(en.folder_loaded("Music", 1), "Loaded 1 song from Music");
        assert_eq!(en.folder_loaded("Music", 2), "Loaded 2 songs from Music");
        assert_eq!(zh.folder_loaded("Music", 2), "已从 Music 加载 2 首歌曲");
        assert_ne!(en.folder_empty("Music"), zh.folder_empty("Music"));
        assert_ne!(en.folder_dialog_failed("x"), zh.folder_dialog_failed("x"));
        assert_eq!(en.filter_no_cover(), "No cover");
        assert_eq!(zh.filter_no_cover(), "无封面");
        assert_eq!(en.filter_no_lyrics(), "No lyrics");
        assert_eq!(zh.filter_no_lyrics(), "无歌词");
        assert_eq!(en.playlist_filtered_count(2, 5), "2 of 5 songs");
        assert_eq!(zh.playlist_filtered_count(2, 5), "显示 2 / 5 首歌曲");
        assert_ne!(
            en.playlist_search_placeholder(),
            zh.playlist_search_placeholder()
        );
        assert_ne!(en.playlist_no_results(), zh.playlist_no_results());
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
        assert!(
            filled_en.contains("Filled from NetEase Cloud Music"),
            "{filled_en}"
        );
        assert!(
            filled_en.contains("No cover art found on NetEase Cloud Music"),
            "{filled_en}"
        );
        assert!(!filled_en.contains("% match"), "{filled_en}");

        assert_ne!(en.ne_title(), zh.ne_title());
        assert_ne!(en.ne_hint(), zh.ne_hint());
        assert_ne!(en.ne_search(), zh.ne_search());
        assert_ne!(en.netease_login_desc(), zh.netease_login_desc());
        assert_ne!(
            en.netease_credentials_missing(),
            zh.netease_credentials_missing()
        );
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
        assert_eq!(en.theme_name(ColorTheme::Default), "Default");
        assert_eq!(zh.theme_name(ColorTheme::Default), "默认");
        assert_eq!(en.theme_name(ColorTheme::Gruvbox), "Gruvbox");
        assert_eq!(zh.theme_name(ColorTheme::Solarized), "Solarized");
        assert_eq!(
            en.candidates_ready(1),
            "Found 1 match — choose one to fill in."
        );
        assert_eq!(
            en.candidates_ready(2),
            "Found 2 matches — choose one to fill in."
        );
        assert!(zh.candidates_ready(3).contains("3 个匹配结果"));
        assert_ne!(en.candidates_hint(), zh.candidates_hint());
        assert_ne!(en.candidate_cancelled(), zh.candidate_cancelled());
        assert_ne!(en.candidate_resolving(), zh.candidate_resolving());
        assert_ne!(en.no_matches(), zh.no_matches());
        assert_eq!(en.lyrics_netease_title(), "Lyrics from NetEase Cloud Music");
        assert_eq!(zh.lyrics_netease_title(), "从网易云音乐查询歌词");
        assert!(en.lyrics_netease_hint().contains("NetEase Cloud Music"));
        assert!(zh.lyrics_netease_hint().contains("网易云音乐"));
        assert_eq!(en.lyrics_lrclib_title(), "Lyrics from LRCLIB");
        assert_eq!(zh.lyrics_lrclib_title(), "从 LRCLIB 查询歌词");
        assert!(en.lyrics_lrclib_hint().contains("LRCLIB"));
        assert!(zh.lyrics_lrclib_hint().contains("LRCLIB"));
        assert_eq!(en.source_lrclib(), "LRCLIB");
        assert_eq!(zh.source_lrclib(), "LRCLIB");
        assert_eq!(en.lyrics_download(), "Download");
        assert_eq!(zh.lyrics_download(), "下载");
        assert!(en.lyrics_found_netease(2).contains("NetEase Cloud Music"));
        assert!(zh.lyrics_found_netease(2).contains("网易云音乐"));
        assert_eq!(zh.lyrics_source_netease(), "网易云音乐");
        assert_eq!(
            Language::ZhHant.texts().lyrics_found_netease(1),
            "已從網易雲音樂找到 1 個歌詞結果，可預覽或下載。"
        );
        assert_eq!(en.lyrics_preview(), "Preview");
        assert_eq!(zh.lyrics_preview(), "预览");
        assert_eq!(
            en.lyrics_found(1),
            "Found 1 lyric result — preview or download one."
        );
        assert_eq!(
            en.lyrics_found(2),
            "Found 2 lyric results — preview or download one."
        );
        assert!(zh.lyrics_found(2).contains("2 个歌词结果"));
        assert!(en.lyrics_searching_for("Song", "").contains("“Song”…"));
        assert!(
            en.lyrics_searching_for("Song", "Artist")
                .contains("by Artist")
        );
        assert!(zh.lyrics_searching_for("乌鸦", "许嵩").contains("许嵩"));
        assert!(
            en.lrclib_error(&LrclibError::Http(500))
                .contains("HTTP 500")
        );
        assert!(
            zh.lrclib_error(&LrclibError::Http(500))
                .contains("LRCLIB 请求失败")
        );
        assert!(
            zh.lrclib_error(&LrclibError::Network("x".into()))
                .contains("连接 LRCLIB 失败")
        );
        assert_eq!(Language::ZhHant.texts().lyrics_download(), "下載");
        assert_eq!(Language::ZhHant.texts().lyrics_preview(), "預覽");
        assert_eq!(en.lyrics_match_album(), "Album match");
        assert_eq!(zh.lyrics_match_album(), "专辑匹配");
        assert_eq!(en.lyrics_match_duration(), "Duration match");
        assert_eq!(zh.lyrics_match_duration(), "时长匹配");
        let netease = SourceId::new("netease");
        for status in [
            AuthStatus::MissingConfig,
            AuthStatus::NeedsLogin,
            AuthStatus::Ready,
        ] {
            let en_label = en.auth_status_label(&netease, &status);
            let zh_label = zh.auth_status_label(&netease, &status);
            assert_ne!(en_label, zh_label, "{status:?}");
            assert_eq!(
                Language::ZhHant
                    .texts()
                    .auth_status_label(&netease, &status),
                crate::chinese::to_traditional(&zh_label)
            );
        }
        assert_eq!(en.qr_status_label(&QrStatus::Waiting), "Waiting for scan…");
        assert_eq!(zh.qr_status_label(&QrStatus::Waiting), "等待扫码…");
        assert_eq!(
            Language::ZhHant.texts().qr_status_label(&QrStatus::Expired),
            "二維碼已過期。"
        );
        assert_eq!(en.source_name(&SourceId::new("custom")), "custom");
        let mb = SourceId::new("musicbrainz");
        let network = SourceError::with_detail(mb.clone(), SourceErrorKind::Network, "x");
        assert_eq!(
            en.source_error(&network),
            "Network error contacting MusicBrainz: x"
        );
        assert!(
            !en.source_error(&network)
                .contains("MusicBrainz: Network error")
        );
        assert!(zh.source_error(&network).contains("连接MusicBrainz失败：x"));
        assert!(!zh.source_error(&network).contains("Network error"));
        let no_match = SourceError::new(mb, SourceErrorKind::NoMatch);
        assert_eq!(en.source_error(&no_match), "No match found on MusicBrainz.");
        let custom = SourceId::new("custom");
        let filled_custom = en.filled_source(
            &custom,
            "Song",
            "Artist",
            "Album",
            100,
            CoverOutcome::NoneFound,
        );
        assert!(
            filled_custom.contains("Filled from custom"),
            "{filled_custom}"
        );
        assert!(!filled_custom.contains("NetEase"), "{filled_custom}");
        let filled_zh =
            zh.filled_source(&custom, "Song", "Artist", "Album", 100, CoverOutcome::Added);
        assert!(filled_zh.contains("已从custom填充"), "{filled_zh}");
        assert_eq!(
            en.auth_status_label(&SourceId::new("lrclib"), &AuthStatus::NotRequired),
            ""
        );
        assert_eq!(en.language_system(), "Follow system");
        assert_eq!(zh.language_system(), "跟随系统");
        assert_eq!(en.appearance_system(), "Follow system");
        assert_eq!(zh.appearance_system(), "跟随系统");
        assert!(
            en.netease_credentials_missing()
                .contains("TAG_TUNE_NETEASE_APP_ID")
        );
        assert!(zh.netease_credentials_missing().contains("settings.json"));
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
        assert!(
            filled_hant.contains("已從 MusicBrainz 填充"),
            "{filled_hant}"
        );
        assert!(filled_hant.contains("已添加封面"), "{filled_hant}");
        let netease_hant = hant.filled_netease("烏鴉", "許嵩", "呼吸之野", CoverOutcome::Added);
        assert!(
            netease_hant.contains("已從網易雲音樂填充"),
            "{netease_hant}"
        );
        let login_hant = hant.netease_error(&NeteaseError::LoginRequired);
        assert!(
            login_hant.contains("掃碼") && login_hant.contains("網易雲音樂"),
            "{login_hant}"
        );

        assert!(
            en.lookup_needs_file(&SourceId::new("netease"))
                .contains("NetEase Cloud Music")
        );
        assert!(
            zh.lookup_needs_file(&SourceId::new("netease"))
                .contains("网易云音乐")
        );
        assert!(
            en.lookup_missing_fields(&SourceId::new("netease"), true, true)
                .contains("NetEase Cloud Music")
        );
        assert!(
            zh.lookup_missing_fields(&SourceId::new("netease"), false, true)
                .contains("歌手")
        );
        assert!(
            en.searching(&SourceId::new("netease"), "乌鸦", "许嵩")
                .contains("NetEase Cloud Music")
        );
        assert!(
            zh.searching(&SourceId::new("netease"), "乌鸦", "许嵩")
                .contains("网易云音乐")
        );

        let api = NeteaseError::Api {
            code: 1402,
            message: "非法sign参数".into(),
        };
        assert!(en.netease_error(&api).contains("(1402)"));
        assert!(zh.netease_error(&api).contains("网易云接口错误"));
        assert!(
            zh.netease_error(&NeteaseError::LoginRequired)
                .contains("扫码登录")
        );
        assert!(
            en.netease_error(&NeteaseError::NotAuthorized("denied".into()))
                .contains("not authorized")
        );
        assert!(
            zh.netease_error(&NeteaseError::NoMatch("x".into()))
                .contains("没有找到匹配的歌曲")
        );
        assert!(
            en.netease_error(&NeteaseError::InvalidConfig("bad key".into()))
                .contains("bad key")
        );
    }
}
