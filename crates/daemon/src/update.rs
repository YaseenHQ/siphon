//! Update checking and installer hand-off.
//!
//! The backend owns the check and the installer run; the UI only renders the
//! offer and sends `ApplyUpdate`. The setup runs silently with `/RESTART`: it
//! closes both processes, lays the files down and opens the window again,
//! which starts a daemon of its own.

use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use serde::Deserialize;
use siphon_shared::riffle::Update;
use siphon_shared::riffle::UpdateView;
use thiserror::Error;

use crate::app::App;
use crate::app::JobDone;
use crate::constants::MAX_JSON;
use crate::constants::MAX_UPDATE;
use crate::constants::RELEASES_URL;
pub use crate::constants::UPDATE_CHECK_INTERVAL as CHECK_INTERVAL;
use crate::constants::UPDATE_TIMEOUT;
use crate::http::Client;

/// The update work in flight. `Updates::offer` is the offer; this is what is
/// being done about it, so "busy" and "which job will finish" are one fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateJob {
    Checking,
    Downloading,
}

/// The update subsystem's state, owned by `App` as one field: the offer
/// on display, the job in flight, and when the next check is due. Its
/// handlers are the `impl App` block at the bottom of this module,
/// reached by direct same-turn calls from the loop and job dispatch.
#[derive(Debug)]
pub struct Updates {
    pub offer: Option<Release>,
    pub job: Option<UpdateJob>,
    pub check_at: Instant,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            offer: None,
            job: None,
            check_at: Instant::now(),
        }
    }
}
#[cfg(windows)]
const INSTALL_KEY: &str = "Software\\Ozeniken\\Siphon";

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("http: {0}")]
    Http(#[from] crate::http::Error),
    #[error("json: {0}")]
    Json(#[from] sonic_rs::Error),
    #[error("update check returned status {0}")]
    Status(crate::http::StatusCode),
    #[error("request timed out")]
    Timeout,
    #[error("{0}")]
    Invalid(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// Only produced on platforms without the installer hand-off.
    #[allow(dead_code)]
    #[error("no installer for this build")]
    NoInstaller,
}

/// A published release worth offering: the version plus where to get it.
/// `installer_url` is `None` when the release carries no installer asset.
#[derive(Clone, Debug)]
pub struct Release {
    pub version: semver::Version,
    pub installer_url: Option<String>,
    pub page_url: String,
}

#[derive(Debug, Deserialize)]
struct ReleaseJson {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<AssetJson>,
}

#[derive(Debug, Deserialize)]
struct AssetJson {
    name: String,
    browser_download_url: String,
}

/// Decodes one `releases/latest` body. Tags carry a `v` prefix (`v0.1.3`);
/// anything that is not semver after stripping it is refused.
///
/// The installer is the `-setup.exe` asset: a portable build or an archive can
/// sit in the same release without being mistaken for one.
pub fn parse_release(body: &[u8]) -> Result<Release, UpdateError> {
    let json: ReleaseJson = sonic_rs::from_slice(body)?;
    let tag = json.tag_name.strip_prefix('v').unwrap_or(&json.tag_name);
    let version = semver::Version::parse(tag).map_err(|error| {
        UpdateError::Invalid(format!("bad release tag {}: {error}", json.tag_name))
    })?;
    let installer_url = json
        .assets
        .into_iter()
        .find(|asset| asset.name.to_lowercase().ends_with("-setup.exe"))
        .map(|asset| asset.browser_download_url);
    Ok(Release {
        version,
        installer_url,
        page_url: json.html_url,
    })
}

/// True when the release is strictly newer than this build.
#[must_use]
pub fn newer_than_current(release: &Release) -> bool {
    semver::Version::parse(env!("CARGO_PKG_VERSION")).is_ok_and(|current| release.version > current)
}

/// Fetches the latest published release. Draft releases are invisible here.
pub async fn fetch_latest(client: &Client) -> Result<Release, UpdateError> {
    let mut response = crate::http::timeout(
        UPDATE_TIMEOUT,
        client.get_with(
            RELEASES_URL,
            &[
                ("User-Agent", "siphon"),
                ("Accept", "application/vnd.github+json"),
            ],
        ),
    )
    .await
    .map_err(|_| UpdateError::Timeout)??;
    if !response.status.is_success() {
        return Err(UpdateError::Status(response.status));
    }
    let body = crate::http::timeout(UPDATE_TIMEOUT, response.body.read_to_end(MAX_JSON))
        .await
        .map_err(|_| UpdateError::Timeout)??;
    parse_release(&body)
}

/// How this copy was installed: by the per-user installer or standalone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InstallMode {
    /// Constructed only by the Windows registry check.
    #[allow(dead_code)]
    Installed,
    Portable,
}

/// An installed copy lives under the `InstallDir` the installer recorded;
/// anything else (portable exe, dev build) is standalone.
#[cfg(windows)]
#[must_use]
pub fn install_mode() -> InstallMode {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    let install_dir = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(INSTALL_KEY)
        .and_then(|key| key.get_value::<String, _>("InstallDir"))
        .ok()
        .map(PathBuf::from);
    match (exe_dir, install_dir) {
        (Some(exe), Some(installed)) if exe.starts_with(&installed) => InstallMode::Installed,
        _ => InstallMode::Portable,
    }
}

#[cfg(not(windows))]
#[must_use]
pub const fn install_mode() -> InstallMode {
    InstallMode::Portable
}

/// Downloads the installer to the temp dir. The body is read before the file
/// is written, so a failed download leaves no partial `.exe` behind.
pub async fn download_installer(
    client: &Client,
    url: &str,
    version: &semver::Version,
) -> Result<PathBuf, UpdateError> {
    let mut response = crate::http::timeout(UPDATE_TIMEOUT, client.get(url))
        .await
        .map_err(|_| UpdateError::Timeout)??;
    if !response.status.is_success() {
        return Err(UpdateError::Status(response.status));
    }
    let body = crate::http::timeout(UPDATE_TIMEOUT, response.body.read_to_end(MAX_UPDATE))
        .await
        .map_err(|_| UpdateError::Timeout)??;
    let path = std::env::temp_dir().join(format!("siphon-update-{version}.exe"));
    compio::fs::write(&path, body).await.0?;
    Ok(path)
}

/// Launches the installer and returns immediately. The daemon exits so no
/// files are locked; `/RESTART` makes the setup reopen the window once the
/// install is done, and that window brings back a daemon of its own.
#[cfg(windows)]
pub fn install_and_relaunch(installer: &Path) -> Result<(), UpdateError> {
    std::process::Command::new(installer)
        .args(["/S", "/RESTART"])
        .spawn()?;
    Ok(())
}

#[cfg(not(windows))]
pub const fn install_and_relaunch(_installer: &Path) -> Result<(), UpdateError> {
    Err(UpdateError::NoInstaller)
}

/// Opens the release page for builds with no installer hand-off.
#[cfg(windows)]
pub fn open_page(url: &str) {
    use std::os::windows::process::CommandExt as _;

    // CREATE_NO_WINDOW: cmd would otherwise allocate a console that
    // flashes on screen before `start` hands the URL to the browser.
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .creation_flags(0x0800_0000)
        .spawn();
}

/// Opens the release page for builds with no installer hand-off.
#[cfg(not(windows))]
pub const fn open_page(_url: &str) {}

/// The update offer as the UI renders it.
pub fn update_view(release: &Release) -> UpdateView {
    UpdateView {
        version: release.version.to_string(),
        page_url: release.page_url.clone(),
        installer: release.installer_url.is_some(),
    }
}

impl App {
    pub(crate) fn handle_apply_update(&mut self) {
        let Some(offer) = self.updates.offer.clone() else {
            return;
        };
        if self.updates.job.is_some() {
            return;
        }
        let installer = matches!(install_mode(), InstallMode::Installed)
            .then(|| offer.installer_url.clone())
            .flatten();
        if let Some(url) = installer {
            self.updates.job = Some(UpdateJob::Downloading);
            let client = Rc::clone(&self.client);
            let version = offer.version;
            self.spawn_job(async move {
                JobDone::UpdateDownloadFinished(download_installer(&client, &url, &version).await)
            });
        } else {
            open_page(&offer.page_url);
        }
    }

    pub(crate) fn finish_update_download(&mut self, result: Result<PathBuf, UpdateError>) {
        match result {
            Ok(path) => match install_and_relaunch(&path) {
                Ok(()) => {
                    tracing::info!(target: "update", "installer launched, stopping for upgrade");
                    // The Riffle listener has no shutdown path; exiting
                    // releases the binaries the installer replaces.
                    std::process::exit(0);
                }
                Err(error) => {
                    self.updates.job = None;
                    self.set_error(format!("couldn't launch installer: {error}"));
                }
            },
            Err(error) => {
                self.updates.job = None;
                self.set_error(format!("update download failed: {error}"));
            }
        }
    }

    pub fn push_update_check(&mut self) {
        self.updates.check_at = Instant::now() + CHECK_INTERVAL;
        if self.updates.job.is_some() {
            return;
        }
        self.updates.job = Some(UpdateJob::Checking);
        let client = Rc::clone(&self.client);
        self.spawn_job(async move { JobDone::UpdateCheckFinished(fetch_latest(&client).await) });
    }

    pub(crate) fn on_update_check_finished(&mut self, result: Result<Release, UpdateError>) {
        self.updates.job = None;
        match result {
            Ok(release) => {
                if newer_than_current(&release) {
                    tracing::info!(target: "update", "new release: {}", release.version);
                    self.updates.offer = Some(release.clone());
                    self.bus
                        .publish(Update::Update(Some(update_view(&release))));
                } else if self.updates.offer.take().is_some() {
                    self.bus.publish(Update::Update(None));
                }
            }
            Err(error) => {
                tracing::info!(target: "update", "check failed: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &[u8] = br#"{
        "tag_name": "v0.2.0",
        "html_url": "https://github.com/ozeniken/siphon/releases/tag/v0.2.0",
        "assets": [
            {"name": "siphon_0.2.0_x64-portable.exe",
             "browser_download_url": "https://example.com/siphon_0.2.0_x64-portable.exe"},
            {"name": "siphon-0.2.0-x64-setup.exe",
             "browser_download_url": "https://example.com/siphon-0.2.0-x64-setup.exe"}
        ]
    }"#;

    #[test]
    fn parse_picks_version_installer_and_page() {
        let release = parse_release(BODY).unwrap();
        assert_eq!(release.version, semver::Version::new(0, 2, 0));
        assert_eq!(
            release.installer_url.as_deref(),
            Some("https://example.com/siphon-0.2.0-x64-setup.exe")
        );
        assert_eq!(
            release.page_url,
            "https://github.com/ozeniken/siphon/releases/tag/v0.2.0"
        );
    }

    #[test]
    fn parse_ignores_the_portable_exe() {
        let body = br#"{"tag_name": "v0.2.0", "html_url": "https://example.com/r",
            "assets": [{"name": "siphon_0.2.0_x64-portable.exe",
                        "browser_download_url": "https://example.com/siphon-portable.exe"}]}"#;
        let release = parse_release(body).unwrap();
        assert!(release.installer_url.is_none());
    }

    #[test]
    fn parse_without_installer_yields_none() {
        let body = br#"{"tag_name": "v0.2.0", "html_url": "https://example.com/r",
            "assets": [{"name": "notes.txt", "browser_download_url": "https://example.com/n"}]}"#;
        let release = parse_release(body).unwrap();
        assert!(release.installer_url.is_none());
    }

    #[test]
    fn parse_rejects_non_semver_tag() {
        let body = br#"{"tag_name": "nightly", "html_url": "https://example.com/r", "assets": []}"#;
        assert!(parse_release(body).is_err());
    }
}
