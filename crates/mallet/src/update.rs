//! Keeping Mallet up to date: asking GitHub for the newest release, and installing it in
//! place of the running program.
//!
//! The check reads the repository's latest release and compares its `vMAJOR.MINOR.PATCH`
//! tag with this build's version. Installing downloads this platform's file from that
//! release into the folder Mallet runs from, checks it against the `.sha256` file the
//! release publishes beside it, and swaps it in. Windows will not overwrite a running
//! program but will rename it, so the old one becomes `mallet.exe.old`, which the next
//! start deletes. On Linux the new program is renamed over the old one, which keeps
//! running from the file it already opened.
//!
//! Download addresses are built from the tag and the release workflow's file names, never
//! taken from GitHub's answer. After an install, Mallet starts the new program as it
//! closes; that copy waits for this one to exit (see [`RESTART_ENV`]) before it starts
//! its servers, and does not hand its map back to the copy that is leaving.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mallet_content::plain_io_error;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The GitHub repository Mallet is released from, as `owner/name`.
pub const REPOSITORY: &str = "riggs9162/mallet";

/// How long the automatic check waits before asking GitHub again, in seconds, whether
/// Mallet stays open or restarts in between. Thirty checks an hour stay well inside the
/// sixty unauthenticated requests GitHub allows, however often Mallet restarts.
pub const CHECK_INTERVAL_SECS: u64 = 2 * 60;

/// Set by the Mallet that installed an update to its own process id when it starts the
/// new program. The new program waits for that process to exit first.
pub const RESTART_ENV: &str = "MALLET_RESTART_AFTER";

/// Overrides the version this build reports, such as `0.1.0`, to try the update path
/// against a real release. It also lets a debug build check by itself.
pub const PRETEND_ENV: &str = "MALLET_PRETEND_VERSION";

/// The name a release's download has while it is being written and checked.
const DOWNLOAD_NAME: &str = ".mallet-update.download";
/// The name the unpacked Linux program has before it is renamed into place.
#[cfg(not(windows))]
const STAGED_NAME: &str = ".mallet-update.new";
/// How long a restarted Mallet waits for the one that started it to exit.
const RESTART_WAIT: Duration = Duration::from_secs(20);

/// A release's version, compared part by part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    /// Reads `1.2.3` or a tag such as `v1.2.3`. Anything else, including pre-release
    /// suffixes, is not a version Mallet offers.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text.split('.');
        let mut next = || -> Option<u32> {
            let part = parts.next()?;
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        let version = Version {
            major: next()?,
            minor: next()?,
            patch: next()?,
        };
        parts.next().is_none().then_some(version)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// The version of this build, or the one [`PRETEND_ENV`] names.
pub fn current() -> Version {
    std::env::var(PRETEND_ENV)
        .ok()
        .and_then(|text| Version::parse(&text))
        .or_else(|| Version::parse(env!("CARGO_PKG_VERSION")))
        .unwrap_or(Version {
            major: 0,
            minor: 0,
            patch: 0,
        })
}

/// Whether Mallet looks for updates by itself when it starts: release builds do, and
/// debug builds only while pretending to be an older version.
pub fn checks_by_itself() -> bool {
    !cfg!(debug_assertions) || std::env::var_os(PRETEND_ENV).is_some()
}

/// A published release of Mallet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Release {
    /// Its tag, such as `v0.64.0`.
    pub tag: String,
    /// Its release notes, as Markdown.
    pub notes: String,
    /// Expected output size when the release offers a compressed Windows executable.
    #[serde(skip_serializing_if = "Option::is_none")]
    uncompressed_exe_size: Option<u64>,
}

impl Release {
    /// The release's version, if its tag is a plain `vMAJOR.MINOR.PATCH`.
    pub fn version(&self) -> Option<Version> {
        Version::parse(&self.tag)
    }

    /// Whether this release is newer than the running build.
    pub fn is_newer(&self) -> bool {
        self.version().is_some_and(|version| version > current())
    }

    /// The release's page on GitHub.
    pub fn page_url(&self) -> String {
        format!("https://github.com/{REPOSITORY}/releases/tag/{}", self.tag)
    }
}

/// The page listing every release, for when no single release is known.
pub fn releases_url() -> String {
    format!("https://github.com/{REPOSITORY}/releases")
}

/// Seconds since 1970, for remembering when the last check ran.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Whether the automatic check should ask GitHub again, given when it last did. A time
/// in the future, from a clock that was wrong, counts as due.
pub fn check_due(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|last| last > now || now - last >= CHECK_INTERVAL_SECS)
}

/// How long until the automatic check is due again; zero when it is due now.
pub fn next_check_in(last: Option<u64>, now: u64) -> Duration {
    match last {
        Some(last) if !check_due(Some(last), now) => Duration::from_secs(last + CHECK_INTERVAL_SECS - now),
        _ => Duration::ZERO,
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(60))
        .user_agent(concat!("Mallet/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Asks GitHub for the newest published release.
pub fn fetch_latest() -> Result<Release, String> {
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        size: u64,
    }
    #[derive(Deserialize)]
    struct Answer {
        #[serde(default)]
        assets: Vec<Asset>,
        tag_name: String,
        #[serde(default)]
        body: Option<String>,
    }
    let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
    let response = agent()
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|error| match error {
            ureq::Error::Status(403 | 429, _) => {
                "GitHub is limiting how often it is asked. Try again in an hour.".to_owned()
            }
            ureq::Error::Status(404, _) => "No release of Mallet has been published yet.".to_owned(),
            ureq::Error::Status(code, _) => format!("GitHub answered with error {code}."),
            ureq::Error::Transport(transport) => unreachable_github(&transport),
        })?;
    let answer: Answer = serde_json::from_reader(response.into_reader().take(4 << 20))
        .map_err(|error| format!("GitHub sent an answer Mallet does not understand. Try again later. [{error}]"))?;
    let uncompressed_exe_size = asset_name(&answer.tag_name).and_then(|name| {
        let gzip = format!("{name}.gz");
        if !cfg!(windows) || !answer.assets.iter().any(|asset| asset.name == gzip) {
            return None;
        }
        answer
            .assets
            .iter()
            .find(|asset| asset.name == name)
            .map(|asset| asset.size)
    });
    let release = Release {
        uncompressed_exe_size,
        tag: answer.tag_name,
        notes: answer.body.unwrap_or_default(),
    };
    if release.version().is_none() {
        return Err(format!(
            "The newest release has a version Mallet does not understand, {}. See the release page.",
            release.tag
        ));
    }
    Ok(release)
}

/// Checks for the newest release on a thread of its own. `wake` runs once the answer is
/// waiting, so the window can redraw.
pub fn spawn_check(wake: impl Fn() + Send + 'static) -> Receiver<Result<Release, String>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("update check".to_owned())
        .spawn(move || {
            let _ = sender.send(fetch_latest());
            wake();
        })
        .expect("could not start the update check");
    receiver
}

/// The release file this system installs from, or `None` where Mallet publishes none.
pub fn asset_name(tag: &str) -> Option<String> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some(format!("mallet-{tag}-windows-x64.exe"))
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(format!("mallet-{tag}-linux-x64.tar.gz"))
    } else {
        None
    }
}

fn download_url(tag: &str, name: &str) -> String {
    format!("https://github.com/{REPOSITORY}/releases/download/{tag}/{name}")
}

/// Reads a `.sha256` file as `sha256sum` writes it: the hash, then the file's name.
pub fn parse_checksum(text: &str) -> Option<String> {
    let hash = text.split_whitespace().next()?.to_ascii_lowercase();
    (hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(hash)
}

/// What an install running in the background reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallEvent {
    /// Bytes downloaded so far, and how many there are when GitHub says.
    Progress { done: u64, total: Option<u64> },
    /// The new program is in place of the old one, which was at this path.
    Installed { exe: PathBuf },
    /// The release has no file for this system yet; the Linux one follows the Windows one
    /// by a few minutes.
    NotReady,
    /// Nothing was replaced, for this reason.
    Failed(String),
}

/// Downloads, checks and installs `release` on a thread of its own, reporting progress.
/// `wake` runs after every report.
pub fn spawn_install(release: Release, wake: impl Fn() + Send + 'static) -> Receiver<InstallEvent> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("update install".to_owned())
        .spawn(move || {
            let report = |event| {
                let _ = sender.send(event);
                wake();
            };
            let result = std::env::current_exe()
                .map_err(|error| {
                    Failure::Failed(format!(
                        "Could not find Mallet's program file: {}",
                        plain_io_error(&error)
                    ))
                })
                .and_then(|exe| install(&release, exe, &sender, &wake));
            report(match result {
                Ok(exe) => InstallEvent::Installed { exe },
                Err(Failure::NotReady) => InstallEvent::NotReady,
                Err(Failure::Failed(reason)) => InstallEvent::Failed(reason),
            });
        })
        .expect("could not start the update install");
    receiver
}

/// Why an install stopped.
enum Failure {
    NotReady,
    Failed(String),
}

impl From<String> for Failure {
    fn from(reason: String) -> Self {
        Failure::Failed(reason)
    }
}

/// What to do when GitHub cannot be reached, with the technical reason last.
fn unreachable_github(reason: &ureq::Transport) -> String {
    format!(
        "Could not reach GitHub. Check your internet connection and that no firewall blocks Mallet, or download new \
         versions from the release page. [{reason}]"
    )
}

/// Fetches `url`; a missing file means the release is not complete yet.
fn get(url: &str) -> Result<ureq::Response, Failure> {
    agent().get(url).call().map_err(|error| match error {
        ureq::Error::Status(404, _) => Failure::NotReady,
        ureq::Error::Status(code, _) => Failure::Failed(format!("GitHub answered with error {code}.")),
        ureq::Error::Transport(transport) => Failure::Failed(unreachable_github(&transport)),
    })
}

/// Streams the original asset bytes so both Windows downloads share one checksum.
fn download_reader(release: &Release, name: &str) -> Result<(Box<dyn Read>, Option<u64>), Failure> {
    if cfg!(windows) {
        if let Some(size) = release
            .uncompressed_exe_size
            .filter(|size| *size > 0 && *size < u64::MAX)
        {
            match get(&download_url(&release.tag, &format!("{name}.gz"))) {
                Ok(response) => {
                    let decoded = flate2::read::GzDecoder::new(response.into_reader());
                    return Ok((Box::new(decoded.take(size + 1)), Some(size)));
                }
                Err(Failure::NotReady) => {}
                Err(error) => return Err(error),
            }
        }
    }
    let response = get(&download_url(&release.tag, name))?;
    let total = response.header("Content-Length").and_then(|length| length.parse().ok());
    Ok((response.into_reader(), total))
}

/// Downloads `release` beside `exe`, checks it and puts it in place of `exe`.
fn install(
    release: &Release,
    exe: PathBuf,
    sender: &Sender<InstallEvent>,
    wake: &dyn Fn(),
) -> Result<PathBuf, Failure> {
    let folder = exe
        .parent()
        .ok_or_else(|| "Mallet's program file has no folder.".to_owned())?
        .to_owned();
    let name = asset_name(&release.tag).ok_or_else(|| "Mallet publishes no download for this system.".to_owned())?;
    let checksum = get(&download_url(&release.tag, &format!("{name}.sha256")))?
        .into_string()
        .map_err(|error| {
            format!("The file that proves the download is genuine could not be read. Try again later. [{error}]")
        })?;
    let expected = parse_checksum(&checksum).ok_or_else(|| {
        "The file that proves the download is genuine cannot be read. Try again later, or \
         download the new version from the release page."
            .to_owned()
    })?;
    let (mut reader, total) = download_reader(release, &name)?;
    let download = folder.join(DOWNLOAD_NAME);
    let mut file = File::create(&download).map_err(|error| {
        format!(
            "Mallet cannot write to its folder, {}: {}. Download the new version from the release page.",
            folder.display(),
            plain_io_error(&error)
        )
    })?;
    let written = copy_hashed(&mut reader, &mut file, |done| {
        let _ = sender.send(InstallEvent::Progress { done, total });
        wake();
    });
    drop(file);
    let discard = |reason: String| {
        let _ = std::fs::remove_file(&download);
        Failure::Failed(reason)
    };
    let hash = written.map_err(|error| discard(format!("The download stopped: {error}")))?;
    if hash != expected {
        return Err(discard(
            "The download is incomplete or changed on the way, so nothing was replaced. Try again.".to_owned(),
        ));
    }
    let staged = unpack(&download, &folder)
        .map_err(|error| discard(format!("Could not unpack the download: {}", plain_io_error(&error))))?;
    swap(&exe, &staged).map_err(|error| {
        let _ = std::fs::remove_file(&staged);
        format!("Could not replace Mallet's program file: {}", plain_io_error(&error))
    })?;
    Ok(exe)
}

/// Copies `reader` into `writer`, returning the SHA-256 of everything copied as lowercase
/// hex. `progress` hears the running total every quarter second or so.
fn copy_hashed(reader: &mut dyn Read, writer: &mut dyn Write, mut progress: impl FnMut(u64)) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    let mut done = 0u64;
    let mut reported = Instant::now();
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hasher.update(&buffer[..read]);
        writer.write_all(&buffer[..read])?;
        done += read as u64;
        if reported.elapsed() >= Duration::from_millis(250) {
            reported = Instant::now();
            progress(done);
        }
    }
    writer.flush()?;
    progress(done);
    Ok(format!("{:x}", hasher.finalize()))
}

/// The Windows download is the program itself.
#[cfg(windows)]
fn unpack(download: &Path, _folder: &Path) -> io::Result<PathBuf> {
    Ok(download.to_owned())
}

/// Takes the `mallet` program out of the Linux archive and makes it runnable.
#[cfg(not(windows))]
fn unpack(download: &Path, folder: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let staged = folder.join(STAGED_NAME);
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(File::open(download)?));
    let mut found = false;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        if path.file_name().is_some_and(|name| name == "mallet") && entry.header().entry_type().is_file() {
            let mut out = File::create(&staged)?;
            io::copy(&mut entry, &mut out)?;
            out.sync_all()?;
            found = true;
            break;
        }
    }
    let _ = std::fs::remove_file(download);
    if !found {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the archive holds no mallet program",
        ));
    }
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    Ok(staged)
}

/// The name the replaced Windows program keeps until the next start deletes it.
pub fn leftover_path(exe: &Path) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    exe.with_file_name(name)
}

/// Moves the running program aside and the new one into its place, putting the old one
/// back if the second step fails.
#[cfg(windows)]
fn swap(exe: &Path, staged: &Path) -> io::Result<()> {
    let old = leftover_path(exe);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old)?;
    if let Err(error) = std::fs::rename(staged, exe) {
        let _ = std::fs::rename(&old, exe);
        return Err(error);
    }
    Ok(())
}

/// Renames the new program over the running one, which keeps running from the file it
/// already has open.
#[cfg(not(windows))]
fn swap(exe: &Path, staged: &Path) -> io::Result<()> {
    std::fs::rename(staged, exe)
}

/// Deletes what an earlier update left beside the program: the replaced program and any
/// unfinished download. A file still in use by another running Mallet stays.
pub fn remove_leftovers() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let _ = std::fs::remove_file(leftover_path(&exe));
    if let Some(folder) = exe.parent() {
        let _ = std::fs::remove_file(folder.join(DOWNLOAD_NAME));
        #[cfg(not(windows))]
        let _ = std::fs::remove_file(folder.join(STAGED_NAME));
    }
}

/// Starts the newly installed program at `exe`, opening `map` if given. It waits for this
/// process to exit before it starts.
pub fn relaunch(exe: &Path, map: Option<&Path>) -> io::Result<()> {
    std::process::Command::new(exe)
        .args(crate::debug::on().then_some("--debug"))
        .args(map)
        .env(RESTART_ENV, std::process::id().to_string())
        .spawn()
        .map(drop)
}

/// When a Mallet that installed an update started this one, waits for it to exit and
/// returns `true`; the caller then skips handing its map to a running Mallet, which would
/// be the one leaving.
pub fn wait_for_previous() -> bool {
    let Some(value) = std::env::var_os(RESTART_ENV) else {
        return false;
    };
    std::env::remove_var(RESTART_ENV);
    if let Some(pid) = value.to_str().and_then(|text| text.parse::<u32>().ok()) {
        wait_for_exit(pid, RESTART_WAIT);
    }
    true
}

/// Waits up to `timeout` for the process `pid` to exit, returning at once when it is gone
/// already. The process handle is checked before use and closed exactly once, which is all
/// the unsafe calls rely on.
#[cfg(windows)]
fn wait_for_exit(pid: u32, timeout: Duration) {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    let milliseconds = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
    unsafe {
        let handle = OpenProcess(SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return;
        }
        WaitForSingleObject(handle, milliseconds);
        CloseHandle(handle);
    }
}

/// Waits up to `timeout` for the process `pid` to exit, watching its `/proc` entry.
#[cfg(not(windows))]
fn wait_for_exit(pid: u32, timeout: Duration) {
    let process = PathBuf::from(format!("/proc/{pid}"));
    let deadline = Instant::now() + timeout;
    while process.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_read_from_tags_and_compare_numerically() {
        let v = |text| Version::parse(text).unwrap();
        assert_eq!(v("v0.63.0"), v("0.63.0"));
        assert!(v("v0.10.0") > v("v0.9.9"));
        assert!(v("v1.0.0") > v("v0.99.99"));
        assert!(v("v0.63.1") > v("v0.63.0"));
        assert_eq!(v("v1.2.07").to_string(), "1.2.7");
        for bad in ["", "v", "1.2", "1.2.3.4", "v1.2.3-beta", "1..3", "x1.2.3", "v-1.2.3"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn checksum_files_give_their_hash() {
        let hash = "a".repeat(64);
        assert_eq!(parse_checksum(&format!("{hash}  mallet.exe\n")), Some(hash.clone()));
        assert_eq!(
            parse_checksum(&format!("{}  mallet.exe", hash.to_uppercase())),
            Some(hash)
        );
        assert_eq!(parse_checksum("abc  mallet.exe"), None);
        assert_eq!(parse_checksum(""), None);
        assert_eq!(parse_checksum(&"z".repeat(64)), None);
    }

    #[test]
    fn the_automatic_check_waits_its_interval() {
        assert!(check_due(None, 1000));
        assert!(!check_due(Some(1000), 1000 + CHECK_INTERVAL_SECS - 1));
        assert!(check_due(Some(1000), 1000 + CHECK_INTERVAL_SECS));
        assert!(check_due(Some(5000), 1000));
        assert_eq!(next_check_in(None, 1000), Duration::ZERO);
        assert_eq!(
            next_check_in(Some(1000), 1010),
            Duration::from_secs(CHECK_INTERVAL_SECS - 10)
        );
        assert_eq!(next_check_in(Some(1000), 1000 + CHECK_INTERVAL_SECS), Duration::ZERO);
        assert_eq!(next_check_in(Some(5000), 1000), Duration::ZERO);
    }

    #[test]
    fn copying_hashes_what_was_copied() {
        let mut out = Vec::new();
        let mut seen = 0;
        let hash = copy_hashed(&mut &b"abc"[..], &mut out, |done| seen = done).unwrap();
        assert_eq!(out, b"abc");
        assert_eq!(seen, 3);
        assert_eq!(hash, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn the_replaced_program_keeps_its_name_with_old_added() {
        assert_eq!(
            leftover_path(Path::new("C:/Mallet/mallet.exe")),
            PathBuf::from("C:/Mallet/mallet.exe.old")
        );
    }

    #[test]
    fn release_downloads_follow_the_workflow_names() {
        let name = asset_name("v1.2.3");
        if cfg!(all(windows, target_arch = "x86_64")) {
            assert_eq!(name.as_deref(), Some("mallet-v1.2.3-windows-x64.exe"));
        }
        assert_eq!(
            download_url("v1.2.3", "x.exe"),
            "https://github.com/riggs9162/mallet/releases/download/v1.2.3/x.exe"
        );
    }
}
