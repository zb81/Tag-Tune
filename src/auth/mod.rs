//! Application-level authentication state and login task lifecycle.

use crate::netease::{NeteaseError, NeteaseSession, QrPoll};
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
    Failed { kind: SourceErrorKind },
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

pub struct AuthManager {
    pub(crate) netease: NeteaseSession,
    qr_login: Option<QrLoginUi>,
    qr_seq: u64,
}

impl Default for AuthManager {
    fn default() -> Self {
        Self {
            netease: NeteaseSession::default(),
            qr_login: None,
            qr_seq: 0,
        }
    }
}

impl AuthManager {
    #[cfg(not(test))]
    pub fn load() -> Self {
        Self {
            netease: NeteaseSession::load(),
            qr_login: None,
            qr_seq: 0,
        }
    }

    #[cfg(test)]
    pub fn load() -> Self {
        Self::default()
    }

    fn credentials(&self, settings: &Settings) -> (String, String) {
        #[cfg(test)]
        {
            crate::settings::resolve_netease_credentials_inner(settings, None, None, "", "")
        }
        #[cfg(not(test))]
        {
            crate::settings::resolve_netease_credentials(settings)
        }
    }

    fn persist_session(&self) {
        #[cfg(not(test))]
        if let Err(err) = self.netease.save_to(&NeteaseSession::path()) {
            eprintln!("tag-tune: could not save NetEase session: {err}");
        }
    }

    pub fn status(&self, source: &SourceId, settings: &Settings) -> AuthStatus {
        if source != &netease_id() {
            return AuthStatus::NotRequired;
        }
        let (app_id, private_key) = self.credentials(settings);
        if app_id.is_empty() || private_key.is_empty() {
            return AuthStatus::MissingConfig;
        }
        if self.netease.is_valid_for(&app_id, crate::netease::now_ms()) {
            AuthStatus::Ready
        } else {
            AuthStatus::NeedsLogin
        }
    }

    pub fn is_signed_in(&self, settings: &Settings) -> bool {
        self.status(&netease_id(), settings) == AuthStatus::Ready
    }

    pub fn snapshot(&self, source: &SourceId, settings: &Settings) -> AuthSnapshot {
        if source != &netease_id() {
            return AuthSnapshot::default();
        }
        let (app_id, private_key) = self.credentials(settings);
        AuthSnapshot {
            configured: !app_id.is_empty() && !private_key.is_empty(),
            app_id,
            private_key,
            device_id: self.netease.device_id.clone(),
            access_token: self.netease.access_token.clone(),
            user_session: self.netease.user_session,
            expires_at_ms: self.netease.expires_at_ms,
        }
    }

    pub fn ensure_device_id(&mut self) {
        if self.netease.ensure_device_id() {
            self.persist_session();
        }
    }

    pub fn device_id(&self) -> &str {
        &self.netease.device_id
    }

    pub fn clear_user_token(&mut self) {
        self.netease.clear_user_token();
        self.persist_session();
    }

    pub fn logout(&mut self) {
        self.netease.clear_user_token();
        self.persist_session();
    }

    pub fn login_ui(&self) -> Option<&QrLoginUi> {
        self.qr_login.as_ref()
    }

    #[cfg(test)]
    pub fn login_ui_mut(&mut self) -> Option<&mut QrLoginUi> {
        self.qr_login.as_mut()
    }

    pub fn qr_seq(&self) -> u64 {
        self.qr_seq
    }

    #[cfg(test)]
    pub fn set_qr_seq(&mut self, seq: u64) {
        self.qr_seq = seq;
    }

    pub fn bump_qr_seq(&mut self) -> u64 {
        self.qr_seq = self.qr_seq.wrapping_add(1);
        self.qr_seq
    }

    #[cfg(test)]
    pub fn set_qr_login(&mut self, ui: Option<QrLoginUi>) {
        self.qr_login = ui;
    }

    pub fn begin_qr_ui(&mut self) -> u64 {
        let seq = self.bump_qr_seq();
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

    pub fn apply_qr_poll(
        &mut self,
        seq: u64,
        poll: &Result<QrPoll, NeteaseError>,
        settings: &Settings,
    ) -> Option<QrPollAction> {
        if seq != self.qr_seq || self.qr_login.is_none() {
            return None;
        }
        match poll {
            Ok(QrPoll::Waiting) => {
                if let Some(ui) = self.qr_login.as_mut() {
                    ui.status = QrStatus::Waiting;
                }
                Some(QrPollAction::Waiting)
            }
            Ok(QrPoll::Scanned) => {
                if let Some(ui) = self.qr_login.as_mut() {
                    ui.status = QrStatus::Scanned;
                }
                Some(QrPollAction::Scanned)
            }
            Ok(QrPoll::Expired) => {
                if let Some(ui) = self.qr_login.as_mut() {
                    ui.status = QrStatus::Expired;
                }
                Some(QrPollAction::Expired)
            }
            Ok(QrPoll::Confirmed(tokens)) => {
                let (app_id, _) = self.credentials(settings);
                self.netease.app_id = app_id;
                self.netease.access_token = tokens.access_token.clone();
                self.netease.refresh_token = tokens.refresh_token.clone();
                self.netease.expires_at_ms = tokens.expires_at_ms;
                self.netease.user_session = true;
                self.persist_session();
                self.qr_login = None;
                self.qr_seq = self.qr_seq.wrapping_add(1);
                Some(QrPollAction::Confirmed)
            }
            Err(err) => {
                let error = map_netease_error(&netease_id(), err.clone());
                if let Some(ui) = self.qr_login.as_mut() {
                    ui.status = QrStatus::Failed(error.clone());
                }
                Some(QrPollAction::Failed(error))
            }
        }
    }

    pub fn close_qr_login(&mut self) -> bool {
        if self.qr_login.take().is_some() {
            self.qr_seq = self.qr_seq.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Fails fast for a metadata/lyric query that needs NetEase auth.
    /// Returns `Ok(())` when credentials and a valid session are present.
    pub fn validate_for_query(
        &mut self,
        source: &SourceId,
        settings: &Settings,
    ) -> Result<(), SourceError> {
        match self.status(source, settings) {
            AuthStatus::NotRequired | AuthStatus::Ready => Ok(()),
            AuthStatus::MissingConfig => Err(SourceError::new(
                source.clone(),
                SourceErrorKind::MissingConfig,
            )),
            AuthStatus::NeedsLogin => {
                if self.netease.user_session {
                    self.clear_user_token();
                }
                Err(SourceError::new(source.clone(), SourceErrorKind::LoginRequired))
            }
            AuthStatus::Failed { kind } => Err(SourceError::new(source.clone(), kind)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netease::NeteaseTokens;
    use crate::settings::Settings;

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
        assert_eq!(manager.status(&netease_id(), &settings), AuthStatus::MissingConfig);
        settings.app_id = "app-test".into();
        settings.private_key = "key".into();
        assert_eq!(manager.status(&netease_id(), &settings), AuthStatus::NeedsLogin);

        let mut manager = AuthManager::default();
        manager.netease.app_id = "app-test".into();
        manager.netease.access_token = "token".into();
        manager.netease.expires_at_ms = crate::netease::now_ms() + 3_600_000;
        manager.netease.user_session = true;
        assert_eq!(manager.status(&netease_id(), &settings), AuthStatus::Ready);
        let snapshot = manager.snapshot(&netease_id(), &settings);
        assert!(snapshot.configured);
        assert_eq!(snapshot.access_token, "token");
        assert!(snapshot.user_session);
    }

    #[test]
    fn apply_qr_poll_state_machine_ignores_stale_seq() {
        let settings = settings_with_creds();
        let mut manager = AuthManager::default();
        let seq = manager.begin_qr_ui();
        assert_eq!(manager.login_ui().unwrap().status, QrStatus::Starting);

        assert_eq!(
            manager.apply_qr_poll(seq, &Ok(QrPoll::Waiting), &settings),
            Some(QrPollAction::Waiting)
        );
        assert_eq!(manager.login_ui().unwrap().status, QrStatus::Waiting);
        assert_eq!(
            manager.apply_qr_poll(seq, &Ok(QrPoll::Scanned), &settings),
            Some(QrPollAction::Scanned)
        );
        assert_eq!(manager.login_ui().unwrap().status, QrStatus::Scanned);

        let tokens = NeteaseTokens {
            access_token: "user-token".into(),
            refresh_token: "user-refresh".into(),
            expires_at_ms: crate::netease::now_ms() + 3_600_000,
        };
        assert_eq!(
            manager.apply_qr_poll(seq - 1, &Ok(QrPoll::Confirmed(tokens.clone())), &settings),
            None
        );
        assert!(manager.login_ui().is_some());
        assert!(!manager.is_signed_in(&settings));

        assert_eq!(
            manager.apply_qr_poll(seq, &Ok(QrPoll::Confirmed(tokens)), &settings),
            Some(QrPollAction::Confirmed)
        );
        assert!(manager.login_ui().is_none());
        assert!(manager.is_signed_in(&settings));
        assert_eq!(manager.netease.access_token, "user-token");
        assert_eq!(manager.netease.refresh_token, "user-refresh");
        assert_eq!(manager.netease.app_id, "app-test");

        let seq = manager.begin_qr_ui();
        assert_eq!(
            manager.apply_qr_poll(seq, &Ok(QrPoll::Expired), &settings),
            Some(QrPollAction::Expired)
        );
        assert_eq!(manager.login_ui().unwrap().status, QrStatus::Expired);

        let seq = manager.begin_qr_ui();
        let failed = manager
            .apply_qr_poll(seq, &Err(NeteaseError::LoginRequired), &settings)
            .unwrap();
        assert!(matches!(failed, QrPollAction::Failed(SourceError {
            kind: SourceErrorKind::LoginRequired,
            ..
        })));
    }

    #[test]
    fn validate_for_query_clears_expired_user_token() {
        let mut settings = Settings::default();
        let mut manager = AuthManager::default();
        let err = manager.validate_for_query(&netease_id(), &settings).unwrap_err();
        assert_eq!(err.kind, SourceErrorKind::MissingConfig);
        settings = settings_with_creds();
        let err = manager.validate_for_query(&netease_id(), &settings).unwrap_err();
        assert_eq!(err.kind, SourceErrorKind::LoginRequired);
        manager.netease.app_id = "app-test".into();
        manager.netease.user_session = true;
        manager.netease.access_token = "expired".into();
        manager.netease.expires_at_ms = 1;
        let err = manager.validate_for_query(&netease_id(), &settings).unwrap_err();
        assert_eq!(err.kind, SourceErrorKind::LoginRequired);
        assert!(!manager.netease.user_session);
        assert!(manager.netease.access_token.is_empty());
        assert!(manager.validate_for_query(&SourceId::new("lrclib"), &settings).is_ok());
    }
}
