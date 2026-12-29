//! Lyrics lookup from [LRCLIB](https://lrclib.net).
//!
//! [`search`] queries `https://lrclib.net/api/search` with the song title and (optionally) the
//! artist and album. The service answers with a JSON array of lyric candidates; each candidate
//! carries synchronized lyrics (`syncedLyrics`, LRC timestamps), plain lyrics (`plainLyrics`) or
//! flags an instrumental track.
//!
//! [`save_lrc`] writes a candidate's lyrics next to the audio file using the audio file's stem
//! and the `.lrc` extension, which is the sibling lyric file convention used by the song list.

use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

/// LRCLIB search endpoint.
pub const API_BASE: &str = "https://lrclib.net/api/search";
/// Identifies the application to LRCLIB as requested by its API guidelines.
pub const USER_AGENT: &str = "Tag-Tune/0.1.0";
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;

/// A user-facing LRCLIB request failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LrclibError {
    EmptyQuery,
    Http(u16),
    Network(String),
    InvalidResponse(String),
}

impl fmt::Display for LrclibError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyQuery => f.write_str("Enter a song title before searching lyrics."),
            Self::Http(code) => write!(f, "LRCLIB request failed (HTTP {code})."),
            Self::Network(message) => write!(f, "Network error contacting LRCLIB: {message}"),
            Self::InvalidResponse(message) => {
                write!(f, "Unexpected LRCLIB response: {message}")
            }
        }
    }
}

impl std::error::Error for LrclibError {}

pub use crate::sources::model::LyricCandidate;

#[derive(Debug, Deserialize)]
struct RawCandidate {
    #[serde(default)]
    id: i64,
    // LRCLIB responses include both `name` and `trackName` with the same value, so they must be
    // separate fields (a serde alias would reject the duplicate key).
    #[serde(rename = "trackName", default)]
    track_name: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(rename = "artistName", default)]
    artist_name: String,
    #[serde(rename = "albumName", default)]
    album_name: String,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    #[serde(rename = "plainLyrics", default)]
    plain_lyrics: Option<String>,
    #[serde(rename = "syncedLyrics", default)]
    synced_lyrics: Option<String>,
}

impl From<RawCandidate> for LyricCandidate {
    fn from(raw: RawCandidate) -> Self {
        Self {
            source: crate::sources::SourceId::new("lrclib"),
            id: raw.id.to_string(),
            title: raw
                .track_name
                .or(raw.name)
                .unwrap_or_default()
                .trim()
                .to_string(),
            artist: raw.artist_name.trim().to_string(),
            album: raw.album_name.trim().to_string(),
            duration_secs: raw.duration.filter(|value| *value > 0.0),
            instrumental: raw.instrumental,
            plain_lyrics: raw.plain_lyrics,
            synced_lyrics: raw.synced_lyrics,
        }
    }
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(*byte as char);
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

/// Builds the search URL with `track_name` and optional `artist_name` / `album_name` query
/// parameters.
#[cfg(test)]
pub fn search_url(track_name: &str, artist_name: &str, album_name: &str) -> String {
    search_url_with(API_BASE, track_name, artist_name, album_name)
}

fn search_url_with(base: &str, track_name: &str, artist_name: &str, album_name: &str) -> String {
    let mut url = format!("{base}?track_name={}", percent_encode(track_name.trim()));
    let artist = artist_name.trim();
    if !artist.is_empty() {
        url.push_str("&artist_name=");
        url.push_str(&percent_encode(artist));
    }
    let album = album_name.trim();
    if !album.is_empty() {
        url.push_str("&album_name=");
        url.push_str(&percent_encode(album));
    }
    url
}

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .user_agent(USER_AGENT)
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(25))
        .timeout_write(Duration::from_secs(10))
        .build()
}

fn fetch_json(agent: &ureq::Agent, url: &str) -> Result<String, LrclibError> {
    let response = agent
        .get(url)
        .set("User-Agent", USER_AGENT)
        .set("Accept", "application/json")
        .call()
        .map_err(|err| match err {
            ureq::Error::Status(code, _) => LrclibError::Http(code),
            ureq::Error::Transport(err) => LrclibError::Network(err.to_string()),
        })?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_JSON_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| LrclibError::Network(format!("could not read response: {err}")))?;
    if bytes.len() > MAX_JSON_BYTES {
        return Err(LrclibError::InvalidResponse("response is too large".into()));
    }
    String::from_utf8(bytes)
        .map_err(|_| LrclibError::InvalidResponse("response is not valid UTF-8".into()))
}

fn parse_candidates(json: &str) -> Result<Vec<LyricCandidate>, LrclibError> {
    let raw: Vec<RawCandidate> = serde_json::from_str(json).map_err(|err| {
        // LRCLIB reports some failures as a JSON object such as `{"code": 404, "message": "..."}`.
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(json)
            && let Some(message) = value.get("message").and_then(|v| v.as_str())
        {
            return LrclibError::InvalidResponse(message.to_string());
        }
        LrclibError::InvalidResponse(err.to_string())
    })?;
    Ok(raw.into_iter().map(LyricCandidate::from).collect())
}

#[allow(clippy::too_many_arguments)]
fn search_with(
    agent: &ureq::Agent,
    base: &str,
    track_name: &str,
    artist_name: &str,
    album_name: &str,
) -> Result<Vec<LyricCandidate>, LrclibError> {
    let track_name = track_name.trim();
    if track_name.is_empty() {
        return Err(LrclibError::EmptyQuery);
    }
    let url = search_url_with(base, track_name, artist_name, album_name);
    let json = fetch_json(agent, &url)?;
    parse_candidates(&json)
}

/// Searches LRCLIB for lyrics matching `track_name` and optional `artist_name` / `album_name`.
///
/// This function blocks (network I/O); call it from a background worker.
pub fn search(
    track_name: &str,
    artist_name: &str,
    album_name: &str,
) -> Result<Vec<LyricCandidate>, LrclibError> {
    search_with(&http_agent(), API_BASE, track_name, artist_name, album_name)
}

/// Returns the `.lrc` path next to `audio_path` with the same file stem.
pub fn lrc_path_for(audio_path: &Path) -> PathBuf {
    audio_path.with_extension("lrc")
}

/// Writes `lyrics` to the song's directory as `<audio stem>.lrc`, replacing any existing file.
pub fn save_lrc(audio_path: &Path, lyrics: &str) -> Result<PathBuf, std::io::Error> {
    if lyrics.trim().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "no lyrics to save",
        ));
    }
    let lrc_path = lrc_path_for(audio_path);
    fs::write(&lrc_path, lyrics.as_bytes())?;
    Ok(lrc_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{ErrorKind, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Instant;

    const FIXTURE: &str = r#"[
        {
            "id": 101,
            "name": "乌鸦",
            "trackName": "乌鸦",
            "artistName": "许嵩",
            "albumName": "呼吸之野",
            "duration": 274.0,
            "instrumental": false,
            "plainLyrics": "乌鸦 plain",
            "syncedLyrics": "[00:00.00]乌鸦 synced\n[00:10.00]第二行"
        },
        {
            "id": 102,
            "trackName": "乌鸦",
            "artistName": "许嵩",
            "albumName": "呼吸之野 (Live)",
            "duration": 280.5,
            "instrumental": false,
            "plainLyrics": "Only plain lyrics",
            "syncedLyrics": null
        },
        {
            "id": 103,
            "trackName": "乌鸦",
            "artistName": "许嵩",
            "albumName": "Instrumental",
            "duration": 200,
            "instrumental": true,
            "plainLyrics": "",
            "syncedLyrics": null
        }
    ]"#;

    #[test]
    fn builds_encoded_search_urls() {
        assert_eq!(
            search_url("乌鸦", "许嵩", ""),
            "https://lrclib.net/api/search?track_name=%E4%B9%8C%E9%B8%A6&artist_name=%E8%AE%B8%E5%B5%A9"
        );
        assert_eq!(
            search_url_with("http://x/api/search", " A B& C ", "Artist", "Album/1"),
            "http://x/api/search?track_name=A%20B%26%20C&artist_name=Artist&album_name=Album%2F1"
        );
        assert_eq!(
            search_url_with("http://x/api/search", "Title", "", ""),
            "http://x/api/search?track_name=Title"
        );
        assert_eq!(percent_encode("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn parses_candidates_and_prefers_synced_lyrics() {
        let candidates = parse_candidates(FIXTURE).unwrap();
        assert_eq!(candidates.len(), 3);

        let synced = &candidates[0];
        assert_eq!(synced.id, "101");
        assert_eq!(synced.title, "乌鸦");
        assert_eq!(synced.artist, "许嵩");
        assert_eq!(synced.album, "呼吸之野");
        assert_eq!(synced.duration_secs, Some(274.0));
        assert!(synced.has_synced_lyrics());
        assert!(synced.has_lyrics());
        assert_eq!(
            synced.lyrics(),
            Some("[00:00.00]乌鸦 synced\n[00:10.00]第二行")
        );

        let plain = &candidates[1];
        assert!(!plain.has_synced_lyrics());
        assert!(plain.has_lyrics());
        assert_eq!(plain.lyrics(), Some("Only plain lyrics"));

        let instrumental = &candidates[2];
        assert!(instrumental.instrumental);
        assert!(!instrumental.has_synced_lyrics());
        assert!(!instrumental.has_lyrics());
        assert_eq!(instrumental.lyrics(), None);
        assert_eq!(instrumental.duration_secs, Some(200.0));
    }

    #[test]
    fn treats_blank_lyrics_and_error_objects_as_unusable() {
        let candidates = parse_candidates(
            r#"[{"id": 1, "trackName": "Song", "plainLyrics": "   ", "syncedLyrics": ""}]"#,
        )
        .unwrap();
        assert!(!candidates[0].has_lyrics());
        assert_eq!(candidates[0].lyrics(), None);
        assert_eq!(candidates[0].artist, "");

        let candidates =
            parse_candidates(r#"[{"id": 2, "name": "Old Field", "artistName": "A"}]"#).unwrap();
        assert_eq!(candidates[0].title, "Old Field");
        assert!(!candidates[0].has_lyrics());

        // Real LRCLIB responses contain both `name` and `trackName`; both must parse cleanly.
        let both = parse_candidates(
            r#"[{"id": 3, "name": "Bohemian Rhapsody", "trackName": "Bohemian Rhapsody", "artistName": "Queen"}]"#,
        )
        .unwrap();
        assert_eq!(both[0].title, "Bohemian Rhapsody");
        assert_eq!(both[0].artist, "Queen");

        assert_eq!(
            parse_candidates(r#"{"code": 404, "message": "Not found"}"#).unwrap_err(),
            LrclibError::InvalidResponse("Not found".into())
        );
        assert!(matches!(
            parse_candidates("not json").unwrap_err(),
            LrclibError::InvalidResponse(_)
        ));
    }

    #[test]
    fn save_lrc_uses_the_song_stem_and_extension() {
        let dir = std::env::temp_dir().join(format!("tag-tune-lrclib-save-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let song = dir.join("03 - Midnight Drive.flac");
        fs::write(&song, b"not really audio").unwrap();

        let saved = save_lrc(&song, "[00:00.00]Hello").unwrap();
        assert_eq!(saved, dir.join("03 - Midnight Drive.lrc"));
        assert_eq!(fs::read_to_string(&saved).unwrap(), "[00:00.00]Hello");

        // Downloading again replaces the previous file.
        let saved = save_lrc(&song, "[00:01.00]Updated").unwrap();
        assert_eq!(fs::read_to_string(&saved).unwrap(), "[00:01.00]Updated");

        let err = save_lrc(&song, "   ").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        let _ = fs::remove_dir_all(&dir);
    }

    #[derive(Default)]
    struct MockState {
        requests: Mutex<Vec<String>>,
        stop: AtomicBool,
        handles: Mutex<Vec<thread::JoinHandle<()>>>,
    }

    fn start_mock_server(status: &'static str, body: &'static str) -> (String, Arc<MockState>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(MockState::default());
        let server_state = Arc::clone(&state);
        let thread = thread::spawn(move || {
            while !server_state.stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let state = Arc::clone(&server_state);
                        let handle = thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                            let request = read_request_head(&mut stream);
                            state.requests.lock().unwrap().push(request);
                            let content_type = if status == "200 OK" {
                                "application/json"
                            } else {
                                "text/plain"
                            };
                            write_response(&mut stream, status, content_type, body.as_bytes());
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
        state.handles.lock().unwrap().push(thread);
        (format!("http://{addr}/api/search"), state)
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
        ureq::AgentBuilder::new()
            .user_agent(USER_AGENT)
            .try_proxy_from_env(false)
            .build()
    }

    #[test]
    fn searches_the_mock_service_and_sends_query_parameters() {
        let (base, state) = start_mock_server("200 OK", FIXTURE);
        let candidates = search_with(&test_agent(), &base, " 乌鸦 ", "许嵩", "呼吸之野").unwrap();
        stop_mock_server(&state);

        assert_eq!(candidates.len(), 3);
        assert_eq!(
            candidates[0].lyrics(),
            Some("[00:00.00]乌鸦 synced\n[00:10.00]第二行")
        );
        let requests = state.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(
            requests[0].contains("GET /api/search?track_name=%E4%B9%8C%E9%B8%A6"),
            "{}",
            requests[0]
        );
        assert!(
            requests[0].contains("&artist_name=%E8%AE%B8%E5%B5%A9"),
            "{}",
            requests[0]
        );
        assert!(
            requests[0].contains("&album_name=%E5%91%BC%E5%90%B8%E4%B9%8B%E9%87%8E"),
            "{}",
            requests[0]
        );
        assert!(
            requests[0].contains("User-Agent: Tag-Tune/0.1.0"),
            "{}",
            requests[0]
        );
    }

    #[test]
    fn reports_empty_queries_and_service_errors() {
        let agent = test_agent();
        assert_eq!(
            search_with(&agent, "http://127.0.0.1:1/api/search", "  ", "", "").unwrap_err(),
            LrclibError::EmptyQuery
        );

        let (base, state) = start_mock_server("500 Internal Server Error", "oops");
        let err = search_with(&agent, &base, "Song", "", "").unwrap_err();
        stop_mock_server(&state);
        assert_eq!(err, LrclibError::Http(500));
        assert!(err.to_string().contains("HTTP 500"));

        let (base, state) = start_mock_server("200 OK", "not json");
        let err = search_with(&agent, &base, "Song", "", "").unwrap_err();
        stop_mock_server(&state);
        assert!(matches!(err, LrclibError::InvalidResponse(_)));
    }
}
