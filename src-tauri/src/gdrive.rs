use std::path::Path;
use std::sync::Mutex;

use crate::models::{DriveFileItem, DriveRole};

/// Scopes OAuth 2.0 Google Drive prévus par la spécification technique (section 9).
pub const GDRIVE_SCOPE_FILE: &str = "https://www.googleapis.com/auth/drive.file";
pub const GDRIVE_SCOPE_READONLY: &str = "https://www.googleapis.com/auth/drive.readonly";
pub const GDRIVE_ROOT_FOLDER_NAME: &str = "ChoralReader";

#[derive(Debug)]
pub struct GDriveClient {
    _http: reqwest::Client,
    connected: Mutex<bool>,
    access_token: Mutex<Option<String>>,
}

impl Default for GDriveClient {
    fn default() -> Self {
        Self::new()
    }
}

impl GDriveClient {
    pub fn new() -> Self {
        Self {
            _http: reqwest::Client::new(),
            connected: Mutex::new(false),
            access_token: Mutex::new(None),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connected.lock().map(|g| *g).unwrap_or(false)
    }

    /// Stub OAuth 2.0 PKCE (sans secret embarqué) :
    /// - Desktop : navigateur système + serveur HTTP de callback temporaire `127.0.0.1:<port>`.
    /// - Android : URI personnalisé `fr.choralreader.app:/oauth2redirect`.
    pub async fn connect(&self) -> Result<(), String> {
        Err(format!(
            "Connexion Google Drive OAuth 2.0 PKCE non configurée (scopes cibles : {GDRIVE_SCOPE_FILE}, {GDRIVE_SCOPE_READONLY})."
        ))
    }

    pub async fn disconnect(&self) -> Result<(), String> {
        if let Ok(mut flag) = self.connected.lock() {
            *flag = false;
        }
        if let Ok(mut token) = self.access_token.lock() {
            *token = None;
        }
        Ok(())
    }

    pub async fn list_folder(&self, _folder_id: Option<&str>) -> Result<Vec<DriveFileItem>, String> {
        if !self.is_connected() {
            return Err("Google Drive non connecté. L'application reste 100 % utilisable hors ligne.".to_string());
        }
        Ok(Vec::new())
    }

    pub async fn download_file(
        &self,
        _file_id: &str,
        _dest_name: &str,
        _data_dir: &Path,
    ) -> Result<String, String> {
        Err("Téléchargement Google Drive (GET /drive/v3/files/{id}?alt=media) non encore branché.".to_string())
    }

    pub async fn push_book(
        &self,
        _book_id: &str,
        _folder_id: Option<&str>,
        _data_dir: &Path,
    ) -> Result<DriveFileItem, String> {
        Err(format!(
            "Publication .choralbook vers '{GDRIVE_ROOT_FOLDER_NAME}/books/' non encore branchée."
        ))
    }

    pub async fn share_book(
        &self,
        _file_id: &str,
        _role: DriveRole,
        _email: Option<&str>,
    ) -> Result<String, String> {
        Err("Partage Google Drive (POST /drive/v3/files/{id}/permissions) non encore branché.".to_string())
    }
}
