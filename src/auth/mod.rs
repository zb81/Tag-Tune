//! Application-level authentication state and login task lifecycle.

use std::any::Any;
use std::sync::{Arc, Mutex};

use crate::netease::{self, NeteaseSession, QrLogin, QrPoll};
use crate::settings::Settings;
use crate::sources::netease::map_netease_error;
use crate::sources::{AuthSnapshot, SourceError, SourceErrorKind, SourceId};

pub fn netease_id() -> SourceId {
    SourceId::new("netease")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthStatus {
    NotRequired,
    MissingConfig,
    NeedsLogin,
    Ready,
    #[allow(dead_code)]
    Failed {
        kind: SourceErrorKind,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum QrStatus {
    Starting,
    Waiting,
    Scanned,
    Expired,
    Failed(SourceError),
}

#[derive(Clone, Debug, PartialEq)]
pub struct QrLoginUi {
    pub url: Option<String>,
    pub status: QrStatus,
}

#[derive(Clone, Debug, PartialEq)]
pub enum QrPollAction {
    Waiting,
    Scanned,
    Expired,
    Confirmed,
    Failed(SourceError),
}

/// Result of one poll request from an auth driver.
#[derive(Clone, Debug, PartialEq)]
pub enum AuthPollOutcome {
    Waiting,
    Scanned,
    Expired,
    Confirmed,
}

/// Challenge returned when a login flow begins. `state` is driver-owned data needed for polling.
pub struct LoginChallenge {
    pub url: String,
    pub state: Arc<dyn Any + Send + Sync>,
}

/// Pluggable authentication driver for one source.
pub trait AuthDriver: Send + Sync {
    #[cfg(test)]
    fn as_any(&self) -> &dyn Any;
    fn source_id(&self) -> SourceId;
    fn status(&self, settings: &Settings) -> AuthStatus;
    fn snapshot(&self, settings: &Settings) -> AuthSnapshot;
    /// Validates local credentials for login and returns `(app_id, private_key)`.
    fn validate_login(&self, settings: &Settings) -> Result<(String, String), SourceError>;
    fn begin_login(
        &self,
        settings: &Settings,
        app_id: &str,
        private_key: &str,
        device_id: &str,
    ) -> Result<LoginChallenge, SourceError>;
    fn poll_login(
        &self,
        settings: &Settings,
        device_id: &str,
        challenge: &LoginChallenge,
    ) -> Result<AuthPollOutcome, SourceError>;
    fn clear_user_token(&self);
    fn ensure_device_id(&self);
    fn device_id(&self) -> String;
    fn has_user_token(&self) -> bool;
}

struct NeteaseChallenge {
    uni_key: String,
    anonymous_token: String,
}

pub struct NeteaseAuthDriver {
    session: Mutex<NeteaseSession>,
}

impl Default for NeteaseAuthDriver {
    fn default() -> Self {
        Self {
            session: Mutex::new(NeteaseSession::default()),
        }
    }
}

impl NeteaseAuthDriver {
    #[cfg(not(test))]
    fn load() -> Self {
        Self {
            session: Mutex::new(NeteaseSession::load()),
        }
    }

    #[cfg(test)]
    fn load() -> Self {
        Self::default()
    }

    fn credentials(settings: &Settings) -> (String, String) {
        #[cfg(test)]
        {
            crate::settings::resolve_netease_credentials_inner(settings, None, None, "", "")
        }
        #[cfg(not(test))]
        {
            crate::settings::resolve_netease_credentials(settings)
        }
    }

    fn persist(&self, session: &NeteaseSession) {
        #[cfg(not(test))]
        if let Err(err) = session.save_to(&NeteaseSession::path()) {
            eprintln!("tag-tune: could not save NetEase session: {err}");
        }
        #[cfg(test)]
        let _ = session;
    }
}

impl AuthDriver for NeteaseAuthDriver {
    #[cfg(test)]
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn source_id(&self) -> SourceId {
        netease_id()
    }

    fn status(&self, settings: &Settings) -> AuthStatus {
        let (app_id, private_key) = Self::credentials(settings);
        if app_id.is_empty() || private_key.is_empty() {
            return AuthStatus::MissingConfig;
        }
        let session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if session.is_valid_for(&app_id, netease::now_ms()) {
            AuthStatus::Ready
        } else {
            AuthStatus::NeedsLogin
        }
    }

    fn snapshot(&self, settings: &Settings) -> AuthSnapshot {
        let (app_id, private_key) = Self::credentials(settings);
        let session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        AuthSnapshot {
            configured: !app_id.is_empty() && !private_key.is_empty(),
            app_id,
            private_key,
            device_id: session.device_id.clone(),
            access_token: session.access_token.clone(),
            user_session: session.user_session,
            expires_at_ms: session.expires_at_ms,
        }
    }

    fn validate_login(&self, settings: &Settings) -> Result<(String, String), SourceError> {
        let (app_id, private_key) = Self::credentials(settings);
        if app_id.is_empty() || private_key.is_empty() {
            return Err(SourceError::new(
                netease_id(),
                SourceErrorKind::MissingConfig,
            ));
        }
        netease::validate_private_key(&private_key)
            .map_err(|err| map_netease_error(&netease_id(), err))?;
        Ok((app_id, private_key))
    }

    fn begin_login(
        &self,
        _settings: &Settings,
        app_id: &str,
        private_key: &str,
        device_id: &str,
    ) -> Result<LoginChallenge, SourceError> {
        let QrLogin {
            url,
            uni_key,
            anonymous_token,
        } = netease::start_qr_login(app_id, private_key, device_id)
            .map_err(|err| map_netease_error(&netease_id(), err))?;
        Ok(LoginChallenge {
            url,
            state: Arc::new(NeteaseChallenge {
                uni_key,
                anonymous_token,
            }),
        })
    }

    fn poll_login(
        &self,
        _settings: &Settings,
        device_id: &str,
        challenge: &LoginChallenge,
    ) -> Result<AuthPollOutcome, SourceError> {
        let challenge = challenge
            .state
            .downcast_ref::<NeteaseChallenge>()
            .ok_or_else(|| SourceError::new(netease_id(), SourceErrorKind::InvalidResponse))?;
        let (app_id, private_key) = Self::credentials(_settings);
        let poll = netease::poll_qr_login(
            &app_id,
            &private_key,
            device_id,
            &challenge.anonymous_token,
            &challenge.uni_key,
        )
        .map_err(|err| map_netease_error(&netease_id(), err))?;
        match poll {
            QrPoll::Waiting => Ok(AuthPollOutcome::Waiting),
            QrPoll::Scanned => Ok(AuthPollOutcome::Scanned),
            QrPoll::Expired => Ok(AuthPollOutcome::Expired),
            QrPoll::Confirmed(tokens) => {
                let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
                session.app_id = app_id;
                session.access_token = tokens.access_token;
                session.refresh_token = tokens.refresh_token;
                session.expires_at_ms = tokens.expires_at_ms;
                session.user_session = true;
                self.persist(&session);
                Ok(AuthPollOutcome::Confirmed)
            }
        }
    }

    fn clear_user_token(&self) {
        let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        session.clear_user_token();
        self.persist(&session);
    }

    fn ensure_device_id(&self) {
        let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if session.ensure_device_id() {
            self.persist(&session);
        }
    }

    fn device_id(&self) -> String {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .device_id
            .clone()
    }

    fn has_user_token(&self) -> bool {
        let session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        !session.access_token.trim().is_empty()
    }
}

pub struct AuthManager {
    drivers: Vec<Arc<dyn AuthDriver>>,
    qr_login: Option<QrLoginUi>,
    qr_seq: u64,
    login_source: Option<SourceId>,
}

impl Default for AuthManager {
    fn default() -> Self {
        Self::with_drivers(vec![Arc::new(NeteaseAuthDriver::default())])
    }
}

impl AuthManager {
    fn with_drivers(drivers: Vec<Arc<dyn AuthDriver>>) -> Self {
        Self {
            drivers,
            qr_login: None,
            qr_seq: 0,
            login_source: None,
        }
    }

    pub fn load() -> Self {
        Self::with_drivers(vec![Arc::new(NeteaseAuthDriver::load())])
    }

    pub fn driver(&self, source: &SourceId) -> Option<Arc<dyn AuthDriver>> {
        self.drivers
            .iter()
            .find(|driver| &driver.source_id() == source)
            .cloned()
    }

    pub fn has_source(&self, source: &SourceId) -> bool {
        self.driver(source).is_some()
    }

    pub fn status(&self, source: &SourceId, settings: &Settings) -> AuthStatus {
        self.driver(source)
            .map(|driver| driver.status(settings))
            .unwrap_or(AuthStatus::NotRequired)
    }

    pub fn is_signed_in(&self, settings: &Settings) -> bool {
        self.status(&netease_id(), settings) == AuthStatus::Ready
    }

    pub fn snapshot(&self, source: &SourceId, settings: &Settings) -> AuthSnapshot {
        self.driver(source)
            .map(|driver| driver.snapshot(settings))
            .unwrap_or_default()
    }

    pub fn prepare_source(&self, source: &SourceId, _settings: &Settings) {
        if let Some(driver) = self.driver(source) {
            driver.ensure_device_id();
        }
    }

    pub fn device_id(&self, source: &SourceId) -> String {
        self.driver(source)
            .map(|driver| driver.device_id())
            .unwrap_or_default()
    }

    pub fn has_user_token(&self, source: &SourceId) -> bool {
        self.driver(source)
            .is_some_and(|driver| driver.has_user_token())
    }

    pub fn clear_user_token(&mut self, source: &SourceId) {
        if let Some(driver) = self.driver(source) {
            driver.clear_user_token();
        }
    }

    pub fn logout(&mut self, source: &SourceId) {
        if let Some(driver) = self.driver(source) {
            driver.clear_user_token();
        }
    }

    pub fn login_ui(&self) -> Option<&QrLoginUi> {
        self.qr_login.as_ref()
    }

    pub fn login_source(&self) -> Option<&SourceId> {
        self.login_source.as_ref()
    }

    pub fn qr_seq(&self) -> u64 {
        self.qr_seq
    }

    #[cfg(test)]
    pub fn set_qr_seq(&mut self, seq: u64) {
        self.qr_seq = seq;
    }

    #[cfg(test)]
    pub fn set_qr_login(&mut self, ui: Option<QrLoginUi>) {
        self.qr_login = ui;
    }

    #[cfg(test)]
    pub fn login_ui_mut(&mut self) -> Option<&mut QrLoginUi> {
        self.qr_login.as_mut()
    }

    pub fn bump_qr_seq(&mut self) -> u64 {
        self.qr_seq = self.qr_seq.wrapping_add(1);
        self.qr_seq
    }

    pub fn begin_qr_ui(&mut self, source: SourceId) -> u64 {
        let seq = self.bump_qr_seq();
        self.login_source = Some(source);
        self.qr_login = Some(QrLoginUi {
            url: None,
            status: QrStatus::Starting,
        });
        seq
    }

    pub fn set_qr_url(&mut self, seq: u64, url: String) -> bool {
        if seq != self.qr_seq {
            return false;
        }
        if let Some(ui) = self.qr_login.as_mut() {
            ui.url = Some(url);
            ui.status = QrStatus::Waiting;
        }
        true
    }

    pub fn fail_qr(&mut self, seq: u64, error: SourceError) -> bool {
        if seq != self.qr_seq {
            return false;
        }
        if let Some(ui) = self.qr_login.as_mut() {
            ui.status = QrStatus::Failed(error);
        }
        true
    }

    /// Applies one generic poll result to the active login overlay.
    pub fn apply_poll(
        &mut self,
        seq: u64,
        result: Result<AuthPollOutcome, SourceError>,
    ) -> Option<QrPollAction> {
        if seq != self.qr_seq || self.qr_login.is_none() {
            return None;
        }
        match result {
            Ok(AuthPollOutcome::Waiting) => {
                if let Some(ui) = self.qr_login.as_mut() {
                    ui.status = QrStatus::Waiting;
                }
                Some(QrPollAction::Waiting)
            }
            Ok(AuthPollOutcome::Scanned) => {
                if let Some(ui) = self.qr_login.as_mut() {
                    ui.status = QrStatus::Scanned;
                }
                Some(QrPollAction::Scanned)
            }
            Ok(AuthPollOutcome::Expired) => {
                if let Some(ui) = self.qr_login.as_mut() {
                    ui.status = QrStatus::Expired;
                }
                Some(QrPollAction::Expired)
            }
            Ok(AuthPollOutcome::Confirmed) => {
                self.qr_login = None;
                self.login_source = None;
                self.qr_seq = self.qr_seq.wrapping_add(1);
                Some(QrPollAction::Confirmed)
            }
            Err(error) => {
                if let Some(ui) = self.qr_login.as_mut() {
                    ui.status = QrStatus::Failed(error.clone());
                }
                Some(QrPollAction::Failed(error))
            }
        }
    }

    pub fn close_qr_login(&mut self) -> bool {
        if self.qr_login.take().is_some() {
            self.login_source = None;
            self.qr_seq = self.qr_seq.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Fails fast for a metadata/lyric query that needs authentication.
    pub fn validate_for_query(
        &mut self,
        source: &SourceId,
        settings: &Settings,
    ) -> Result<(), SourceError> {
        let Some(driver) = self.driver(source) else {
            return Ok(());
        };
        match driver.status(settings) {
            AuthStatus::NotRequired | AuthStatus::Ready => Ok(()),
            AuthStatus::MissingConfig => Err(SourceError::new(
                source.clone(),
                SourceErrorKind::MissingConfig,
            )),
            AuthStatus::NeedsLogin => {
                if driver.has_user_token() {
                    driver.clear_user_token();
                }
                Err(SourceError::new(
                    source.clone(),
                    SourceErrorKind::LoginRequired,
                ))
            }
            AuthStatus::Failed { kind } => Err(SourceError::new(source.clone(), kind)),
        }
    }

    #[cfg(test)]
    pub fn test_set_netease_session(
        &self,
        app_id: &str,
        access_token: &str,
        refresh_token: &str,
        device_id: &str,
        expires_at_ms: u64,
        user_session: bool,
    ) {
        let driver = self.driver(&netease_id()).expect("netease driver");
        let netease = driver
            .as_any()
            .downcast_ref::<NeteaseAuthDriver>()
            .expect("netease driver type");
        let mut session = netease.session.lock().unwrap_or_else(|e| e.into_inner());
        session.app_id = app_id.into();
        session.access_token = access_token.into();
        session.refresh_token = refresh_token.into();
        session.device_id = device_id.into();
        session.expires_at_ms = expires_at_ms;
        session.user_session = user_session;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_with_creds() -> Settings {
        Settings {
            app_id: "app-test".into(),
            private_key: "key".into(),
            ..Default::default()
        }
    }

    #[test]
    fn status_reflects_credentials_and_session() {
        let manager = AuthManager::default();
        let mut settings = Settings::default();
        assert_eq!(
            manager.status(&SourceId::new("lrclib"), &settings),
            AuthStatus::NotRequired
        );
        assert_eq!(
            manager.status(&netease_id(), &settings),
            AuthStatus::MissingConfig
        );
        settings.app_id = "app-test".into();
        settings.private_key = "key".into();
        assert_eq!(
            manager.status(&netease_id(), &settings),
            AuthStatus::NeedsLogin
        );

        let manager = AuthManager::default();
        manager.test_set_netease_session(
            "app-test",
            "token",
            "refresh",
            "ncmcli_0123456789abcdef01234567",
            crate::netease::now_ms() + 3_600_000,
            true,
        );
        assert_eq!(manager.status(&netease_id(), &settings), AuthStatus::Ready);
        let snapshot = manager.snapshot(&netease_id(), &settings);
        assert!(snapshot.configured);
        assert_eq!(snapshot.access_token, "token");
        assert!(snapshot.user_session);
    }

    #[test]
    fn apply_poll_state_machine_ignores_stale_seq() {
        let mut manager = AuthManager::default();
        let seq = manager.begin_qr_ui(netease_id());
        assert_eq!(manager.login_ui().unwrap().status, QrStatus::Starting);

        assert_eq!(
            manager.apply_poll(seq, Ok(AuthPollOutcome::Waiting)),
            Some(QrPollAction::Waiting)
        );
        assert_eq!(manager.login_ui().unwrap().status, QrStatus::Waiting);
        assert_eq!(
            manager.apply_poll(seq, Ok(AuthPollOutcome::Scanned)),
            Some(QrPollAction::Scanned)
        );
        assert_eq!(manager.login_ui().unwrap().status, QrStatus::Scanned);
        assert_eq!(
            manager.apply_poll(seq - 1, Ok(AuthPollOutcome::Confirmed)),
            None
        );
        assert!(manager.login_ui().is_some());
        assert_eq!(
            manager.apply_poll(seq, Ok(AuthPollOutcome::Confirmed)),
            Some(QrPollAction::Confirmed)
        );
        assert!(manager.login_ui().is_none());
        assert!(manager.login_source().is_none());

        let seq = manager.begin_qr_ui(netease_id());
        assert_eq!(
            manager.apply_poll(seq, Ok(AuthPollOutcome::Expired)),
            Some(QrPollAction::Expired)
        );
        assert_eq!(manager.login_ui().unwrap().status, QrStatus::Expired);

        let seq = manager.begin_qr_ui(netease_id());
        let failed = manager
            .apply_poll(
                seq,
                Err(SourceError::new(
                    netease_id(),
                    SourceErrorKind::LoginRequired,
                )),
            )
            .unwrap();
        assert!(matches!(
            failed,
            QrPollAction::Failed(SourceError {
                kind: SourceErrorKind::LoginRequired,
                ..
            })
        ));
    }

    #[test]
    fn validate_for_query_clears_expired_user_token() {
        let mut settings = Settings::default();
        let mut manager = AuthManager::default();
        let err = manager
            .validate_for_query(&netease_id(), &settings)
            .unwrap_err();
        assert_eq!(err.kind, SourceErrorKind::MissingConfig);
        settings = settings_with_creds();
        let err = manager
            .validate_for_query(&netease_id(), &settings)
            .unwrap_err();
        assert_eq!(err.kind, SourceErrorKind::LoginRequired);
        manager.test_set_netease_session(
            "app-test",
            "expired",
            "",
            "ncmcli_0123456789abcdef01234567",
            1,
            true,
        );
        let err = manager
            .validate_for_query(&netease_id(), &settings)
            .unwrap_err();
        assert_eq!(err.kind, SourceErrorKind::LoginRequired);
        let snapshot = manager.snapshot(&netease_id(), &settings);
        assert!(!snapshot.user_session);
        assert!(snapshot.access_token.is_empty());
        assert!(
            manager
                .validate_for_query(&SourceId::new("lrclib"), &settings)
                .is_ok()
        );
    }
}
