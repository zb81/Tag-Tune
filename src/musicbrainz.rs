//! MusicBrainz recording search + Cover Art Archive lookup.
//!
//! The user's song title and artist are sent to the MusicBrainz web service as a Lucene query:
//!
//! ```text
//! https://musicbrainz.org/ws/2/recording?query=recording:"乌鸦" AND artist:"许嵩"&fmt=json&limit=10&offset=0
//! ```
//!
//! Every request carries a descriptive `User-Agent` header (required by the MusicBrainz API).
//! Search is paged on the service: the response's `count` is the total number of matching
//! recordings, `limit` is the page size (10) and `offset` is the zero-based recording offset.
//! Each recording on the page contributes one candidate using its best-ranked release, which
//! supplies album, album artist, date, track / disc numbers and genre. The candidate's front cover
//! is downloaded from the Cover Art Archive
//! (`https://coverartarchive.org/release/<release-mbid>/front-1200`, which redirects to the
//! `..._thumb1200.jpg` image) only after the user selects it.
//!
//! This module returns metadata exactly as MusicBrainz provides it. Simplified/Traditional Chinese
//! conversion is applied by the UI according to the language setting.

use std::io::Read;
use std::time::Duration;

use serde::Deserialize;

use crate::tags::{CoverArt, detect_image_mime};

/// MusicBrainz requires a meaningful User-Agent with application name, version and contact.
pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36";

const MB_RECORDING_API: &str = "https://musicbrainz.org/ws/2/recording";
const COVER_ART_API: &str = "https://coverartarchive.org/release";

/// Number of recordings requested per page (`limit` query parameter and picker page size).
#[cfg_attr(not(test), allow(dead_code))]
pub const SEARCH_PAGE_SIZE: u32 = 10;
/// MusicBrainz accepts at most 100 results per search request.
const MAX_SEARCH_LIMIT: u32 = 100;
/// Minimum relevance score (0–100) accepted on the first page of a search.
const MIN_SCORE: u32 = 60;
/// How many ranked candidates of the first page are tried for cover art in the legacy lookup test.
#[cfg(test)]
const MAX_COVER_ATTEMPTS: usize = 3;
/// Upper bound for a downloaded cover image.
const MAX_COVER_BYTES: usize = 12 * 1024 * 1024;
/// Upper bound for a candidate thumbnail image.
const MAX_THUMBNAIL_BYTES: usize = 3 * 1024 * 1024;

pub use crate::sources::model::LookupOutcome;

/// One selectable MusicBrainz candidate. Each recording contributes one candidate using its
/// best-ranked release; cover art is fetched only after the user chooses the candidate.
#[derive(Clone, Debug, PartialEq)]
pub struct LookupCandidate {
    pub release_id: String,
    pub outcome: LookupOutcome,
}

/// One server page of MusicBrainz search results. `total` is the service's `count` verbatim
/// (overall number of matching recordings, falling back to `offset + candidates.len()` only when
/// `count` is absent), `offset` is the zero-based recording offset and `limit` is the requested
/// page size.
#[derive(Clone, Debug, PartialEq)]
pub struct MusicBrainzSearchPage {
    pub candidates: Vec<LookupCandidate>,
    pub total: usize,
    pub offset: u32,
    pub limit: u32,
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    count: Option<usize>,
    #[serde(default)]
    recordings: Vec<Recording>,
}

#[derive(Debug, Deserialize)]
struct Recording {
    #[serde(default)]
    score: Option<u32>,
    #[serde(default)]
    title: String,
    #[serde(rename = "artist-credit", default)]
    artist_credit: Vec<ArtistCredit>,
    #[serde(rename = "first-release-date", default)]
    first_release_date: Option<String>,
    #[serde(default)]
    releases: Vec<Release>,
    #[serde(default)]
    tags: Vec<Tag>,
}

#[derive(Debug, Deserialize)]
struct ArtistCredit {
    #[serde(default)]
    name: String,
    #[serde(default)]
    joinphrase: Option<String>,
    #[serde(default)]
    artist: Option<Artist>,
}

#[derive(Debug, Deserialize)]
struct Artist {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct Release {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(rename = "artist-credit", default)]
    artist_credit: Vec<ArtistCredit>,
    #[serde(rename = "release-group", default)]
    release_group: Option<ReleaseGroup>,
    #[serde(default)]
    media: Vec<Medium>,
    #[serde(default)]
    tags: Vec<Tag>,
}

#[derive(Debug, Deserialize, Default)]
struct ReleaseGroup {
    #[serde(rename = "primary-type", default)]
    primary_type: Option<String>,
    #[serde(rename = "secondary-types", default)]
    secondary_types: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Medium {
    #[serde(default)]
    position: Option<u32>,
    #[serde(rename = "track-count", default)]
    track_count: Option<u32>,
    #[serde(rename = "track", default)]
    tracks: Vec<Track>,
}

#[derive(Debug, Deserialize)]
struct Track {
    #[serde(default)]
    number: Option<String>,
    #[serde(default)]
    title: String,
}

#[derive(Debug, Deserialize)]
struct Tag {
    #[serde(default)]
    name: String,
    #[serde(default)]
    count: Option<i64>,
}

/// Escapes a value as a Lucene phrase for the MusicBrainz search syntax.
pub fn lucene_phrase(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.trim().chars() {
        if ch == '"' || ch == '\\' {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

/// Builds the Lucene query `recording:"title" AND artist:"artist"`.
pub fn build_query(title: &str, artist: &str) -> String {
    format!(
        "recording:{} AND artist:{}",
        lucene_phrase(title),
        lucene_phrase(artist)
    )
}

/// Percent-encodes UTF-8 bytes for a URL query value (`space` becomes `%20`).
pub fn percent_encode(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len() * 3);
    for &byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0x0F) as usize] as char);
            }
        }
    }
    out
}

fn search_url_with(mb_base: &str, title: &str, artist: &str, offset: u32, limit: u32) -> String {
    let limit = limit.clamp(1, MAX_SEARCH_LIMIT);
    format!(
        "{mb_base}?query={}&fmt=json&limit={limit}&offset={offset}",
        percent_encode(&build_query(title, artist))
    )
}

fn cover_url_with(caa_base: &str, release_id: &str) -> String {
    format!("{caa_base}/{release_id}/front-1200")
}

/// Full MusicBrainz recording-search URL for `title` and `artist`.
#[cfg(test)]
fn search_url(title: &str, artist: &str) -> String {
    search_url_with(MB_RECORDING_API, title, artist, 0, SEARCH_PAGE_SIZE)
}

/// Cover Art Archive URL for a release's 1200 px front cover (redirects to the image).
#[cfg(test)]
fn cover_url(release_id: &str) -> String {
    cover_url_with(COVER_ART_API, release_id)
}

fn joined_credit(credit: &[ArtistCredit]) -> String {
    let mut out = String::new();
    for entry in credit {
        let name = if entry.name.trim().is_empty() {
            entry
                .artist
                .as_ref()
                .map_or("", |artist| artist.name.as_str())
        } else {
            entry.name.as_str()
        };
        out.push_str(name.trim());
        if let Some(join) = entry.joinphrase.as_deref() {
            out.push_str(join);
        }
    }
    out.trim().to_string()
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn pick_genre(tags: &[Tag]) -> Option<String> {
    tags.iter()
        .filter(|tag| !tag.name.trim().is_empty())
        .max_by_key(|tag| tag.count.unwrap_or(0))
        .map(|tag| tag.name.trim().to_string())
}

/// Ordering of a release: official studio albums first, compilations/live releases later.
fn rank_releases(recording: &Recording) -> Vec<usize> {
    let mut order: Vec<usize> = (0..recording.releases.len()).collect();
    order.sort_by_key(|&index| {
        let release = &recording.releases[index];
        let official = i32::from(release.status.as_deref() != Some("Official"));
        let (secondary, kind) = match release.release_group.as_ref() {
            Some(group) => {
                let secondary = i32::from(group.secondary_types.iter().any(|kind| {
                    matches!(
                        kind.as_str(),
                        "Compilation"
                            | "Live"
                            | "Remix"
                            | "Soundtrack"
                            | "DJ-mix"
                            | "Mixtape/Street"
                    )
                }));
                let kind = match group.primary_type.as_deref() {
                    Some("Album") => 0,
                    Some("EP") => 1,
                    Some("Single") => 2,
                    Some("Broadcast") => 3,
                    Some(_) => 4,
                    None => 2,
                };
                (secondary, kind)
            }
            None => (0, 2),
        };
        let date = release
            .date
            .as_deref()
            .map(str::trim)
            .filter(|date| !date.is_empty())
            .unwrap_or("9999")
            .to_string();
        (official, secondary, kind, date, index)
    });
    order
}

fn track_and_disc(recording: &Recording, release: &Release) -> (String, String) {
    let mut selected: Option<(&Medium, &Track)> = None;
    for medium in &release.media {
        if let Some(track) = medium.tracks.iter().find(|track| {
            !track.title.trim().is_empty()
                && track
                    .title
                    .trim()
                    .eq_ignore_ascii_case(recording.title.trim())
        }) {
            selected = Some((medium, track));
            break;
        }
    }
    if selected.is_none() {
        for medium in &release.media {
            if let Some(track) = medium.tracks.first() {
                selected = Some((medium, track));
                break;
            }
        }
    }

    let mut track_field = String::new();
    let mut disc_field = String::new();
    if let Some((medium, track)) = selected {
        let number = track.number.as_deref().unwrap_or("").trim();
        if let Ok(number) = number.parse::<u32>() {
            match medium.track_count.unwrap_or(0) {
                total if total > 0 => track_field = format!("{number}/{total}"),
                _ => track_field = number.to_string(),
            }
        }
        if let Some(position) = medium.position.filter(|&position| position > 0) {
            let discs = release.media.len() as u32;
            disc_field = if discs > 1 {
                format!("{position}/{discs}")
            } else {
                position.to_string()
            };
        }
    }
    (track_field, disc_field)
}

fn build_candidate(
    recording: &Recording,
    release: Option<&Release>,
    score: u32,
) -> LookupCandidate {
    let artist = joined_credit(&recording.artist_credit);
    let fallback_date = non_empty(recording.first_release_date.as_deref()).unwrap_or("");
    let recording_genre = pick_genre(&recording.tags).unwrap_or_default();

    let Some(release) = release else {
        return LookupCandidate {
            release_id: String::new(),
            outcome: LookupOutcome {
                title: recording.title.trim().to_string(),
                artist,
                album: String::new(),
                album_artist: String::new(),
                year: fallback_date.to_string(),
                genre: recording_genre,
                track: String::new(),
                disc: String::new(),
                cover: None,
                cover_error: None,
                score,
            },
        };
    };

    let album_artist = {
        let credit = joined_credit(&release.artist_credit);
        if credit.is_empty() {
            artist.clone()
        } else {
            credit
        }
    };
    let date = non_empty(release.date.as_deref()).unwrap_or(fallback_date);
    let (track, disc) = track_and_disc(recording, release);
    let genre = if recording_genre.is_empty() {
        pick_genre(&release.tags).unwrap_or_default()
    } else {
        recording_genre
    };

    LookupCandidate {
        release_id: release.id.clone(),
        outcome: LookupOutcome {
            title: recording.title.trim().to_string(),
            artist,
            album: release.title.trim().to_string(),
            album_artist,
            year: date.to_string(),
            genre,
            track,
            disc,
            cover: None,
            cover_error: None,
            score,
        },
    }
}

/// Builds the single candidate for `recording`: its best-ranked release, or a release-less
/// candidate when MusicBrainz returned no releases for it.
fn candidate_for_recording(recording: &Recording) -> LookupCandidate {
    let score = recording.score.unwrap_or(0);
    let release = rank_releases(recording)
        .first()
        .map(|&index| &recording.releases[index]);
    build_candidate(recording, release, score)
}

/// Parses one page of a MusicBrainz recording-search JSON response.
///
/// `count` becomes [`MusicBrainzSearchPage::total`] verbatim (the overall number of matching
/// recordings; `offset + candidates.len()` is used only if `count` is missing); `limit`/`offset`
/// are echoed back. Every recording on the page yields exactly one candidate.
/// A first page whose best score is below [`MIN_SCORE`] is reported as "no close match"; later
/// pages keep all returned recordings so the page count stays consistent with `count`.
fn page_from_json(
    json: &str,
    title: &str,
    artist: &str,
    offset: u32,
    limit: u32,
) -> Result<MusicBrainzSearchPage, String> {
    let limit = limit.clamp(1, MAX_SEARCH_LIMIT);
    let response: SearchResponse = serde_json::from_str(json)
        .map_err(|err| format!("Unexpected MusicBrainz response: {err}"))?;
    // MusicBrainz reports the overall number of matching recordings in `count`; display that
    // value verbatim. Only fall back to the offset + page length when `count` is missing.
    let reported_count = response.count;

    if response.recordings.is_empty() {
        if offset == 0 {
            return Err(format!(
                "No MusicBrainz match found for “{title}” by {artist}. Check the spelling and try again."
            ));
        }
        // Past the last page: keep the reported total so the pager can recover.
        return Ok(MusicBrainzSearchPage {
            candidates: Vec::new(),
            total: reported_count.unwrap_or(offset as usize),
            offset,
            limit,
        });
    }

    if offset == 0 {
        let best_score = response
            .recordings
            .iter()
            .map(|recording| recording.score.unwrap_or(0))
            .max()
            .unwrap_or(0);
        if best_score < MIN_SCORE {
            return Err(format!(
                "No close MusicBrainz match for “{title}” by {artist} (best result scored {best_score}%). Check the title and artist and try again."
            ));
        }
    }

    let candidates: Vec<LookupCandidate> = response
        .recordings
        .iter()
        .map(candidate_for_recording)
        .collect();
    let total = reported_count.unwrap_or(offset as usize + candidates.len());
    Ok(MusicBrainzSearchPage {
        candidates,
        total,
        offset,
        limit,
    })
}

#[derive(Debug)]
enum FetchError {
    Status {
        code: u16,
        retry_after: Option<String>,
    },
    Network(String),
}

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .user_agent(USER_AGENT)
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(25))
        .timeout_write(Duration::from_secs(10))
        .build()
}

fn fetch_once(
    agent: &ureq::Agent,
    url: &str,
    accept: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, FetchError> {
    // The User-Agent header is required by the MusicBrainz web service.
    let request = agent
        .get(url)
        .set("User-Agent", USER_AGENT)
        .set("Accept", accept);
    match request.call() {
        Ok(response) => {
            let mut bytes = Vec::new();
            response
                .into_reader()
                .take(max_bytes as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|err| FetchError::Network(format!("could not read response: {err}")))?;
            if bytes.len() > max_bytes {
                return Err(FetchError::Network("response is too large".into()));
            }
            Ok(bytes)
        }
        Err(ureq::Error::Status(code, response)) => Err(FetchError::Status {
            code,
            retry_after: response.header("retry-after").map(str::to_string),
        }),
        Err(ureq::Error::Transport(err)) => Err(FetchError::Network(err.to_string())),
    }
}

fn retry_delay(retry_after: Option<&str>) -> Duration {
    let seconds = retry_after
        .and_then(|value| value.trim().parse::<f64>().ok())
        .unwrap_or(1.2)
        .clamp(1.0, 6.0);
    Duration::from_secs_f64(seconds)
}

/// Performs one GET, retrying with a short pause on MusicBrainz rate limits (HTTP 429) and
/// transient unavailability (HTTP 503, which MusicBrainz returns while its global rate limiter
/// is busy). Up to six attempts are made (about ten seconds worst case), honouring `Retry-After`.
fn fetch_with_retry(
    agent: &ureq::Agent,
    url: &str,
    accept: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, FetchError> {
    const MAX_ATTEMPTS: usize = 6;
    let mut attempt = 0;
    loop {
        attempt += 1;
        match fetch_once(agent, url, accept, max_bytes) {
            Err(FetchError::Status { code, retry_after })
                if (code == 429 || code == 503) && attempt < MAX_ATTEMPTS =>
            {
                let delay = retry_delay(retry_after.as_deref())
                    + Duration::from_millis(300 * (attempt as u64 - 1));
                std::thread::sleep(delay);
            }
            other => return other,
        }
    }
}

fn fetch_text(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    let bytes = fetch_with_retry(agent, url, "application/json", 4 * 1024 * 1024).map_err(
        |err| match err {
            FetchError::Status { code: 429, .. } => {
                "MusicBrainz rate limit reached (HTTP 429). Wait a moment and try again."
                    .to_string()
            }
            FetchError::Status { code: 503, .. } => {
                "MusicBrainz is temporarily unavailable (HTTP 503). Please try again in a moment."
                    .to_string()
            }
            FetchError::Status { code, .. } => format!("MusicBrainz request failed (HTTP {code})."),
            FetchError::Network(message) => {
                format!("Network error contacting MusicBrainz: {message}")
            }
        },
    )?;
    String::from_utf8(bytes)
        .map_err(|_| "MusicBrainz returned a response that is not valid UTF-8.".to_string())
}

/// Downloads the 1200 px front cover of a release, or `Ok(None)` when the archive has none.
fn fetch_cover(
    agent: &ureq::Agent,
    caa_base: &str,
    release_id: &str,
) -> Result<Option<Vec<u8>>, String> {
    let url = cover_url_with(caa_base, release_id);
    match fetch_with_retry(agent, &url, "image/*", MAX_COVER_BYTES) {
        Ok(bytes) => {
            if detect_image_mime(&bytes).is_some() {
                Ok(Some(bytes))
            } else {
                Err("Cover Art Archive returned an unrecognized image.".to_string())
            }
        }
        Err(FetchError::Status { code: 404, .. }) => Ok(None),
        Err(FetchError::Status { code, .. }) => {
            Err(format!("Cover Art Archive request failed (HTTP {code})."))
        }
        Err(FetchError::Network(message)) => {
            Err(format!("Network error fetching cover art: {message}"))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn search_with(
    agent: &ureq::Agent,
    mb_base: &str,
    title: &str,
    artist: &str,
    offset: u32,
    limit: u32,
) -> Result<MusicBrainzSearchPage, String> {
    let title = title.trim();
    let artist = artist.trim();
    if title.is_empty() || artist.is_empty() {
        return Err(
            "Enter both the song title and the artist before searching MusicBrainz.".to_string(),
        );
    }
    let url = search_url_with(mb_base, title, artist, offset, limit);
    let json = fetch_text(agent, &url)?;
    page_from_json(&json, title, artist, offset, limit)
}

/// Searches one page of MusicBrainz recordings (`recording:"title" AND artist:"artist"`) and
/// returns one candidate per recording, without downloading any cover art.
///
/// `offset` is the zero-based recording offset and `limit` is the page size (normally
/// [`SEARCH_PAGE_SIZE`]). The returned page's `total` is MusicBrainz's overall `count`.
///
/// This function blocks (network I/O); call it from a background worker.
pub fn search(
    title: &str,
    artist: &str,
    offset: u32,
    limit: u32,
) -> Result<MusicBrainzSearchPage, String> {
    search_with(
        &http_agent(),
        MB_RECORDING_API,
        title,
        artist,
        offset,
        limit,
    )
}

fn resolve_candidate_with(
    agent: &ureq::Agent,
    caa_base: &str,
    candidate: &LookupCandidate,
) -> LookupOutcome {
    let mut outcome = candidate.outcome.clone();
    if candidate.release_id.is_empty() {
        return outcome;
    }
    match fetch_cover(agent, caa_base, &candidate.release_id) {
        Ok(Some(bytes)) => match CoverArt::new(bytes) {
            Ok(cover) => outcome.cover = Some(cover),
            Err(err) => outcome.cover_error = Some(err.to_string()),
        },
        Ok(None) => {}
        Err(err) => outcome.cover_error = Some(err),
    }
    outcome
}

/// Downloads the cover art for one user-selected candidate and returns the metadata to fill in.
///
/// This function blocks (network I/O); call it from a background worker.
pub fn resolve_candidate(candidate: &LookupCandidate) -> LookupOutcome {
    resolve_candidate_with(&http_agent(), COVER_ART_API, candidate)
}

fn cover_thumbnail_url_with(caa_base: &str, release_id: &str) -> String {
    // 500 px keeps the candidate list responsive while looking sharp in the picker.
    format!("{caa_base}/{release_id}/front-500")
}

fn fetch_thumbnail_with(
    agent: &ureq::Agent,
    caa_base: &str,
    candidate: &LookupCandidate,
) -> Option<Vec<u8>> {
    if candidate.release_id.is_empty() {
        return None;
    }
    let url = cover_thumbnail_url_with(caa_base, &candidate.release_id);
    match fetch_with_retry(agent, &url, "image/*", MAX_THUMBNAIL_BYTES) {
        Ok(bytes) if detect_image_mime(&bytes).is_some() => Some(bytes),
        _ => None,
    }
}

/// Downloads the 500 px front cover used as a picker thumbnail for a candidate.
///
/// This function blocks (network I/O); call it from a background worker. Returns `None` when the
/// release has no thumbnail or it cannot be fetched.
pub fn fetch_thumbnail(candidate: &LookupCandidate) -> Option<Vec<u8>> {
    fetch_thumbnail_with(&http_agent(), COVER_ART_API, candidate)
}

#[cfg(test)]
fn lookup_with(
    title: &str,
    artist: &str,
    mb_base: &str,
    caa_base: &str,
    agent: &ureq::Agent,
) -> Result<LookupOutcome, String> {
    let title = title.trim();
    let artist = artist.trim();
    let page = search_with(agent, mb_base, title, artist, 0, SEARCH_PAGE_SIZE)?;

    let mut fallback: Option<LookupOutcome> = None;
    for candidate in page.candidates.into_iter().take(MAX_COVER_ATTEMPTS) {
        let mut outcome = candidate.outcome;
        if outcome.title.is_empty() {
            outcome.title = title.to_string();
        }
        if outcome.artist.is_empty() {
            outcome.artist = artist.to_string();
        }
        if candidate.release_id.is_empty() {
            if fallback.is_none() {
                fallback = Some(outcome);
            }
            continue;
        }
        match fetch_cover(agent, caa_base, &candidate.release_id) {
            Ok(Some(bytes)) => {
                match CoverArt::new(bytes) {
                    Ok(cover) => outcome.cover = Some(cover),
                    Err(err) => outcome.cover_error = Some(err.to_string()),
                }
                return Ok(outcome);
            }
            Ok(None) => {
                if fallback.is_none() {
                    fallback = Some(outcome);
                }
            }
            Err(err) => {
                outcome.cover_error = Some(err);
                return Ok(outcome);
            }
        }
    }
    fallback.ok_or_else(|| format!("No release with metadata was found for “{title}” by {artist}."))
}

/// Searches MusicBrainz for `recording:"title" AND artist:"artist"`, selects the best match and
/// downloads its front cover from the Cover Art Archive.
///
/// This function blocks (network I/O); call it from a background worker.
#[cfg(test)]
pub fn lookup(title: &str, artist: &str) -> Result<LookupOutcome, String> {
    lookup_with(
        title,
        artist,
        MB_RECORDING_API,
        COVER_ART_API,
        &http_agent(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{ErrorKind, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Instant;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join(name),
        )
        .unwrap()
    }

    fn logo_png() -> Vec<u8> {
        std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("assets")
                .join("TagTune.png"),
        )
        .unwrap()
    }

    #[test]
    fn builds_escaped_queries_and_urls() {
        assert_eq!(
            build_query("乌鸦", "许嵩"),
            "recording:\"乌鸦\" AND artist:\"许嵩\""
        );
        let url = search_url("乌鸦", "许嵩");
        assert!(
            url.starts_with("https://musicbrainz.org/ws/2/recording?query="),
            "{url}"
        );
        assert!(
            url.contains(
                "recording%3A%22%E4%B9%8C%E9%B8%A6%22%20AND%20artist%3A%22%E8%AE%B8%E5%B5%A9%22"
            ),
            "{url}"
        );
        assert!(url.ends_with("&fmt=json&limit=10&offset=0"), "{url}");
        let next = search_url_with(MB_RECORDING_API, "乌鸦", "许嵩", 20, SEARCH_PAGE_SIZE);
        assert!(next.ends_with("&fmt=json&limit=10&offset=20"), "{next}");
        assert_eq!(
            build_query(" He said \"hi\" ", "A\\B"),
            "recording:\"He said \\\"hi\\\"\" AND artist:\"A\\\\B\""
        );
        assert_eq!(percent_encode("a b&c/乌"), "a%20b%26c%2F%E4%B9%8C");
        assert_eq!(
            cover_url("abc"),
            "https://coverartarchive.org/release/abc/front-1200"
        );
        assert_eq!(
            cover_thumbnail_url_with(COVER_ART_API, "abc"),
            "https://coverartarchive.org/release/abc/front-500"
        );
    }

    #[test]
    fn parses_the_real_search_fixture() {
        let json = String::from_utf8(fixture("musicbrainz-search.json")).unwrap();
        let page = page_from_json(&json, "乌鸦", "许嵩", 0, SEARCH_PAGE_SIZE).unwrap();
        // `count` is the overall recording total; each recording yields one candidate.
        assert_eq!(page.total, 2);
        assert_eq!(page.offset, 0);
        assert_eq!(page.limit, SEARCH_PAGE_SIZE);
        assert_eq!(page.candidates.len(), 2);

        let best = &page.candidates[0];
        assert_eq!(best.release_id, "a6d2222d-08fe-444b-b105-3c98980d9c08");
        let out = &best.outcome;
        assert_eq!(out.title, "乌鸦");
        assert_eq!(out.artist, "许嵩");
        assert_eq!(out.album, "呼吸之野");
        assert_eq!(out.album_artist, "许嵩");
        assert_eq!(out.year, "2021-05-14");
        assert_eq!(out.track, "1/10");
        assert_eq!(out.disc, "1");
        assert_eq!(out.genre, "");
        assert_eq!(out.score, 100);
        assert!(out.cover.is_none());

        // The second (lower-scored) recording still gets one candidate using its own best release.
        assert_eq!(page.candidates[1].outcome.title, "烏咪想有個家");
        assert_eq!(page.candidates[1].outcome.artist, "許雅涵");
        assert_eq!(page.candidates[1].outcome.album, "香草咪咪");
    }

    #[test]
    fn one_candidate_per_recording_uses_best_ranked_release() {
        let json = r#"{
            "count": 1,
            "recordings": [{
                "id": "rec-1",
                "score": 98,
                "title": "Song",
                "artist-credit": [
                    {"name": "Artist A", "joinphrase": " feat. "},
                    {"name": "Artist B"}
                ],
                "releases": [
                    {
                        "id": "single", "title": "Song Single", "status": "Official", "date": "2020-01-01",
                        "release-group": {"primary-type": "Single"},
                        "media": [{"position": 1, "track-count": 1, "track": [{"number": "1", "title": "Song"}]}]
                    },
                    {
                        "id": "comp", "title": "Greatest Hits", "status": "Official", "date": "2019-01-01",
                        "release-group": {"primary-type": "Album", "secondary-types": ["Compilation"]},
                        "media": [{"position": 1, "track-count": 12, "track": [{"number": "3", "title": "Song"}]}]
                    },
                    {
                        "id": "album", "title": "Studio Album", "status": "Official", "date": "2021-03-05",
                        "release-group": {"primary-type": "Album", "secondary-types": []},
                        "artist-credit": [{"name": "Artist A"}],
                        "media": [
                            {"position": 1, "track-count": 10, "track": []},
                            {"position": 2, "track-count": 12, "track": [{"number": "7", "title": "Song"}]}
                        ]
                    },
                    {"id": "bootleg", "title": "Live Bootleg", "status": "Bootleg", "date": "2018-01-01",
                     "release-group": {"primary-type": "Album"}, "media": []}
                ],
                "tags": [{"count": 2, "name": "rock"}, {"count": 5, "name": "indie rock"}]
            }]
        }"#;
        let response: SearchResponse = serde_json::from_str(json).unwrap();
        let order = rank_releases(&response.recordings[0]);
        let ids: Vec<&str> = order
            .iter()
            .map(|&index| response.recordings[0].releases[index].id.as_str())
            .collect();
        assert_eq!(ids, vec!["album", "single", "comp", "bootleg"]);

        let page = page_from_json(json, "Song", "Artist A", 0, SEARCH_PAGE_SIZE).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(
            page.candidates.len(),
            1,
            "only the best release is a candidate"
        );
        let candidate = &page.candidates[0];
        assert_eq!(candidate.release_id, "album");
        let best = &candidate.outcome;
        assert_eq!(best.title, "Song");
        assert_eq!(best.artist, "Artist A feat. Artist B");
        assert_eq!(best.album, "Studio Album");
        assert_eq!(best.album_artist, "Artist A");
        assert_eq!(best.year, "2021-03-05");
        assert_eq!(best.track, "7/12");
        assert_eq!(best.disc, "2/2");
        assert_eq!(best.genre, "indie rock");
        assert_eq!(best.score, 98);
    }

    #[test]
    fn total_uses_service_count_verbatim() {
        // The displayed total is the service's count, not the number of candidates on the page.
        let json = r#"{
            "count": 321,
            "recordings": [
                {"title": "Song", "score": 100, "artist-credit": [{"name": "Artist"}], "releases": []}
            ]
        }"#;
        let page = page_from_json(json, "Song", "Artist", 0, SEARCH_PAGE_SIZE).unwrap();
        assert_eq!(page.total, 321);
        assert_eq!(page.candidates.len(), 1);

        // count is echoed on later pages too; only a missing count falls back to offset + rows.
        let later = page_from_json(json, "Song", "Artist", 20, SEARCH_PAGE_SIZE).unwrap();
        assert_eq!(later.total, 321);
        assert_eq!(later.candidates.len(), 1);
        let missing = r#"{
            "recordings": [
                {"title": "Song", "score": 100, "artist-credit": [{"name": "Artist"}], "releases": []}
            ]
        }"#;
        let fallback = page_from_json(missing, "Song", "Artist", 20, SEARCH_PAGE_SIZE).unwrap();
        assert_eq!(fallback.total, 21);
        assert_eq!(fallback.candidates.len(), 1);
    }

    #[test]
    fn rejects_empty_or_weak_results() {
        let empty = page_from_json(
            r#"{"count": 0, "recordings": []}"#,
            "Song",
            "Artist",
            0,
            SEARCH_PAGE_SIZE,
        )
        .unwrap_err();
        assert!(empty.contains("No MusicBrainz match found"), "{empty}");
        let weak = page_from_json(
            r#"{"recordings": [{"title": "Other", "score": 12, "artist-credit": [{"name": "X"}]}]}"#,
            "Song",
            "Artist",
            0,
            SEARCH_PAGE_SIZE,
        )
        .unwrap_err();
        assert!(weak.contains("No close MusicBrainz match"), "{weak}");
        assert!(
            page_from_json("not json", "a", "b", 0, SEARCH_PAGE_SIZE)
                .unwrap_err()
                .contains("Unexpected MusicBrainz response")
        );
        // No releases still yields the recording's title/artist so those fields can be filled.
        let no_release = page_from_json(
            r#"{"count": 1, "recordings": [{"title": "Song", "score": 100, "first-release-date": "2010", "artist-credit": [{"name": "Artist"}]}]}"#,
            "Song",
            "Artist",
            0,
            SEARCH_PAGE_SIZE,
        )
        .unwrap();
        assert_eq!(no_release.total, 1);
        assert_eq!(no_release.candidates.len(), 1);
        assert_eq!(no_release.candidates[0].outcome.year, "2010");
        assert_eq!(no_release.candidates[0].outcome.album, "");

        // Later pages accept every returned recording (even low scores) and empty pages keep the
        // service's total so the pager stays consistent with `count`.
        let later = page_from_json(
            r#"{"count": 30, "recordings": [{"title": "Other", "score": 12, "artist-credit": [{"name": "X"}]}]}"#,
            "Song",
            "Artist",
            20,
            SEARCH_PAGE_SIZE,
        )
        .unwrap();
        assert_eq!(later.total, 30);
        assert_eq!(later.candidates.len(), 1);
        let past_end = page_from_json(
            r#"{"count": 30, "recordings": []}"#,
            "Song",
            "Artist",
            40,
            SEARCH_PAGE_SIZE,
        )
        .unwrap();
        assert_eq!(past_end.total, 30);
        assert!(past_end.candidates.is_empty());
    }

    #[derive(Default)]
    struct MockState {
        requests: Mutex<Vec<String>>,
        stop: AtomicBool,
        handles: Mutex<Vec<thread::JoinHandle<()>>>,
    }

    /// Serves `musicbrainz-search.json` for `/ws/2/recording` and `logo_png()` for `/front-1200`.
    fn start_mock_server() -> (String, Arc<MockState>) {
        start_mock_server_with_json(fixture("musicbrainz-search.json"))
    }

    /// Like [`start_mock_server`] but with a custom search response; covers for `single` are 404.
    fn start_mock_server_with_json(json: Vec<u8>) -> (String, Arc<MockState>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(MockState::default());
        let server_state = Arc::clone(&state);
        let png = logo_png();
        let thread = thread::spawn(move || {
            while !server_state.stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let json = json.clone();
                        let png = png.clone();
                        let state = Arc::clone(&server_state);
                        let handle = thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                            let request = read_request_head(&mut stream);
                            state.requests.lock().unwrap().push(request.clone());
                            let first_line = request.lines().next().unwrap_or("");
                            let path = first_line.split_whitespace().nth(1).unwrap_or("");
                            if path.starts_with("/ws/2/recording") {
                                write_response(&mut stream, "200 OK", "application/json", &json);
                            } else if path.contains("/release/single/front-500")
                                || path.contains("/release/single/front-1200")
                            {
                                write_response(
                                    &mut stream,
                                    "404 Not Found",
                                    "text/plain",
                                    b"not found",
                                );
                            } else if path.contains("/front-500") || path.contains("/front-1200") {
                                write_response(&mut stream, "200 OK", "image/png", &png);
                            } else {
                                write_response(
                                    &mut stream,
                                    "404 Not Found",
                                    "text/plain",
                                    b"not found",
                                );
                            }
                        });
                        server_state.handles.lock().unwrap().push(handle);
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(_) => break,
                }
            }
        });
        // Keep the accept thread reachable through the same handle list so the server shuts down.
        state.handles.lock().unwrap().push(thread);
        (format!("http://{addr}"), state)
    }

    fn stop_mock_server(state: &Arc<MockState>) {
        state.stop.store(true, Ordering::SeqCst);
        for handle in state.handles.lock().unwrap().drain(..) {
            let _ = handle.join();
        }
    }

    fn read_request_head(stream: &mut TcpStream) -> String {
        let mut bytes = Vec::new();
        let mut buf = [0u8; 1024];
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    bytes.extend_from_slice(&buf[..n]);
                    if bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn write_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
        let _ = stream.flush();
    }

    fn test_agent() -> ureq::Agent {
        // Ignore environment proxies for loopback mock requests.
        ureq::AgentBuilder::new()
            .user_agent(USER_AGENT)
            .try_proxy_from_env(false)
            .build()
    }

    #[test]
    fn search_requests_page_with_limit_offset_and_sets_total() {
        let json = r#"{
            "count": 27,
            "recordings": [
                {"title": "Song", "score": 100, "artist-credit": [{"name": "Artist A"}], "releases": []},
                {"title": "Song (Live)", "score": 90, "artist-credit": [{"name": "Artist A"}],
                 "releases": [{"id": "live", "title": "Live Album", "status": "Official", "date": "2020-01-01",
                     "release-group": {"primary-type": "Album"}, "media": []}]}
            ]
        }"#;
        let (base, server) = start_mock_server_with_json(json.as_bytes().to_vec());
        let page = search_with(
            &test_agent(),
            &format!("{base}/ws/2/recording"),
            "Song",
            "Artist A",
            20,
            SEARCH_PAGE_SIZE,
        )
        .unwrap();
        stop_mock_server(&server);

        assert_eq!(page.total, 27);
        assert_eq!(page.offset, 20);
        assert_eq!(page.limit, 10);
        assert_eq!(page.candidates.len(), 2);
        assert_eq!(page.candidates[0].release_id, "");
        assert_eq!(page.candidates[1].release_id, "live");
        assert_eq!(page.candidates[1].outcome.album, "Live Album");

        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        let line = request.lines().next().unwrap_or("");
        assert!(line.starts_with("GET /ws/2/recording?query="), "{line}");
        assert!(line.contains("recording%3A%22Song%22"), "{line}");
        assert!(
            line.ends_with("&fmt=json&limit=10&offset=20 HTTP/1.1"),
            "{line}"
        );
        assert!(
            request
                .to_ascii_lowercase()
                .contains(&format!("user-agent: {}", USER_AGENT.to_ascii_lowercase())),
            "{request}"
        );
    }

    #[test]
    fn lookup_sends_user_agent_and_downloads_cover() {
        let (base, server) = start_mock_server();
        let result = lookup_with(
            "乌鸦",
            "许嵩",
            &format!("{base}/ws/2/recording"),
            &format!("{base}/release"),
            &test_agent(),
        );
        stop_mock_server(&server);

        let outcome = result.unwrap();
        assert_eq!(outcome.title, "乌鸦");
        assert_eq!(outcome.artist, "许嵩");
        assert_eq!(outcome.album, "呼吸之野");
        assert_eq!(outcome.album_artist, "许嵩");
        assert_eq!(outcome.year, "2021-05-14");
        assert_eq!(outcome.track, "1/10");
        assert_eq!(outcome.disc, "1");
        assert!(outcome.cover_error.is_none());
        let cover = outcome.cover.expect("cover downloaded");
        assert_eq!(cover.mime, "image/png");
        assert_eq!(cover.data, logo_png());

        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 2, "search + cover: {requests:?}");
        for request in requests.iter() {
            let lower = request.to_ascii_lowercase();
            assert!(
                lower.contains(&format!("user-agent: {}", USER_AGENT.to_ascii_lowercase())),
                "{request}"
            );
        }
        let search = &requests[0];
        assert!(search.starts_with("GET /ws/2/recording?query="), "{search}");
        assert!(
            search.contains("recording%3A%22%E4%B9%8C%E9%B8%A6%22"),
            "{search}"
        );
        assert!(search.contains("fmt=json&limit=10&offset=0"), "{search}");
        let cover_request = &requests[1];
        assert!(
            cover_request
                .starts_with("GET /release/a6d2222d-08fe-444b-b105-3c98980d9c08/front-1200"),
            "{cover_request}"
        );
    }

    #[test]
    fn search_returns_candidates_and_resolves_the_selected_release() {
        let json = r#"{
            "count": 2,
            "recordings": [
                {
                    "title": "Song", "score": 98,
                    "artist-credit": [{"name": "Artist A"}],
                    "releases": [
                        {
                            "id": "single", "title": "Song Single", "status": "Official", "date": "2020-01-01",
                            "release-group": {"primary-type": "Single"},
                            "media": [{"position": 1, "track-count": 1, "track": [{"number": "1", "title": "Song"}]}]
                        },
                        {
                            "id": "album", "title": "Studio Album", "status": "Official", "date": "2021-03-05",
                            "release-group": {"primary-type": "Album"},
                            "media": [{"position": 1, "track-count": 10, "track": [{"number": "3", "title": "Song"}]}]
                        }
                    ]
                },
                {
                    "title": "Other", "score": 70,
                    "artist-credit": [{"name": "Artist B"}],
                    "releases": [
                        {"id": "single", "title": "Other Single", "status": "Official", "date": "2019-01-01",
                         "release-group": {"primary-type": "Single"}, "media": []}
                    ]
                }
            ]
        }"#;
        let (base, server) = start_mock_server_with_json(json.as_bytes().to_vec());
        let agent = test_agent();
        let recording_url = format!("{base}/ws/2/recording");
        let caa_base = format!("{base}/release");

        // Searching returns one candidate per recording using its best-ranked release, without
        // fetching cover art yet.
        let page = search_with(
            &agent,
            &recording_url,
            "Song",
            "Artist A",
            0,
            SEARCH_PAGE_SIZE,
        )
        .unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.candidates.len(), 2);
        let candidates = page.candidates;
        assert_eq!(candidates[0].release_id, "album");
        assert_eq!(candidates[0].outcome.album, "Studio Album");
        assert_eq!(candidates[0].outcome.year, "2021-03-05");
        assert_eq!(candidates[0].outcome.track, "3/10");
        assert!(candidates[0].outcome.cover.is_none());
        assert_eq!(candidates[1].release_id, "single");
        assert_eq!(candidates[1].outcome.album, "Other Single");

        // Picker thumbnails use the 500 px front-500 endpoint; missing thumbnails return None.
        let album_thumb =
            fetch_thumbnail_with(&agent, &caa_base, &candidates[0]).expect("album thumbnail");
        assert_eq!(album_thumb, logo_png());
        assert!(fetch_thumbnail_with(&agent, &caa_base, &candidates[1]).is_none());

        // Resolving the chosen album downloads its cover; resolving the single reports no cover.
        let album = resolve_candidate_with(&agent, &caa_base, &candidates[0]);
        assert_eq!(album.album, "Studio Album");
        assert!(album.cover_error.is_none());
        assert_eq!(album.cover.as_ref().expect("album cover").data, logo_png());
        let single = resolve_candidate_with(&agent, &caa_base, &candidates[1]);
        assert_eq!(single.album, "Other Single");
        assert!(single.cover.is_none());
        assert!(single.cover_error.is_none());
        stop_mock_server(&server);

        let requests = server.requests.lock().unwrap();
        assert_eq!(
            requests.len(),
            5,
            "search + 2 thumbnails + 2 covers: {requests:?}"
        );
        let search_line = requests[0].lines().next().unwrap_or("");
        assert!(
            search_line.starts_with("GET /ws/2/recording?query="),
            "{search_line}"
        );
        assert!(
            search_line.contains("fmt=json&limit=10&offset=0"),
            "{search_line}"
        );
        let album_thumb = requests[1].lines().next().unwrap_or("");
        assert!(
            album_thumb.starts_with("GET /release/album/front-500"),
            "{album_thumb}"
        );
        let single_thumb = requests[2].lines().next().unwrap_or("");
        assert!(
            single_thumb.starts_with("GET /release/single/front-500"),
            "{single_thumb}"
        );
        let album_cover = requests[3].lines().next().unwrap_or("");
        assert!(
            album_cover.starts_with("GET /release/album/front-1200"),
            "{album_cover}"
        );
        let single_cover = requests[4].lines().next().unwrap_or("");
        assert!(
            single_cover.starts_with("GET /release/single/front-1200"),
            "{single_cover}"
        );
    }

    #[test]
    #[ignore = "requires network access to musicbrainz.org and coverartarchive.org"]
    fn live_musicbrainz_lookup_smoke() {
        // Run manually with network access:
        //   cargo test musicbrainz::tests::live_musicbrainz -- --ignored --nocapture
        let outcome = lookup("乌鸦", "许嵩").expect("live MusicBrainz lookup");
        assert_eq!(outcome.title, "乌鸦");
        assert_eq!(outcome.artist, "许嵩");
        assert!(
            outcome.album.contains("呼吸之野"),
            "album: {}",
            outcome.album
        );
        assert!(outcome.year.starts_with("2021"), "year: {}", outcome.year);
        assert!(outcome.cover.is_some(), "cover: {:?}", outcome.cover_error);
    }

    #[test]
    #[ignore = "requires network access to musicbrainz.org"]
    fn live_musicbrainz_paged_search_smoke() {
        // MusicBrainz occasionally answers 503 bursts; retry the live smoke a few times.
        let live_search = |offset: u32| -> MusicBrainzSearchPage {
            let mut last_error = String::new();
            for attempt in 0..3 {
                match search("龙卷风", "周杰伦", offset, SEARCH_PAGE_SIZE) {
                    Ok(page) => return page,
                    Err(err) => {
                        last_error = err;
                        if attempt < 2 {
                            std::thread::sleep(Duration::from_secs(3));
                        }
                    }
                }
            }
            panic!("live MusicBrainz search at offset {offset}: {last_error}");
        };
        let first = live_search(0);
        assert_eq!(first.offset, 0);
        assert_eq!(first.limit, SEARCH_PAGE_SIZE);
        assert!(!first.candidates.is_empty(), "no candidates on page 1");
        assert!(first.candidates.len() <= SEARCH_PAGE_SIZE as usize);
        assert!(
            first.total > first.candidates.len(),
            "expected more than one page: total={} candidates={}",
            first.total,
            first.candidates.len()
        );

        let second = live_search(SEARCH_PAGE_SIZE);
        assert_eq!(second.offset, SEARCH_PAGE_SIZE);
        assert_eq!(second.total, first.total);
        assert!(!second.candidates.is_empty(), "no candidates on page 2");
        let first_ids: Vec<&str> = first
            .candidates
            .iter()
            .map(|c| c.release_id.as_str())
            .collect();
        let second_ids: Vec<&str> = second
            .candidates
            .iter()
            .map(|c| c.release_id.as_str())
            .collect();
        assert_ne!(first_ids, second_ids, "page 2 repeated page 1");
        println!(
            "MusicBrainz total={} page1={} page2={}",
            first.total,
            first.candidates.len(),
            second.candidates.len()
        );
    }
}
