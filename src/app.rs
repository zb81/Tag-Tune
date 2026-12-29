//! GPUI application state and view for the tag editor.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, Theme, ThemeMode,
    ThemeRegistry, TitleBar,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
    label::Label,
    scroll::{ScrollableElement as _, Scrollbar, ScrollbarMode},
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, ExternalPaths, FontWeight, Hsla, Image, ImageFormat,
    ListSizingBehavior, MouseButton, ObjectFit, PathPromptOptions, Role, ScrollStrategy,
    SharedString, Subscription, UniformListScrollHandle, Window, WindowAppearance, div, img, px,
    relative, rgb, uniform_list,
};
use qrcode::{Color as QrColor, QrCode};

use crate::auth::{AuthManager, AuthStatus, QrPollAction, QrStatus, netease_id};
use crate::chinese::ChineseVariant;
use crate::i18n::{CoverOutcome, Texts};
use crate::library::{self, SongEntry};
use crate::musicbrainz::LookupOutcome;
#[cfg(test)]
use crate::netease;
use crate::settings::{
    Appearance, AppearancePreference, ColorTheme, LanguagePreference, Settings, UiSize,
};
use crate::sources::{
    LyricCandidate, MetadataCandidate, MetadataQuery, PageRequest, ProviderContext,
    SourceDescriptor, SourceError, SourceErrorKind, SourceIcon, SourceId, SourceRegistry,
};
use crate::tags::{self, CoverArt, CoverChange, LoadedTrack, TagFields};

/// Severity of the message shown in the status bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Success,
    Error,
}

/// One message in the status bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub kind: StatusKind,
    pub text: String,
}

impl Status {
    pub fn info(text: impl Into<String>) -> Self {
        Self {
            kind: StatusKind::Info,
            text: text.into(),
        }
    }

    pub fn success(text: impl Into<String>) -> Self {
        Self {
            kind: StatusKind::Success,
            text: text.into(),
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            kind: StatusKind::Error,
            text: text.into(),
        }
    }
}

/// Non-editable information about the file currently open in the editor.
struct TrackInfo {
    path: PathBuf,
    file_name: String,
    format: String,
    /// Duration and bitrate, e.g. `3:24 · 842 kbps`.
    audio_line: String,
    /// Stream format details, e.g. `24-bit · 44.1 kHz · Stereo`.
    audio_detail: String,
    /// Audio duration in seconds, used to rank lyric candidates.
    duration_secs: Option<f64>,
}

/// The nine text inputs of the tag form.
struct FieldInputs {
    title: Entity<InputState>,
    artist: Entity<InputState>,
    album: Entity<InputState>,
    album_artist: Entity<InputState>,
    genre: Entity<InputState>,
    year: Entity<InputState>,
    track: Entity<InputState>,
    disc: Entity<InputState>,
    comment: Entity<InputState>,
}

/// Applies the interface language's OpenCC script variant to the textual metadata in `outcome`.
/// Year, track, disc and cover art are untouched, and Latin text passes through OpenCC unchanged.
fn convert_outcome_language(outcome: &mut LookupOutcome, variant: Option<ChineseVariant>) {
    let Some(variant) = variant else {
        return;
    };
    for text in [
        &mut outcome.title,
        &mut outcome.artist,
        &mut outcome.album,
        &mut outcome.album_artist,
        &mut outcome.genre,
    ] {
        if !text.is_empty() {
            *text = variant.convert(text);
        }
    }
}

/// Which source bar is being rendered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SourceBarKind {
    Metadata,
    Lyrics,
}

impl SourceBarKind {
    fn id_prefix(self) -> &'static str {
        match self {
            Self::Metadata => "lookup",
            Self::Lyrics => "lyrics",
        }
    }
}

/// Candidates per page in the search-results picker; both sources request 10 per server page.
const CANDIDATES_PER_PAGE: usize = 10;

/// Query parameters kept for server-side page requests.
#[derive(Clone, Debug)]
struct CandidateQuery {
    source: SourceId,
    title: String,
    artist: String,
}

/// Open search-results picker state. Both sources paginate on the server: switching pages issues
/// a new request with the source's `offset` and page size (10) and uses the reported total.
struct CandidateList {
    query: CandidateQuery,
    /// Candidates on the current page (at most [`CANDIDATES_PER_PAGE`]).
    items: Vec<MetadataCandidate>,
    /// Lazily loaded picker thumbnails, aligned with `items`.
    thumbnails: Vec<Option<Arc<Image>>>,
    /// Zero-based current page.
    page: usize,
    page_count: usize,
    /// Overall candidate count reported by the source.
    total: usize,
    /// True while a page request is in flight.
    loading: bool,
    /// Page being requested while `loading` is true.
    pending_page: Option<usize>,
    /// Last failed page request, shown inside the picker.
    error: Option<String>,
}

impl CandidateList {
    fn page_count_for_total(total: usize) -> usize {
        total.div_ceil(CANDIDATES_PER_PAGE).max(1)
    }
}

/// Which attributes of the current song a lyric candidate matches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct LyricMatch {
    album: bool,
    duration: bool,
}

impl LyricMatch {
    fn score(self) -> u8 {
        u8::from(self.album) + u8::from(self.duration)
    }

    fn is_full(self) -> bool {
        self.album && self.duration
    }
}

/// Allowed difference between the audio duration and a candidate's duration.
const LYRIC_DURATION_TOLERANCE_SECS: f64 = 3.0;

fn album_names_match(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    !a.is_empty() && !b.is_empty() && a.to_lowercase() == b.to_lowercase()
}

fn lyric_durations_match(audio: Option<f64>, candidate: Option<f64>) -> bool {
    match (audio, candidate) {
        (Some(audio), Some(candidate)) if audio > 0.0 && candidate > 0.0 => {
            (audio - candidate).abs() <= LYRIC_DURATION_TOLERANCE_SECS
        }
        _ => false,
    }
}

/// Sorts lyric candidates so those matching the song's album and/or duration come first, keeping
/// the service order for ties. Returns the ranked candidates alongside their match flags.
fn rank_lyric_candidates(
    candidates: Vec<LyricCandidate>,
    song_album: &str,
    song_duration: Option<f64>,
) -> (Vec<LyricCandidate>, Vec<LyricMatch>) {
    let mut ranked: Vec<(LyricCandidate, LyricMatch)> = candidates
        .into_iter()
        .map(|candidate| {
            let matched = LyricMatch {
                album: album_names_match(song_album, &candidate.album),
                duration: lyric_durations_match(song_duration, candidate.duration_secs),
            };
            (candidate, matched)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.score().cmp(&a.1.score()));
    ranked.into_iter().unzip()
}

/// Open lyric-results popup state.
struct LyricsPopup {
    candidates: Vec<LyricCandidate>,
    /// Album/duration match flags aligned with `candidates`.
    matches: Vec<LyricMatch>,
    /// Candidate whose lyric text is currently expanded, if any.
    preview: Option<usize>,
    source: SourceId,
}

/// Result of the background lyric lookup for the source selected in the lyrics bar.
enum LyricSearchOutcome {
    Found {
        candidates: Vec<LyricCandidate>,
        source: SourceId,
    },
    Empty,
    Failed(SourceError),
}

/// Parses a 1-based page number typed into the picker's jump box and clamps it to the available
/// pages. Returns the zero-based target page, or `None` for empty/non-numeric input.
fn parse_page_jump(input: &str, page_count: usize) -> Option<usize> {
    let page_number = input.trim().parse::<usize>().ok()?;
    if page_count == 0 {
        return None;
    }
    Some(page_number.clamp(1, page_count) - 1)
}

/// Top-level application view.
pub struct TagTuneApp {
    logo: Arc<Image>,
    inputs: FieldInputs,
    /// Keeps input subscriptions alive for the lifetime of the view.
    _subscriptions: Vec<Subscription>,
    track: Option<TrackInfo>,
    /// Current cover art in the editor (original, newly picked, or `None` after removal).
    cover: Option<CoverArt>,
    /// Encoded cover image for `img()`.
    cover_image: Option<Arc<Image>>,
    /// True once the cover was replaced or removed since the last load/save.
    cover_dirty: bool,
    /// Tag values on disk at the last load/save.
    saved: TagFields,
    /// Cover on disk at the last load/save.
    saved_cover: Option<CoverArt>,
    status: Option<Status>,
    lookup_pending: bool,
    lookup_seq: u64,
    /// Persisted user preferences (interface size, language, light/dark, source, credentials).
    settings: Settings,
    /// Whether the settings dialog is shown.
    settings_open: bool,
    /// Registered metadata/lyric query sources.
    registry: SourceRegistry,
    /// Centralized account/session and QR login state.
    auth: AuthManager,
    /// Search results waiting for the user to choose one.
    candidates: Option<CandidateList>,
    /// Page-number input for quickly jumping to another candidate page.
    candidate_page_input: Entity<InputState>,
    /// True while cover/details for the chosen candidate are being fetched.
    candidate_resolving: bool,
    /// Which candidate row is currently being resolved (for its loading indicator).
    candidate_selected: Option<usize>,
    /// True while a lyric search request is in flight.
    lyrics_pending: bool,
    /// Invalidates lyric search tasks after closing the popup or switching songs.
    lyrics_seq: u64,
    /// Lyric results waiting for the user to preview or download one.
    lyrics_popup: Option<LyricsPopup>,
    /// Folder opened as the current song list, or `None` after opening single files.
    folder: Option<PathBuf>,
    /// Songs listed in the left sidebar's playlist card; clicking a row loads it.
    songs: Vec<SongEntry>,
    /// Index into `songs` of the track currently shown in the editor.
    current_song: Option<usize>,
    /// Indices into `songs` matching the current search text and filters, in list order.
    visible_songs: Vec<usize>,
    /// Search box above the song list (matches title, artist or file name).
    playlist_search: Entity<InputState>,
    /// Trimmed, lower-cased search text that `visible_songs` was last computed for.
    applied_search_query: String,
    /// Show only songs without embedded cover art.
    filter_no_cover: bool,
    /// Show only songs without a sibling lyric file of the same name.
    filter_no_lyrics: bool,
    /// Scroll state of the virtualized song list.
    playlist_scroll: UniformListScrollHandle,
    /// True while a folder is being scanned/read in the background.
    folder_loading: bool,
    /// Invalidates background folder scans once another folder or file is opened.
    folder_seq: u64,
}

fn logo_image() -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, crate::LOGO.to_vec()))
}

/// Custom music-note icon for the "Open audio file" buttons. It is drawn from embedded SVG
/// bytes so it does not depend on the component icon bundle, which has no music glyph.
const MUSIC_ICON: &[u8] = include_bytes!("../assets/icons/music.svg");
/// Custom list-with-note icon for the song list card header.
const PLAYLIST_ICON: &[u8] = include_bytes!("../assets/icons/playlist.svg");

fn music_icon() -> Icon {
    Icon::default().data(MUSIC_ICON)
}

fn playlist_icon() -> Icon {
    Icon::default().data(PLAYLIST_ICON)
}

/// Decodes raw image bytes (cover art or picker thumbnails) for `img()`.
fn raw_image(bytes: &[u8]) -> Option<Arc<Image>> {
    let mime = tags::detect_image_mime(bytes)?;
    let format = ImageFormat::from_mime_type(mime)?;
    Some(Arc::new(Image::from_bytes(format, bytes.to_vec())))
}

fn cover_image(cover: &CoverArt) -> Option<Arc<Image>> {
    let format = ImageFormat::from_mime_type(&cover.mime)?;
    Some(Arc::new(Image::from_bytes(format, cover.data.clone())))
}

/// Sample metadata and cover used by `--demo` and the UI tests.
pub fn demo_track() -> LoadedTrack {
    let cover = CoverArt::new(crate::LOGO.to_vec()).ok();
    let fields = TagFields {
        title: "Midnight Drive".into(),
        artist: "The Night Owls".into(),
        album: "Night Sessions".into(),
        album_artist: "The Night Owls".into(),
        genre: "Synthwave".into(),
        year: "2024-05-01".into(),
        track: "3/12".into(),
        disc: "1/1".into(),
        comment: "Demo metadata — open a real file to edit it.".into(),
    };
    LoadedTrack {
        path: PathBuf::from("Music")
            .join("Night Sessions")
            .join("03 - Midnight Drive.flac"),
        format: "FLAC".into(),
        fields,
        cover,
        audio: Some(tags::AudioInfo {
            duration_secs: 204.0,
            bitrate_kbps: Some(842),
            sample_rate_hz: Some(44_100),
            channels: Some(2),
            bit_depth: Some(24),
        }),
    }
}

/// Whether `path` has one of the audio extensions the editor opens.
pub fn is_audio_path(path: &Path) -> bool {
    tags::is_audio_path(path)
}

fn hex_color(value: u32) -> Hsla {
    Hsla::from(rgb(value))
}

/// Whether a platform window appearance represents dark mode.
fn is_dark_system_appearance(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// Official gpui-component theme files bundled into the application (v1.1.0).
const BUILTIN_THEME_FILES: &[&str] = &[
    include_str!("../assets/themes/ayu.json"),
    include_str!("../assets/themes/catppuccin.json"),
    include_str!("../assets/themes/everforest.json"),
    include_str!("../assets/themes/flexoki.json"),
    include_str!("../assets/themes/gruvbox.json"),
    include_str!("../assets/themes/solarized.json"),
];

/// Registers the bundled official themes with the GPUI Kit theme registry once.
fn ensure_builtin_themes(cx: &mut App) {
    if ThemeRegistry::global(cx).themes().contains_key("Ayu Light") {
        return;
    }
    for content in BUILTIN_THEME_FILES {
        if let Err(err) = ThemeRegistry::global_mut(cx).load_themes_from_str(content) {
            eprintln!("tag-tune: could not register built-in theme: {err}");
        }
    }
}

/// Applies the selected color theme family, resolved light/dark mode, interface size and (for
/// the `Default` family) Tag Tune's surface/hover palette to the GPUI component theme. When
/// `AppearancePreference::System` is selected, the current platform window appearance decides
/// between light and dark.
///
/// The stock neutral theme maps card backgrounds and button hover to the same gray (and makes
/// dark hover nearly indistinguishable from dark cards), so the `Default` family gets explicit,
/// higher-contrast surfaces:
///
/// * Light: cards use soft `#f5f5f5`, buttons stay white and hover to `#e4e4e7`.
/// * Dark: cards stay `#262626`, buttons (`#2e2e33`) hover to `#3f3f46`.
///
/// The bundled official theme families keep their own published palettes.
pub fn apply_theme(settings: &Settings, cx: &mut App) {
    let system_dark = is_dark_system_appearance(cx.window_appearance());
    apply_theme_with_system(settings, system_dark, cx);
}

fn apply_theme_with_system(settings: &Settings, system_dark: bool, cx: &mut App) {
    ensure_builtin_themes(cx);
    let resolved = settings.appearance.resolve(system_dark);
    let mode = match resolved {
        Appearance::Dark => ThemeMode::Dark,
        Appearance::Light => ThemeMode::Light,
    };
    // Loads the default palette for the mode (also initializes the global Theme on first use).
    Theme::change(mode, None, cx);
    // The candidate list can show up to 10 rows; keep its scrollbar visible when it overflows
    // instead of relying on the platform's auto-hide setting.
    Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);

    let theme_name = match resolved {
        Appearance::Dark => settings.theme.dark_theme_name(),
        Appearance::Light => settings.theme.light_theme_name(),
    };
    let config = match theme_name {
        Some(name) => ThemeRegistry::global(cx).themes().get(name).cloned(),
        None => Some(match mode {
            ThemeMode::Dark => ThemeRegistry::global(cx).default_dark_theme().clone(),
            ThemeMode::Light => ThemeRegistry::global(cx).default_light_theme().clone(),
        }),
    };
    if let Some(config) = config {
        // Explicitly apply the family's config: `Theme::change` alone would keep re-applying a
        // previously installed official config stored in `dark_theme` / `light_theme`.
        Theme::update(cx, |theme| theme.apply_config(&config));
    }

    let font_size = px(settings.size.font_size());
    let custom_palette = settings.theme == ColorTheme::Default;
    Theme::update(cx, |theme| {
        theme.font_size = font_size;
        theme.radius = px(8.);
        theme.radius_lg = px(12.);
        // Input borders/rings and other focus indicators use `theme.ring`; keep them in the
        // current palette's primary color instead of the stock neutral ring.
        theme.ring = theme.primary;
        if !custom_palette {
            return;
        }
        if resolved == Appearance::Dark {
            // Dark mode: brighten hover/active steps against the #262626 cards.
            theme.button = hex_color(0x2e2e33);
            theme.button_hover = hex_color(0x3f3f46);
            theme.button_active = hex_color(0x232327);
            theme.secondary_hover = hex_color(0x3f3f46);
            theme.secondary_active = hex_color(0x232327);
            theme.button_secondary_hover = hex_color(0x3f3f46);
            theme.button_secondary_active = hex_color(0x232327);
            theme.accent = hex_color(0x333338);
            theme.button_primary_hover = hex_color(0xd4d4d8);
            theme.button_primary_active = hex_color(0xa1a1aa);
        } else {
            // Light mode: softer card surface, clearly distinct from button hover.
            theme.secondary = hex_color(0xf5f5f5);
            theme.secondary_hover = hex_color(0xe4e4e7);
            theme.secondary_active = hex_color(0xd4d4d8);
            theme.button = hex_color(0xffffff);
            theme.button_hover = hex_color(0xe4e4e7);
            theme.button_active = hex_color(0xd4d4d8);
            theme.button_secondary_hover = hex_color(0xe4e4e7);
            theme.button_secondary_active = hex_color(0xd4d4d8);
            theme.accent = hex_color(0xe4e4e7);
            theme.button_primary_hover = hex_color(0x3f3f46);
            theme.button_primary_active = hex_color(0x09090b);
        }
    });
}

impl TagTuneApp {
    /// Deterministic settings for headless UI tests plus the production default size.
    #[cfg(test)]
    fn test_settings() -> Settings {
        Settings {
            language: LanguagePreference::En,
            appearance: AppearancePreference::Dark,
            ..Settings::default()
        }
    }

    /// Creates the view with deterministic settings (used by tests).
    #[cfg(test)]
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_settings(window, cx, Self::test_settings())
    }

    pub fn new_with_settings(
        window: &mut Window,
        cx: &mut Context<Self>,
        mut settings: Settings,
    ) -> Self {
        let registry = SourceRegistry::builtin();
        if settings.normalize_sources(&registry) {
            #[cfg(not(test))]
            {
                eprintln!("tag-tune: invalid query source in settings; reset to defaults");
                if let Err(err) = settings.save() {
                    eprintln!("tag-tune: could not save settings: {err}");
                }
            }
        }
        let texts = settings.language.texts();
        let [
            ph_title,
            ph_artist,
            ph_album,
            ph_album_artist,
            ph_genre,
            ph_year,
            ph_track,
            ph_disc,
            ph_comment,
        ] = texts.input_placeholders();
        let title = cx.new(|cx| InputState::new(window, cx).placeholder(ph_title));
        let artist = cx.new(|cx| InputState::new(window, cx).placeholder(ph_artist));
        let album = cx.new(|cx| InputState::new(window, cx).placeholder(ph_album));
        let album_artist = cx.new(|cx| InputState::new(window, cx).placeholder(ph_album_artist));
        let genre = cx.new(|cx| InputState::new(window, cx).placeholder(ph_genre));
        let year = cx.new(|cx| InputState::new(window, cx).placeholder(ph_year));
        let track = cx.new(|cx| InputState::new(window, cx).placeholder(ph_track));
        let disc = cx.new(|cx| InputState::new(window, cx).placeholder(ph_disc));
        let comment = cx.new(|cx| InputState::new(window, cx).placeholder(ph_comment));
        let page_placeholder = texts.candidates_jump_placeholder();
        let candidate_page_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(page_placeholder));
        let search_placeholder = texts.playlist_search_placeholder();
        let playlist_search =
            cx.new(|cx| InputState::new(window, cx).placeholder(search_placeholder));

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &playlist_search,
            window,
            |this: &mut Self, _, event: &InputEvent, _window, cx| match event {
                InputEvent::Change => {
                    this.refilter_songs(cx);
                    this.playlist_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &candidate_page_input,
            window,
            |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.jump_to_candidates_page(window, cx),
                InputEvent::Change => cx.notify(),
                InputEvent::Focus | InputEvent::Blur => {}
            },
        ));
        for input in [
            &title,
            &artist,
            &album,
            &album_artist,
            &genre,
            &year,
            &track,
            &disc,
            &comment,
        ] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            ));
        }
        // Repaint when the OS switches between light and dark mode while "Follow system" is active.
        subscriptions.push(cx.observe_window_appearance(window, |this, window, cx| {
            if this.settings.appearance == AppearancePreference::System {
                apply_theme_with_system(
                    &this.settings,
                    is_dark_system_appearance(window.appearance()),
                    cx,
                );
                cx.notify();
            }
        }));

        Self {
            logo: logo_image(),
            inputs: FieldInputs {
                title,
                artist,
                album,
                album_artist,
                genre,
                year,
                track,
                disc,
                comment,
            },
            _subscriptions: subscriptions,
            track: None,
            cover: None,
            cover_image: None,
            cover_dirty: false,
            saved: TagFields::default(),
            saved_cover: None,
            status: None,
            lookup_pending: false,
            lookup_seq: 0,
            settings,
            settings_open: false,
            registry,
            auth: AuthManager::load(),
            candidates: None,
            candidate_page_input,
            candidate_resolving: false,
            candidate_selected: None,
            lyrics_pending: false,
            lyrics_seq: 0,
            lyrics_popup: None,
            folder: None,
            songs: Vec::new(),
            current_song: None,
            visible_songs: Vec::new(),
            playlist_search,
            applied_search_query: String::new(),
            filter_no_cover: false,
            filter_no_lyrics: false,
            playlist_scroll: UniformListScrollHandle::new(),
            folder_loading: false,
            folder_seq: 0,
        }
    }

    pub fn new_demo_with_settings(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings: Settings,
    ) -> Self {
        let mut app = Self::new_with_settings(window, cx, settings);
        app.install_track(demo_track(), window, cx);
        let message = app.texts().demo_preview();
        app.status = Some(Status::info(message));
        app
    }

    pub fn texts(&self) -> Texts {
        self.settings.language.texts()
    }

    /// Persists the current settings to the user config file (disabled under unit tests).
    fn persist_settings(&self) {
        #[cfg(not(test))]
        if let Err(err) = self.settings.save() {
            eprintln!("tag-tune: could not save settings: {err}");
        }
    }

    /// Resolved NetEase AppID and PrivateKey: environment variables override `settings.json`,
    /// which overrides local `.env` files. Tests bypass `.env` and the process environment so
    /// they stay deterministic.
    fn netease_credentials(&self) -> (String, String) {
        #[cfg(test)]
        {
            crate::settings::resolve_netease_credentials_inner(&self.settings, None, None, "", "")
        }
        #[cfg(not(test))]
        {
            crate::settings::resolve_netease_credentials(&self.settings)
        }
    }

    /// Whether the stored user session is valid for the current AppID.
    fn netease_signed_in(&self) -> bool {
        self.auth.is_signed_in(&self.settings)
    }

    fn provider_context(&self, source: &SourceId) -> ProviderContext {
        ProviderContext {
            auth: self.auth.snapshot(source, &self.settings),
        }
    }

    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = true;
        cx.notify();
    }

    pub fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = false;
        cx.notify();
    }

    /// Switches the metadata source used by the editor's auto-fill button.
    pub fn set_lookup_source(&mut self, source: SourceId, cx: &mut Context<Self>) {
        let source = self.registry.resolve_metadata_source(&source);
        if self.lookup_pending || self.settings.lookup_source == source {
            return;
        }
        self.settings.lookup_source = source;
        self.persist_settings();
        cx.notify();
    }

    /// Switches the lyric lookup source used by the editor's lyrics bar.
    pub fn set_lyrics_source(&mut self, source: SourceId, cx: &mut Context<Self>) {
        let source = self.registry.resolve_lyrics_source(&source);
        if self.lyrics_pending || self.settings.lyrics_source == source {
            return;
        }
        self.settings.lyrics_source = source;
        self.persist_settings();
        cx.notify();
    }

    /// Changes the interface size (small / medium / large), re-themes and persists.
    pub fn set_size(&mut self, size: UiSize, cx: &mut Context<Self>) {
        if self.settings.size == size {
            return;
        }
        self.settings.size = size;
        apply_theme(&self.settings, cx);
        self.persist_settings();
        cx.notify();
    }

    /// Changes the interface language preference (follow system / English / Chinese), updates
    /// input placeholders and persists.
    pub fn set_language(
        &mut self,
        language: LanguagePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.language == language {
            return;
        }
        self.settings.language = language;
        let texts = self.texts();
        let placeholders = texts.input_placeholders();
        let inputs = [
            &self.inputs.title,
            &self.inputs.artist,
            &self.inputs.album,
            &self.inputs.album_artist,
            &self.inputs.genre,
            &self.inputs.year,
            &self.inputs.track,
            &self.inputs.disc,
            &self.inputs.comment,
        ];
        for (input, placeholder) in inputs.into_iter().zip(placeholders) {
            input.update(cx, |state, cx| {
                state.set_placeholder(placeholder, window, cx)
            });
        }
        let jump_placeholder = texts.candidates_jump_placeholder();
        self.candidate_page_input.update(cx, |state, cx| {
            state.set_placeholder(jump_placeholder, window, cx)
        });
        let search_placeholder = texts.playlist_search_placeholder();
        self.playlist_search.update(cx, |state, cx| {
            state.set_placeholder(search_placeholder, window, cx)
        });
        self.persist_settings();
        cx.notify();
    }

    /// Target script for metadata conversion from the resolved interface language.
    fn metadata_variant(&self) -> Option<ChineseVariant> {
        self.settings.language.resolve().chinese_variant()
    }

    /// Changes the appearance preference (follow system / dark / light), re-themes and persists.
    pub fn set_appearance(&mut self, appearance: AppearancePreference, cx: &mut Context<Self>) {
        if self.settings.appearance == appearance {
            return;
        }
        self.settings.appearance = appearance;
        apply_theme(&self.settings, cx);
        self.persist_settings();
        cx.notify();
    }

    /// Changes the color theme family, re-themes and persists.
    pub fn set_color_theme(&mut self, theme: ColorTheme, cx: &mut Context<Self>) {
        if self.settings.theme == theme {
            return;
        }
        self.settings.theme = theme;
        apply_theme(&self.settings, cx);
        self.persist_settings();
        cx.notify();
    }

    /// The text currently in the form, trimmed.
    pub fn fields(&self, cx: &App) -> TagFields {
        let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        TagFields {
            title: read(&self.inputs.title),
            artist: read(&self.inputs.artist),
            album: read(&self.inputs.album),
            album_artist: read(&self.inputs.album_artist),
            genre: read(&self.inputs.genre),
            year: read(&self.inputs.year),
            track: read(&self.inputs.track),
            disc: read(&self.inputs.disc),
            comment: read(&self.inputs.comment),
        }
    }

    /// Whether the form or cover differs from what is saved on disk.
    pub fn is_dirty(&self, cx: &App) -> bool {
        self.cover_dirty || self.fields(cx) != self.saved
    }

    fn set_input(
        input: &Entity<InputState>,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value: SharedString = value.to_string().into();
        input.update(cx, |state, cx| state.set_value(value, window, cx));
    }

    fn set_inputs(&mut self, fields: &TagFields, window: &mut Window, cx: &mut Context<Self>) {
        Self::set_input(&self.inputs.title, &fields.title, window, cx);
        Self::set_input(&self.inputs.artist, &fields.artist, window, cx);
        Self::set_input(&self.inputs.album, &fields.album, window, cx);
        Self::set_input(&self.inputs.album_artist, &fields.album_artist, window, cx);
        Self::set_input(&self.inputs.genre, &fields.genre, window, cx);
        Self::set_input(&self.inputs.year, &fields.year, window, cx);
        Self::set_input(&self.inputs.track, &fields.track, window, cx);
        Self::set_input(&self.inputs.disc, &fields.disc, window, cx);
        Self::set_input(&self.inputs.comment, &fields.comment, window, cx);
    }

    /// Drops any pending lookup so its result cannot be applied to a different file.
    fn cancel_lookup(&mut self) {
        self.lookup_seq = self.lookup_seq.wrapping_add(1);
        self.lookup_pending = false;
        self.candidates = None;
        self.candidate_resolving = false;
        self.candidate_selected = None;
        self.lyrics_seq = self.lyrics_seq.wrapping_add(1);
        self.lyrics_pending = false;
        self.lyrics_popup = None;
    }

    fn set_status(&mut self, status: Status, cx: &mut Context<Self>) {
        self.status = Some(status);
        cx.notify();
    }

    /// Loads a single audio file into the editor, replacing any open track and the song list.
    pub fn open_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_lookup();
        self.folder_seq = self.folder_seq.wrapping_add(1);
        self.folder_loading = false;
        match tags::load(path) {
            Ok(track) => {
                // A single file is a one-row list, so the playlist column always reflects what
                // is open, including its cover/lyrics state for the filters.
                let entry = SongEntry::from_loaded_fields(
                    path.to_path_buf(),
                    &track.fields,
                    track.cover.is_some(),
                );
                self.folder = None;
                self.songs = vec![entry];
                self.current_song = Some(0);
                self.install_track(track, window, cx);
                self.refilter_songs(cx);
                self.playlist_scroll.scroll_to_item(0, ScrollStrategy::Top);
                let name = self
                    .track
                    .as_ref()
                    .map_or_else(String::new, |info| info.file_name.clone());
                self.status = Some(Status::info(self.texts().loaded(&name)));
            }
            Err(err) => {
                self.status = Some(Status::error(err.to_string()));
            }
        }
        cx.notify();
    }

    /// Scans `folder` recursively in the background, lists its audio files in the left sidebar
    /// and opens the first song. Any pending lookup or older scan is discarded.
    pub fn open_folder(&mut self, folder: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if !folder.is_dir() {
            let message = self.texts().folder_not_found(&folder.display().to_string());
            self.set_status(Status::error(message), cx);
            return;
        }
        self.cancel_lookup();
        self.folder_seq = self.folder_seq.wrapping_add(1);
        let seq = self.folder_seq;
        self.folder_loading = true;
        self.status = Some(Status::info(self.texts().folder_scanning()));
        cx.notify();

        let folder = folder.to_path_buf();
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let scan_folder = folder.clone();
            let songs = executor
                .spawn(async move { library::load_folder(&scan_folder) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if seq != this.folder_seq {
                    return;
                }
                this.folder_loading = false;
                if songs.is_empty() {
                    let message = this.texts().folder_empty(&folder.display().to_string());
                    this.status = Some(Status::error(message));
                    cx.notify();
                    return;
                }
                let count = songs.len();
                this.folder = Some(folder.clone());
                this.songs = songs;
                this.current_song = None;
                this.refilter_songs(cx);
                this.playlist_scroll.scroll_to_item(0, ScrollStrategy::Top);
                // `load_song` reports a detailed error when the first song cannot be parsed;
                // otherwise the status summarizes the whole folder.
                if this.load_song(0, window, cx) {
                    let message = this
                        .texts()
                        .folder_loaded(&folder.display().to_string(), count);
                    this.status = Some(Status::info(message));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Loads the song list row at `index` into the editor after the user clicked it.
    pub fn select_song(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.songs.len() {
            return;
        }
        if self.current_song == Some(index) && self.track.is_some() {
            return;
        }
        self.load_song(index, window, cx);
    }

    /// Recomputes which songs are listed from the current search text and filters.
    ///
    /// The list keeps the folder's natural order; a song must pass every active condition
    /// (search text, "No cover", "No lyrics").
    pub(crate) fn refilter_songs(&mut self, cx: &App) {
        let query = self.playlist_search.read(cx).value().trim().to_lowercase();
        self.applied_search_query = query.clone();
        let no_cover = self.filter_no_cover;
        let no_lyrics = self.filter_no_lyrics;
        if query.is_empty() && !no_cover && !no_lyrics {
            self.visible_songs = (0..self.songs.len()).collect();
            return;
        }
        self.visible_songs = self
            .songs
            .iter()
            .enumerate()
            .filter(|(_, song)| {
                if no_cover && song.has_cover {
                    return false;
                }
                if no_lyrics && song.has_lyrics {
                    return false;
                }
                query.is_empty() || song.matches_search(&query)
            })
            .map(|(index, _)| index)
            .collect();
    }

    fn after_filter_change(&mut self, cx: &mut Context<Self>) {
        self.refilter_songs(cx);
        self.playlist_scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// Sets the song-list search box (used by the clear button and tests) and re-filters.
    pub fn set_playlist_search(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.playlist_search
            .update(cx, |state, cx| state.set_value(query, window, cx));
        self.after_filter_change(cx);
    }

    pub fn clear_playlist_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_playlist_search("", window, cx);
    }

    pub fn toggle_no_cover_filter(&mut self, cx: &mut Context<Self>) {
        self.filter_no_cover = !self.filter_no_cover;
        self.after_filter_change(cx);
    }

    pub fn toggle_no_lyrics_filter(&mut self, cx: &mut Context<Self>) {
        self.filter_no_lyrics = !self.filter_no_lyrics;
        self.after_filter_change(cx);
    }

    /// Loads the song list row at `index`, marking it as the current row on success.
    fn load_song(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(path) = self.songs.get(index).map(|song| song.path.clone()) else {
            return false;
        };
        self.cancel_lookup();
        match tags::load(&path) {
            Ok(track) => {
                self.current_song = Some(index);
                self.install_track(track, window, cx);
                let name = self
                    .track
                    .as_ref()
                    .map_or_else(String::new, |info| info.file_name.clone());
                self.status = Some(Status::info(self.texts().loaded(&name)));
                cx.notify();
                true
            }
            Err(err) => {
                self.status = Some(Status::error(err.to_string()));
                cx.notify();
                false
            }
        }
    }

    fn install_track(&mut self, track: LoadedTrack, window: &mut Window, cx: &mut Context<Self>) {
        let file_name = track
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| track.path.display().to_string());
        let audio_line = track
            .audio
            .as_ref()
            .map(tags::AudioInfo::headline)
            .unwrap_or_default();
        let audio_detail = track
            .audio
            .as_ref()
            .map(tags::AudioInfo::detail)
            .unwrap_or_default();
        let duration_secs = track
            .audio
            .as_ref()
            .map(|audio| audio.duration_secs)
            .filter(|secs| *secs > 0.0);
        self.set_inputs(&track.fields, window, cx);
        self.saved = track.fields.clone();
        self.saved_cover = track.cover.clone();
        self.cover_image = track.cover.as_ref().and_then(cover_image);
        self.cover = track.cover;
        self.cover_dirty = false;
        self.track = Some(TrackInfo {
            path: track.path,
            file_name,
            format: track.format,
            audio_line,
            audio_detail,
            duration_secs,
        });
    }

    /// Handles paths dropped onto the window: a folder becomes the song list (recursively
    /// scanned), several audio files become a list of those files, and a single audio file is
    /// opened directly. Reports an error when nothing usable was dropped.
    pub fn open_dropped(&mut self, files: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        if let Some(folder) = files.iter().find(|path| path.is_dir()) {
            self.open_folder(folder, window, cx);
            return;
        }
        let audio: Vec<PathBuf> = files
            .iter()
            .filter(|path| is_audio_path(path))
            .cloned()
            .collect();
        match audio.len() {
            0 => {
                let message = self.texts().unsupported_drop();
                self.set_status(Status::error(message), cx);
            }
            1 => self.open_path(&audio[0], window, cx),
            _ => {
                self.cancel_lookup();
                self.folder_seq = self.folder_seq.wrapping_add(1);
                self.folder_loading = false;
                self.folder = None;
                self.songs = library::songs_from_paths(&audio);
                self.current_song = None;
                self.refilter_songs(cx);
                self.playlist_scroll.scroll_to_item(0, ScrollStrategy::Top);
                self.load_song(0, window, cx);
            }
        }
    }

    fn open_folder_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.first() {
                        this.open_folder(path, window, cx);
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(err)) => {
                    let message = this.texts().folder_dialog_failed(&err.to_string());
                    this.set_status(Status::error(message), cx);
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    fn open_audio_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open audio file".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.first() {
                        this.open_path(path, window, cx);
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(err)) => {
                    let message = this.texts().open_dialog_failed(&err.to_string());
                    this.set_status(Status::error(message), cx);
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    fn choose_cover_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.track.is_none() {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose cover art".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await;
            let _ = this.update_in(cx, |this, _window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.first() {
                        this.pick_cover(path, cx);
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(err)) => {
                    let message = this.texts().cover_dialog_failed(&err.to_string());
                    this.set_status(Status::error(message), cx);
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    /// Uses the image at `path` as the new cover (embedded on the next save).
    pub fn pick_cover(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.track.is_none() {
            return;
        }
        let cover = match CoverArt::from_file(path) {
            Ok(cover) => cover,
            Err(err) => {
                self.set_status(Status::error(err.to_string()), cx);
                return;
            }
        };
        let Some(image) = cover_image(&cover) else {
            let message = self.texts().cover_decode_error();
            self.set_status(Status::error(message), cx);
            return;
        };
        self.cover = Some(cover);
        self.cover_image = Some(image);
        self.cover_dirty = true;
        self.status = Some(Status::info(self.texts().cover_ready()));
        cx.notify();
    }

    /// Marks cover art for removal (applied on the next save).
    pub fn remove_cover(&mut self, cx: &mut Context<Self>) {
        if self.track.is_none() || (self.cover.is_none() && !self.cover_dirty) {
            return;
        }
        self.cover = None;
        self.cover_image = None;
        self.cover_dirty = true;
        self.status = Some(Status::info(self.texts().cover_marked_removed()));
        cx.notify();
    }

    /// Discards unsaved edits and restores the values last loaded from / saved to disk.
    pub fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.track.is_none() {
            return;
        }
        let saved = self.saved.clone();
        self.set_inputs(&saved, window, cx);
        self.cover = self.saved_cover.clone();
        self.cover_image = self.saved_cover.as_ref().and_then(cover_image);
        self.cover_dirty = false;
        self.status = Some(Status::info(self.texts().reverted()));
        cx.notify();
    }

    /// Writes the form and cover into the open file's primary tag.
    pub fn save(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.track.as_ref() else {
            return;
        };
        let fields = self.fields(cx);
        let change = if self.cover_dirty {
            match &self.cover {
                Some(cover) => CoverChange::Replace(cover.clone()),
                None => CoverChange::Remove,
            }
        } else {
            CoverChange::Keep
        };
        let result = tags::write(&info.path, &fields, &change);
        let file_name = info.file_name.clone();
        match result {
            Ok(()) => {
                self.saved = fields;
                self.saved_cover = self.cover.clone();
                self.cover_dirty = false;
                // Keep the matching song-list row in sync with the saved title/artist/cover so
                // search, the "No cover" filter and the row text reflect the file on disk.
                let has_cover = self.cover.is_some();
                if let Some(entry) = self
                    .current_song
                    .and_then(|index| self.songs.get_mut(index))
                {
                    entry.has_cover = has_cover;
                    entry.refresh_from_fields(&self.saved);
                }
                self.refilter_songs(cx);
                self.status = Some(Status::success(self.texts().saved(&file_name)));
            }
            Err(err) => {
                self.status = Some(Status::error(err.to_string()));
            }
        }
        cx.notify();
    }

    /// Handles an error returned by a provider before or during a query. Returns true when the
    /// error was handled.
    fn handle_query_source_error(
        &mut self,
        error: SourceError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = self.texts().source_error(&error);
        if error.kind == SourceErrorKind::LoginRequired {
            if self.auth.has_source(&error.source) {
                self.auth.clear_user_token(&error.source);
                self.status = Some(Status::error(message));
                cx.notify();
                self.start_qr_login_for(error.source.clone(), window, cx);
                return;
            }
        }
        self.status = Some(Status::error(message));
        cx.notify();
    }

    /// Starts a metadata lookup for the current form's Title and Artist using the selected
    /// source.
    pub fn start_lookup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.settings.lookup_source.clone();
        let Some(provider) = self.registry.metadata_arc(&source) else {
            let error = SourceError::new(source, SourceErrorKind::Unsupported);
            self.set_status(Status::error(self.texts().source_error(&error)), cx);
            return;
        };
        let Some(path) = self.track.as_ref().map(|info| info.path.clone()) else {
            let message = self.texts().lookup_needs_file(&source);
            self.set_status(Status::error(message), cx);
            return;
        };
        let title = self.inputs.title.read(cx).value().trim().to_string();
        let artist = self.inputs.artist.read(cx).value().trim().to_string();
        let album = self.inputs.album.read(cx).value().trim().to_string();
        let artist_required = self
            .registry
            .descriptor(&source)
            .is_some_and(|descriptor| descriptor.capabilities.metadata_requires_artist);
        if title.is_empty() || (artist_required && artist.is_empty()) {
            let message = self.texts().lookup_missing_fields(
                &source,
                title.is_empty(),
                artist_required && artist.is_empty(),
            );
            self.set_status(Status::error(message), cx);
            return;
        }
        if let Err(err) = self.auth.validate_for_query(&source, &self.settings) {
            self.handle_query_source_error(err, window, cx);
            return;
        }
        self.auth.prepare_source(&source, &self.settings);
        let ctx = self.provider_context(&source);
        let query = MetadataQuery {
            title: title.clone(),
            artist: artist.clone(),
            album,
        };
        if let Err(err) = provider.validate(&ctx, &query) {
            self.handle_query_source_error(err, window, cx);
            return;
        }

        self.lookup_seq = self.lookup_seq.wrapping_add(1);
        let seq = self.lookup_seq;
        self.lookup_pending = true;
        self.candidates = None;
        self.candidate_resolving = false;
        self.candidate_selected = None;
        let message = self.texts().searching(&source, &title, &artist);
        self.status = Some(Status::info(message));
        cx.notify();

        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let search_query = query.clone();
            let result = executor
                .spawn(async move {
                    let page = PageRequest {
                        page: 0,
                        page_size: CANDIDATES_PER_PAGE as u32,
                    };
                    provider.search(&ctx, &search_query, &page)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if seq != this.lookup_seq {
                    return;
                }
                this.lookup_pending = false;
                if this.track.as_ref().map(|info| &info.path) != Some(&path) {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(page) => {
                        if page.candidates.is_empty() {
                            let message = this.texts().no_matches();
                            this.status = Some(Status::error(message));
                            cx.notify();
                        } else {
                            this.open_candidate_list(
                                source.clone(),
                                title.clone(),
                                artist.clone(),
                                page.candidates,
                                page.total,
                                window,
                                cx,
                            );
                        }
                    }
                    Err(err) => this.handle_query_source_error(err, window, cx),
                }
            });
        })
        .detach();
    }

    /// Shows test-only MusicBrainz results in the candidate picker.
    #[cfg(test)]
    #[allow(dead_code)]
    fn show_musicbrainz_candidates(
        &mut self,
        title: String,
        artist: String,
        page: crate::musicbrainz::MusicBrainzSearchPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = page
            .candidates
            .into_iter()
            .map(|candidate| MetadataCandidate {
                source: SourceId::new("musicbrainz"),
                outcome: candidate.outcome,
                payload: Arc::new(crate::sources::musicbrainz::MusicBrainzPayload {
                    release_id: candidate.release_id,
                }),
            })
            .collect();
        self.open_candidate_list(
            SourceId::new("musicbrainz"),
            title,
            artist,
            items,
            page.total,
            window,
            cx,
        );
    }

    /// Shows test-only NetEase results in the candidate picker.
    #[cfg(test)]
    fn show_netease_candidates(
        &mut self,
        title: String,
        page: netease::NeteaseSearchPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = page
            .candidates
            .into_iter()
            .map(|candidate| {
                let outcome = candidate.outcome.clone();
                MetadataCandidate {
                    source: SourceId::new("netease"),
                    outcome,
                    payload: Arc::new(candidate),
                }
            })
            .collect();
        self.open_candidate_list(
            SourceId::new("netease"),
            title,
            String::new(),
            items,
            page.total,
            window,
            cx,
        );
    }

    /// Opens the picker for the first server page, converts candidate metadata to the interface
    /// language's Chinese script, and starts loading thumbnails.
    fn open_candidate_list(
        &mut self,
        source: SourceId,
        title: String,
        artist: String,
        mut items: Vec<MetadataCandidate>,
        total: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = items.len();
        if count == 0 {
            let message = self.texts().no_matches();
            self.status = Some(Status::error(message));
            cx.notify();
            return;
        }
        let variant = self.metadata_variant();
        for item in &mut items {
            convert_outcome_language(item.outcome_mut(), variant);
        }
        let paging = self
            .registry
            .descriptor(&source)
            .is_some_and(|descriptor| descriptor.capabilities.metadata_paging);
        let page_count = if paging {
            CandidateList::page_count_for_total(total)
        } else {
            1
        };
        self.candidates = Some(CandidateList {
            query: CandidateQuery {
                source,
                title,
                artist,
            },
            items,
            thumbnails: vec![None; count],
            page: 0,
            page_count,
            total,
            loading: false,
            pending_page: None,
            error: None,
        });
        self.candidate_resolving = false;
        self.candidate_selected = None;
        Self::set_input(&self.candidate_page_input, "", window, cx);
        let message = self.texts().candidates_ready(total);
        self.status = Some(Status::info(message));
        cx.notify();
        self.spawn_candidate_thumbnails(window, cx);
    }

    /// Starts loading thumbnails for the current candidate page in the background.
    fn spawn_candidate_thumbnails(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = self.candidates.as_ref() else {
            return;
        };
        let supports_thumbnails = self
            .registry
            .descriptor(&list.query.source)
            .is_some_and(|descriptor| descriptor.capabilities.metadata_thumbnails);
        if !supports_thumbnails {
            return;
        }
        let page = list.page;
        let thumbnail_items = list.items.clone();
        let seq = self.lookup_seq;
        for (index, candidate) in thumbnail_items.into_iter().enumerate() {
            let Some(provider) = self.registry.metadata_arc(&candidate.source) else {
                continue;
            };
            let ctx = self.provider_context(&candidate.source);
            let executor = cx.background_executor().clone();
            cx.spawn_in(window, async move |this, cx| {
                let bytes = executor
                    .spawn(async move { provider.thumbnail(&ctx, &candidate) })
                    .await;
                let Some(bytes) = bytes else {
                    return;
                };
                let Some(image) = raw_image(&bytes) else {
                    return;
                };
                let _ = this.update_in(cx, |this, _window, cx| {
                    if seq != this.lookup_seq {
                        return;
                    }
                    if let Some(list) = this.candidates.as_mut()
                        && list.page == page
                        && let Some(slot) = list.thumbnails.get_mut(index)
                    {
                        *slot = Some(image);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Moves the candidate picker to the previous page.
    pub fn prev_candidates_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = self.candidates.as_ref() else {
            return;
        };
        if list.loading || list.page == 0 {
            return;
        }
        self.go_to_candidates_page(list.page - 1, window, cx);
    }

    /// Moves the candidate picker to the next page.
    pub fn next_candidates_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = self.candidates.as_ref() else {
            return;
        };
        if list.loading || list.page + 1 >= list.page_count {
            return;
        }
        self.go_to_candidates_page(list.page + 1, window, cx);
    }

    /// Jumps to the 1-based page number typed into the picker's jump box, clamped to the range
    /// of available pages.
    pub fn jump_to_candidates_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self
            .candidate_page_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let Some(list) = self.candidates.as_ref() else {
            return;
        };
        if list.loading {
            return;
        }
        let Some(target_page) = parse_page_jump(&raw, list.page_count) else {
            return;
        };
        if target_page == list.page {
            Self::set_input(&self.candidate_page_input, "", window, cx);
            cx.notify();
            return;
        }
        self.go_to_candidates_page(target_page, window, cx);
    }

    /// Requests `target_page` from the current candidate source using its page size and
    /// replaces the picker's items, thumbnails and pager state.
    fn go_to_candidates_page(
        &mut self,
        target_page: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(list) = self.candidates.as_ref() else {
            return;
        };
        if list.loading || target_page >= list.page_count || target_page == list.page {
            return;
        }
        let query = list.query.clone();
        let source = query.source.clone();
        let Some(provider) = self.registry.metadata_arc(&source) else {
            return;
        };
        let paging = self
            .registry
            .descriptor(&source)
            .is_some_and(|descriptor| descriptor.capabilities.metadata_paging);
        if !paging {
            return;
        }
        self.auth.prepare_source(&source, &self.settings);
        let ctx = self.provider_context(&source);
        let seq = self.lookup_seq;
        if let Some(list) = self.candidates.as_mut() {
            list.loading = true;
            list.pending_page = Some(target_page);
            list.error = None;
        }
        Self::set_input(&self.candidate_page_input, "", window, cx);
        cx.notify();

        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let search_query = MetadataQuery {
                title: query.title.clone(),
                artist: query.artist.clone(),
                album: String::new(),
            };
            let result = executor
                .spawn(async move {
                    let page = PageRequest {
                        page: target_page,
                        page_size: CANDIDATES_PER_PAGE as u32,
                    };
                    provider.search(&ctx, &search_query, &page)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if seq != this.lookup_seq {
                    return;
                }
                let still_valid = this.candidates.as_ref().is_some_and(|list| {
                    list.loading
                        && list.pending_page == Some(target_page)
                        && list.query.source == source
                });
                if !still_valid {
                    return;
                }
                let variant = this.metadata_variant();
                match result {
                    Ok(page) => {
                        let mut items = page.candidates;
                        for item in &mut items {
                            convert_outcome_language(item.outcome_mut(), variant);
                        }
                        let count = items.len();
                        if count == 0 {
                            let message = this.texts().no_matches().to_string();
                            if let Some(list) = this.candidates.as_mut() {
                                list.loading = false;
                                list.pending_page = None;
                                list.error = Some(message);
                            }
                            cx.notify();
                            return;
                        }
                        let page_count = CandidateList::page_count_for_total(page.total);
                        if let Some(list) = this.candidates.as_mut() {
                            list.loading = false;
                            list.pending_page = None;
                            list.items = items;
                            list.thumbnails = vec![None; count];
                            list.page = target_page;
                            list.total = page.total;
                            list.page_count = page_count;
                            list.error = None;
                        }
                        this.spawn_candidate_thumbnails(window, cx);
                        cx.notify();
                    }
                    Err(err) if err.kind == SourceErrorKind::LoginRequired => {
                        this.candidates = None;
                        this.handle_query_source_error(err, window, cx);
                    }
                    Err(err) => {
                        let message = this.texts().source_error(&err);
                        if let Some(list) = this.candidates.as_mut() {
                            list.loading = false;
                            list.pending_page = None;
                            list.error = Some(message);
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Closes the search-results popup without changing the form and cancels any in-flight
    /// candidate resolution.
    pub fn close_candidates(&mut self, cx: &mut Context<Self>) {
        if self.candidates.is_none() {
            return;
        }
        self.lookup_seq = self.lookup_seq.wrapping_add(1);
        self.candidates = None;
        self.candidate_resolving = false;
        self.candidate_selected = None;
        let message = self.texts().candidate_cancelled();
        self.status = Some(Status::info(message));
        cx.notify();
    }

    /// Resolves the user's chosen candidate (fetching its cover art / song details in the
    /// background) and fills the form when it completes.
    pub fn select_candidate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.candidate_resolving {
            return;
        }
        let Some(candidate) = self
            .candidates
            .as_ref()
            .and_then(|list| list.items.get(index))
            .cloned()
        else {
            return;
        };
        let source = candidate.source.clone();
        let Some(provider) = self.registry.metadata_arc(&source) else {
            return;
        };
        let Some(path) = self.track.as_ref().map(|info| info.path.clone()) else {
            return;
        };
        let needs_resolution = self
            .registry
            .descriptor(&source)
            .is_some_and(|descriptor| descriptor.capabilities.metadata_resolution);
        if !needs_resolution {
            self.candidates = None;
            self.candidate_resolving = false;
            self.candidate_selected = None;
            self.apply_lookup_from(source, candidate.outcome, window, cx);
            return;
        }
        self.auth.prepare_source(&source, &self.settings);
        let ctx = self.provider_context(&source);
        let seq = self.lookup_seq;
        self.candidate_resolving = true;
        self.candidate_selected = Some(index);
        let message = self.texts().candidate_resolving();
        self.status = Some(Status::info(message));
        cx.notify();

        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = executor
                .spawn(async move { provider.resolve(&ctx, &candidate) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if seq != this.lookup_seq {
                    return;
                }
                this.candidate_resolving = false;
                this.candidate_selected = None;
                this.candidates = None;
                if this.track.as_ref().map(|info| &info.path) != Some(&path) {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(outcome) => this.apply_lookup_from(source, outcome, window, cx),
                    Err(err) => this.handle_query_source_error(err, window, cx),
                }
            });
        })
        .detach();
    }

    /// Searches the lyric source selected in the lyrics bar for lyrics matching the current
    /// form's Title, Artist and Album.
    pub fn start_lyric_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.settings.lyrics_source.clone();
        let Some(provider) = self.registry.lyrics_arc(&source) else {
            let error = SourceError::new(source, SourceErrorKind::Unsupported);
            self.set_status(Status::error(self.texts().source_error(&error)), cx);
            return;
        };
        let Some(path) = self.track.as_ref().map(|info| info.path.clone()) else {
            let message = self.texts().lyrics_needs_file();
            self.set_status(Status::error(message), cx);
            return;
        };
        let title = self.inputs.title.read(cx).value().trim().to_string();
        let artist = self.inputs.artist.read(cx).value().trim().to_string();
        let album = self.inputs.album.read(cx).value().trim().to_string();
        if title.is_empty() {
            let message = self.texts().lyrics_missing_title();
            self.set_status(Status::error(message), cx);
            return;
        }
        if let Err(err) = self.auth.validate_for_query(&source, &self.settings) {
            self.handle_query_source_error(err, window, cx);
            return;
        }
        self.auth.prepare_source(&source, &self.settings);
        let ctx = self.provider_context(&source);
        let query = crate::sources::LyricQuery {
            title: title.clone(),
            artist: artist.clone(),
            album,
        };
        if let Err(err) = provider.validate(&ctx, &query) {
            self.handle_query_source_error(err, window, cx);
            return;
        }

        self.lyrics_seq = self.lyrics_seq.wrapping_add(1);
        let seq = self.lyrics_seq;
        self.lyrics_pending = true;
        self.lyrics_popup = None;
        let message = self.texts().lyrics_searching_for(&title, &artist);
        self.status = Some(Status::info(message));
        cx.notify();

        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let search_query = query.clone();
            let source_for_outcome = source.clone();
            let outcome = executor
                .spawn(async move {
                    match provider.search(&ctx, &search_query) {
                        Ok(candidates) if !candidates.is_empty() => LyricSearchOutcome::Found {
                            candidates,
                            source: source_for_outcome,
                        },
                        Ok(_) => LyricSearchOutcome::Empty,
                        Err(err) => LyricSearchOutcome::Failed(err),
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if seq != this.lyrics_seq {
                    return;
                }
                this.lyrics_pending = false;
                if this.track.as_ref().map(|info| &info.path) != Some(&path) {
                    cx.notify();
                    return;
                }
                match outcome {
                    LyricSearchOutcome::Found { candidates, source } => {
                        this.show_lyric_results_from(candidates, source, cx)
                    }
                    LyricSearchOutcome::Empty => {
                        let message = this.texts().lyrics_no_matches();
                        this.status = Some(Status::error(message));
                        cx.notify();
                    }
                    LyricSearchOutcome::Failed(err) => {
                        this.handle_query_source_error(err, window, cx)
                    }
                }
            });
        })
        .detach();
    }

    /// Opens the lyric-results popup for non-empty LRCLIB results, or reports no matches.
    #[cfg(test)]
    #[allow(dead_code)]
    fn show_lyric_results(&mut self, candidates: Vec<LyricCandidate>, cx: &mut Context<Self>) {
        self.show_lyric_results_from(candidates, SourceId::new("lrclib"), cx);
    }

    /// Opens the lyric-results popup for non-empty results from `source`.
    fn show_lyric_results_from(
        &mut self,
        candidates: Vec<LyricCandidate>,
        source: SourceId,
        cx: &mut Context<Self>,
    ) {
        if candidates.is_empty() {
            self.lyrics_popup = None;
            let message = self.texts().lyrics_no_matches();
            self.status = Some(Status::error(message));
            cx.notify();
            return;
        }
        let song_album = self.inputs.album.read(cx).value().trim().to_string();
        let song_duration = self.track.as_ref().and_then(|info| info.duration_secs);
        let (candidates, matches) = rank_lyric_candidates(candidates, &song_album, song_duration);
        let count = candidates.len();
        let message = self.texts().lyrics_found_source(&source, count);
        self.lyrics_popup = Some(LyricsPopup {
            candidates,
            matches,
            preview: None,
            source,
        });
        self.status = Some(Status::info(message));
        cx.notify();
    }

    /// Expands or collapses the lyric text preview for candidate `index`.
    pub fn toggle_lyric_preview(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(popup) = self.lyrics_popup.as_mut() else {
            return;
        };
        if index >= popup.candidates.len() || !popup.candidates[index].has_lyrics() {
            return;
        }
        popup.preview = if popup.preview == Some(index) {
            None
        } else {
            Some(index)
        };
        cx.notify();
    }

    /// Closes the lyric-results popup without writing anything.
    pub fn close_lyrics_popup(&mut self, cx: &mut Context<Self>) {
        if self.lyrics_popup.is_none() {
            return;
        }
        self.lyrics_seq = self.lyrics_seq.wrapping_add(1);
        self.lyrics_popup = None;
        let message = self.texts().lyrics_cancelled();
        self.status = Some(Status::info(message));
        cx.notify();
    }

    /// Saves candidate `index`'s lyrics as `<song stem>.lrc` next to the open audio file.
    pub fn download_lyric_candidate(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(candidate) = self
            .lyrics_popup
            .as_ref()
            .and_then(|popup| popup.candidates.get(index))
            .cloned()
        else {
            return;
        };
        let Some(source) = self.lyrics_popup.as_ref().map(|popup| popup.source.clone()) else {
            return;
        };
        let can_download = self
            .registry
            .descriptor(&source)
            .is_some_and(|descriptor| descriptor.capabilities.lyrics_download);
        if !can_download {
            let error = SourceError::new(source, SourceErrorKind::Unsupported);
            let message = self.texts().source_error(&error);
            self.set_status(Status::error(message), cx);
            return;
        }
        let Some(lyrics) = candidate.lyrics().map(str::to_string) else {
            let message = self.texts().lyrics_no_text();
            self.set_status(Status::error(message), cx);
            return;
        };
        let Some(path) = self.track.as_ref().map(|info| info.path.clone()) else {
            let message = self.texts().lyrics_needs_file();
            self.set_status(Status::error(message), cx);
            return;
        };
        match crate::lrclib::save_lrc(&path, &lyrics) {
            Ok(lrc_path) => {
                self.lyrics_seq = self.lyrics_seq.wrapping_add(1);
                self.lyrics_popup = None;
                // Refresh the matching song-list row so the "No lyrics" filter and badge update.
                if let Some(entry) = self.current_song.and_then(|i| self.songs.get_mut(i)) {
                    entry.has_lyrics = true;
                    entry.lyrics_path = Some(lrc_path.clone());
                }
                self.refilter_songs(cx);
                let display = lrc_path.display().to_string();
                let message = self.texts().lyrics_downloaded(&display);
                self.status = Some(Status::success(message));
            }
            Err(err) => {
                let message = self.texts().lyrics_save_failed(&err.to_string());
                self.status = Some(Status::error(message));
            }
        }
        cx.notify();
    }

    /// Opens the NetEase QR sign-in overlay (kept as a convenience wrapper for settings/tests).
    pub fn start_qr_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_qr_login_for(netease_id(), window, cx);
    }

    /// Opens the QR sign-in overlay for `source` using its registered auth driver.
    pub fn start_qr_login_for(
        &mut self,
        source: SourceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(driver) = self.auth.driver(&source) else {
            let error = SourceError::new(source, SourceErrorKind::Unsupported);
            let message = self.texts().source_error(&error);
            self.set_status(Status::error(message), cx);
            return;
        };
        let precheck = driver.validate_login(&self.settings);
        let seq = self.auth.begin_qr_ui(source.clone());
        let (app_id, private_key) = match precheck {
            Ok(values) => values,
            Err(error) => {
                let message = self.texts().source_error(&error);
                self.auth.fail_qr(seq, error);
                self.status = Some(Status::error(message));
                cx.notify();
                return;
            }
        };
        self.auth.prepare_source(&source, &self.settings);
        let device_id = self.auth.device_id(&source);

        // Show the overlay immediately while the QR code is being created.
        let message = self.texts().netease_qr_starting();
        self.status = Some(Status::info(message));
        cx.notify();

        let settings = self.settings.clone();
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let start_driver = driver.clone();
            let start_settings = settings.clone();
            let start_device_id = device_id.clone();
            let started = executor
                .spawn(async move {
                    start_driver.begin_login(
                        &start_settings,
                        &app_id,
                        &private_key,
                        &start_device_id,
                    )
                })
                .await;
            let challenge = match started {
                Ok(challenge) => Arc::new(challenge),
                Err(error) => {
                    let _ = this.update_in(cx, |this, _window, cx| {
                        if seq != this.auth.qr_seq() {
                            return;
                        }
                        let message = this.texts().source_error(&error);
                        this.auth.fail_qr(seq, error);
                        this.status = Some(Status::error(message));
                        cx.notify();
                    });
                    return;
                }
            };

            let ui_url = challenge.url.clone();
            let ready = this.update_in(cx, |this, _window, cx| -> bool {
                if seq != this.auth.qr_seq() {
                    return false;
                }
                if !this.auth.set_qr_url(seq, ui_url) {
                    return false;
                }
                let message = this.texts().qr_status_label(&QrStatus::Waiting);
                this.status = Some(Status::info(message));
                cx.notify();
                true
            });
            if !matches!(ready, Ok(true)) {
                return;
            }

            loop {
                executor.timer(Duration::from_secs(2)).await;
                let poll_driver = driver.clone();
                let poll_settings = settings.clone();
                let poll_device = device_id.clone();
                let poll_challenge = challenge.clone();
                let poll = executor
                    .spawn(async move {
                        poll_driver.poll_login(&poll_settings, &poll_device, &poll_challenge)
                    })
                    .await;
                let keep_going = this.update_in(cx, |this, _window, cx| -> bool {
                    if seq != this.auth.qr_seq() {
                        return false;
                    }
                    let keep_going = this.apply_qr_poll_result(seq, poll);
                    cx.notify();
                    keep_going
                });
                match keep_going {
                    Ok(true) => continue,
                    _ => break,
                }
            }
        })
        .detach();
    }

    /// Applies one generic poll result to the overlay. Returns `true` while polling should continue.
    fn apply_qr_poll_result(
        &mut self,
        seq: u64,
        result: Result<crate::auth::AuthPollOutcome, SourceError>,
    ) -> bool {
        let source = self.auth.login_source().cloned().unwrap_or_else(netease_id);
        match self.auth.apply_poll(seq, result) {
            Some(QrPollAction::Waiting) => {
                let message = self.texts().qr_status_label(&QrStatus::Waiting);
                self.status = Some(Status::info(message));
                true
            }
            Some(QrPollAction::Scanned) => {
                let message = self.texts().qr_status_label(&QrStatus::Scanned);
                self.status = Some(Status::info(message));
                true
            }
            Some(QrPollAction::Expired) => {
                let message = self.texts().qr_status_label(&QrStatus::Expired);
                self.status = Some(Status::info(message));
                false
            }
            Some(QrPollAction::Confirmed) => {
                let message = self.texts().auth_login_success(&source);
                self.status = Some(Status::success(message));
                false
            }
            Some(QrPollAction::Failed(error)) => {
                let message = self.texts().source_error(&error);
                self.status = Some(Status::error(message));
                false
            }
            None => false,
        }
    }

    #[cfg(test)]
    fn apply_qr_poll(
        &mut self,
        seq: u64,
        result: Result<crate::auth::AuthPollOutcome, SourceError>,
    ) -> bool {
        self.apply_qr_poll_result(seq, result)
    }

    /// Closes the QR sign-in overlay and stops any pending poll loop.
    pub fn close_qr_login(&mut self, cx: &mut Context<Self>) {
        if self.auth.close_qr_login() {
            cx.notify();
        }
    }

    /// Clears the stored NetEase user token (the device ID and credentials are kept).
    pub fn logout_netease(&mut self, cx: &mut Context<Self>) {
        self.auth.logout(&netease_id());
        let message = self.texts().auth_logout(&netease_id());
        self.status = Some(Status::info(message));
        cx.notify();
    }

    /// Fills the form (and cover, when downloaded) from a MusicBrainz match. Populated fields are
    /// replaced; fields the match has no value for and the user's comment are left untouched.
    #[cfg(test)]
    fn apply_lookup(
        &mut self,
        outcome: LookupOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_lookup_from(SourceId::new("musicbrainz"), outcome, window, cx);
    }

    /// Fills the form (and cover, when downloaded) from a NetEase Cloud Music match.
    #[cfg(test)]
    fn apply_netease_lookup(
        &mut self,
        outcome: LookupOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_lookup_from(SourceId::new("netease"), outcome, window, cx);
    }

    fn apply_lookup_from(
        &mut self,
        source: SourceId,
        outcome: LookupOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut outcome = outcome;
        convert_outcome_language(&mut outcome, self.metadata_variant());
        if !outcome.title.is_empty() {
            Self::set_input(&self.inputs.title, &outcome.title, window, cx);
        }
        if !outcome.artist.is_empty() {
            Self::set_input(&self.inputs.artist, &outcome.artist, window, cx);
        }
        if !outcome.album.is_empty() {
            Self::set_input(&self.inputs.album, &outcome.album, window, cx);
        }
        if !outcome.album_artist.is_empty() {
            Self::set_input(&self.inputs.album_artist, &outcome.album_artist, window, cx);
        }
        if !outcome.year.is_empty() {
            Self::set_input(&self.inputs.year, &outcome.year, window, cx);
        }
        if !outcome.track.is_empty() {
            Self::set_input(&self.inputs.track, &outcome.track, window, cx);
        }
        if !outcome.disc.is_empty() {
            Self::set_input(&self.inputs.disc, &outcome.disc, window, cx);
        }
        if !outcome.genre.is_empty() {
            Self::set_input(&self.inputs.genre, &outcome.genre, window, cx);
        }

        let cover_error = outcome.cover_error.clone();
        let cover_fetched = outcome.cover.is_some();
        let mut cover_applied = false;
        let mut cover_decode_failed = false;
        if let Some(cover) = outcome.cover {
            match cover_image(&cover) {
                Some(image) => {
                    self.cover = Some(cover);
                    self.cover_image = Some(image);
                    self.cover_dirty = true;
                    cover_applied = true;
                }
                None => cover_decode_failed = true,
            }
        }

        let cover_outcome = if cover_applied {
            CoverOutcome::Added
        } else if cover_decode_failed {
            CoverOutcome::DecodeFailed
        } else if let Some(err) = cover_error.as_deref() {
            CoverOutcome::Error(err)
        } else if !cover_fetched {
            CoverOutcome::NoneFound
        } else {
            CoverOutcome::Added
        };
        let message = self.texts().filled_source(
            &source,
            &outcome.title,
            &outcome.artist,
            &outcome.album,
            outcome.score,
            cover_outcome,
        );
        self.status = Some(Status::success(message));
        cx.notify();
    }

    fn status_color(&self, kind: StatusKind, theme: &gpui_kit::component::Theme) -> Hsla {
        match kind {
            StatusKind::Info => theme.muted_foreground,
            StatusKind::Success => theme.success,
            StatusKind::Error => theme.danger,
        }
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tx = self.texts();
        TitleBar::new()
            .child(
                div()
                    .flex()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        img(self.logo.clone())
                            .w(px(26.))
                            .h(px(26.))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        Label::new("Tag Tune")
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground),
                    )
                    .child(
                        Label::new(tx.app_subtitle())
                            .text_size(px(12.))
                            .text_color(theme.muted_foreground)
                            .truncate(),
                    ),
            )
            // `occlude` keeps the title bar's drag hitbox from claiming clicks on Windows, so
            // the button receives its press instead of the OS caption handling it as a drag.
            .child(
                div().occlude().h_full().flex().items_center().child(
                    Button::new("open-settings")
                        .small()
                        .icon(IconName::Settings)
                        .label(tx.settings())
                        .tooltip(tx.settings())
                        .on_click(cx.listener(|this, _, _window, cx| this.open_settings(cx))),
                ),
            )
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tx = self.texts();
        let s = self.settings.size.scale();
        let sp = move |value: f32| px(value * s);
        div()
            .id("empty-state")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                img(self.logo.clone())
                    .w(sp(120.))
                    .h(sp(120.))
                    .object_fit(ObjectFit::Contain),
            )
            .child(
                Label::new(tx.empty_title())
                    .text_size(sp(22.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground),
            )
            .child(
                Label::new("MP3 · FLAC · OGG Vorbis · Opus · M4A · WAV · AIFF · APE · WavPack")
                    .text_color(theme.muted_foreground),
            )
            .child(div().h(px(4.)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("open-empty")
                            .primary()
                            .label(tx.open_audio())
                            .icon(music_icon())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_audio_dialog(window, cx)
                            })),
                    )
                    .child(
                        Button::new("open-folder-empty")
                            .label(tx.open_folder())
                            .icon(IconName::FolderOpen)
                            .loading(self.folder_loading)
                            .disabled(self.folder_loading)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_folder_dialog(window, cx)
                            })),
                    ),
            )
            .child(
                Label::new(tx.empty_hint())
                    .text_sm()
                    .text_color(theme.muted_foreground),
            )
    }

    fn render_field(
        &self,
        label: &'static str,
        input: &Entity<InputState>,
        id: &'static str,
        theme: &Theme,
        scale: f32,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                Label::new(label)
                    .id(SharedString::from(format!("{id}-label")))
                    .text_size(px(12. * scale))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground),
            )
            // Extra vertical padding: a taller control gives text more breathing room above/below.
            .child(
                Input::new(input)
                    .id(id)
                    .aria_label(label)
                    .w_full()
                    .small()
                    .h(px(42. * scale))
                    .py(px(10. * scale)),
            )
    }

    fn render_lyrics_bar(&self, cx: &mut Context<Self>) -> Div {
        self.render_source_bar(SourceBarKind::Lyrics, cx)
    }

    fn render_lookup_bar(&self, cx: &mut Context<Self>) -> Div {
        self.render_source_bar(SourceBarKind::Metadata, cx)
    }

    /// Generic source bar for metadata lookup or lyric lookup, driven by `SourceRegistry`.
    #[inline(never)]
    fn render_source_bar(&self, kind: SourceBarKind, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let tx = self.texts();
        let s = self.settings.size.scale();
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let border = theme.border;
        let card = theme.secondary;

        let (selected, source_id, pending, descriptors) = match kind {
            SourceBarKind::Metadata => (
                self.settings.lookup_source.clone(),
                self.settings.lookup_source.clone(),
                self.lookup_pending,
                self.registry
                    .metadata_sources()
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>(),
            ),
            SourceBarKind::Lyrics => (
                self.settings.lyrics_source.clone(),
                self.settings.lyrics_source.clone(),
                self.lyrics_pending,
                self.registry
                    .lyric_sources()
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>(),
            ),
        };
        let descriptor = self.registry.descriptor(&source_id).cloned();
        let badge_label = descriptor
            .as_ref()
            .map(|descriptor| match descriptor.icon {
                SourceIcon::Badge(label) => label,
            })
            .unwrap_or("?");
        let (title, hint, search_label) = match kind {
            SourceBarKind::Metadata => (
                tx.source_metadata_title(&source_id),
                tx.source_metadata_hint(&source_id),
                tx.source_metadata_search_label(&source_id, pending),
            ),
            SourceBarKind::Lyrics => (
                tx.source_lyrics_title(&source_id),
                tx.source_lyrics_hint(&source_id),
                if pending {
                    tx.lyrics_searching()
                } else {
                    tx.lyrics_search()
                }
                .to_string(),
            ),
        };
        let search_id = match kind {
            SourceBarKind::Metadata => "lookup-search",
            SourceBarKind::Lyrics => "lyrics-search",
        };
        let mut controls = div().flex().items_center().gap_2().w_full();
        for entry in &descriptors {
            controls =
                controls.child(self.source_bar_button(cx, kind, entry, &entry.id == &selected));
        }
        controls = controls.child(div().flex_1());
        if descriptor
            .as_ref()
            .is_some_and(|descriptor| descriptor.auth.is_some())
        {
            let status = self.auth.status(&source_id, &self.settings);
            if status != AuthStatus::NotRequired {
                let dot = match status {
                    AuthStatus::Ready => theme.success,
                    AuthStatus::MissingConfig => theme.danger,
                    _ => muted,
                };
                let label = tx.auth_status_label(&source_id, &status);
                let login_label = tx.auth_action_label(&source_id, status == AuthStatus::Ready);
                let login_source = source_id.clone();
                let login_id = match kind {
                    SourceBarKind::Metadata => format!("{}-login", source_id.as_str()),
                    SourceBarKind::Lyrics => format!("lyrics-{}-login", source_id.as_str()),
                };
                controls = controls
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(div().size(px(7.)).rounded_full().bg(dot))
                            .child(
                                Label::new(label)
                                    .id(SharedString::from(format!(
                                        "{}-{}-auth-label",
                                        kind.id_prefix(),
                                        source_id.as_str()
                                    )))
                                    .text_size(px(12. * s))
                                    .text_color(muted),
                            ),
                    )
                    .child(
                        Button::new(SharedString::from(login_id))
                            .small()
                            .label(login_label)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_qr_login_for(login_source.clone(), window, cx)
                            })),
                    );
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .min_h(px(132. * s))
            .p_3()
            .rounded(px(12. * s))
            .bg(card)
            .border_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .w_full()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(34. * s))
                            .h(px(34. * s))
                            .flex_shrink_0()
                            .rounded(px(8. * s))
                            .bg(theme.accent)
                            .child(
                                Label::new(badge_label)
                                    .id(SharedString::from(format!(
                                        "{}-bar-badge",
                                        kind.id_prefix()
                                    )))
                                    .text_size(px(11. * s))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.accent_foreground),
                            ),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Label::new(title)
                                .id(SharedString::from(format!(
                                    "{}-bar-title",
                                    kind.id_prefix()
                                )))
                                .text_size(px(13. * s))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg),
                        ),
                    )
                    .child(
                        Button::new(search_id)
                            .flex_shrink_0()
                            .label(search_label)
                            .icon(IconName::Globe)
                            .loading(pending)
                            .disabled(pending)
                            .on_click(cx.listener(move |this, _, window, cx| match kind {
                                SourceBarKind::Metadata => this.start_lookup(window, cx),
                                SourceBarKind::Lyrics => this.start_lyric_search(window, cx),
                            })),
                    ),
            )
            .child(
                Label::new(hint)
                    .id(SharedString::from(format!("{}-bar-hint", kind.id_prefix())))
                    .w_full()
                    .text_size(px(12. * s))
                    .text_color(muted),
            )
            .child(controls)
    }

    fn source_bar_button(
        &self,
        cx: &mut Context<Self>,
        kind: SourceBarKind,
        descriptor: &SourceDescriptor,
        selected: bool,
    ) -> Button {
        let tx = self.texts();
        let pending = match kind {
            SourceBarKind::Metadata => self.lookup_pending,
            SourceBarKind::Lyrics => self.lyrics_pending,
        };
        let id = SharedString::from(format!(
            "{}-source-{}",
            kind.id_prefix(),
            descriptor.id.as_str()
        ));
        let button = Button::new(id)
            .small()
            .label(tx.source_short_name(&descriptor.id))
            .disabled(pending);
        let button = if selected { button.primary() } else { button };
        let source = descriptor.id.clone();
        button.on_click(cx.listener(move |this, _, _window, cx| match kind {
            SourceBarKind::Metadata => this.set_lookup_source(source.clone(), cx),
            SourceBarKind::Lyrics => this.set_lyrics_source(source.clone(), cx),
        }))
    }

    /// Editable tag form card, split out of `render_editor` to keep stack frames small.
    #[inline(never)]
    fn render_tag_form(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let tx = self.texts();
        let s = self.settings.size.scale();
        let border = theme.border;
        let card = theme.secondary;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(12. * s))
            .bg(card)
            .border_1()
            .border_color(border)
            .child(self.render_field(tx.title(), &self.inputs.title, "field-title", &theme, s))
            .child(self.render_field(tx.artist(), &self.inputs.artist, "field-artist", &theme, s))
            .child(self.render_field(tx.album(), &self.inputs.album, "field-album", &theme, s))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(div().flex_1().min_w_0().child(self.render_field(
                        tx.album_artist(),
                        &self.inputs.album_artist,
                        "field-album-artist",
                        &theme,
                        s,
                    )))
                    .child(div().flex_1().min_w_0().child(self.render_field(
                        tx.genre(),
                        &self.inputs.genre,
                        "field-genre",
                        &theme,
                        s,
                    ))),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .w(px(132. * s))
                            .flex_shrink_0()
                            .child(self.render_field(
                                tx.year(),
                                &self.inputs.year,
                                "field-year",
                                &theme,
                                s,
                            )),
                    )
                    .child(div().flex_1().min_w_0().child(self.render_field(
                        tx.track(),
                        &self.inputs.track,
                        "field-track",
                        &theme,
                        s,
                    )))
                    .child(div().flex_1().min_w_0().child(self.render_field(
                        tx.disc(),
                        &self.inputs.disc,
                        "field-disc",
                        &theme,
                        s,
                    ))),
            )
            .child(self.render_field(
                tx.comment(),
                &self.inputs.comment,
                "field-comment",
                &theme,
                s,
            ))
    }

    fn render_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tx = self.texts();
        let s = self.settings.size.scale();
        let primary = theme.primary;
        let muted = theme.muted_foreground;
        let fg = theme.foreground;
        let border = theme.border;
        let card = theme.secondary;
        let dirty = self.is_dirty(cx);
        let info = self.track.as_ref().expect("editor requires an open track");

        // ---- Cover card + info (middle column) ----
        let mut cover_box = div()
            .id("cover-preview")
            .w_full()
            .h(px(256. * s))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10. * s))
            .overflow_hidden()
            .bg(theme.background)
            .border_1()
            .border_color(border);
        cover_box = match &self.cover_image {
            Some(image) => cover_box.child(
                img(image.clone())
                    .size_full()
                    .rounded(px(10. * s))
                    .object_fit(ObjectFit::Cover),
            ),
            None => cover_box.child(Label::new(tx.no_cover()).text_sm().text_color(muted)),
        };

        let mut cover_buttons = div().flex().gap_2().w_full().child(
            div().flex_1().min_w_0().child(
                Button::new("change-cover")
                    .label(tx.change_cover())
                    .icon(IconName::FolderOpen)
                    .w_full()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.choose_cover_dialog(window, cx)),
                    ),
            ),
        );
        if self.cover.is_some() {
            cover_buttons = cover_buttons.child(
                Button::new("remove-cover")
                    .label(tx.remove())
                    .on_click(cx.listener(|this, _, _window, cx| this.remove_cover(cx))),
            );
        }

        let path_text = info.path.display().to_string();
        let cover_card = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded(px(12. * s))
            .bg(card)
            .border_1()
            .border_color(border)
            .child(cover_box)
            .child(cover_buttons)
            .child(div().w_full().h(px(1.)).bg(border))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .w_full()
                    .child(
                        Label::new(info.file_name.clone())
                            .text_size(px(14. * s))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .truncate(),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px(px(7. * s))
                                    .py(px(2. * s))
                                    .rounded(px(6. * s))
                                    .bg(theme.muted)
                                    .child(
                                        Label::new(info.format.clone())
                                            .text_size(px(11. * s))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.muted_foreground),
                                    ),
                            )
                            .child(
                                Label::new(info.audio_line.clone())
                                    .text_size(px(12. * s))
                                    .text_color(muted),
                            ),
                    )
                    .child(
                        Label::new(info.audio_detail.clone())
                            .text_size(px(12. * s))
                            .text_color(muted),
                    )
                    .child(
                        Label::new(path_text)
                            .text_size(px(12. * s))
                            .text_color(muted)
                            .truncate(),
                    ),
            );

        let tip_card = div()
            .flex()
            .flex_col()
            .gap_1p5()
            .p_4()
            .rounded(px(12. * s))
            .bg(card)
            .border_1()
            .border_color(border)
            .child(
                Label::new(tx.tip_title())
                    .text_size(px(12. * s))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg),
            )
            .child(
                Label::new(tx.tip_body())
                    .text_size(px(12. * s))
                    .text_color(muted),
            );

        let sidebar = div()
            .id("sidebar")
            .w(px(280. * s))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_3()
            .overflow_y_scroll()
            .child(cover_card)
            .child(tip_card);

        let lookup_bar = self.render_lookup_bar(cx);
        let lyrics_bar = self.render_lyrics_bar(cx);
        let form = self.render_tag_form(cx);

        let dirty_chip = if dirty {
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(div().size(px(7.)).rounded_full().bg(primary))
                .child(
                    Label::new(tx.unsaved_chip())
                        .text_size(px(12. * s))
                        .text_color(muted),
                )
        } else {
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(div().size(px(7.)).rounded_full().bg(theme.success))
                .child(
                    Label::new(tx.saved_chip())
                        .text_size(px(12. * s))
                        .text_color(muted),
                )
        };

        let actions = div()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .child(
                Button::new("revert-changes")
                    .label(tx.revert())
                    .disabled(!dirty)
                    .on_click(cx.listener(|this, _, window, cx| this.revert(window, cx))),
            )
            .child(
                Button::new("save-changes")
                    .primary()
                    .label(tx.save())
                    .icon(IconName::Check)
                    .disabled(!dirty)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );

        let tags_scroll = div()
            .id("tags-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Label::new(tx.tags())
                            .text_size(px(16. * s))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("open-audio")
                            .label(tx.open_audio_ellipsis())
                            .icon(music_icon())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_audio_dialog(window, cx)
                            })),
                    )
                    .child(dirty_chip),
            )
            .child(lookup_bar)
            .child(lyrics_bar)
            .child(form);
        let tags_pane = div()
            .id("tags-pane")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(tags_scroll)
            .child(actions);

        div()
            .id("editor")
            .flex()
            .flex_1()
            .min_h_0()
            .gap_4()
            .p_4()
            .child(self.render_playlist_column(cx))
            .child(sidebar)
            .child(tags_pane)
    }

    /// Leftmost column of the editor: the song list with its search box and "No cover" /
    /// "No lyrics" filters. The list itself is a `uniform_list`, so only the rows inside the
    /// visible viewport are built and laid out, no matter how many songs the folder contains.
    fn render_playlist_column(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tx = self.texts();
        let s = self.settings.size.scale();
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let border = theme.border;
        let card = theme.secondary;

        let total = self.songs.len();
        let shown = self.visible_songs.len();
        let query = self.playlist_search.read(cx).value().trim().to_string();
        let filtering = !query.is_empty() || self.filter_no_cover || self.filter_no_lyrics;
        let count_label = if filtering {
            tx.playlist_filtered_count(shown, total)
        } else {
            tx.playlist_count(total)
        };
        let location: SharedString = match &self.folder {
            Some(folder) => folder.display().to_string().into(),
            None => self
                .songs
                .first()
                .map(|song| {
                    song.path
                        .parent()
                        .map(|parent| parent.display().to_string())
                        .unwrap_or_default()
                })
                .unwrap_or_default()
                .into(),
        };

        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .child(playlist_icon().small().text_color(muted))
            .child(
                Label::new(tx.playlist_title())
                    .text_size(px(13. * s))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg),
            )
            .child(div().flex_1())
            .child(
                Button::new("open-folder-playlist")
                    .small()
                    .icon(IconName::FolderOpen)
                    .tooltip(tx.open_folder_tooltip())
                    .accessibility_label(tx.open_folder())
                    .loading(self.folder_loading)
                    .disabled(self.folder_loading)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_folder_dialog(window, cx)),
                    ),
            );

        let mut column = div()
            .id("playlist-column")
            .w(px(244. * s))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(12. * s))
            .bg(card)
            .border_1()
            .border_color(border)
            .child(header);

        if self.songs.is_empty() {
            return column.child(
                div()
                    .id("playlist-empty")
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .px_2()
                    .child(
                        Label::new(tx.playlist_empty())
                            .text_size(px(12. * s))
                            .text_color(muted)
                            .text_center(),
                    ),
            );
        }

        // ---- Search box + clear button ----
        let mut search_row = div().flex().items_center().gap_1().w_full().child(
            div().flex_1().min_w_0().child(
                Input::new(&self.playlist_search)
                    .id("playlist-search")
                    .aria_label(tx.playlist_search_label())
                    .small()
                    .h(px(36. * s))
                    .py(px(6. * s))
                    .w_full(),
            ),
        );
        if !query.is_empty() {
            search_row = search_row.child(
                Button::new("playlist-search-clear")
                    .small()
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip(tx.playlist_clear_search())
                    .accessibility_label(tx.playlist_clear_search())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.clear_playlist_search(window, cx)),
                    ),
            );
        }

        // ---- "No cover" / "No lyrics" filter toggles (independent, combined with AND) ----
        let cover_button = if self.filter_no_cover {
            Button::new("filter-no-cover").primary()
        } else {
            Button::new("filter-no-cover")
        };
        let cover_button = cover_button
            .small()
            .w_full()
            .label(tx.filter_no_cover())
            .tooltip(tx.filter_no_cover_tooltip())
            .accessibility_label(tx.filter_no_cover())
            .on_click(cx.listener(|this, _, _window, cx| this.toggle_no_cover_filter(cx)));
        let lyrics_button = if self.filter_no_lyrics {
            Button::new("filter-no-lyrics").primary()
        } else {
            Button::new("filter-no-lyrics")
        };
        let lyrics_button = lyrics_button
            .small()
            .w_full()
            .label(tx.filter_no_lyrics())
            .tooltip(tx.filter_no_lyrics_tooltip())
            .accessibility_label(tx.filter_no_lyrics())
            .on_click(cx.listener(|this, _, _window, cx| this.toggle_no_lyrics_filter(cx)));
        let filters = div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .child(div().flex_1().min_w_0().child(cover_button))
            .child(div().flex_1().min_w_0().child(lyrics_button));

        column = column
            .child(
                Label::new(SharedString::from(count_label))
                    .text_size(px(11.5 * s))
                    .text_color(muted)
                    .truncate(),
            )
            .child(
                Label::new(location)
                    .text_size(px(11.5 * s))
                    .text_color(muted)
                    .truncate(),
            )
            .child(search_row)
            .child(filters)
            .child(div().w_full().h(px(1.)).bg(border));

        if shown == 0 {
            return column.child(
                div()
                    .id("playlist-no-results")
                    .role(Role::Status)
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .px_2()
                    .child(
                        Label::new(tx.playlist_no_results())
                            .text_size(px(12. * s))
                            .text_color(muted)
                            .text_center(),
                    ),
            );
        }

        let list = uniform_list(
            "song-list",
            shown,
            cx.processor(|this: &mut Self, range: Range<usize>, window, cx| {
                this.render_song_list_range(range, window, cx)
            }),
        )
        .flex_1()
        .size_full()
        .with_sizing_behavior(ListSizingBehavior::Auto)
        .track_scroll(&self.playlist_scroll);

        column.child(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(list)
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .w(Scrollbar::width())
                        .child(
                            Scrollbar::vertical(&self.playlist_scroll)
                                .viewport_from_layout()
                                .max_fps(60),
                        ),
                ),
        )
    }

    /// Pill labels shown at the end of a song row for the metadata it lacks: embedded cover
    /// art and a sibling lyric file.
    fn song_missing_tags(&self, song: &SongEntry) -> Vec<&'static str> {
        let tx = self.texts();
        let mut tags = Vec::new();
        if !song.has_cover {
            tags.push(tx.filter_no_cover());
        }
        if !song.has_lyrics {
            tags.push(tx.filter_no_lyrics());
        }
        tags
    }

    /// Small capsule-shaped tag using the active theme's primary color: a tinted primary
    /// background with primary text. On the selected (primary-filled) row it switches to the
    /// primary foreground color so the pill stays readable.
    fn render_song_tag(
        &self,
        label: &'static str,
        selected: bool,
        theme: &Theme,
        id: SharedString,
    ) -> impl IntoElement {
        let s = self.settings.size.scale();
        let (bg, fg) = if selected {
            (
                theme.primary_foreground.opacity(0.2),
                theme.primary_foreground,
            )
        } else {
            (theme.primary.opacity(0.14), theme.primary)
        };
        div()
            .flex()
            .items_center()
            .justify_center()
            .h(px(16. * s))
            .px(px(6. * s))
            .rounded_full()
            .bg(bg)
            .flex_shrink_0()
            .child(
                Label::new(label)
                    .id(id)
                    .text_size(px(9.5 * s))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg),
            )
    }

    /// Builds only the song rows in `range` (indices into `visible_songs`) for the virtualized
    /// list. Each row has the uniform height the list measured, so scrolling stays smooth even
    /// for folders with thousands of songs.
    fn render_song_list_range(
        &mut self,
        range: Range<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let s = self.settings.size.scale();
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let row_height = px(50. * s);

        range
            .filter_map(|visible_index| {
                let song_index = *self.visible_songs.get(visible_index)?;
                let song = self.songs.get(song_index)?;
                let selected = self.current_song == Some(song_index);
                let title_color = if selected {
                    theme.primary_foreground
                } else {
                    fg
                };
                let sub_color = if selected {
                    theme.primary_foreground.opacity(0.75)
                } else {
                    muted
                };
                let mut content = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .min_w_0()
                    .child(
                        div()
                            .w(px(22. * s))
                            .flex_shrink_0()
                            .flex()
                            .justify_end()
                            .child(
                                Label::new(SharedString::from((song_index + 1).to_string()))
                                    .id(SharedString::from(format!("song-{song_index}-number")))
                                    .text_size(px(11.5 * s))
                                    .text_color(sub_color),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap_0p5()
                            .flex_1()
                            .min_w_0()
                            .child(
                                Label::new(SharedString::from(song.title.clone()))
                                    .id(SharedString::from(format!("song-{song_index}-title")))
                                    .text_size(px(13. * s))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(title_color)
                                    .truncate(),
                            )
                            .child(
                                Label::new(SharedString::from(song.subtitle().to_string()))
                                    .id(SharedString::from(format!("song-{song_index}-subtitle")))
                                    .text_size(px(11.5 * s))
                                    .text_color(sub_color)
                                    .truncate(),
                            ),
                    );
                let missing_tags = self.song_missing_tags(song);
                if !missing_tags.is_empty() {
                    content = content.child(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .justify_center()
                            .gap(px(2. * s))
                            .flex_shrink_0()
                            .children(missing_tags.into_iter().enumerate().map(
                                |(tag_index, label)| {
                                    self.render_song_tag(
                                        label,
                                        selected,
                                        &theme,
                                        SharedString::from(format!(
                                            "song-{song_index}-tag-{tag_index}"
                                        )),
                                    )
                                },
                            )),
                    );
                }
                let button = Button::new(SharedString::from(format!("song-{song_index}")))
                    .w_full()
                    .h_full()
                    .accessibility_label(song.title.clone());
                let button = if selected {
                    button.primary()
                } else {
                    button.ghost()
                };
                Some(
                    div()
                        .h(row_height)
                        .w_full()
                        .pr(px(6. * s))
                        .child(
                            button
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_song(song_index, window, cx)
                                }))
                                .child(content),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tx = self.texts();
        let s = self.settings.size.scale();
        let (message, color) = match &self.status {
            Some(status) => (status.text.clone(), self.status_color(status.kind, &theme)),
            None if self.track.is_some() => (
                tx.footer_default_editor().to_string(),
                theme.muted_foreground,
            ),
            None => (tx.footer_default_open().to_string(), theme.muted_foreground),
        };
        div()
            .flex()
            .items_center()
            .h(px(36.))
            .px_5()
            .bg(theme.status_bar)
            .border_t_1()
            .border_color(theme.status_bar_border)
            .child(
                div().id("status").role(Role::Status).min_w_0().child(
                    Label::new(message)
                        .text_size(px(12. * s))
                        .text_color(color)
                        .truncate(),
                ),
            )
    }

    fn choice_button(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        label: &'static str,
        selected: bool,
        on_select: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Div {
        let button = Button::new(id).label(label).w_full();
        let button = if selected { button.primary() } else { button };
        div().flex_1().min_w_0().child(
            button.on_click(cx.listener(move |this, _, window, cx| on_select(this, window, cx))),
        )
    }

    fn render_settings_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tx = self.texts();
        let s = self.settings.size.scale();
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let border = theme.border;

        let section = |title: &'static str, id: &'static str, row: Div| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    Label::new(title)
                        .id(id)
                        .text_size(px(13. * s))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg),
                )
                .child(row)
        };

        let size_row = div()
            .flex()
            .gap_2()
            .w_full()
            .child(self.choice_button(
                cx,
                "settings-size-small",
                tx.size_small(),
                self.settings.size == UiSize::Small,
                |this, _window, cx| this.set_size(UiSize::Small, cx),
            ))
            .child(self.choice_button(
                cx,
                "settings-size-medium",
                tx.size_medium(),
                self.settings.size == UiSize::Medium,
                |this, _window, cx| this.set_size(UiSize::Medium, cx),
            ))
            .child(self.choice_button(
                cx,
                "settings-size-large",
                tx.size_large(),
                self.settings.size == UiSize::Large,
                |this, _window, cx| this.set_size(UiSize::Large, cx),
            ));

        let language_row = div()
            .flex()
            .gap_2()
            .w_full()
            .child(self.choice_button(
                cx,
                "settings-lang-system",
                tx.language_system(),
                self.settings.language == LanguagePreference::System,
                |this, window, cx| this.set_language(LanguagePreference::System, window, cx),
            ))
            .child(self.choice_button(
                cx,
                "settings-lang-en",
                tx.language_english(),
                self.settings.language == LanguagePreference::En,
                |this, window, cx| this.set_language(LanguagePreference::En, window, cx),
            ))
            .child(self.choice_button(
                cx,
                "settings-lang-zh",
                tx.language_simplified(),
                self.settings.language == LanguagePreference::Zh,
                |this, window, cx| this.set_language(LanguagePreference::Zh, window, cx),
            ))
            .child(self.choice_button(
                cx,
                "settings-lang-zh-hant",
                tx.language_traditional(),
                self.settings.language == LanguagePreference::ZhHant,
                |this, window, cx| this.set_language(LanguagePreference::ZhHant, window, cx),
            ));

        let appearance_row = div()
            .flex()
            .gap_2()
            .w_full()
            .child(self.choice_button(
                cx,
                "settings-theme-system",
                tx.appearance_system(),
                self.settings.appearance == AppearancePreference::System,
                |this, _window, cx| this.set_appearance(AppearancePreference::System, cx),
            ))
            .child(self.choice_button(
                cx,
                "settings-theme-dark",
                tx.appearance_dark(),
                self.settings.appearance == AppearancePreference::Dark,
                |this, _window, cx| this.set_appearance(AppearancePreference::Dark, cx),
            ))
            .child(self.choice_button(
                cx,
                "settings-theme-light",
                tx.appearance_light(),
                self.settings.appearance == AppearancePreference::Light,
                |this, _window, cx| this.set_appearance(AppearancePreference::Light, cx),
            ));

        // ---- Color theme family (Default + bundled official gpui-component themes) ----
        let color_button = |cx: &mut Context<Self>, id: &'static str, theme: ColorTheme| {
            self.choice_button(
                cx,
                id,
                tx.theme_name(theme),
                self.settings.theme == theme,
                move |this, _window, cx| this.set_color_theme(theme, cx),
            )
        };
        let theme_row_one = div()
            .flex()
            .gap_2()
            .w_full()
            .child(color_button(
                cx,
                "settings-color-default",
                ColorTheme::Default,
            ))
            .child(color_button(cx, "settings-color-ayu", ColorTheme::Ayu))
            .child(color_button(
                cx,
                "settings-color-catppuccin",
                ColorTheme::Catppuccin,
            ))
            .child(color_button(
                cx,
                "settings-color-everforest",
                ColorTheme::Everforest,
            ));
        let theme_row_two = div()
            .flex()
            .gap_2()
            .w_full()
            .child(color_button(
                cx,
                "settings-color-flexoki",
                ColorTheme::Flexoki,
            ))
            .child(color_button(
                cx,
                "settings-color-gruvbox",
                ColorTheme::Gruvbox,
            ))
            .child(color_button(
                cx,
                "settings-color-solarized",
                ColorTheme::Solarized,
            ))
            .child(div().flex_1().min_w_0());
        let theme_rows = div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .child(theme_row_one)
            .child(theme_row_two);

        // ---- NetEase Cloud Music account (credentials come from env / settings.json) ----
        let account_signed_in = self.netease_signed_in();
        let (app_id, private_key) = self.netease_credentials();
        let credentials_ready = !app_id.is_empty() && !private_key.is_empty();
        let account_dot = if account_signed_in {
            theme.success
        } else if credentials_ready {
            muted
        } else {
            theme.danger
        };
        let account_label = if account_signed_in {
            tx.netease_account_signed_in()
        } else if credentials_ready {
            tx.netease_account_signed_out()
        } else {
            tx.netease_credentials_short()
        };
        let login_label = if account_signed_in {
            tx.netease_relogin()
        } else {
            tx.netease_login()
        };
        let mut account_row = div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .child(
                div()
                    .size(px(7.))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(account_dot),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Label::new(account_label)
                        .text_size(px(12. * s))
                        .text_color(muted),
                ),
            )
            .child(
                Button::new("settings-netease-login")
                    .small()
                    .label(login_label)
                    .on_click(cx.listener(|this, _, window, cx| this.start_qr_login(window, cx))),
            );
        if self.auth.has_user_token(&netease_id()) {
            account_row = account_row.child(
                Button::new("settings-netease-logout")
                    .small()
                    .label(tx.netease_logout())
                    .on_click(cx.listener(|this, _, _window, cx| this.logout_netease(cx))),
            );
        }

        // Scrollable sections keep the header and Done button always visible, even at Large size
        // where the dialog is taller than the minimum window height.
        let sections = div()
            .id("settings-scroll")
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(section(
                tx.settings_size(),
                "settings-section-size",
                size_row,
            ))
            .child(div().w_full().h(px(1.)).bg(border))
            .child(section(
                tx.settings_language(),
                "settings-section-language",
                language_row,
            ))
            .child(div().w_full().h(px(1.)).bg(border))
            .child(section(
                tx.settings_appearance(),
                "settings-section-appearance",
                appearance_row,
            ))
            .child(div().w_full().h(px(1.)).bg(border))
            .child(section(
                tx.settings_theme(),
                "settings-section-theme",
                theme_rows,
            ))
            .child(div().w_full().h(px(1.)).bg(border))
            .child(section(
                tx.settings_netease(),
                "settings-section-netease",
                account_row,
            ));

        let card = div()
            .id("settings-dialog")
            .w(px(500. * s))
            .max_h(relative(0.94))
            .flex()
            .flex_col()
            .gap_4()
            .p_5()
            .rounded(px(14. * s))
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(border)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(IconName::Settings).small().text_color(muted))
                    .child(
                        Label::new(tx.settings_title())
                            .text_size(px(16. * s))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("settings-x")
                            .small()
                            .icon(IconName::Close)
                            .accessibility_label(tx.close_settings())
                            .on_click(cx.listener(|this, _, _window, cx| this.close_settings(cx))),
                    ),
            )
            .child(sections)
            .child(
                div().flex().justify_end().child(
                    Button::new("settings-done")
                        .primary()
                        .label(tx.done())
                        .on_click(cx.listener(|this, _, _window, cx| this.close_settings(cx))),
                ),
            );

        div()
            .id("settings-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.overlay)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_settings(cx)),
            )
            .child(card)
    }

    fn render_candidates_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tx = self.texts();
        let s = self.settings.size.scale();
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let border = theme.border;

        let mut rows = Vec::new();
        // (current page, page count, overall total, loading next page)
        let mut page_info: Option<(usize, usize, usize, bool)> = None;
        let mut page_error: Option<String> = None;
        if let Some(list) = self.candidates.as_ref() {
            page_info = Some((list.page, list.page_count, list.total, list.loading));
            page_error = list.error.clone();
            for (index, candidate) in list.items.iter().enumerate() {
                let outcome = candidate.outcome();
                let title_line: SharedString = if outcome.artist.is_empty() {
                    outcome.title.clone().into()
                } else {
                    format!("{} — {}", outcome.title, outcome.artist).into()
                };
                let mut meta_parts: Vec<String> = Vec::new();
                if !outcome.album.is_empty() {
                    meta_parts.push(outcome.album.clone());
                }
                if !outcome.year.is_empty() {
                    meta_parts.push(outcome.year.clone());
                }
                if !outcome.track.is_empty() {
                    meta_parts.push(format!("{} {}", tx.track(), outcome.track));
                }
                let meta_line: Option<SharedString> = if meta_parts.is_empty() {
                    None
                } else {
                    Some(meta_parts.join(" · ").into())
                };
                let id: SharedString = format!("candidate-{index}").into();
                let selected = self.candidate_selected == Some(index);

                let mut thumb_box = div()
                    .size(px(44. * s))
                    .flex_shrink_0()
                    .rounded(px(6. * s))
                    .overflow_hidden()
                    .bg(theme.accent)
                    .flex()
                    .items_center()
                    .justify_center();
                if let Some(image) = list.thumbnails.get(index).and_then(|thumb| thumb.as_ref()) {
                    thumb_box = thumb_box
                        .child(img(image.clone()).size_full().object_fit(ObjectFit::Cover));
                } else {
                    thumb_box = thumb_box.child(
                        Label::new("♪")
                            .id(SharedString::from(format!("candidate-{index}-thumb")))
                            .text_size(px(18. * s))
                            .text_color(muted),
                    );
                }

                let mut content = div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_0p5()
                    .flex_1()
                    .min_w_0()
                    .child(
                        Label::new(title_line.clone())
                            .id(SharedString::from(format!("candidate-{index}-title")))
                            .text_size(px(13. * s))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .truncate(),
                    );
                if let Some(meta_line) = meta_line {
                    content = content.child(
                        Label::new(meta_line)
                            .id(SharedString::from(format!("candidate-{index}-meta")))
                            .text_size(px(11.5 * s))
                            .text_color(muted)
                            .truncate(),
                    );
                }
                let row = div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .w_full()
                    .min_w_0()
                    .child(thumb_box)
                    .child(content);
                let button = Button::new(id)
                    .w_full()
                    .h(px(62. * s))
                    .disabled(self.candidate_resolving)
                    .loading(selected)
                    .accessibility_label(title_line)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_candidate(index, window, cx)
                    }));
                rows.push(button.child(row));
            }
        }

        let list = div()
            .id("candidate-list")
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .flex_1()
            .min_h_0()
            .max_h(px(600. * s))
            .overflow_y_scrollbar()
            .children(rows);

        let footer = match page_info {
            Some((page, pages, total, loading)) => {
                let total_label = Label::new(SharedString::from(tx.candidates_total(total)))
                    .text_size(px(12. * s))
                    .text_color(muted);
                let mut controls = div().flex().items_center().gap_2();
                if pages > 1 {
                    controls = controls
                        .child(
                            Button::new("candidates-prev")
                                .small()
                                .label(tx.candidates_prev())
                                .disabled(page == 0 || loading)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.prev_candidates_page(window, cx)
                                })),
                        )
                        .child(
                            Label::new(SharedString::from(tx.candidates_page(page + 1, pages)))
                                .text_size(px(12. * s))
                                .text_color(muted),
                        )
                        .child(
                            Button::new("candidates-next")
                                .small()
                                .label(tx.candidates_next())
                                .loading(loading)
                                .disabled(page + 1 >= pages || loading)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.next_candidates_page(window, cx)
                                })),
                        );
                }
                controls = controls.child(total_label);
                if pages > 1 {
                    controls = controls.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .ml_2()
                            .child(
                                Label::new(tx.candidates_jump_label())
                                    .text_size(px(12. * s))
                                    .text_color(muted),
                            )
                            .child(
                                Input::new(&self.candidate_page_input)
                                    .id("candidates-page-input")
                                    .aria_label(tx.candidates_jump_label())
                                    .small()
                                    .h(px(34. * s))
                                    .w(px(60. * s))
                                    .py(px(6. * s))
                                    .disabled(loading),
                            )
                            .child(
                                Button::new("candidates-go")
                                    .small()
                                    .label(tx.candidates_jump())
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.jump_to_candidates_page(window, cx)
                                    })),
                            ),
                    );
                }
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .child(controls)
                    .child(
                        Button::new("candidate-cancel")
                            .label(tx.candidates_cancel())
                            .on_click(
                                cx.listener(|this, _, _window, cx| this.close_candidates(cx)),
                            ),
                    )
            }
            None => div(),
        };

        let mut card = div()
            .id("candidate-dialog")
            .w(px(600. * s))
            .max_h(relative(0.9))
            .flex()
            .flex_col()
            .gap_3()
            .p_5()
            .rounded(px(14. * s))
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(border)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(IconName::Globe).small().text_color(muted))
                    .child(
                        Label::new(tx.candidates_title())
                            .text_size(px(16. * s))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("candidate-x")
                            .small()
                            .icon(IconName::Close)
                            .accessibility_label(tx.candidates_close())
                            .on_click(
                                cx.listener(|this, _, _window, cx| this.close_candidates(cx)),
                            ),
                    ),
            )
            .child(
                Label::new(tx.candidates_hint())
                    .text_size(px(12. * s))
                    .text_color(muted),
            )
            .child(list);
        if let Some(error) = page_error {
            card = card.child(
                Label::new(error)
                    .text_size(px(12. * s))
                    .text_color(theme.danger)
                    .text_center(),
            );
        }
        let card = card.child(footer);

        div()
            .id("candidate-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.overlay)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_candidates(cx)),
            )
            .child(card)
    }

    fn format_lyric_duration(secs: Option<f64>) -> Option<String> {
        let secs = secs.filter(|value| *value > 0.0)?.round() as u64;
        Some(format!("{}:{:02}", secs / 60, secs % 60))
    }

    fn render_lyrics_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tx = self.texts();
        let s = self.settings.size.scale();
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let border = theme.border;

        let mut rows = Vec::new();
        if let Some(popup) = self.lyrics_popup.as_ref() {
            let source_can_download = self
                .registry
                .descriptor(&popup.source)
                .is_some_and(|descriptor| descriptor.capabilities.lyrics_download);
            for (index, candidate) in popup.candidates.iter().enumerate() {
                let title_line: SharedString = if candidate.artist.is_empty() {
                    candidate.title.clone().into()
                } else {
                    format!("{} — {}", candidate.title, candidate.artist).into()
                };
                let mut meta_parts: Vec<String> = Vec::new();
                if !candidate.album.is_empty() {
                    meta_parts.push(candidate.album.clone());
                }
                if let Some(duration) = Self::format_lyric_duration(candidate.duration_secs) {
                    meta_parts.push(duration);
                }
                let meta_line: Option<SharedString> = if meta_parts.is_empty() {
                    None
                } else {
                    Some(meta_parts.join(" · ").into())
                };
                let matched = popup.matches.get(index).copied().unwrap_or_default();
                let (badge_label, badge_color) = if candidate.instrumental {
                    (tx.lyrics_instrumental_badge(), muted)
                } else if candidate.has_synced_lyrics() {
                    (tx.lyrics_synced_badge(), theme.primary)
                } else if candidate.has_lyrics() {
                    (tx.lyrics_plain_badge(), muted)
                } else {
                    (tx.lyrics_no_lyrics_badge(), muted)
                };
                let badge = div()
                    .flex_shrink_0()
                    .px(px(7. * s))
                    .py(px(2. * s))
                    .rounded_full()
                    .bg(theme.muted)
                    .child(
                        Label::new(badge_label)
                            .id(SharedString::from(format!("lyric-badge-{index}")))
                            .text_size(px(10. * s))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(badge_color),
                    );

                let mut info = div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_0p5()
                    .flex_1()
                    .min_w_0()
                    .child(
                        Label::new(title_line.clone())
                            .id(SharedString::from(format!("lyric-title-{index}")))
                            .text_size(px(13. * s))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .truncate(),
                    );
                if let Some(meta_line) = meta_line {
                    info = info.child(
                        Label::new(meta_line)
                            .id(SharedString::from(format!("lyric-meta-{index}")))
                            .text_size(px(11.5 * s))
                            .text_color(muted)
                            .truncate(),
                    );
                }
                if matched.score() > 0 {
                    let mut match_tags = div().flex().items_center().gap_1p5().flex_wrap();
                    if matched.album {
                        match_tags = match_tags.child(
                            div()
                                .px(px(6. * s))
                                .py(px(1. * s))
                                .rounded_full()
                                .bg(theme.primary.opacity(0.18))
                                .child(
                                    Label::new(tx.lyrics_match_album())
                                        .id(SharedString::from(format!(
                                            "lyric-match-album-{index}"
                                        )))
                                        .text_size(px(9.5 * s))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.primary),
                                ),
                        );
                    }
                    if matched.duration {
                        match_tags = match_tags.child(
                            div()
                                .px(px(6. * s))
                                .py(px(1. * s))
                                .rounded_full()
                                .bg(theme.primary.opacity(0.18))
                                .child(
                                    Label::new(tx.lyrics_match_duration())
                                        .id(SharedString::from(format!(
                                            "lyric-match-duration-{index}"
                                        )))
                                        .text_size(px(9.5 * s))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.primary),
                                ),
                        );
                    }
                    info = info.child(match_tags);
                }

                let previewing = popup.preview == Some(index);
                let has_lyrics = candidate.has_lyrics();
                let preview_button = if has_lyrics {
                    Some(
                        Button::new(SharedString::from(format!("lyric-preview-{index}")))
                            .small()
                            .label(if previewing {
                                tx.lyrics_hide_preview()
                            } else {
                                tx.lyrics_preview()
                            })
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.toggle_lyric_preview(index, cx)
                            })),
                    )
                } else {
                    None
                };
                let download_button =
                    Button::new(SharedString::from(format!("lyric-download-{index}")))
                        .small()
                        .primary()
                        .label(tx.lyrics_download())
                        .disabled(!has_lyrics || !source_can_download)
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.download_lyric_candidate(index, cx)
                        }));

                let (row_bg, row_border) = if matched.is_full() {
                    (theme.primary.opacity(0.14), theme.primary)
                } else if matched.score() > 0 {
                    (theme.primary.opacity(0.06), theme.primary.opacity(0.5))
                } else {
                    (theme.secondary, border)
                };
                let mut row = div()
                    .id(SharedString::from(format!("lyric-candidate-{index}")))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .w_full()
                    .p_3()
                    .rounded(px(10. * s))
                    .bg(row_bg)
                    .border_1()
                    .border_color(row_border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .w_full()
                            .min_w_0()
                            .child(info)
                            .child(badge)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .flex_shrink_0()
                                    .children(preview_button)
                                    .child(download_button),
                            ),
                    );
                if previewing && let Some(lyrics) = candidate.lyrics() {
                    let preview_box = div()
                        .id(SharedString::from(format!("lyric-preview-text-{index}")))
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .w_full()
                        .max_h(px(220. * s))
                        .overflow_y_scrollbar()
                        .p_3()
                        .pr(px(18. * s))
                        .rounded(px(8. * s))
                        .bg(theme.background)
                        .border_1()
                        .border_color(border)
                        .child(
                            Label::new(tx.lyrics_preview_label())
                                .id(SharedString::from(format!("lyric-preview-title-{index}")))
                                .text_size(px(11. * s))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted),
                        )
                        .children(lyrics.lines().enumerate().map(|(line_index, line)| {
                            let text = if line.trim().is_empty() {
                                " ".to_string()
                            } else {
                                line.to_string()
                            };
                            Label::new(SharedString::from(text))
                                .id(SharedString::from(format!(
                                    "lyric-preview-line-{index}-{line_index}"
                                )))
                                .text_size(px(12. * s))
                                .text_color(fg)
                        }));
                    row = row.child(preview_box);
                }
                rows.push(row);
            }
        }

        let source_label = self
            .lyrics_popup
            .as_ref()
            .map(|popup| tx.source_name(&popup.source))
            .unwrap_or_else(|| tx.lyrics_source_lrclib().to_string());
        let source_badge = div()
            .px(px(7. * s))
            .py(px(2. * s))
            .rounded_full()
            .bg(theme.primary.opacity(0.16))
            .child(
                Label::new(SharedString::from(source_label))
                    .id("lyric-source-badge")
                    .text_size(px(10. * s))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.primary),
            );

        let list = div()
            .id("lyric-list")
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .flex_1()
            .min_h_0()
            .max_h(px(520. * s))
            .overflow_y_scrollbar()
            .children(rows);

        let card = div()
            .id("lyric-dialog")
            .w(px(680. * s))
            .max_h(relative(0.9))
            .flex()
            .flex_col()
            .gap_3()
            .p_5()
            .rounded(px(14. * s))
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(border)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(IconName::Globe).small().text_color(muted))
                    .child(
                        Label::new(tx.lyrics_popup_title())
                            .text_size(px(16. * s))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg),
                    )
                    .child(source_badge)
                    .child(div().flex_1())
                    .child(
                        Button::new("lyric-x")
                            .small()
                            .icon(IconName::Close)
                            .accessibility_label(tx.lyrics_close())
                            .on_click(
                                cx.listener(|this, _, _window, cx| this.close_lyrics_popup(cx)),
                            ),
                    ),
            )
            .child(
                Label::new(tx.lyrics_popup_hint())
                    .text_size(px(12. * s))
                    .text_color(muted),
            )
            .child(list)
            .child(
                div().flex().justify_end().child(
                    Button::new("lyric-cancel")
                        .label(tx.lyrics_cancel())
                        .on_click(cx.listener(|this, _, _window, cx| this.close_lyrics_popup(cx))),
                ),
            );

        div()
            .id("lyrics-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.overlay)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_lyrics_popup(cx)),
            )
            .child(card)
    }

    /// Renders `url` as a crisp QR code made of square modules (with a white quiet zone).
    fn render_qr_matrix(&self, url: &str, s: f32) -> Div {
        let Ok(code) = QrCode::new(url.as_bytes()) else {
            return div().child(
                Label::new("QR")
                    .text_size(px(12. * s))
                    .text_color(hex_color(0x111827)),
            );
        };
        let width = code.width();
        let colors = code.to_colors();
        let target = 188.0 * s;
        let module = (target / width as f32).floor().max(2.0);
        let mut rows = Vec::with_capacity(width);
        for y in 0..width {
            let mut row = div().flex().flex_row();
            for x in 0..width {
                let dark = colors[y * width + x] == QrColor::Dark;
                row = row.child(
                    div()
                        .w(px(module))
                        .h(px(module))
                        .flex_shrink_0()
                        .bg(if dark {
                            hex_color(0x111827)
                        } else {
                            hex_color(0xffffff)
                        }),
                );
            }
            rows.push(row);
        }
        div()
            .p(px(12. * s))
            .rounded(px(8. * s))
            .bg(hex_color(0xffffff))
            .border_1()
            .border_color(hex_color(0xe4e4e7))
            .flex()
            .flex_col()
            .children(rows)
    }

    fn render_qr_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tx = self.texts();
        let s = self.settings.size.scale();
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let border = theme.border;

        let login_source = self.auth.login_source().cloned().unwrap_or_else(netease_id);
        let (status_text, status_color, show_qr, retry_label) = match self.auth.login_ui() {
            Some(ui) => {
                let status_text = tx.qr_status_label(&ui.status);
                match &ui.status {
                    QrStatus::Starting => (status_text, muted, false, None),
                    QrStatus::Waiting => (status_text, muted, ui.url.is_some(), None),
                    QrStatus::Scanned => (status_text, theme.success, ui.url.is_some(), None),
                    QrStatus::Expired => (
                        status_text,
                        theme.danger,
                        false,
                        Some(tx.auth_qr_refresh(&login_source)),
                    ),
                    QrStatus::Failed(_) => (
                        status_text,
                        theme.danger,
                        false,
                        Some(tx.auth_qr_retry(&login_source)),
                    ),
                }
            }
            None => (String::new(), muted, false, None),
        };

        let status_label = Label::new(status_text)
            .text_size(px(12. * s))
            .text_color(status_color)
            .text_center();
        let mut body = div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .w_full()
            .min_h(px(212. * s));
        if show_qr {
            let url = self
                .auth
                .login_ui()
                .and_then(|ui| ui.url.as_deref())
                .unwrap_or("");
            body = body
                .child(
                    div()
                        .flex()
                        .justify_center()
                        .w_full()
                        .child(self.render_qr_matrix(url, s)),
                )
                .child(status_label);
        } else {
            body = body.child(div().px_4().child(status_label));
        }
        if let Some(label) = retry_label {
            let source = self.auth.login_source().cloned().unwrap_or_else(netease_id);
            body = body.child(
                Button::new("netease-login-retry")
                    .primary()
                    .label(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_qr_login_for(source.clone(), window, cx)
                    })),
            );
        }

        let card = div()
            .id("netease-login-dialog")
            .w(px(400. * s))
            .flex()
            .flex_col()
            .gap_4()
            .p_5()
            .rounded(px(14. * s))
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(border)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(IconName::Globe).small().text_color(muted))
                    .child(
                        Label::new(tx.auth_login_title(&login_source))
                            .text_size(px(16. * s))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("netease-login-x")
                            .small()
                            .icon(IconName::Close)
                            .accessibility_label(SharedString::from(
                                tx.auth_qr_close(&login_source),
                            ))
                            .on_click(cx.listener(|this, _, _window, cx| this.close_qr_login(cx))),
                    ),
            )
            .child(
                Label::new(tx.auth_login_desc(&login_source))
                    .text_size(px(12. * s))
                    .text_color(muted),
            )
            .child(body)
            .child(
                div().flex().justify_end().child(
                    Button::new("netease-login-cancel")
                        .label(SharedString::from(tx.auth_qr_cancel(&login_source)))
                        .on_click(cx.listener(|this, _, _window, cx| this.close_qr_login(cx))),
                ),
            );

        div()
            .id("netease-login-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.overlay)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_qr_login(cx)),
            )
            .child(card)
    }
}

impl Render for TagTuneApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Keep the song list in sync with the search box even if the input's Change event was
        // coalesced: whenever the trimmed query differs from the one last applied, re-filter
        // before building the frame.
        let query = self.playlist_search.read(cx).value().trim().to_lowercase();
        if query != self.applied_search_query {
            self.refilter_songs(cx);
            self.playlist_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }

        let theme = cx.theme().clone();
        let body = if self.track.is_some() {
            self.render_editor(cx).into_any_element()
        } else {
            self.render_empty(cx).into_any_element()
        };

        let mut root = div()
            .id("app-root")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_title_bar(cx))
            .child(body)
            .child(self.render_footer(cx))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.open_dropped(paths.paths(), window, cx);
            }));
        if self.settings_open {
            root = root.child(self.render_settings_overlay(cx));
        }
        if self.candidates.is_some() {
            root = root.child(self.render_candidates_overlay(cx));
        }
        if self.lyrics_popup.is_some() {
            root = root.child(self.render_lyrics_overlay(cx));
        }
        if self.auth.login_ui().is_some() {
            root = root.child(self.render_qr_overlay(cx));
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::QrLoginUi;
    use crate::sources::provider::{LyricProvider, MetadataProvider};
    use crate::sources::registry::SourceEntry;
    use crate::sources::{
        LyricQuery, MetadataSearchPage, SourceCapabilities, SourceDescriptor, SourceIcon,
    };
    use gpui_kit::base::Root;
    use gpui_kit::size;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{TestAppContext, WindowHandle};
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

    struct TempCopy {
        path: PathBuf,
    }

    impl TempCopy {
        fn new(fixture: &str) -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("tag-tune-app-{}-{id}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join(fixture);
            let src = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join(fixture);
            fs::copy(src, &path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempCopy {
        fn drop(&mut self) {
            if let Some(dir) = self.path.parent() {
                let _ = fs::remove_dir_all(dir);
            }
        }
    }

    /// Temporary folder tree for folder/playlist tests.
    struct TempFolder {
        path: PathBuf,
    }

    impl TempFolder {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("tag-tune-folder-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn add_fixture(&self, fixture: &str, relative: &str) -> PathBuf {
            let dest = self.path.join(relative);
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            let src = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join(fixture);
            fs::copy(src, &dest).unwrap();
            dest
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    /// Runs a GPUI UI test body inside a headless `TestAppContext` (the same setup that
    /// `#[gpui_kit::test]` generates, spelled out so the binary test crate stays within rustc's
    /// macro recursion limit).
    fn run_gpui_test(test: fn(&mut TestAppContext)) {
        gpui_kit::run_test(
            1,
            &[],
            0,
            &mut |dispatcher, _seed| {
                let mut cx = TestAppContext::build(dispatcher.clone(), None);
                let _entity_refcounts = cx.app.borrow().ref_counts_drop_handle();
                test(&mut cx);
                cx.run_until_parked();
                cx.update(|cx| {
                    cx.background_executor().forbid_parking();
                    cx.quit();
                });
                cx.run_until_parked();
                drop(cx);
                dispatcher.drain_tasks();
            },
            None,
        );
    }

    #[test]
    fn opens_edits_and_reverts_fields_test() {
        run_gpui_test(opens_edits_and_reverts_fields);
    }

    #[test]
    fn saves_cover_and_tags_and_clears_dirty_state_test() {
        run_gpui_test(saves_cover_and_tags_and_clears_dirty_state);
    }

    #[test]
    fn applies_musicbrainz_lookup_into_fields_and_cover_test() {
        run_gpui_test(applies_musicbrainz_lookup_into_fields_and_cover);
    }

    #[test]
    fn lookup_without_album_genre_or_cover_keeps_existing_values_test() {
        run_gpui_test(lookup_without_album_genre_or_cover_keeps_existing_values);
    }

    #[test]
    fn lookup_requires_title_and_artist_test() {
        run_gpui_test(lookup_requires_title_and_artist);
    }

    #[test]
    fn invalid_track_number_reports_error_without_clearing_dirty_test() {
        run_gpui_test(invalid_track_number_reports_error_without_clearing_dirty);
    }

    #[test]
    fn rejects_unsupported_drops_and_bad_covers_test() {
        run_gpui_test(rejects_unsupported_drops_and_bad_covers);
    }

    #[test]
    fn opening_another_file_discards_pending_lookup_test() {
        run_gpui_test(opening_another_file_discards_pending_lookup);
    }

    #[test]
    fn save_button_writes_the_file_through_the_ui_test() {
        run_gpui_test(save_button_writes_the_file_through_the_ui);
    }

    #[test]
    fn demo_state_is_dirty_free_and_renders_test() {
        run_gpui_test(demo_state_is_dirty_free_and_renders);
    }

    #[test]
    fn folder_playlist_lists_songs_and_click_switches_test() {
        run_gpui_test(folder_playlist_lists_songs_and_click_switches);
    }

    #[test]
    fn dropping_files_or_folders_builds_the_song_list_test() {
        run_gpui_test(dropping_files_or_folders_builds_the_song_list);
    }

    #[test]
    fn playlist_search_and_filters_narrow_the_song_list_test() {
        run_gpui_test(playlist_search_and_filters_narrow_the_song_list);
    }

    #[test]
    fn playlist_virtualizes_large_song_lists_test() {
        run_gpui_test(playlist_virtualizes_large_song_lists);
    }

    fn open_test_window(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<TagTuneApp>) {
        let mut content = None;
        let window = cx.open_window(size(px(1040.), px(780.)), |window, cx| {
            let view = cx.new(|cx| TagTuneApp::new(window, cx));
            content = Some(view.clone());
            Root::new(view, window, cx)
        });
        (window, content.expect("window builder ran"))
    }

    fn sample_outcome(cover: bool) -> LookupOutcome {
        let png = fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("assets")
                .join("TagTune.png"),
        )
        .unwrap();
        LookupOutcome {
            title: "乌鸦".into(),
            artist: "许嵩".into(),
            album: "呼吸之野".into(),
            album_artist: "许嵩".into(),
            year: "2021-05-14".into(),
            genre: "Mandopop".into(),
            track: "1/10".into(),
            disc: "1".into(),
            cover: if cover {
                Some(CoverArt::new(png).unwrap())
            } else {
                None
            },
            cover_error: None,
            score: 100,
        }
    }

    fn logo_path() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("TagTune.png")
    }

    fn opens_edits_and_reverts_fields(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("sample.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                assert_eq!(app.fields(cx).artist, "Foo artist");
                assert!(!app.is_dirty(cx));
                let original = app.fields(cx);

                app.inputs.title.update(cx, |state, cx| {
                    state.set_value("  A New Title  ", window, cx)
                });
                assert!(app.is_dirty(cx));
                assert_eq!(app.fields(cx).title, "A New Title");

                app.revert(window, cx);
                assert!(!app.is_dirty(cx));
                assert_eq!(app.fields(cx), original);
            });
        })
        .unwrap();
    }

    fn saves_cover_and_tags_and_clears_dirty_state(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("sample.mp3");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.inputs
                    .artist
                    .update(cx, |state, cx| state.set_value("New Artist", window, cx));
                app.inputs
                    .album
                    .update(cx, |state, cx| state.set_value("New Album", window, cx));
                app.pick_cover(&logo_path(), cx);
                assert!(app.is_dirty(cx));
                assert!(app.cover_image.is_some());

                app.save(window, cx);
                assert_eq!(app.status.as_ref().unwrap().kind, StatusKind::Success);
                assert!(!app.is_dirty(cx));

                let loaded = tags::load(&copy.path).unwrap();
                assert_eq!(loaded.fields.artist, "New Artist");
                assert_eq!(loaded.fields.album, "New Album");
                let cover = loaded.cover.unwrap();
                assert_eq!(cover.mime, "image/png");

                // Removing the cover is only a draft until save; saving drops it from the file.
                app.remove_cover(cx);
                assert!(app.is_dirty(cx));
                assert!(app.cover_image.is_none());
                app.save(window, cx);
                assert!(tags::load(&copy.path).unwrap().cover.is_none());
            });
        })
        .unwrap();
    }

    fn applies_musicbrainz_lookup_into_fields_and_cover(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.inputs
                    .comment
                    .update(cx, |state, cx| state.set_value("My own note", window, cx));
                app.apply_lookup(sample_outcome(true), window, cx);
                let fields = app.fields(cx);
                assert_eq!(fields.title, "乌鸦");
                assert_eq!(fields.artist, "许嵩");
                assert_eq!(fields.album, "呼吸之野");
                assert_eq!(fields.album_artist, "许嵩");
                assert_eq!(fields.year, "2021-05-14");
                assert_eq!(fields.track, "1/10");
                assert_eq!(fields.disc, "1");
                assert_eq!(fields.genre, "Mandopop");
                // The comment is the user's own and is never overwritten by a lookup.
                assert_eq!(fields.comment, "My own note");
                assert!(app.is_dirty(cx));
                assert!(app.cover_dirty);
                assert!(app.cover_image.is_some());
                assert_eq!(app.cover.as_ref().unwrap().mime, "image/png");
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Success);
                assert!(status.text.contains("Cover art added"), "{}", status.text);
            });
        })
        .unwrap();
    }

    fn lookup_without_album_genre_or_cover_keeps_existing_values(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.inputs.genre.update(cx, |state, cx| {
                    state.set_value("Existing Genre", window, cx)
                });
                app.inputs
                    .comment
                    .update(cx, |state, cx| state.set_value("Keep me", window, cx));
                let mut outcome = sample_outcome(false);
                outcome.album.clear();
                outcome.album_artist.clear();
                outcome.genre.clear();
                outcome.track.clear();
                outcome.disc.clear();
                app.apply_lookup(outcome, window, cx);
                let fields = app.fields(cx);
                assert_eq!(fields.title, "乌鸦");
                assert_eq!(fields.artist, "许嵩");
                assert_eq!(fields.genre, "Existing Genre");
                assert_eq!(fields.comment, "Keep me");
                assert_eq!(fields.year, "2021-05-14");
                assert_eq!(fields.album, "");
                assert!(!app.cover_dirty);
                assert!(app.cover.is_none());
                let status = app.status.as_ref().unwrap();
                assert!(
                    status.text.contains("No cover art found"),
                    "{}",
                    status.text
                );
            });
        })
        .unwrap();
    }

    fn lookup_requires_title_and_artist(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.start_lookup(window, cx);
                assert!(!app.lookup_pending);
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Error);
                assert!(
                    status.text.contains("song title and artist"),
                    "{}",
                    status.text
                );

                app.inputs
                    .title
                    .update(cx, |state, cx| state.set_value("Manual Title", window, cx));
                app.start_lookup(window, cx);
                assert!(!app.lookup_pending);
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Error);
                assert!(status.text.contains("artist"), "{}", status.text);
            });
        })
        .unwrap();
    }

    fn invalid_track_number_reports_error_without_clearing_dirty(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.inputs
                    .track
                    .update(cx, |state, cx| state.set_value("not-a-number", window, cx));
                app.save(window, cx);
                assert_eq!(app.status.as_ref().unwrap().kind, StatusKind::Error);
                assert!(app.is_dirty(cx));
            });
        })
        .unwrap();
    }

    fn rejects_unsupported_drops_and_bad_covers(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("sample.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_dropped(&[PathBuf::from("notes.txt")], window, cx);
                assert_eq!(app.status.as_ref().unwrap().kind, StatusKind::Error);
                app.open_dropped(&[PathBuf::from("missing.flac")], window, cx);
                assert_eq!(app.status.as_ref().unwrap().kind, StatusKind::Error);

                app.open_path(&copy.path, window, cx);
                app.pick_cover(&PathBuf::from("not-an-image.png"), cx);
                assert_eq!(app.status.as_ref().unwrap().kind, StatusKind::Error);
                assert!(!app.is_dirty(cx));
                assert!(app.track.is_some());
            });
        })
        .unwrap();
    }

    fn opening_another_file_discards_pending_lookup(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let first = TempCopy::new("empty.flac");
        let second = TempCopy::new("sample.mp3");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&first.path, window, cx);
                app.lookup_seq = 3;
                app.lookup_pending = true;
                app.open_path(&second.path, window, cx);
                assert_eq!(app.lookup_seq, 4);
                assert!(!app.lookup_pending);
                assert_eq!(app.fields(cx).album, "");
            });
        })
        .unwrap();
    }

    fn save_button_writes_the_file_through_the_ui(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| app.open_path(&copy.path, window, cx));
            window.render_frame(cx);
            window.click("field-title", cx);
            window.input("Button Saved Title", cx);
            window.click("field-artist", cx);
            window.input("Button Artist", cx);
            window.click("save-changes", cx);
        })
        .unwrap();

        let loaded = tags::load(&copy.path).unwrap();
        assert_eq!(loaded.fields.title, "Button Saved Title");
        assert_eq!(loaded.fields.artist, "Button Artist");
        cx.update(|cx| {
            let app = view.read(cx);
            assert_eq!(
                app.status.as_ref().map(|status| status.kind),
                Some(StatusKind::Success)
            );
            assert!(!app.is_dirty(cx));
        });
    }

    fn demo_state_is_dirty_free_and_renders(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.install_track(demo_track(), window, cx);
                app.status = Some(Status::info("Previewing demo metadata"));
                assert!(!app.is_dirty(cx));
                let info = app.track.as_ref().unwrap();
                assert!(info.audio_line.contains("3:24"), "{}", info.audio_line);
                assert!(info.audio_line.contains("842 kbps"), "{}", info.audio_line);
                assert!(
                    info.audio_detail.contains("24-bit"),
                    "{}",
                    info.audio_detail
                );
                assert!(
                    info.audio_detail.contains("44.1 kHz"),
                    "{}",
                    info.audio_detail
                );
                assert!(
                    info.audio_detail.contains("Stereo"),
                    "{}",
                    info.audio_detail
                );
                assert_eq!(
                    tags::AudioInfo {
                        duration_secs: 204.0,
                        bitrate_kbps: Some(842),
                        sample_rate_hz: Some(44_100),
                        channels: Some(2),
                        bit_depth: Some(24)
                    }
                    .summary(),
                    "3:24 · 842 kbps · 24-bit · 44.1 kHz · Stereo"
                );
            });
            window.render_frame(cx);
            assert!(window.find("save-changes").bounds().size.width > px(0.));
        })
        .unwrap();
    }

    fn folder_playlist_lists_songs_and_click_switches(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let folder = TempFolder::new();
        let first_path = folder.add_fixture("sample.flac", "01 - First.flac");
        let second_path = folder.add_fixture("sample.mp3", "Disc 2/02 - Second.mp3");
        fs::write(folder.path.join("notes.txt"), "not audio").unwrap();
        let expected_first = tags::load(&first_path).unwrap().fields;
        let expected_second = tags::load(&second_path).unwrap().fields;
        let (window, view) = open_test_window(cx);

        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| app.open_folder(&folder.path, window, cx));
            // Scanning happens on the background executor; the UI keeps rendering meanwhile.
            view.read_with(cx, |app, _| {
                assert!(app.folder_loading);
                assert!(
                    app.status
                        .as_ref()
                        .unwrap()
                        .text
                        .contains("Scanning folder")
                );
            });
            window.render_frame(cx);
            assert!(window.find("open-folder-empty").bounds().size.width > px(0.));
        })
        .unwrap();

        cx.run_until_parked();

        cx.update_window(window.into(), |_, window, cx| {
            view.read_with(cx, |app, cx| {
                assert!(!app.folder_loading);
                assert_eq!(app.folder.as_deref(), Some(folder.path.as_path()));
                let names: Vec<&str> = app
                    .songs
                    .iter()
                    .map(|song| song.file_name.as_str())
                    .collect();
                assert_eq!(names, vec!["01 - First.flac", "02 - Second.mp3"]);
                assert_eq!(app.current_song, Some(0));
                assert_eq!(app.fields(cx), expected_first);
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Info);
                assert!(
                    status.text.contains("Loaded 2 songs from"),
                    "{}",
                    status.text
                );
            });
            window.render_frame(cx);
            assert!(window.find("open-folder-playlist").bounds().size.width > px(0.));
            assert!(window.find("song-0").bounds().size.width > px(0.));
            assert!(window.find("song-1").bounds().size.width > px(0.));
            assert!(window.find("open-audio").bounds().size.width > px(0.));
            assert!(window.find("playlist-search").bounds().size.width > px(0.));
            assert!(window.find("filter-no-cover").bounds().size.width > px(0.));
            assert!(window.find("filter-no-lyrics").bounds().size.width > px(0.));
            // The song list is its own leftmost column: list < cover card < tag form.
            let list_x = window.find("open-folder-playlist").bounds().origin.x;
            let cover_x = window.find("change-cover").bounds().origin.x;
            let form_x = window.find("field-title").bounds().origin.x;
            assert!(list_x < cover_x, "song list must be left of the cover card");
            assert!(cover_x < form_x, "cover card must be left of the tag form");

            // Clicking the second row loads that song into the editor.
            window.click("song-1", cx);
            view.read_with(cx, |app, cx| {
                assert_eq!(app.current_song, Some(1));
                assert_eq!(app.fields(cx), expected_second);
                assert_eq!(
                    app.track.as_ref().map(|info| info.path.as_path()),
                    Some(second_path.as_path())
                );
                assert_eq!(app.status.as_ref().unwrap().kind, StatusKind::Info);
            });

            // Saving refreshes the row's title/artist shown in the song list.
            view.update(cx, |app, cx| {
                app.inputs
                    .title
                    .update(cx, |state, cx| state.set_value("Renamed Row", window, cx));
                app.inputs
                    .artist
                    .update(cx, |state, cx| state.set_value("Row Artist", window, cx));
                app.save(window, cx);
                assert!(!app.is_dirty(cx));
                assert_eq!(app.songs[1].title, "Renamed Row");
                assert_eq!(app.songs[1].subtitle(), "Row Artist");
                assert_eq!(app.songs[0].title, expected_first.title);
            });

            // Clicking the active row again keeps the current track.
            window.render_frame(cx);
            window.click("song-0", cx);
            view.read_with(cx, |app, cx| {
                assert_eq!(app.current_song, Some(0));
                assert_eq!(app.fields(cx), expected_first);
            });
        })
        .unwrap();
    }

    fn dropping_files_or_folders_builds_the_song_list(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let folder = TempFolder::new();
        let first_path = folder.add_fixture("sample.flac", "b - Second.flac");
        let second_path = folder.add_fixture("sample.mp3", "a - First.mp3");
        fs::write(folder.path.join("notes.txt"), "not audio").unwrap();
        let empty_folder = TempFolder::new();
        let (window, view) = open_test_window(cx);

        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                // Dropping a folder scans it recursively and lists songs in natural order.
                app.open_dropped(&[folder.path.clone()], window, cx);
                assert!(app.folder_loading);
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let app = view.read(cx);
            assert!(!app.folder_loading);
            let names: Vec<&str> = app
                .songs
                .iter()
                .map(|song| song.file_name.as_str())
                .collect();
            assert_eq!(names, vec!["a - First.mp3", "b - Second.flac"]);
            assert_eq!(app.current_song, Some(0));
            assert_eq!(app.status.as_ref().unwrap().kind, StatusKind::Info);
        });

        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                // Several dropped audio files become a list of those files, in drop order.
                app.open_dropped(&[first_path.clone(), second_path.clone()], window, cx);
                assert_eq!(app.folder, None);
                assert_eq!(app.songs.len(), 2);
                assert_eq!(app.songs[0].path, first_path);
                assert_eq!(app.songs[1].path, second_path);
                assert_eq!(app.current_song, Some(0));
                assert_eq!(app.status.as_ref().unwrap().kind, StatusKind::Info);

                // A single dropped file keeps the list to that one file.
                app.open_dropped(&[second_path.clone()], window, cx);
                assert_eq!(app.songs.len(), 1);
                assert_eq!(app.current_song, Some(0));
                // `sample.mp3` has no title tag, so the row falls back to the file stem.
                assert_eq!(app.songs[0].title, "a - First");
                assert_eq!(app.songs[0].file_name, "a - First.mp3");

                // A folder without supported audio reports an error and keeps the current list.
                app.open_dropped(&[empty_folder.path.clone()], window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let app = view.read(cx);
            assert!(!app.folder_loading);
            assert_eq!(app.songs.len(), 1);
            assert_eq!(app.current_song, Some(0));
            let status = app.status.as_ref().unwrap();
            assert_eq!(status.kind, StatusKind::Error);
            assert!(
                status.text.contains("No supported audio files"),
                "{}",
                status.text
            );
        });

        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                // A path that is neither a folder nor an audio file is still rejected.
                app.open_dropped(&[folder.path.join("notes.txt")], window, cx);
                assert_eq!(app.status.as_ref().unwrap().kind, StatusKind::Error);
                // A missing folder reports "Folder not found".
                app.open_folder(&folder.path.join("missing"), window, cx);
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Error);
                assert!(status.text.contains("Folder not found"), "{}", status.text);
            });
        })
        .unwrap();
    }

    fn playlist_search_and_filters_narrow_the_song_list(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let folder = TempFolder::new();
        let alpha = folder.add_fixture("sample.flac", "01 Alpha.flac");
        let beta = folder.add_fixture("sample.mp3", "02 Beta.mp3");
        let _gamma = folder.add_fixture("empty.flac", "03 Gamma.flac");
        let _delta = folder.add_fixture("sample.ogg", "04 Delta.ogg");
        // Embed a cover in Beta so at least one song has cover art and one (Gamma) does not.
        let cover = CoverArt::from_file(&logo_path()).unwrap();
        let beta_fields = tags::load(&beta).unwrap().fields;
        tags::write(&beta, &beta_fields, &CoverChange::Replace(cover)).unwrap();
        // Lyric files: same-level siblings with the same stem; extension matching is
        // case-insensitive. Alpha intentionally has no lyric file.
        fs::write(folder.path.join("02 Beta.LRC"), "[00:00]la").unwrap();
        fs::write(folder.path.join("03 Gamma.lrc"), "[00:00]la").unwrap();
        fs::write(folder.path.join("04 Delta.txt"), "la").unwrap();
        let alpha_fields = tags::load(&alpha).unwrap().fields;
        let (window, view) = open_test_window(cx);

        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| app.open_folder(&folder.path, window, cx));
        })
        .unwrap();
        cx.run_until_parked();

        // Flags come from the files: embedded cover art and sibling lyric files only.
        cx.update(|cx| {
            let app = view.read(cx);
            assert!(!app.folder_loading);
            let names: Vec<&str> = app
                .songs
                .iter()
                .map(|song| song.file_name.as_str())
                .collect();
            assert_eq!(
                names,
                vec![
                    "01 Alpha.flac",
                    "02 Beta.mp3",
                    "03 Gamma.flac",
                    "04 Delta.ogg"
                ]
            );
            assert!(app.songs[0].lyrics_path.is_none());
            assert!(!app.songs[0].has_lyrics);
            assert!(app.songs[1].has_cover, "cover embedded into Beta");
            assert!(app.songs[1].has_lyrics);
            assert!(!app.songs[2].has_cover, "empty.flac has no embedded cover");
            assert!(app.songs[2].has_lyrics);
            assert!(app.songs[3].has_lyrics);
            assert_eq!(app.visible_songs, vec![0, 1, 2, 3]);

            // Song rows mark missing metadata with pill tags: Alpha lacks lyrics, Beta has
            // both, Gamma lacks an embedded cover.
            assert!(app.song_missing_tags(&app.songs[0]).contains(&"No lyrics"));
            assert!(app.song_missing_tags(&app.songs[1]).is_empty());
            assert_eq!(app.song_missing_tags(&app.songs[2]), vec!["No cover"]);
            assert!(!app.song_missing_tags(&app.songs[3]).contains(&"No lyrics"));
        });

        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("playlist-search").bounds().size.width > px(0.));
            assert!(window.find("filter-no-cover").bounds().size.width > px(0.));
            assert!(window.find("filter-no-lyrics").bounds().size.width > px(0.));
            assert!(window.try_find("playlist-search-clear").is_none());

            // Typing in the search box filters by title, artist or file name (case-insensitive).
            window.click("playlist-search", cx);
            window.input("beta", cx);
            assert_eq!(
                view.read_with(cx, |app, cx| app
                    .playlist_search
                    .read(cx)
                    .value()
                    .to_string()),
                "beta"
            );
            view.read_with(cx, |app, cx| {
                assert_eq!(app.visible_songs, vec![1]);
                // Filtering never changes which track is open in the editor.
                assert_eq!(app.current_song, Some(0));
                assert_eq!(app.fields(cx), alpha_fields);
            });
            window.render_frame(cx);
            assert!(window.try_find("song-1").is_some());
            assert!(window.try_find("song-0").is_none());
            assert!(window.find("playlist-search-clear").bounds().size.width > px(0.));

            // The clear button empties the query and restores every row.
            window.click("playlist-search-clear", cx);
            view.read_with(cx, |app, _| {
                assert_eq!(app.visible_songs, vec![0, 1, 2, 3]);
            });
            window.render_frame(cx);
            assert!(window.try_find("playlist-search-clear").is_none());

            view.update(cx, |app, cx| {
                // Surrounding whitespace and case do not matter.
                app.set_playlist_search("  BETA ", window, cx);
                assert_eq!(app.visible_songs, vec![1]);
                // File-name matches: both FLAC files.
                app.set_playlist_search("flac", window, cx);
                assert_eq!(app.visible_songs, vec![0, 2]);
                // No match shows the empty-result message instead of rows.
                app.set_playlist_search("zzz-no-such-song", window, cx);
                assert!(app.visible_songs.is_empty());
            });
            window.render_frame(cx);
            // The empty-result message replaces the rows (no song row is registered).
            assert!(window.try_find("song-0").is_none());
            assert!(window.try_find("song-1").is_none());
            assert!(window.try_find("song-2").is_none());
            assert!(window.try_find("song-3").is_none());

            view.update(cx, |app, cx| app.set_playlist_search("", window, cx));

            // "No cover": only songs without embedded cover art.
            window.render_frame(cx);
            window.click("filter-no-cover", cx);
            view.read_with(cx, |app, _| {
                assert!(app.filter_no_cover);
                let expected: Vec<usize> = app
                    .songs
                    .iter()
                    .enumerate()
                    .filter(|(_, song)| !song.has_cover)
                    .map(|(index, _)| index)
                    .collect();
                assert!(expected.contains(&2));
                assert!(!expected.contains(&1));
                assert!(expected.len() < app.songs.len());
                assert_eq!(app.visible_songs, expected);
            });

            // "No lyrics" combines with "No cover" (AND).
            window.click("filter-no-lyrics", cx);
            view.read_with(cx, |app, _| {
                assert!(app.filter_no_cover && app.filter_no_lyrics);
                let expected: Vec<usize> = app
                    .songs
                    .iter()
                    .enumerate()
                    .filter(|(_, song)| !song.has_cover && !song.has_lyrics)
                    .map(|(index, _)| index)
                    .collect();
                assert_eq!(app.visible_songs, expected);
            });
            // Turning "No cover" off leaves only the songs without lyric files (Alpha).
            window.click("filter-no-cover", cx);
            view.read_with(cx, |app, _| {
                assert!(!app.filter_no_cover && app.filter_no_lyrics);
                assert_eq!(app.visible_songs, vec![0]);
            });
            // Search text and the active filter intersect.
            view.update(cx, |app, cx| app.set_playlist_search("alpha", window, cx));
            view.read_with(cx, |app, _| assert_eq!(app.visible_songs, vec![0]));
            view.update(cx, |app, cx| app.set_playlist_search("beta", window, cx));
            view.read_with(cx, |app, _| assert!(app.visible_songs.is_empty()));

            // Clear everything again.
            view.update(cx, |app, cx| {
                app.set_playlist_search("", window, cx);
                app.toggle_no_lyrics_filter(cx);
            });
            view.read_with(cx, |app, _| {
                assert!(!app.filter_no_cover && !app.filter_no_lyrics);
                assert_eq!(app.visible_songs, vec![0, 1, 2, 3]);
            });

            // Open Gamma (no cover), switch on "No cover", then embed a cover and save:
            // the row leaves the filtered list as soon as the file on disk has cover art.
            window.render_frame(cx);
            window.click("song-2", cx);
            view.update(cx, |app, cx| {
                assert_eq!(app.current_song, Some(2));
                app.toggle_no_cover_filter(cx);
                assert!(app.visible_songs.contains(&2));
                app.pick_cover(&logo_path(), cx);
                app.save(window, cx);
                assert!(app.songs[2].has_cover);
                assert!(!app.visible_songs.contains(&2), "saved cover hides the row");
                let expected: Vec<usize> = app
                    .songs
                    .iter()
                    .enumerate()
                    .filter(|(_, song)| !song.has_cover)
                    .map(|(index, _)| index)
                    .collect();
                assert_eq!(app.visible_songs, expected);

                // Removing the cover and saving brings the row back into the "No cover" list.
                app.remove_cover(cx);
                app.save(window, cx);
                assert!(!app.songs[2].has_cover);
                assert!(app.visible_songs.contains(&2));
                // The missing-cover tag returns as soon as the saved file has no cover.
                assert_eq!(app.song_missing_tags(&app.songs[2]), vec!["No cover"]);

                // Tag labels follow the interface language.
                app.set_language(LanguagePreference::Zh, window, cx);
                assert_eq!(app.song_missing_tags(&app.songs[2]), vec!["无封面"]);
                assert!(app.song_missing_tags(&app.songs[0]).contains(&"无歌词"));
                assert!(app.song_missing_tags(&app.songs[1]).is_empty());
            });
            // Render the localized pills once to verify the tags build inside the virtual rows.
            window.render_frame(cx);
            assert!(window.try_find("song-2").is_some());
        })
        .unwrap();
    }

    fn playlist_virtualizes_large_song_lists(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.install_track(demo_track(), window, cx);
                app.folder = Some(PathBuf::from("Music"));
                app.songs = (0..5000)
                    .map(|index| {
                        SongEntry::with_fields(
                            PathBuf::from(format!("Music/{index:04}.flac")),
                            &format!("Song {index}"),
                            "Artist",
                        )
                    })
                    .collect();
                app.current_song = Some(0);
                app.refilter_songs(cx);
                app.playlist_scroll.scroll_to_item(0, ScrollStrategy::Top);
            });
            window.render_frame(cx);
            view.read_with(cx, |app, _| assert_eq!(app.visible_songs.len(), 5000));

            // Only the rows inside the viewport exist in the element tree, even though the
            // list has 5000 songs.
            assert!(window.find("song-0").bounds().size.width > px(0.));
            assert!(
                window.try_find("song-40").is_none(),
                "offscreen rows are not built"
            );
            assert!(
                window.try_find("song-4999").is_none(),
                "offscreen rows are not built"
            );

            // Scrolling to a far-away row builds that window of rows instead.
            view.update(cx, |app, _| {
                app.playlist_scroll
                    .scroll_to_item(2500, ScrollStrategy::Top);
            });
            window.render_frame(cx);
            assert!(window.try_find("song-2500").is_some());
            assert!(window.try_find("song-2505").is_some());
            assert!(window.try_find("song-0").is_none(), "old rows are recycled");
            assert!(window.try_find("song-4999").is_none());

            // Search maps visible list indices to the original songs before virtualizing.
            view.update(cx, |app, cx| {
                app.set_playlist_search("Song 4999", window, cx)
            });
            window.render_frame(cx);
            view.read_with(cx, |app, _| assert_eq!(app.visible_songs, vec![4999]));
            assert!(window.try_find("song-4999").is_some());
            assert!(window.try_find("song-2500").is_none());
        })
        .unwrap();
    }

    #[test]
    fn settings_dialog_changes_size_language_and_appearance_test() {
        run_gpui_test(settings_dialog_changes_size_language_and_appearance);
    }

    fn settings_dialog_changes_size_language_and_appearance(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| app.open_path(&copy.path, window, cx));
            window.render_frame(cx);
            window.click("open-settings", cx);
            assert!(view.read_with(cx, |app, _| app.settings_open));

            window.click("settings-size-large", cx);
            window.click("settings-lang-zh", cx);
            window.click("settings-theme-light", cx);
            window.render_frame(cx);
            assert_eq!(window.find("field-title").label(), Some("歌曲名"));
            assert_eq!(
                view.read_with(cx, |app, _| app.texts().settings().to_string()),
                "设置"
            );

            // Traditional Chinese is a separate language preference with localized labels.
            window.click("settings-lang-zh-hant", cx);
            assert_eq!(
                view.read_with(cx, |app, _| app.settings.clone()),
                Settings {
                    size: UiSize::Large,
                    language: LanguagePreference::ZhHant,
                    appearance: AppearancePreference::Light,
                    theme: ColorTheme::Default,
                    lookup_source: SourceId::new("musicbrainz"),
                    lyrics_source: SourceId::new("lrclib"),
                    app_id: String::new(),
                    private_key: String::new(),
                }
            );
            window.render_frame(cx);
            assert_eq!(window.find("field-title").label(), Some("歌曲名"));
            assert_eq!(window.find("field-album").label(), Some("專輯"));
            assert_eq!(
                view.read_with(cx, |app, _| app.texts().settings().to_string()),
                "設置"
            );

            window.click("settings-done", cx);
            assert!(!view.read_with(cx, |app, _| app.settings_open));

            // Switch back to small/dark/English through the settings dialog.
            window.render_frame(cx);
            window.click("open-settings", cx);
            window.click("settings-size-small", cx);
            window.click("settings-lang-en", cx);
            window.click("settings-theme-dark", cx);
            window.click("settings-x", cx);
            assert!(!view.read_with(cx, |app, _| app.settings_open));
            window.render_frame(cx);
            assert_eq!(window.find("field-title").label(), Some("Title"));
        })
        .unwrap();

        cx.update(|cx| {
            let app = view.read(cx);
            assert_eq!(app.settings.size, UiSize::Small);
            assert_eq!(app.settings.language, LanguagePreference::En);
            assert_eq!(app.settings.appearance, AppearancePreference::Dark);
            assert!(cx.theme().is_dark());
            assert_eq!(cx.theme().font_size, px(13.));
            assert_eq!(app.texts().save(), "Save changes");
        });
    }

    #[test]
    fn set_language_updates_texts_and_labels_test() {
        run_gpui_test(set_language_updates_texts_and_labels);
    }

    fn set_language_updates_texts_and_labels(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| app.open_path(&copy.path, window, cx));
            view.update(cx, |app, cx| {
                app.set_language(LanguagePreference::Zh, window, cx)
            });
            window.render_frame(cx);
            assert_eq!(
                view.read_with(cx, |app, _| app.settings.language),
                LanguagePreference::Zh
            );
            assert_eq!(
                view.read_with(cx, |app, _| app.texts().save().to_string()),
                "保存更改"
            );
            assert_eq!(window.find("field-title").label(), Some("歌曲名"));
            assert_eq!(window.find("field-comment").label(), Some("注释"));

            view.update(cx, |app, cx| {
                app.set_language(LanguagePreference::ZhHant, window, cx)
            });
            window.render_frame(cx);
            assert_eq!(
                view.read_with(cx, |app, _| app.settings.language),
                LanguagePreference::ZhHant
            );
            assert_eq!(
                view.read_with(cx, |app, _| app.texts().save().to_string()),
                "保存更改"
            );
            assert_eq!(window.find("field-title").label(), Some("歌曲名"));
            assert_eq!(window.find("field-album").label(), Some("專輯"));
            assert_eq!(window.find("field-comment").label(), Some("註釋"));
            assert_eq!(
                view.read_with(cx, |app, _| app.texts().settings().to_string()),
                "設置"
            );

            view.update(cx, |app, cx| {
                app.set_language(LanguagePreference::En, window, cx)
            });
            window.render_frame(cx);
            assert_eq!(window.find("field-title").label(), Some("Title"));
            assert_eq!(window.find("field-comment").label(), Some("Comment"));
            assert_eq!(
                view.read_with(cx, |app, _| app.texts().save().to_string()),
                "Save changes"
            );
        })
        .unwrap();
    }

    #[test]
    fn settings_source_switch_and_netease_account_controls_test() {
        run_gpui_test(settings_source_switch_and_netease_account_controls);
    }

    fn settings_source_switch_and_netease_account_controls(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| app.open_path(&copy.path, window, cx));
            window.render_frame(cx);

            // Switch the metadata source from the editor bar.
            window.click("lookup-source-netease", cx);
            assert_eq!(
                view.read_with(cx, |app, _| app.settings.lookup_source.clone()),
                SourceId::new("netease")
            );
            window.render_frame(cx);
            assert!(window.find("netease-login").bounds().size.width > px(0.));
            assert!(window.find("lookup-search").bounds().size.width > px(0.));

            // Settings keeps the NetEase account controls but no credential inputs.
            window.click("open-settings", cx);
            window.render_frame(cx);
            assert!(window.find("settings-netease-login").bounds().size.width > px(0.));
            window.click("settings-done", cx);
            assert!(!view.read_with(cx, |app, _| app.settings_open));

            // Switch back to MusicBrainz through the same control.
            window.render_frame(cx);
            window.click("lookup-source-musicbrainz", cx);
            assert_eq!(
                view.read_with(cx, |app, _| app.settings.lookup_source.clone()),
                SourceId::new("musicbrainz")
            );
        })
        .unwrap();
    }

    #[test]
    fn settings_follow_system_options_test() {
        run_gpui_test(settings_follow_system_options);
    }

    fn settings_follow_system_options(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| app.open_path(&copy.path, window, cx));
            window.render_frame(cx);
            window.click("open-settings", cx);
            window.render_frame(cx);

            // Both rows offer "Follow system"; selecting them stores the preference and
            // resolves the theme from the current system appearance (Light in the test window).
            window.click("settings-lang-system", cx);
            window.click("settings-theme-system", cx);
            view.read_with(cx, |app, _| {
                assert_eq!(app.settings.language, LanguagePreference::System);
                assert_eq!(app.settings.appearance, AppearancePreference::System);
            });
            assert!(
                !cx.theme().is_dark(),
                "system appearance is Light in the test window"
            );

            // Explicit choices still override the system preference.
            window.click("settings-lang-en", cx);
            window.click("settings-theme-dark", cx);
            view.read_with(cx, |app, cx| {
                assert_eq!(app.settings.language, LanguagePreference::En);
                assert_eq!(app.settings.appearance, AppearancePreference::Dark);
                assert!(cx.theme().is_dark());
                assert_eq!(app.texts().save(), "Save changes");
            });
        })
        .unwrap();
    }

    #[test]
    fn netease_lookup_without_credentials_explains_configuration_test() {
        run_gpui_test(netease_lookup_without_credentials_explains_configuration);
    }

    fn netease_lookup_without_credentials_explains_configuration(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.inputs
                    .title
                    .update(cx, |state, cx| state.set_value("乌鸦", window, cx));
                app.inputs
                    .artist
                    .update(cx, |state, cx| state.set_value("许嵩", window, cx));
                app.set_lookup_source(SourceId::new("netease"), cx);
                app.settings_open = false;
                app.start_lookup(window, cx);

                assert!(!app.lookup_pending);
                assert!(
                    !app.settings_open,
                    "credentials are configured outside the UI"
                );
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Error);
                assert!(
                    status
                        .text
                        .contains("NetEase credentials are not configured"),
                    "{}",
                    status.text
                );
                assert!(
                    status.text.contains("TAG_TUNE_NETEASE_APP_ID"),
                    "{}",
                    status.text
                );
                assert!(
                    status.text.contains("TAG_TUNE_NETEASE_PRIVATE_KEY"),
                    "{}",
                    status.text
                );

                // NetEase searches by title only: an empty Artist still reaches the credential
                // check instead of failing with a missing-artist error.
                app.inputs
                    .artist
                    .update(cx, |state, cx| state.set_value("", window, cx));
                app.start_lookup(window, cx);
                let status = app.status.as_ref().unwrap();
                assert!(
                    status
                        .text
                        .contains("NetEase credentials are not configured"),
                    "{}",
                    status.text
                );

                // A missing title is still required and mentions NetEase Cloud Music.
                app.inputs
                    .title
                    .update(cx, |state, cx| state.set_value("", window, cx));
                app.start_lookup(window, cx);
                let status = app.status.as_ref().unwrap();
                assert!(status.text.contains("no song title"), "{}", status.text);
                assert!(
                    status.text.contains("NetEase Cloud Music"),
                    "{}",
                    status.text
                );

                // Chinese localization of the credential prompt (title restored, artist empty).
                app.inputs
                    .title
                    .update(cx, |state, cx| state.set_value("乌鸦", window, cx));
                app.set_language(LanguagePreference::Zh, window, cx);
                app.start_lookup(window, cx);
                assert!(!app.lookup_pending);
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Error);
                assert!(
                    status.text.contains("尚未配置网易云凭证"),
                    "{}",
                    status.text
                );
                assert!(
                    status.text.contains("TAG_TUNE_NETEASE_APP_ID"),
                    "{}",
                    status.text
                );
            });
        })
        .unwrap();
    }

    #[test]
    fn netease_lookup_fills_fields_and_uses_source_specific_status_test() {
        run_gpui_test(netease_lookup_fills_fields_and_uses_source_specific_status);
    }

    fn netease_lookup_fills_fields_and_uses_source_specific_status(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.inputs
                    .comment
                    .update(cx, |state, cx| state.set_value("My own note", window, cx));
                app.settings.lookup_source = SourceId::new("netease");
                app.apply_netease_lookup(sample_outcome(true), window, cx);
                let fields = app.fields(cx);
                assert_eq!(fields.title, "乌鸦");
                assert_eq!(fields.artist, "许嵩");
                assert_eq!(fields.album, "呼吸之野");
                assert_eq!(fields.album_artist, "许嵩");
                assert_eq!(fields.year, "2021-05-14");
                assert_eq!(fields.track, "1/10");
                assert_eq!(fields.disc, "1");
                assert_eq!(fields.genre, "Mandopop");
                assert_eq!(fields.comment, "My own note");
                assert!(app.is_dirty(cx));
                assert!(app.cover_dirty);
                assert!(app.cover_image.is_some());
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Success);
                assert!(
                    status.text.contains("Filled from NetEase Cloud Music"),
                    "{}",
                    status.text
                );
                assert!(status.text.contains("Cover art added"), "{}", status.text);
                assert!(!status.text.contains("% match"), "{}", status.text);

                // Chinese status, without a cover on the result.
                app.set_language(LanguagePreference::Zh, window, cx);
                app.apply_netease_lookup(sample_outcome(false), window, cx);
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Success);
                assert!(
                    status.text.contains("已从网易云音乐填充"),
                    "{}",
                    status.text
                );
                assert!(
                    status.text.contains("网易云音乐没有提供封面"),
                    "{}",
                    status.text
                );
            });
        })
        .unwrap();
    }

    #[test]
    fn metadata_conversion_follows_interface_language_test() {
        run_gpui_test(metadata_conversion_follows_interface_language);
    }

    fn metadata_conversion_follows_interface_language(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.inputs
                    .comment
                    .update(cx, |state, cx| state.set_value("My note 乌鸦", window, cx));

                let mut traditional = sample_outcome(false);
                traditional.title = "龍捲風".into();
                traditional.artist = "周杰倫".into();
                traditional.album = "葉惠美".into();
                traditional.album_artist = "周杰倫".into();
                traditional.genre = "華語流行".into();
                traditional.year = "2003-07-31".into();
                traditional.track = "1/10".into();
                traditional.disc = "1".into();

                // English leaves metadata exactly as returned by the source.
                app.apply_lookup(traditional.clone(), window, cx);
                let fields = app.fields(cx);
                assert_eq!(fields.title, "龍捲風");
                assert_eq!(fields.artist, "周杰倫");
                assert_eq!(fields.album, "葉惠美");
                assert_eq!(fields.album_artist, "周杰倫");
                assert_eq!(fields.genre, "華語流行");
                assert_eq!(fields.comment, "My note 乌鸦");

                // Traditional Chinese converts Simplified metadata to Traditional via OpenCC.
                app.set_language(LanguagePreference::ZhHant, window, cx);
                let mut simplified = sample_outcome(false);
                simplified.title = "龙卷风".into();
                simplified.artist = "周杰伦".into();
                simplified.album = "叶惠美".into();
                simplified.album_artist = "周杰伦".into();
                simplified.genre = "华语流行".into();
                simplified.year = "2003-07-31".into();
                simplified.track = "1/10".into();
                simplified.disc = "1".into();
                app.apply_lookup(simplified.clone(), window, cx);
                let fields = app.fields(cx);
                assert_eq!(fields.title, "龍捲風");
                assert_eq!(fields.artist, "周杰倫");
                assert_eq!(fields.album, "葉惠美");
                assert_eq!(fields.album_artist, "周杰倫");
                assert_eq!(fields.genre, "華語流行");
                assert_eq!(fields.year, "2003-07-31");
                assert_eq!(fields.track, "1/10");
                assert_eq!(fields.disc, "1");
                assert_eq!(
                    fields.comment, "My note 乌鸦",
                    "existing comment is not converted"
                );
                let status = app.status.as_ref().unwrap();
                assert!(
                    status.text.contains("已從 MusicBrainz 填充"),
                    "{}",
                    status.text
                );

                // Simplified Chinese converts Traditional metadata to Simplified via OpenCC.
                app.set_language(LanguagePreference::Zh, window, cx);
                app.apply_lookup(traditional.clone(), window, cx);
                let fields = app.fields(cx);
                assert_eq!(fields.title, "龙卷风");
                assert_eq!(fields.artist, "周杰伦");
                assert_eq!(fields.album, "叶惠美");
                assert_eq!(fields.album_artist, "周杰伦");
                assert_eq!(fields.genre, "华语流行");

                // Latin-only metadata is left untouched in both Chinese modes.
                let mut latin = sample_outcome(false);
                latin.title = "Lemon".into();
                latin.artist = "Kenshi Yonezu".into();
                latin.album = "BOOTLEG".into();
                latin.album_artist = "Kenshi Yonezu".into();
                latin.genre = "J-Pop".into();
                app.set_language(LanguagePreference::ZhHant, window, cx);
                app.apply_lookup(latin, window, cx);
                let fields = app.fields(cx);
                assert_eq!(fields.title, "Lemon");
                assert_eq!(fields.artist, "Kenshi Yonezu");
                assert_eq!(fields.album, "BOOTLEG");
                assert_eq!(fields.album_artist, "Kenshi Yonezu");
                assert_eq!(fields.genre, "J-Pop");

                // Candidate rows from both sources are converted before display/resolution.
                app.set_language(LanguagePreference::Zh, window, cx);
                show_test_candidates(
                    app,
                    vec![sample_candidate("龍捲風", "葉惠美", "1/10", false)],
                    1,
                    window,
                    cx,
                );
                let list = app.candidates.as_ref().unwrap();
                assert_eq!(list.items[0].outcome().title, "龙卷风");
                assert_eq!(list.items[0].outcome().album, "叶惠美");
                app.close_candidates(cx);

                app.set_language(LanguagePreference::ZhHant, window, cx);
                let mut outcome = sample_outcome(false);
                outcome.title = "乌鸦".into();
                outcome.artist = "许嵩".into();
                outcome.album = "呼吸之野".into();
                outcome.album_artist = "许嵩".into();
                app.show_netease_candidates(
                    "乌鸦".into(),
                    netease::NeteaseSearchPage {
                        candidates: vec![netease::test_candidate(outcome)],
                        total: 1,
                        offset: 0,
                        limit: netease::SEARCH_PAGE_SIZE,
                    },
                    window,
                    cx,
                );
                let list = app.candidates.as_ref().unwrap();
                assert_eq!(list.items[0].outcome().title, "烏鴉");
                assert_eq!(list.items[0].outcome().artist, "許嵩");
                assert_eq!(list.items[0].outcome().album, "呼吸之野");
                app.close_candidates(cx);
            });
        })
        .unwrap();
    }

    fn sample_candidate(title: &str, album: &str, track: &str, cover: bool) -> MetadataCandidate {
        let mut outcome = sample_outcome(cover);
        outcome.title = title.into();
        outcome.album = album.into();
        outcome.track = track.into();
        MetadataCandidate {
            source: SourceId::new("musicbrainz"),
            outcome,
            // Empty release ID means resolving needs no network (cover, if any, is in the outcome).
            payload: Arc::new(crate::sources::musicbrainz::MusicBrainzPayload {
                release_id: String::new(),
            }),
        }
    }

    /// Opens the candidate picker with a synthetic first MusicBrainz page. `total` controls the
    /// pager independently of how many items are supplied.
    fn show_test_candidates(
        app: &mut TagTuneApp,
        items: Vec<MetadataCandidate>,
        total: usize,
        window: &mut Window,
        cx: &mut Context<TagTuneApp>,
    ) {
        app.open_candidate_list(
            SourceId::new("musicbrainz"),
            "测试歌曲".into(),
            "测试歌手".into(),
            items,
            total,
            window,
            cx,
        );
    }

    #[test]
    fn candidate_popup_selection_fills_fields_test() {
        run_gpui_test(candidate_popup_selection_fills_fields);
    }

    fn candidate_popup_selection_fills_fields(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.inputs
                    .comment
                    .update(cx, |state, cx| state.set_value("Keep me", window, cx));
                show_test_candidates(
                    app,
                    vec![
                        sample_candidate("另一首歌", "其他专辑", "2/10", false),
                        sample_candidate("乌鸦", "呼吸之野", "1/10", true),
                    ],
                    2,
                    window,
                    cx,
                );
                // Showing candidates must not touch the form before the user picks one.
                assert_eq!(app.fields(cx).title, "");
                assert_eq!(app.fields(cx).comment, "Keep me");
                assert!(!app.cover_dirty);
                assert_eq!(app.candidates.as_ref().unwrap().items.len(), 2);
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Info);
                assert!(status.text.contains("Found 2 matches"), "{}", status.text);
            });
            window.render_frame(cx);
            assert!(window.find("candidate-0").bounds().size.width > px(0.));
            assert!(window.find("candidate-1").bounds().size.width > px(0.));
            assert!(window.find("candidate-x").bounds().size.width > px(0.));
            assert!(window.find("candidate-cancel").bounds().size.width > px(0.));

            window.click("candidate-1", cx);
            view.read_with(cx, |app, _| {
                assert!(app.candidate_resolving);
                assert_eq!(app.candidate_selected, Some(1));
                assert!(app.candidates.is_some(), "popup stays open while resolving");
            });
        })
        .unwrap();

        // Let the background resolution task finish and apply the chosen candidate.
        cx.run_until_parked();
        cx.update(|cx| {
            let app = view.read(cx);
            assert!(
                app.candidates.is_none(),
                "popup closes after selection resolves"
            );
            assert!(!app.candidate_resolving);
            assert_eq!(app.candidate_selected, None);
            let fields = app.fields(cx);
            assert_eq!(fields.title, "乌鸦");
            assert_eq!(fields.artist, "许嵩");
            assert_eq!(fields.album, "呼吸之野");
            assert_eq!(fields.track, "1/10");
            assert_eq!(fields.comment, "Keep me");
            assert!(app.cover_dirty);
            assert!(app.cover_image.is_some());
            let status = app.status.as_ref().unwrap();
            assert_eq!(status.kind, StatusKind::Success);
            assert!(
                status.text.contains("Filled from MusicBrainz"),
                "{}",
                status.text
            );
            assert!(status.text.contains("Cover art added"), "{}", status.text);
        });
    }

    #[test]
    fn candidate_popup_cancel_leaves_fields_unchanged_test() {
        run_gpui_test(candidate_popup_cancel_leaves_fields_unchanged);
    }

    fn candidate_popup_cancel_leaves_fields_unchanged(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                show_test_candidates(
                    app,
                    vec![
                        sample_candidate("候选一", "专辑一", "1/10", false),
                        sample_candidate("候选二", "专辑二", "2/10", false),
                    ],
                    2,
                    window,
                    cx,
                );
            });
            window.render_frame(cx);
            window.click("candidate-cancel", cx);
            view.read_with(cx, |app, cx| {
                assert!(app.candidates.is_none());
                assert!(!app.candidate_resolving);
                assert_eq!(app.fields(cx).title, "");
                assert!(!app.is_dirty(cx));
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Info);
                assert!(
                    status.text.contains("Selection cancelled"),
                    "{}",
                    status.text
                );
            });

            // The X button behaves the same way.
            window.render_frame(cx);
            view.update(cx, |app, cx| {
                show_test_candidates(
                    app,
                    vec![sample_candidate("候选一", "专辑一", "1/10", false)],
                    1,
                    window,
                    cx,
                );
            });
            window.render_frame(cx);
            assert!(window.find("candidate-0").bounds().size.width > px(0.));
            window.click("candidate-x", cx);
            view.read_with(cx, |app, _| {
                assert!(app.candidates.is_none());
            });
        })
        .unwrap();
    }

    fn lyric_candidate(
        id: i64,
        title: &str,
        artist: &str,
        album: &str,
        synced: Option<&str>,
        plain: Option<&str>,
        instrumental: bool,
    ) -> LyricCandidate {
        LyricCandidate {
            source: SourceId::new("lrclib"),
            id: id.to_string(),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            duration_secs: Some(204.0),
            instrumental,
            plain_lyrics: plain.map(str::to_string),
            synced_lyrics: synced.map(str::to_string),
        }
    }

    #[test]
    fn lyrics_search_requires_file_and_title_test() {
        run_gpui_test(lyrics_search_requires_file_and_title);
    }

    fn lyrics_search_requires_file_and_title(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.start_lyric_search(window, cx);
                assert!(!app.lyrics_pending);
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Error);
                assert!(
                    status.text.contains("Open an audio file"),
                    "{}",
                    status.text
                );

                app.open_path(&copy.path, window, cx);
                app.inputs
                    .title
                    .update(cx, |state, cx| state.set_value("", window, cx));
                app.start_lyric_search(window, cx);
                assert!(!app.lyrics_pending);
                assert!(app.lyrics_popup.is_none());
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Error);
                assert!(
                    status.text.contains("Enter a song title"),
                    "{}",
                    status.text
                );

                // Chinese localization of the same local validation error.
                app.set_language(LanguagePreference::Zh, window, cx);
                app.start_lyric_search(window, cx);
                let status = app.status.as_ref().unwrap();
                assert!(status.text.contains("请先填写歌曲名"), "{}", status.text);
            });
            window.render_frame(cx);
            assert!(window.find("lyrics-search").bounds().size.width > px(0.));
            assert!(window.find("lyrics-source-netease").bounds().size.width > px(0.));
            assert!(window.find("lyrics-source-lrclib").bounds().size.width > px(0.));
            view.read_with(cx, |app, _| {
                assert_eq!(app.settings.lyrics_source, SourceId::new("lrclib"));
            });
            window.click("lyrics-source-netease", cx);
            view.read_with(cx, |app, _| {
                assert_eq!(app.settings.lyrics_source, SourceId::new("netease"));
            });
            window.render_frame(cx);
            window.click("lyrics-source-lrclib", cx);
            view.read_with(cx, |app, _| {
                assert_eq!(app.settings.lyrics_source, SourceId::new("lrclib"));
            });
        })
        .unwrap();
    }

    #[test]
    fn lyrics_popup_previews_and_downloads_same_named_lrc_test() {
        run_gpui_test(lyrics_popup_previews_and_downloads_same_named_lrc);
    }

    fn lyrics_popup_previews_and_downloads_same_named_lrc(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let lrc_path = copy.path.with_extension("lrc");
        let synced = "[00:00.00]First line\n[00:10.00]Second line";
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                assert!(!app.songs[0].has_lyrics);
                app.show_lyric_results(
                    vec![
                        lyric_candidate(
                            1,
                            "Song",
                            "Artist",
                            "Album",
                            Some(synced),
                            Some("plain"),
                            false,
                        ),
                        lyric_candidate(2, "Song", "Artist", "Live", None, None, true),
                    ],
                    cx,
                );
                let popup = app.lyrics_popup.as_ref().unwrap();
                assert_eq!(popup.candidates.len(), 2);
                assert_eq!(popup.preview, None);
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Info);
                assert!(
                    status.text.contains("Found 2 lyric results"),
                    "{}",
                    status.text
                );

                // Nothing is written before the user clicks Download.
                assert!(!lrc_path.exists());
            });
            window.render_frame(cx);
            assert!(window.find("lyric-preview-0").bounds().size.width > px(0.));
            assert!(window.find("lyric-download-0").bounds().size.width > px(0.));
            assert!(window.find("lyric-download-1").bounds().size.width > px(0.));
            assert!(
                window.try_find("lyric-preview-1").is_none(),
                "instrumental results have no preview"
            );
            assert!(window.find("lyric-cancel").bounds().size.width > px(0.));
            assert!(window.find("lyric-x").bounds().size.width > px(0.));

            // Preview expands the lyric text in place without closing the popup.
            window.click("lyric-preview-0", cx);
            view.read_with(cx, |app, _| {
                assert_eq!(app.lyrics_popup.as_ref().unwrap().preview, Some(0));
                assert!(app.lyrics_popup.as_ref().unwrap().candidates[0].has_synced_lyrics());
            });
            window.render_frame(cx);
            assert!(window.find("lyric-preview-line-0-0").bounds().size.width > px(0.));
            assert!(window.find("lyric-preview-line-0-1").bounds().size.width > px(0.));
            assert!(window.try_find("lyric-preview-line-1-0").is_none());

            // Clicking the same preview button collapses it again.
            window.click("lyric-preview-0", cx);
            view.read_with(cx, |app, _| {
                assert_eq!(app.lyrics_popup.as_ref().unwrap().preview, None);
            });
            window.render_frame(cx);
            assert!(window.try_find("lyric-preview-line-0-0").is_none());

            // Download writes the synced lyrics next to the song with the same stem.
            window.click("lyric-download-0", cx);
            view.read_with(cx, |app, _| {
                assert!(
                    app.lyrics_popup.is_none(),
                    "popup closes after a successful download"
                );
                assert_eq!(fs::read_to_string(&lrc_path).unwrap(), synced);
                assert!(app.songs[0].has_lyrics);
                assert_eq!(
                    app.songs[0].lyrics_path.as_deref(),
                    Some(lrc_path.as_path())
                );
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Success);
                assert!(status.text.contains("Saved lyrics to"), "{}", status.text);
                assert!(status.text.contains("empty.lrc"), "{}", status.text);
            });
            view.update(cx, |app, cx| {
                // "No lyrics" filter now hides the song because it has an .lrc sibling.
                app.toggle_no_lyrics_filter(cx);
                assert!(app.visible_songs.is_empty());
                app.toggle_no_lyrics_filter(cx);
                assert_eq!(app.visible_songs, vec![0]);
            });

            // Plain-only results fall back to plainLyrics; results without lyrics cannot download.
            view.update(cx, |app, cx| {
                app.show_lyric_results(
                    vec![
                        lyric_candidate(3, "Plain", "Artist", "", None, Some("plain text"), false),
                        lyric_candidate(4, "Instrumental", "Artist", "", None, None, true),
                    ],
                    cx,
                );
                app.download_lyric_candidate(1, cx);
                assert_eq!(app.status.as_ref().unwrap().kind, StatusKind::Error);
            });
            window.render_frame(cx);
            window.click("lyric-download-0", cx);
            view.read_with(cx, |app, _| {
                assert!(app.lyrics_popup.is_none());
                assert_eq!(fs::read_to_string(&lrc_path).unwrap(), "plain text");
            });

            // Cancel closes the popup without writing.
            view.update(cx, |app, cx| {
                app.show_lyric_results(
                    vec![lyric_candidate(
                        5,
                        "Other",
                        "Artist",
                        "",
                        None,
                        Some("other"),
                        false,
                    )],
                    cx,
                );
            });
            window.render_frame(cx);
            window.click("lyric-cancel", cx);
            view.read_with(cx, |app, _| {
                assert!(app.lyrics_popup.is_none());
                assert_eq!(app.status.as_ref().unwrap().kind, StatusKind::Info);
                assert!(app.status.as_ref().unwrap().text.contains("cancelled"));
                assert_eq!(fs::read_to_string(&lrc_path).unwrap(), "plain text");
            });
        })
        .unwrap();
    }

    #[test]
    fn lyric_candidates_rank_album_and_duration_matches_test() {
        run_gpui_test(lyric_candidates_rank_album_and_duration_matches);
    }

    fn lyric_candidates_rank_album_and_duration_matches(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.track.as_mut().unwrap().duration_secs = Some(204.0);
                app.inputs.album.update(cx, |state, cx| {
                    state.set_value("Night Sessions", window, cx)
                });
                let mut none = lyric_candidate(
                    10,
                    "None",
                    "A",
                    "Other Album",
                    Some("[00:00]none"),
                    None,
                    false,
                );
                none.duration_secs = Some(100.0);
                let mut album_only = lyric_candidate(
                    11,
                    "Album",
                    "A",
                    "night sessions",
                    Some("[00:00]album"),
                    None,
                    false,
                );
                album_only.duration_secs = Some(100.0);
                let mut duration_only = lyric_candidate(
                    12,
                    "Duration",
                    "A",
                    "Other Album",
                    Some("[00:00]duration"),
                    None,
                    false,
                );
                duration_only.duration_secs = Some(206.5);
                let mut both = lyric_candidate(
                    13,
                    "Both",
                    "A",
                    "Night Sessions",
                    Some("[00:00]both"),
                    None,
                    false,
                );
                both.duration_secs = Some(202.0);

                app.show_lyric_results(vec![none, album_only, duration_only, both], cx);
                let popup = app.lyrics_popup.as_ref().unwrap();
                let ids: Vec<&str> = popup.candidates.iter().map(|c| c.id.as_str()).collect();
                assert_eq!(
                    ids,
                    vec!["13", "11", "12", "10"],
                    "full match > single match > no match"
                );
                assert_eq!(
                    popup.matches,
                    vec![
                        LyricMatch {
                            album: true,
                            duration: true
                        },
                        LyricMatch {
                            album: true,
                            duration: false
                        },
                        LyricMatch {
                            album: false,
                            duration: true
                        },
                        LyricMatch::default(),
                    ]
                );
                assert!(popup.matches[0].is_full());

                // Pure helpers reject empty albums and missing durations.
                assert!(!album_names_match("", ""));
                assert!(!album_names_match("Album", ""));
                assert!(!lyric_durations_match(None, Some(204.0)));
                assert!(!lyric_durations_match(Some(204.0), None));
                assert!(lyric_durations_match(Some(204.0), Some(207.0)));
                assert!(!lyric_durations_match(Some(204.0), Some(207.5)));
            });
            window.render_frame(cx);
            assert!(window.find("lyric-match-album-0").bounds().size.width > px(0.));
            assert!(window.find("lyric-match-duration-0").bounds().size.width > px(0.));
            assert!(window.find("lyric-match-album-1").bounds().size.width > px(0.));
            assert!(window.try_find("lyric-match-duration-1").is_none());
            assert!(window.try_find("lyric-match-album-2").is_none());
            assert!(window.find("lyric-match-duration-2").bounds().size.width > px(0.));
            assert!(window.try_find("lyric-match-album-3").is_none());
            assert!(window.try_find("lyric-match-duration-3").is_none());
        })
        .unwrap();
    }

    #[test]
    fn netease_lyrics_require_credentials_and_qr_login_test() {
        run_gpui_test(netease_lyrics_require_credentials_and_qr_login);
    }

    fn netease_lyrics_require_credentials_and_qr_login(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.inputs
                    .title
                    .update(cx, |state, cx| state.set_value("乌鸦", window, cx));
                app.settings.lookup_source = SourceId::new("netease");
                app.settings.lyrics_source = SourceId::new("netease");
            });
            // Both lookup bars show their NetEase account controls simultaneously.
            window.render_frame(cx);
            view.update(cx, |app, cx| {
                app.settings.app_id.clear();
                app.settings.private_key.clear();
                app.start_lyric_search(window, cx);
                assert!(!app.lyrics_pending);
                assert!(app.lyrics_popup.is_none());
                assert!(app.auth.login_ui().is_none());
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Error);
                assert!(
                    status
                        .text
                        .contains("NetEase credentials are not configured"),
                    "{}",
                    status.text
                );

                // With credentials but no valid session, search opens the QR sign-in overlay.
                app.settings.app_id = "app-test".into();
                app.settings.private_key = "not-a-key".into();
                app.start_lyric_search(window, cx);
                assert!(!app.lyrics_pending);
                assert!(app.lyrics_popup.is_none());
                assert!(
                    app.auth.login_ui().is_some(),
                    "QR login overlay should open"
                );
            });
        })
        .unwrap();
    }

    #[test]
    fn netease_lyric_fallback_popup_shows_source_and_downloads_cleaned_lrc_test() {
        run_gpui_test(netease_lyric_fallback_popup_shows_source_and_downloads_cleaned_lrc);
    }

    fn netease_lyric_fallback_popup_shows_source_and_downloads_cleaned_lrc(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let lrc_path = copy.path.with_extension("lrc");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                let candidates = vec![crate::sources::netease::netease_lyric_candidate(
                    netease::NeteaseLyric {
                        song_id: "42".into(),
                        title: "乌鸦".into(),
                        artist: "许嵩".into(),
                        album: "呼吸之野".into(),
                        duration_secs: Some(204.0),
                        lyrics: "[00:00.00]第一行\n[00:10.00]第二行".into(),
                    },
                )];
                app.show_lyric_results_from(candidates, SourceId::new("netease"), cx);
                let popup = app.lyrics_popup.as_ref().unwrap();
                assert_eq!(popup.source, SourceId::new("netease"));
                assert_eq!(popup.candidates[0].id, "42");
                assert_eq!(
                    popup.candidates[0].lyrics(),
                    Some("[00:00.00]第一行\n[00:10.00]第二行")
                );
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Info);
                assert!(
                    status.text.contains("NetEase Cloud Music"),
                    "{}",
                    status.text
                );
            });
            window.render_frame(cx);
            assert!(window.find("lyric-source-badge").bounds().size.width > px(0.));
            window.click("lyric-download-0", cx);
            view.read_with(cx, |app, _| {
                assert!(app.lyrics_popup.is_none());
                assert_eq!(
                    fs::read_to_string(&lrc_path).unwrap(),
                    "[00:00.00]第一行\n[00:10.00]第二行"
                );
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Success);
                assert!(status.text.contains("Saved lyrics to"), "{}", status.text);
            });
        })
        .unwrap();
    }

    struct ScriptedMetadataProvider {
        descriptor: SourceDescriptor,
        error: SourceErrorKind,
    }

    impl MetadataProvider for ScriptedMetadataProvider {
        fn descriptor(&self) -> &SourceDescriptor {
            &self.descriptor
        }
        fn validate(&self, _: &ProviderContext, _: &MetadataQuery) -> Result<(), SourceError> {
            Ok(())
        }
        fn search(
            &self,
            _: &ProviderContext,
            _: &MetadataQuery,
            _: &PageRequest,
        ) -> Result<MetadataSearchPage, SourceError> {
            Err(SourceError::new(
                self.descriptor.id.clone(),
                self.error.clone(),
            ))
        }
        fn thumbnail(&self, _: &ProviderContext, _: &MetadataCandidate) -> Option<Vec<u8>> {
            None
        }
        fn resolve(
            &self,
            _: &ProviderContext,
            _: &MetadataCandidate,
        ) -> Result<LookupOutcome, SourceError> {
            Ok(sample_outcome(false))
        }
    }

    struct CountingLyricProvider {
        descriptor: SourceDescriptor,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        fail: bool,
    }

    impl LyricProvider for CountingLyricProvider {
        fn descriptor(&self) -> &SourceDescriptor {
            &self.descriptor
        }
        fn validate(&self, _: &ProviderContext, _: &LyricQuery) -> Result<(), SourceError> {
            Ok(())
        }
        fn search(
            &self,
            _: &ProviderContext,
            _: &LyricQuery,
        ) -> Result<Vec<LyricCandidate>, SourceError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.fail {
                Err(SourceError::with_detail(
                    self.descriptor.id.clone(),
                    SourceErrorKind::Network,
                    "x",
                ))
            } else {
                Ok(Vec::new())
            }
        }
    }

    fn fake_lyric_descriptor(id: &str, order: u16) -> SourceDescriptor {
        SourceDescriptor {
            id: SourceId::new(id),
            icon: SourceIcon::Badge("T"),
            order,
            capabilities: SourceCapabilities {
                lyrics: true,
                lyrics_download: true,
                ..Default::default()
            },
            auth: None,
        }
    }

    #[test]
    fn provider_auth_errors_follow_central_orchestration_test() {
        run_gpui_test(provider_auth_errors_follow_central_orchestration);
    }

    fn provider_auth_errors_follow_central_orchestration(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.settings.app_id = "app-test".into();
                app.settings.private_key = "key".into();
                app.settings.lookup_source = SourceId::new("netease");
                app.inputs
                    .title
                    .update(cx, |state, cx| state.set_value("乌鸦", window, cx));
                app.inputs
                    .artist
                    .update(cx, |state, cx| state.set_value("许嵩", window, cx));
                let descriptor = crate::sources::netease::descriptor();
                app.registry = SourceRegistry::new(vec![SourceEntry {
                    descriptor: descriptor.clone(),
                    metadata: Some(Arc::new(ScriptedMetadataProvider {
                        descriptor,
                        error: SourceErrorKind::LoginRequired,
                    })),
                    lyrics: None,
                }]);
                app.auth.test_set_netease_session(
                    "app-test",
                    "user-token",
                    "refresh",
                    "ncmcli_0123456789abcdef01234567",
                    netease::now_ms() + 3_600_000,
                    true,
                );
                app.start_lookup(window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let app = view.read(cx);
            assert!(!app.lookup_pending);
            assert!(app.candidates.is_none());
            assert!(!app.auth.has_user_token(&netease_id()));
            assert!(
                app.auth.login_ui().is_some(),
                "QR login overlay should open"
            );
            let status = app.status.as_ref().unwrap();
            assert_eq!(status.kind, StatusKind::Error);
            assert!(!status.text.is_empty());
        });

        // NotAuthorized keeps the session and does not open the QR dialog.
        view.update(cx, |app, _| {
            app.auth.close_qr_login();
            app.auth.test_set_netease_session(
                "app-test",
                "user-token",
                "refresh",
                "ncmcli_0123456789abcdef01234567",
                netease::now_ms() + 3_600_000,
                true,
            );
        });
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                let mut descriptor = crate::sources::netease::descriptor();
                descriptor.auth = None;
                app.registry = SourceRegistry::new(vec![SourceEntry {
                    descriptor: descriptor.clone(),
                    metadata: Some(Arc::new(ScriptedMetadataProvider {
                        descriptor,
                        error: SourceErrorKind::NotAuthorized,
                    })),
                    lyrics: None,
                }]);
                app.start_lookup(window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let app = view.read(cx);
            assert_eq!(
                app.auth.snapshot(&netease_id(), &app.settings).access_token,
                "user-token"
            );
            assert!(app.auth.login_ui().is_none());
            let status = app.status.as_ref().unwrap();
            assert_eq!(status.kind, StatusKind::Error);
            assert!(status.text.contains("not authorized"), "{}", status.text);
        });
    }

    #[test]
    fn failing_lyric_source_never_falls_back_to_other_source_test() {
        run_gpui_test(failing_lyric_source_never_falls_back_to_other_source);
    }

    fn failing_lyric_source_never_falls_back_to_other_source(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        let lrclib_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let other_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let lrclib_calls_clone = lrclib_calls.clone();
        let other_calls_clone = other_calls.clone();
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                app.inputs
                    .title
                    .update(cx, |state, cx| state.set_value("乌鸦", window, cx));
                app.settings.lyrics_source = SourceId::new("lrclib");
                let lr = fake_lyric_descriptor("lrclib", 0);
                let other = fake_lyric_descriptor("other", 1);
                app.registry = SourceRegistry::new(vec![
                    SourceEntry {
                        descriptor: lr.clone(),
                        metadata: None,
                        lyrics: Some(Arc::new(CountingLyricProvider {
                            descriptor: lr,
                            calls: lrclib_calls_clone,
                            fail: true,
                        })),
                    },
                    SourceEntry {
                        descriptor: other.clone(),
                        metadata: None,
                        lyrics: Some(Arc::new(CountingLyricProvider {
                            descriptor: other,
                            calls: other_calls_clone,
                            fail: false,
                        })),
                    },
                ]);
                app.start_lyric_search(window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let app = view.read(cx);
            assert!(!app.lyrics_pending);
            assert!(app.lyrics_popup.is_none());
            let status = app.status.as_ref().unwrap();
            assert_eq!(status.kind, StatusKind::Error);
            assert!(
                status.text.contains("Network error contacting LRCLIB"),
                "{}",
                status.text
            );
        });
        assert_eq!(lrclib_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(other_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn parse_page_jump_clamps_to_available_pages() {
        // The picker page count and both sources' server-page sizes stay in sync.
        assert_eq!(
            CANDIDATES_PER_PAGE as u32,
            crate::musicbrainz::SEARCH_PAGE_SIZE
        );
        assert_eq!(CANDIDATES_PER_PAGE as u32, netease::SEARCH_PAGE_SIZE);
        assert_eq!(parse_page_jump("1", 4), Some(0));
        assert_eq!(parse_page_jump(" 3 ", 4), Some(2));
        assert_eq!(parse_page_jump("4", 4), Some(3));
        assert_eq!(parse_page_jump("99", 4), Some(3));
        assert_eq!(parse_page_jump("0", 4), Some(0));
        assert_eq!(parse_page_jump("", 4), None);
        assert_eq!(parse_page_jump("abc", 4), None);
        assert_eq!(parse_page_jump("2", 0), None);
    }

    #[test]
    fn candidate_popup_shows_ten_per_page_with_scroll_and_jump_test() {
        run_gpui_test(candidate_popup_shows_ten_per_page_with_scroll_and_jump);
    }

    fn candidate_popup_shows_ten_per_page_with_scroll_and_jump(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                let items = (1..=10)
                    .map(|i| {
                        sample_candidate(&format!("候选 {i}"), &format!("专辑 {i}"), "1/10", false)
                    })
                    .collect();
                show_test_candidates(app, items, 32, window, cx);
                let list = app.candidates.as_ref().unwrap();
                assert_eq!(CANDIDATES_PER_PAGE, 10);
                assert_eq!(list.page_count, 4);
                assert_eq!(
                    list.total, 32,
                    "total comes from the source, not the 10 rows on the page"
                );
                assert_eq!(list.page, 0);
                assert_eq!(list.items.len(), 10);
                let status = app.status.as_ref().unwrap();
                assert!(status.text.contains("Found 32 matches"), "{}", status.text);
            });
            window.render_frame(cx);
            for i in 0..10 {
                let id: SharedString = format!("candidate-{i}").into();
                assert!(
                    window.find(id).bounds().size.width > px(0.),
                    "candidate-{i} rendered"
                );
            }
            assert!(
                window.try_find("candidate-10").is_none(),
                "only ten rows per page"
            );
            assert!(window.find("candidates-prev").bounds().size.width > px(0.));
            assert!(window.find("candidates-next").bounds().size.width > px(0.));
            assert!(window.find("candidates-page-input").bounds().size.width > px(0.));
            assert!(window.find("candidates-go").bounds().size.width > px(0.));

            // Jumping to the current page clears the input without issuing a request.
            view.update(cx, |app, cx| {
                app.candidate_page_input
                    .update(cx, |state, cx| state.set_value("1", window, cx));
            });
            window.render_frame(cx);
            window.click("candidates-go", cx);
            view.read_with(cx, |app, cx| {
                let list = app.candidates.as_ref().unwrap();
                assert_eq!(list.page, 0);
                assert!(!list.loading);
                assert_eq!(app.candidate_page_input.read(cx).value(), "");
            });

            // Non-numeric input is ignored.
            view.update(cx, |app, cx| {
                app.candidate_page_input
                    .update(cx, |state, cx| state.set_value("abc", window, cx));
            });
            window.render_frame(cx);
            window.click("candidates-go", cx);
            view.read_with(cx, |app, cx| {
                assert_eq!(app.candidates.as_ref().unwrap().page, 0);
                assert_eq!(app.candidate_page_input.read(cx).value(), "abc");
            });
        })
        .unwrap();
    }

    #[test]
    fn settings_color_theme_selection_test() {
        run_gpui_test(settings_color_theme_selection);
    }

    fn settings_color_theme_selection(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| app.open_path(&copy.path, window, cx));
            window.render_frame(cx);
            window.click("open-settings", cx);
            window.render_frame(cx);

            window.click("settings-color-gruvbox", cx);
            view.read_with(cx, |app, cx| {
                assert_eq!(app.settings.theme, ColorTheme::Gruvbox);
                assert_eq!(cx.theme().theme_name().as_ref(), "Gruvbox Dark");
                assert!(cx.theme().is_dark());
            });

            // The selected family follows the appearance setting to its light variant.
            window.click("settings-theme-light", cx);
            view.read_with(cx, |app, cx| {
                assert_eq!(app.settings.appearance, AppearancePreference::Light);
                assert_eq!(cx.theme().theme_name().as_ref(), "Gruvbox Light");
                assert!(!cx.theme().is_dark());
            });

            window.click("settings-color-catppuccin", cx);
            view.read_with(cx, |_, cx| {
                assert_eq!(cx.theme().theme_name().as_ref(), "Catppuccin Latte");
            });
            window.render_frame(cx);
            window.click("settings-theme-dark", cx);
            view.read_with(cx, |_, cx| {
                assert_eq!(cx.theme().theme_name().as_ref(), "Catppuccin Mocha");
            });
            window.render_frame(cx);

            window.click("settings-color-default", cx);
            view.read_with(cx, |app, cx| {
                assert_eq!(app.settings.theme, ColorTheme::Default);
                assert_eq!(cx.theme().theme_name().as_ref(), "Default Dark");
                // Default family keeps Tag Tune's custom dark palette.
                assert_eq!(cx.theme().button, hex_color(0x2e2e33));
                assert!(
                    (cx.theme().secondary.l - hex_color(0x262626).l).abs() < 0.0001,
                    "default dark card color: {:?}",
                    cx.theme().secondary
                );
            });
        })
        .unwrap();
    }

    #[test]
    fn netease_candidate_picker_uses_server_total_and_pages_test() {
        run_gpui_test(netease_candidate_picker_uses_server_total_and_pages);
    }

    fn netease_candidate_picker_uses_server_total_and_pages(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copy = TempCopy::new("empty.flac");
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.open_path(&copy.path, window, cx);
                let candidates = (1..=10)
                    .map(|i| {
                        let mut outcome = sample_outcome(false);
                        outcome.title = format!("候选 {i}");
                        outcome.album = format!("专辑 {i}");
                        netease::test_candidate(outcome)
                    })
                    .collect();
                app.show_netease_candidates(
                    "乌鸦".into(),
                    netease::NeteaseSearchPage {
                        candidates,
                        total: 321,
                        offset: 0,
                        limit: netease::SEARCH_PAGE_SIZE,
                    },
                    window,
                    cx,
                );
                let list = app.candidates.as_ref().unwrap();
                assert_eq!(list.total, 321);
                assert_eq!(list.page_count, 33);
                assert_eq!(list.page, 0);
                assert_eq!(list.items.len(), 10);
            });
            window.render_frame(cx);
            for i in 0..10 {
                let id: SharedString = format!("candidate-{i}").into();
                assert!(window.find(id).bounds().size.width > px(0.));
            }
            assert!(window.find("candidates-prev").bounds().size.width > px(0.));
            assert!(window.find("candidates-next").bounds().size.width > px(0.));
            assert!(window.find("candidates-page-input").bounds().size.width > px(0.));
            assert!(window.find("candidates-go").bounds().size.width > px(0.));
            window.click("candidate-cancel", cx);
            assert!(view.read_with(cx, |app, _| app.candidates.is_none()));

            // A single short page reports its total but hides the pager buttons.
            view.update(cx, |app, cx| {
                let candidates = (1..=3)
                    .map(|i| {
                        let mut outcome = sample_outcome(false);
                        outcome.title = format!("候选 {i}");
                        netease::test_candidate(outcome)
                    })
                    .collect();
                app.show_netease_candidates(
                    "乌鸦".into(),
                    netease::NeteaseSearchPage {
                        candidates,
                        total: 3,
                        offset: 0,
                        limit: netease::SEARCH_PAGE_SIZE,
                    },
                    window,
                    cx,
                );
                let list = app.candidates.as_ref().unwrap();
                assert_eq!(list.total, 3);
                assert_eq!(list.page_count, 1);
            });
            window.render_frame(cx);
            assert!(window.find("candidate-2").bounds().size.width > px(0.));
            assert!(window.try_find("candidates-prev").is_none());
            assert!(window.try_find("candidates-next").is_none());
            assert!(window.try_find("candidates-page-input").is_none());
            assert!(window.try_find("candidates-go").is_none());
            assert!(window.find("candidate-cancel").bounds().size.width > px(0.));
        })
        .unwrap();
    }

    #[test]
    fn qr_poll_updates_session_and_login_state_machine_test() {
        run_gpui_test(qr_poll_updates_session_and_login_state_machine);
    }

    fn qr_poll_updates_session_and_login_state_machine(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, _window, cx| {
            view.update(cx, |app, cx| {
                app.settings.app_id = "app-test".into();
                app.settings.private_key = "unused-in-this-test".into();
                app.auth.test_set_netease_session(
                    "app-test",
                    "",
                    "",
                    "ncmcli_0123456789abcdef01234567",
                    0,
                    false,
                );
                assert!(!app.netease_signed_in());

                app.auth.set_qr_seq(1);
                app.auth.set_qr_login(Some(QrLoginUi {
                    url: Some("https://163cn.tv/test".into()),
                    status: QrStatus::Starting,
                }));

                assert!(app.apply_qr_poll(1, Ok(crate::auth::AuthPollOutcome::Waiting)));
                assert_eq!(app.auth.login_ui().unwrap().status, QrStatus::Waiting);
                assert!(
                    app.status
                        .as_ref()
                        .unwrap()
                        .text
                        .contains("Waiting for scan")
                );

                assert!(app.apply_qr_poll(1, Ok(crate::auth::AuthPollOutcome::Scanned)));
                assert_eq!(app.auth.login_ui().unwrap().status, QrStatus::Scanned);
                assert!(app.status.as_ref().unwrap().text.contains("Scanned"));

                // A stale poll task must not modify the dialog.
                assert!(!app.apply_qr_poll(0, Ok(crate::auth::AuthPollOutcome::Confirmed)));
                assert!(app.auth.login_ui().is_some());

                // Confirm: overlay closes and status reports success.
                assert!(!app.apply_qr_poll(1, Ok(crate::auth::AuthPollOutcome::Confirmed)));
                assert!(app.auth.login_ui().is_none());
                let status = app.status.as_ref().unwrap();
                assert_eq!(status.kind, StatusKind::Success);
                assert!(
                    status.text.contains("Signed in to NetEase Cloud Music"),
                    "{}",
                    status.text
                );

                app.auth.test_set_netease_session(
                    "app-test",
                    "user-token",
                    "user-refresh",
                    "ncmcli_0123456789abcdef01234567",
                    netease::now_ms() + 3_600_000,
                    true,
                );
                assert!(app.netease_signed_in());

                // Expired QR code stops polling and offers a retry.
                app.auth.set_qr_seq(2);
                app.auth.set_qr_login(Some(QrLoginUi {
                    url: Some("https://163cn.tv/test".into()),
                    status: QrStatus::Waiting,
                }));
                assert!(!app.apply_qr_poll(2, Ok(crate::auth::AuthPollOutcome::Expired)));
                assert_eq!(app.auth.login_ui().unwrap().status, QrStatus::Expired);

                // API login-required errors surface as a localized failure.
                app.auth.set_qr_seq(3);
                app.auth.set_qr_login(Some(QrLoginUi {
                    url: None,
                    status: QrStatus::Starting,
                }));
                assert!(!app.apply_qr_poll(
                    3,
                    Err(SourceError::new(
                        netease_id(),
                        SourceErrorKind::LoginRequired
                    ))
                ));
                match &app.auth.login_ui().unwrap().status {
                    QrStatus::Failed(error) => {
                        let message = app.texts().source_error(error);
                        assert!(message.contains("Sign in to NetEase"), "{message}");
                    }
                    other => panic!("unexpected status: {other:?}"),
                }

                // Closing invalidates in-flight tasks.
                let before = app.auth.qr_seq();
                app.close_qr_login(cx);
                assert!(app.auth.login_ui().is_none());
                assert_eq!(app.auth.qr_seq(), before + 1);

                // Signing out clears the token but keeps the device ID.
                app.logout_netease(cx);
                assert!(!app.netease_signed_in());
                let snapshot = app.auth.snapshot(&netease_id(), &app.settings);
                assert!(snapshot.access_token.is_empty());
                assert_eq!(snapshot.device_id, "ncmcli_0123456789abcdef01234567");
            });
        })
        .unwrap();
    }

    #[test]
    fn blocked_qr_login_states_never_start_network_tasks_test() {
        run_gpui_test(blocked_qr_login_states_never_start_network_tasks);
    }

    fn blocked_qr_login_states_never_start_network_tasks(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                // No credentials: the overlay reports the missing configuration, no task is spawned.
                app.settings.app_id.clear();
                app.settings.private_key.clear();
                app.start_qr_login(window, cx);
                let ui = app.auth.login_ui().expect("dialog shown");
                match &ui.status {
                    QrStatus::Failed(error) => {
                        let message = app.texts().source_error(error);
                        assert!(
                            message.contains("NetEase credentials are not configured"),
                            "{message}"
                        );
                        assert!(message.contains("TAG_TUNE_NETEASE_APP_ID"), "{message}");
                    }
                    other => panic!("unexpected status: {other:?}"),
                }
                assert_eq!(app.status.as_ref().unwrap().kind, StatusKind::Error);

                // Invalid PrivateKey: rejected locally with a localized config error.
                app.set_language(LanguagePreference::Zh, window, cx);
                app.settings.app_id = "app-test".into();
                app.settings.private_key = "not-a-key".into();
                app.start_qr_login(window, cx);
                let ui = app.auth.login_ui().expect("dialog shown");
                match &ui.status {
                    QrStatus::Failed(error) => {
                        let message = app.texts().source_error(error);
                        assert!(message.contains("网易云配置有误"), "{message}")
                    }
                    other => panic!("unexpected status: {other:?}"),
                }
            });
            window.render_frame(cx);
            assert!(window.find("netease-login-retry").bounds().size.width > px(0.));
            assert!(window.find("netease-login-cancel").bounds().size.width > px(0.));
            window.click("netease-login-cancel", cx);
            assert!(view.read_with(cx, |app, _| app.auth.login_ui().is_none()));
        })
        .unwrap();
    }

    #[test]
    fn qr_overlay_renders_qr_code_and_retry_test() {
        run_gpui_test(qr_overlay_renders_qr_code_and_retry);
    }

    fn qr_overlay_renders_qr_code_and_retry(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (window, view) = open_test_window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |app, cx| {
                app.install_track(demo_track(), window, cx);
                app.settings.lookup_source = SourceId::new("netease");
                app.auth.set_qr_seq(1);
                app.auth.set_qr_login(Some(QrLoginUi {
                    url: Some("https://163cn.tv/test".into()),
                    status: QrStatus::Waiting,
                }));
            });
            window.render_frame(cx);
            assert!(window.find("netease-login-x").bounds().size.width > px(0.));
            assert!(window.find("netease-login-cancel").bounds().size.width > px(0.));

            // Expired: the QR matrix is replaced by a message and a refresh button.
            view.update(cx, |app, _| {
                app.auth.login_ui_mut().unwrap().status = QrStatus::Expired;
            });
            window.render_frame(cx);
            assert!(window.find("netease-login-retry").bounds().size.width > px(0.));

            // Close via the X button (stops polling).
            window.click("netease-login-x", cx);
            assert!(view.read_with(cx, |app, _| app.auth.login_ui().is_none()));
        })
        .unwrap();
    }

    #[test]
    fn theme_palette_distinguishes_cards_and_hover_test() {
        run_gpui_test(theme_palette_distinguishes_cards_and_hover);
    }

    fn theme_palette_distinguishes_cards_and_hover(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            apply_theme(
                &Settings {
                    appearance: AppearancePreference::Light,
                    ..Settings::default()
                },
                cx,
            );
            let theme = cx.theme();
            // Light mode: card background and button hover are clearly different colors.
            assert_ne!(theme.secondary, theme.button_hover);
            assert!(
                theme.button_hover.l < theme.secondary.l - 0.03,
                "light hover {:?} should be visibly darker than light card {:?}",
                theme.button_hover,
                theme.secondary
            );
            assert_eq!(theme.tokens.secondary.color, theme.secondary);
            assert_eq!(theme.tokens.button.color, theme.button);
            assert_eq!(theme.tokens.button_hover.color, theme.button_hover);
            assert_eq!(
                theme.tokens.button_primary_hover.color,
                theme.button_primary_hover
            );
            // Focus borders/rings follow the active palette's primary color.
            assert_eq!(theme.ring, theme.primary);
        });
        cx.update(|cx| {
            apply_theme(
                &Settings {
                    appearance: AppearancePreference::Dark,
                    ..Settings::default()
                },
                cx,
            );
            let theme = cx.theme();
            assert_eq!(theme.ring, theme.primary);
            // Dark mode: hover stands out from both the card and the resting button.
            assert!(
                theme.button_hover.l > theme.secondary.l + 0.08,
                "dark hover {:?} should stand out from dark card {:?}",
                theme.button_hover,
                theme.secondary
            );
            assert!(
                theme.button_hover.l > theme.button.l + 0.05,
                "dark hover {:?} should stand out from dark button {:?}",
                theme.button_hover,
                theme.button
            );
            assert!(
                theme.button.l > theme.secondary.l + 0.02,
                "dark button {:?} should be distinguishable from dark card {:?}",
                theme.button,
                theme.secondary
            );
            assert_eq!(theme.tokens.button.color, theme.button);
            assert_eq!(theme.tokens.button_hover.color, theme.button_hover);
            assert_eq!(
                theme.tokens.button_primary_hover.color,
                theme.button_primary_hover
            );
            assert!(theme.button_primary_hover.l < theme.button_primary.l - 0.08);
        });
        // "Follow system" resolves from the OS appearance in both directions.
        cx.update(|cx| {
            let system = Settings {
                appearance: AppearancePreference::System,
                ..Settings::default()
            };
            apply_theme_with_system(&system, true, cx);
            assert!(cx.theme().is_dark());
            assert_eq!(cx.theme().font_size, px(14.));
            apply_theme_with_system(&system, false, cx);
            assert!(!cx.theme().is_dark());
        });
        // Every bundled official theme family loads in both light and dark variants.
        cx.update(|cx| {
            for family in ColorTheme::ALL.into_iter().skip(1) {
                let light = Settings {
                    appearance: AppearancePreference::Light,
                    theme: family,
                    ..Settings::default()
                };
                apply_theme_with_system(&light, false, cx);
                assert_eq!(
                    cx.theme().theme_name().as_ref(),
                    family.light_theme_name().unwrap(),
                    "light theme for {family:?}"
                );
                assert!(!cx.theme().is_dark());
                assert_eq!(cx.theme().font_size, px(14.));
                assert_eq!(
                    cx.theme().ring,
                    cx.theme().primary,
                    "light focus ring for {family:?} should use the theme primary color"
                );

                let dark = Settings {
                    appearance: AppearancePreference::Dark,
                    theme: family,
                    ..Settings::default()
                };
                apply_theme_with_system(&dark, true, cx);
                assert_eq!(
                    cx.theme().theme_name().as_ref(),
                    family.dark_theme_name().unwrap(),
                    "dark theme for {family:?}"
                );
                assert!(cx.theme().is_dark());
                assert_eq!(
                    cx.theme().ring,
                    cx.theme().primary,
                    "dark focus ring for {family:?} should use the theme primary color"
                );
            }
        });
    }
}
