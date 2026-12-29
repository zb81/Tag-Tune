//! User settings: interface size, language, appearance and metadata credentials, persisted as
//! JSON.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::sources::{SourceId, SourceRegistry};

/// Environment variable / `.env` key for the NetEase Open Platform AppID.
#[cfg_attr(test, allow(dead_code))]
pub const NETEASE_APP_ID_ENV: &str = "TAG_TUNE_NETEASE_APP_ID";
/// Environment variable / `.env` key for the NetEase Open Platform PrivateKey.
#[cfg_attr(test, allow(dead_code))]
pub const NETEASE_PRIVATE_KEY_ENV: &str = "TAG_TUNE_NETEASE_PRIVATE_KEY";
/// Name of the optional, git-ignored local credentials file.
pub const ENV_FILE_NAME: &str = ".env";

/// Overall interface scale: typography, spacing and explicit element sizes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl UiSize {
    /// Base font size in logical pixels; GPUI rem-based spacing scales with it.
    pub fn font_size(self) -> f32 {
        match self {
            Self::Small => 13.0,
            Self::Medium => 14.0,
            Self::Large => 16.0,
        }
    }

    /// Multiplier for explicit pixel dimensions (sidebar, cover, badges, …).
    pub fn scale(self) -> f32 {
        match self {
            Self::Small => 0.9,
            Self::Medium => 1.0,
            Self::Large => 1.15,
        }
    }
}

/// Resolved interface language used by the text bundle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    En,
    Zh,
    ZhHant,
}

impl Language {
    /// Target script for metadata conversion. English leaves metadata as returned by the source;
    /// Simplified Chinese converts to Simplified and Traditional Chinese converts to Traditional
    /// using OpenCC rules.
    pub fn chinese_variant(self) -> Option<crate::chinese::ChineseVariant> {
        match self {
            Self::En => None,
            Self::Zh => Some(crate::chinese::ChineseVariant::Simplified),
            Self::ZhHant => Some(crate::chinese::ChineseVariant::Traditional),
        }
    }
}

/// Language preference saved in settings; `System` follows the operating system locale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LanguagePreference {
    #[default]
    System,
    En,
    #[serde(rename = "zh", alias = "zh-hans", alias = "zh_hans")]
    Zh,
    #[serde(rename = "zh-hant", alias = "zhhant", alias = "zh_hant")]
    ZhHant,
}

impl LanguagePreference {
    /// Resolves the preference to a concrete language. `System` uses Traditional Chinese for
    /// `zh-TW` / `zh-HK` / `zh-MO` / `zh-Hant` locales, Simplified Chinese for other `zh` locales
    /// and English otherwise.
    pub fn resolve(self) -> Language {
        let locale = sys_locale::get_locale();
        self.resolve_for_locale(locale.as_deref())
    }

    /// Resolves against an explicit locale (used by tests and for deterministic behavior).
    pub fn resolve_for_locale(self, locale: Option<&str>) -> Language {
        match self {
            Self::System => language_from_locale(locale),
            Self::En => Language::En,
            Self::Zh => Language::Zh,
            Self::ZhHant => Language::ZhHant,
        }
    }
}

/// Maps an OS locale tag (for example `zh-CN`, `zh-Hans`, `zh-TW`, `en-US`) to a UI language.
pub fn language_from_locale(locale: Option<&str>) -> Language {
    let Some(locale) = locale else {
        return Language::En;
    };
    let tag = locale.trim().to_ascii_lowercase().replace('_', "-");
    if !tag.starts_with("zh") {
        return Language::En;
    }
    if tag.starts_with("zh-hant")
        || tag.starts_with("zh-tw")
        || tag.starts_with("zh-hk")
        || tag.starts_with("zh-mo")
    {
        Language::ZhHant
    } else {
        Language::Zh
    }
}

/// Resolved light or dark appearance used by the theme palette.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    Dark,
    Light,
}

/// Appearance preference saved in settings; `System` follows the OS light/dark setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppearancePreference {
    #[default]
    System,
    Dark,
    Light,
}

impl AppearancePreference {
    /// Resolves `System` against the current OS/window appearance.
    pub fn resolve(self, system_dark: bool) -> Appearance {
        match self {
            Self::System => {
                if system_dark {
                    Appearance::Dark
                } else {
                    Appearance::Light
                }
            }
            Self::Dark => Appearance::Dark,
            Self::Light => Appearance::Light,
        }
    }
}

/// Color theme family. `Default` keeps Tag Tune's custom surfaces; the others use the bundled
/// official gpui-component theme files with light and dark variants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorTheme {
    #[default]
    Default,
    Ayu,
    Catppuccin,
    Everforest,
    Flexoki,
    Gruvbox,
    Solarized,
}

impl ColorTheme {
    #[cfg_attr(not(test), allow(dead_code))]
    pub const ALL: [Self; 7] = [
        Self::Default,
        Self::Ayu,
        Self::Catppuccin,
        Self::Everforest,
        Self::Flexoki,
        Self::Gruvbox,
        Self::Solarized,
    ];

    /// Registered gpui-component theme name used for light mode (`None` = custom Tag Tune palette).
    pub fn light_theme_name(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Ayu => Some("Ayu Light"),
            Self::Catppuccin => Some("Catppuccin Latte"),
            Self::Everforest => Some("Everforest Light"),
            Self::Flexoki => Some("Flexoki Light"),
            Self::Gruvbox => Some("Gruvbox Light"),
            Self::Solarized => Some("Solarized Light"),
        }
    }

    /// Registered gpui-component theme name used for dark mode (`None` = custom Tag Tune palette).
    pub fn dark_theme_name(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Ayu => Some("Ayu Dark"),
            Self::Catppuccin => Some("Catppuccin Mocha"),
            Self::Everforest => Some("Everforest Dark"),
            Self::Flexoki => Some("Flexoki Dark"),
            Self::Gruvbox => Some("Gruvbox Dark"),
            Self::Solarized => Some("Solarized Dark"),
        }
    }
}

/// Persisted user settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub size: UiSize,
    pub language: LanguagePreference,
    pub appearance: AppearancePreference,
    /// Color theme family (Default or one of the bundled gpui-component themes).
    pub theme: ColorTheme,
    /// Last selected metadata source ID, e.g. `"musicbrainz"` or `"netease"`.
    pub lookup_source: SourceId,
    /// Last selected lyric source ID, e.g. `"lrclib"` or `"netease"`.
    pub lyrics_source: SourceId,
    /// NetEase Cloud Music Open Platform AppID. Normally configured by manually editing
    /// `settings.json` or via `TAG_TUNE_NETEASE_APP_ID`; it is no longer shown in the UI.
    pub app_id: String,
    /// NetEase Cloud Music Open Platform PrivateKey (base64 PKCS#8 DER or PEM). Normally
    /// configured by manually editing `settings.json` or via `TAG_TUNE_NETEASE_PRIVATE_KEY`.
    pub private_key: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            size: UiSize::default(),
            language: LanguagePreference::default(),
            appearance: AppearancePreference::default(),
            theme: ColorTheme::default(),
            lookup_source: SourceRegistry::default_metadata(),
            lyrics_source: SourceRegistry::default_lyrics(),
            app_id: String::new(),
            private_key: String::new(),
        }
    }
}

impl Settings {
    /// Replaces source IDs that are unknown or do not support their selected use with the
    /// registry's default for that use. Returns true when a value changed.
    pub fn normalize_sources(&mut self, registry: &SourceRegistry) -> bool {
        let metadata = registry.resolve_metadata_source(&self.lookup_source);
        let lyrics = registry.resolve_lyrics_source(&self.lyrics_source);
        let changed = metadata != self.lookup_source || lyrics != self.lyrics_source;
        self.lookup_source = metadata;
        self.lyrics_source = lyrics;
        changed
    }

    /// Loads settings from the user config file, falling back to defaults.
    pub fn load() -> Self {
        let path = Self::config_path();
        match Self::load_from(&path) {
            Ok(settings) => settings,
            Err(err) => {
                if path.exists() {
                    eprintln!("tag-tune: could not read settings: {err}");
                }
                Self::default()
            }
        }
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
        // Tolerate a UTF-8 BOM added by some Windows editors.
        let text = text.trim_start_matches('\u{feff}');
        serde_json::from_str(text).map_err(|err| format!("{}: {err}", path.display()))
    }

    /// Saves settings to the user config file.
    #[cfg(not(test))]
    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::config_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|err| err.to_string())?;
        fs::write(path, format!("{json}\n")).map_err(|err| format!("{}: {err}", path.display()))
    }

    pub fn config_path() -> PathBuf {
        config_dir().join("settings.json")
    }
}

/// Parses a `.env` file into key/value pairs.
///
/// Supports blank lines, `#` comments, an optional leading `export `, and optional matching
/// single or double quotes around values. Values may contain `=` (for example base64 padding).
/// Later duplicate keys win.
pub fn parse_dotenv(text: &str) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    for raw_line in text.trim_start_matches('\u{feff}').lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((key, raw_value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let raw_value = raw_value.trim();
        let bytes = raw_value.as_bytes();
        let value = if raw_value.len() >= 2
            && (bytes[0] == b'"' || bytes[0] == b'\'')
            && bytes[raw_value.len() - 1] == bytes[0]
        {
            &raw_value[1..raw_value.len() - 1]
        } else {
            raw_value
        };
        values.insert(key.to_string(), value.to_string());
    }
    values
}

/// `.env` files searched for default NetEase credentials, highest priority first: config
/// directory, current working directory (the repository root with `cargo run`), then the
/// executable's directory.
fn dotenv_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut push = |path: PathBuf| {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    };
    push(config_dir().join(ENV_FILE_NAME));
    if let Ok(cwd) = std::env::current_dir() {
        push(cwd.join(ENV_FILE_NAME));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        push(dir.join(ENV_FILE_NAME));
    }
    candidates
}

/// Loads the first non-empty AppID and PrivateKey found across `paths` (earlier paths win).
fn load_dotenv_from_paths(paths: &[PathBuf]) -> (String, String) {
    let mut app_id = String::new();
    let mut private_key = String::new();
    for path in paths {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let values = parse_dotenv(&text);
        if app_id.is_empty()
            && let Some(value) = values.get(NETEASE_APP_ID_ENV).map(|value| value.trim())
            && !value.is_empty()
        {
            app_id = value.to_string();
        }
        if private_key.is_empty()
            && let Some(value) = values
                .get(NETEASE_PRIVATE_KEY_ENV)
                .map(|value| value.trim())
            && !value.is_empty()
        {
            private_key = value.to_string();
        }
        if !app_id.is_empty() && !private_key.is_empty() {
            break;
        }
    }
    (app_id, private_key)
}

/// Loads default NetEase credentials from the first local `.env` files that define them.
pub fn load_dotenv_defaults() -> (String, String) {
    load_dotenv_from_paths(&dotenv_candidates())
}

/// Resolves the NetEase AppID/PrivateKey with this precedence:
/// environment variable → `settings.json` → local `.env` file.
///
/// Empty environment variables and empty settings fields are ignored, so each source can
/// override one value independently. Surrounding whitespace is trimmed.
#[cfg_attr(test, allow(dead_code))]
pub fn resolve_netease_credentials(settings: &Settings) -> (String, String) {
    let env_app_id = std::env::var(NETEASE_APP_ID_ENV).ok();
    let env_private_key = std::env::var(NETEASE_PRIVATE_KEY_ENV).ok();
    let (dotenv_app_id, dotenv_private_key) = load_dotenv_defaults();
    resolve_netease_credentials_inner(
        settings,
        env_app_id.as_deref(),
        env_private_key.as_deref(),
        &dotenv_app_id,
        &dotenv_private_key,
    )
}

/// Fully explicit resolver (`env → settings → fallback`); tests pass explicit values when they
/// need to exercise precedence or the "not configured" state deterministically.
pub(crate) fn resolve_netease_credentials_inner(
    settings: &Settings,
    env_app_id: Option<&str>,
    env_private_key: Option<&str>,
    fallback_app_id: &str,
    fallback_private_key: &str,
) -> (String, String) {
    let pick = |env: Option<&str>, stored: &str, fallback: &str| {
        if let Some(value) = env.map(str::trim).filter(|value| !value.is_empty()) {
            return value.to_string();
        }
        let stored = stored.trim();
        if !stored.is_empty() {
            return stored.to_string();
        }
        fallback.trim().to_string()
    };
    (
        pick(env_app_id, &settings.app_id, fallback_app_id),
        pick(env_private_key, &settings.private_key, fallback_private_key),
    )
}

/// Per-user configuration directory (`%APPDATA%\tag-tune` on Windows).
/// `TAG_TUNE_CONFIG_DIR` overrides it (handy for portable setups and tests).
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("TAG_TUNE_CONFIG_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    #[cfg(target_os = "windows")]
    if let Some(dir) = std::env::var_os("APPDATA") {
        return PathBuf::from(dir).join("tag-tune");
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("tag-tune");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME")
            && !dir.is_empty()
        {
            return PathBuf::from(dir).join("tag-tune");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".config").join("tag-tune");
        }
    }
    PathBuf::from(".tag-tune")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

    fn temp_path(name: &str) -> PathBuf {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir()
            .join(format!("tag-tune-settings-{}-{id}", std::process::id()))
            .join(name)
    }

    #[test]
    fn defaults_are_medium_and_follow_system() {
        let settings = Settings::default();
        assert_eq!(settings.size, UiSize::Medium);
        assert_eq!(settings.language, LanguagePreference::System);
        assert_eq!(settings.appearance, AppearancePreference::System);
        assert_eq!(settings.theme, ColorTheme::Default);
        assert_eq!(settings.lookup_source, SourceId::new("musicbrainz"));
        assert_eq!(settings.lyrics_source, SourceId::new("lrclib"));
        assert_eq!(settings.app_id, "");
        assert_eq!(settings.private_key, "");
        assert_eq!(settings.size.font_size(), 14.0);
        assert_eq!(settings.size.scale(), 1.0);
        assert!(UiSize::Small.font_size() < UiSize::Medium.font_size());
        assert!(UiSize::Large.font_size() > UiSize::Medium.font_size());
    }

    #[test]
    fn resolves_language_and_appearance_preferences() {
        assert_eq!(language_from_locale(Some("zh-CN")), Language::Zh);
        assert_eq!(language_from_locale(Some("zh-Hans-CN")), Language::Zh);
        assert_eq!(language_from_locale(Some("zh-SG")), Language::Zh);
        assert_eq!(language_from_locale(Some("ZH_TW")), Language::ZhHant);
        assert_eq!(language_from_locale(Some("zh-Hant")), Language::ZhHant);
        assert_eq!(language_from_locale(Some("zh-HK")), Language::ZhHant);
        assert_eq!(language_from_locale(Some("zh-MO")), Language::ZhHant);
        assert_eq!(language_from_locale(Some("en-US")), Language::En);
        assert_eq!(language_from_locale(Some("ja-JP")), Language::En);
        assert_eq!(language_from_locale(None), Language::En);
        assert_eq!(
            LanguagePreference::System.resolve_for_locale(Some("zh-CN")),
            Language::Zh
        );
        assert_eq!(
            LanguagePreference::System.resolve_for_locale(Some("zh-TW")),
            Language::ZhHant
        );
        assert_eq!(
            LanguagePreference::System.resolve_for_locale(Some("en-GB")),
            Language::En
        );
        assert_eq!(
            LanguagePreference::En.resolve_for_locale(Some("zh-CN")),
            Language::En
        );
        assert_eq!(
            LanguagePreference::Zh.resolve_for_locale(Some("en-US")),
            Language::Zh
        );
        assert_eq!(
            LanguagePreference::ZhHant.resolve_for_locale(Some("en-US")),
            Language::ZhHant
        );

        assert_eq!(Language::En.chinese_variant(), None);
        assert_eq!(
            Language::Zh.chinese_variant(),
            Some(crate::chinese::ChineseVariant::Simplified)
        );
        assert_eq!(
            Language::ZhHant.chinese_variant(),
            Some(crate::chinese::ChineseVariant::Traditional)
        );

        assert_eq!(AppearancePreference::System.resolve(true), Appearance::Dark);
        assert_eq!(
            AppearancePreference::System.resolve(false),
            Appearance::Light
        );
        assert_eq!(AppearancePreference::Dark.resolve(false), Appearance::Dark);
        assert_eq!(AppearancePreference::Light.resolve(true), Appearance::Light);
    }

    #[test]
    fn color_themes_map_to_official_light_and_dark_names() {
        assert_eq!(ColorTheme::ALL.len(), 7);
        assert_eq!(ColorTheme::Default.light_theme_name(), None);
        assert_eq!(ColorTheme::Default.dark_theme_name(), None);
        for theme in &ColorTheme::ALL[1..] {
            assert!(theme.light_theme_name().is_some(), "{theme:?}");
            assert!(theme.dark_theme_name().is_some(), "{theme:?}");
        }
        assert_eq!(
            ColorTheme::Catppuccin.light_theme_name(),
            Some("Catppuccin Latte")
        );
        assert_eq!(
            ColorTheme::Catppuccin.dark_theme_name(),
            Some("Catppuccin Mocha")
        );
        assert_eq!(
            ColorTheme::Solarized.light_theme_name(),
            Some("Solarized Light")
        );
        assert_eq!(
            ColorTheme::Solarized.dark_theme_name(),
            Some("Solarized Dark")
        );
    }

    #[test]
    fn resolves_netease_credentials_with_precedence() {
        let settings = Settings {
            app_id: " file-app ".into(),
            private_key: " file-key ".into(),
            ..Settings::default()
        };
        // settings.json overrides .env
        assert_eq!(
            resolve_netease_credentials_inner(&settings, None, None, "dotenv-app", "dotenv-key"),
            ("file-app".into(), "file-key".into())
        );
        // Environment variables override both settings.json and .env
        assert_eq!(
            resolve_netease_credentials_inner(
                &settings,
                Some(" env-app "),
                Some(" env-key "),
                "dotenv-app",
                "dotenv-key"
            ),
            ("env-app".into(), "env-key".into())
        );
        // Empty environment variables are ignored, and each source overrides independently.
        assert_eq!(
            resolve_netease_credentials_inner(
                &settings,
                Some("  "),
                Some(" env-key "),
                "dotenv-app",
                "dotenv-key"
            ),
            ("file-app".into(), "env-key".into())
        );

        // Empty settings fields fall back to .env, while a single env var overrides only its own value.
        let empty = Settings::default();
        assert_eq!(
            resolve_netease_credentials_inner(&empty, None, None, "dotenv-app", "dotenv-key"),
            ("dotenv-app".into(), "dotenv-key".into())
        );
        assert_eq!(
            resolve_netease_credentials_inner(
                &empty,
                Some("env-app"),
                Some("  "),
                "dotenv-app",
                "dotenv-key"
            ),
            ("env-app".into(), "dotenv-key".into())
        );

        // The explicit resolver can disable .env fallback (used by deterministic UI tests).
        assert_eq!(
            resolve_netease_credentials_inner(&empty, None, None, "", ""),
            (String::new(), String::new())
        );
    }

    #[test]
    fn parses_dotenv_files() {
        let values = parse_dotenv(
            "\u{feff}# local credentials\n\
             TAG_TUNE_NETEASE_APP_ID=app-123\n\
             \n\
             export TAG_TUNE_NETEASE_PRIVATE_KEY = \"a=b==\"\n\
             OTHER='x y'\n\
             EMPTY=\n\
             NO_EQUALS\n",
        );
        assert_eq!(
            values.get("TAG_TUNE_NETEASE_APP_ID").map(String::as_str),
            Some("app-123")
        );
        assert_eq!(
            values
                .get("TAG_TUNE_NETEASE_PRIVATE_KEY")
                .map(String::as_str),
            Some("a=b==")
        );
        assert_eq!(values.get("OTHER").map(String::as_str), Some("x y"));
        assert_eq!(values.get("EMPTY").map(String::as_str), Some(""));
        assert!(!values.contains_key("NO_EQUALS"));
    }

    #[test]
    fn loads_dotenv_defaults_in_candidate_order() {
        let dir = temp_path("dotenv")
            .parent()
            .expect("temp parent")
            .to_path_buf();
        fs::create_dir_all(&dir).unwrap();
        let empty = dir.join("empty.env");
        let high = dir.join("high.env");
        let low = dir.join("low.env");
        let missing = dir.join("missing.env");
        fs::write(
            &empty,
            "TAG_TUNE_NETEASE_APP_ID=\nTAG_TUNE_NETEASE_PRIVATE_KEY=\"\"\n",
        )
        .unwrap();
        fs::write(&high, "TAG_TUNE_NETEASE_APP_ID=high-app\n").unwrap();
        fs::write(
            &low,
            "TAG_TUNE_NETEASE_APP_ID=low-app\nTAG_TUNE_NETEASE_PRIVATE_KEY='low-key=='\n",
        )
        .unwrap();

        // The first candidate with a non-empty value wins for each key independently.
        assert_eq!(
            load_dotenv_from_paths(&[missing.clone(), empty.clone(), high.clone(), low.clone()]),
            ("high-app".into(), "low-key==".into())
        );
        assert_eq!(
            load_dotenv_from_paths(&[missing, empty]),
            (String::new(), String::new())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_and_loads_settings_roundtrip() {
        let path = temp_path("settings.json");
        let settings = Settings {
            size: UiSize::Large,
            language: LanguagePreference::Zh,
            appearance: AppearancePreference::Light,
            theme: ColorTheme::Gruvbox,
            lookup_source: SourceId::new("netease"),
            lyrics_source: SourceId::new("lrclib"),
            app_id: "app-id-123".into(),
            private_key: "private-key-data".into(),
        };
        settings.save_to(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"large\""), "{text}");
        assert!(text.contains("\"zh\""), "{text}");
        assert!(text.contains("\"light\""), "{text}");
        assert!(text.contains("\"gruvbox\""), "{text}");
        assert!(text.contains("\"netease\""), "{text}");
        assert!(text.contains("\"lyrics_source\": \"lrclib\""), "{text}");
        assert!(text.contains("\"app-id-123\""), "{text}");
        assert!(text.contains("\"private-key-data\""), "{text}");
        assert_eq!(Settings::load_from(&path).unwrap(), settings);

        // Traditional Chinese persists as "zh-hant" (with aliases accepted on load).
        let hant = Settings {
            language: LanguagePreference::ZhHant,
            ..Settings::default()
        };
        let hant_path = temp_path("settings-hant.json");
        hant.save_to(&hant_path).unwrap();
        let hant_text = fs::read_to_string(&hant_path).unwrap();
        assert!(
            hant_text.contains("\"language\": \"zh-hant\""),
            "{hant_text}"
        );
        assert_eq!(Settings::load_from(&hant_path).unwrap(), hant);
        let alias_path = temp_path("settings-hant-alias.json");
        fs::create_dir_all(alias_path.parent().unwrap()).unwrap();
        fs::write(&alias_path, r#"{"language":"zhhant"}"#).unwrap();
        assert_eq!(
            Settings::load_from(&alias_path).unwrap().language,
            LanguagePreference::ZhHant
        );

        // Defaults serialize the follow-system preferences and medium size.
        let defaults_path = temp_path("defaults.json");
        Settings::default().save_to(&defaults_path).unwrap();
        let defaults_text = fs::read_to_string(&defaults_path).unwrap();
        assert!(defaults_text.contains("\"medium\""), "{defaults_text}");
        assert!(
            defaults_text.contains("\"language\": \"system\""),
            "{defaults_text}"
        );
        assert!(
            defaults_text.contains("\"appearance\": \"system\""),
            "{defaults_text}"
        );
        assert_eq!(
            Settings::load_from(&defaults_path).unwrap(),
            Settings::default()
        );

        // Missing or partial JSON falls back to field defaults.
        let partial = temp_path("partial.json");
        fs::create_dir_all(partial.parent().unwrap()).unwrap();
        fs::write(&partial, r#"{"size":"small"}"#).unwrap();
        let loaded = Settings::load_from(&partial).unwrap();
        assert_eq!(loaded.size, UiSize::Small);
        assert_eq!(loaded.language, LanguagePreference::System);
        assert_eq!(loaded.appearance, AppearancePreference::System);
        assert_eq!(loaded.theme, ColorTheme::Default);
        assert_eq!(loaded.lookup_source, SourceId::new("musicbrainz"));
        assert_eq!(loaded.lyrics_source, SourceId::new("lrclib"));
        assert_eq!(loaded.app_id, "");

        // Unknown or wrong-capability source IDs are normalized to per-use defaults.
        let registry = SourceRegistry::builtin();
        let mut wrong = Settings {
            lookup_source: SourceId::new("lrclib"),
            lyrics_source: SourceId::new("musicbrainz"),
            ..Settings::default()
        };
        assert!(wrong.normalize_sources(&registry));
        assert_eq!(wrong.lookup_source, SourceId::new("musicbrainz"));
        assert_eq!(wrong.lyrics_source, SourceId::new("lrclib"));
        assert!(!wrong.normalize_sources(&registry));
        let mut unknown = Settings {
            lookup_source: SourceId::new("unknown"),
            lyrics_source: SourceId::new("unknown"),
            ..Settings::default()
        };
        assert!(unknown.normalize_sources(&registry));
        assert_eq!(unknown.lookup_source, SourceId::new("musicbrainz"));
        assert_eq!(unknown.lyrics_source, SourceId::new("lrclib"));
        assert_eq!(loaded.private_key, "");

        // Existing "medium/english/dark" settings from older versions still load unchanged.
        let legacy = temp_path("legacy.json");
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        fs::write(
            &legacy,
            r#"{"size":"medium","language":"en","appearance":"dark"}"#,
        )
        .unwrap();
        let loaded = Settings::load_from(&legacy).unwrap();
        assert_eq!(loaded.size, UiSize::Medium);
        assert_eq!(loaded.language, LanguagePreference::En);
        assert_eq!(loaded.appearance, AppearancePreference::Dark);
        assert_eq!(loaded.theme, ColorTheme::Default);

        let bad = temp_path("bad.json");
        fs::create_dir_all(bad.parent().unwrap()).unwrap();
        fs::write(&bad, "not json").unwrap();
        assert!(Settings::load_from(&bad).is_err());

        let _ = fs::remove_dir_all(path.parent().unwrap());
        let _ = fs::remove_dir_all(defaults_path.parent().unwrap());
        let _ = fs::remove_dir_all(partial.parent().unwrap());
        let _ = fs::remove_dir_all(legacy.parent().unwrap());
        let _ = fs::remove_dir_all(bad.parent().unwrap());
    }
}
