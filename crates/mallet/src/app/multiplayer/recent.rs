use std::fs;
use std::io::Read;

use serde::{Deserialize, Serialize};

use super::Connection;
use crate::config;

const MAX_RECENT: usize = 8;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    pub address: String,
    pub nickname: String,
    #[serde(default)]
    pub tabs: Vec<String>,
}

pub(super) struct History {
    pub entries: Vec<Entry>,
    pub remember: bool,
}

impl Default for History {
    fn default() -> Self {
        let mut entries: Vec<Entry> = config::data_dir()
            .and_then(|dir| fs::File::open(dir.join("multiplayer.json")).ok())
            .and_then(|file| serde_json::from_reader(file.take(65536)).ok())
            .unwrap_or_default();
        entries.retain(|entry| {
            Connection::address(&entry.address).is_ok_and(|url| url.origin().ascii_serialization() == entry.address)
                && entry.nickname.chars().count() <= mallet_session::presence::NAME_LIMIT
                && entry
                    .nickname
                    .chars()
                    .all(|c| c.is_alphanumeric() || " _-.".contains(c))
                && entry.tabs.len() <= mallet_session::MAX_TABS
                && entry.tabs.iter().all(|name| mallet_session::valid_tab(name))
        });
        entries.truncate(MAX_RECENT);
        Self {
            entries,
            remember: true,
        }
    }
}

fn save(entries: &[Entry]) -> Result<(), String> {
    let dir = config::data_dir().ok_or("Settings folder unavailable")?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("multiplayer.json");
    let temp = dir.join(format!("multiplayer-{}.partial", std::process::id()));
    let data = serde_json::to_vec_pretty(entries).map_err(|e| e.to_string())?;
    fs::write(&temp, data)
        .and_then(|_| fs::rename(temp, file))
        .map_err(|e| format!("Cannot save recent sessions: {e}"))
}

fn target(address: &str) -> String {
    format!("{}/Multiplayer/{}", config::app_folder(), address)
}

pub(super) fn recall(address: &str) -> Result<String, String> {
    vault::read(&target(address))
        .filter(|key| mallet_session::valid_key(key))
        .ok_or_else(|| "Saved room key unavailable. Enter the key again.".to_owned())
}

pub(super) fn remember(address: &str, nickname: &str, key: &str) -> Result<(), String> {
    let mut entries = History::default().entries;
    let tabs = entries
        .iter()
        .find(|e| e.address == address)
        .map(|e| e.tabs.clone())
        .unwrap_or_default();
    entries.retain(|e| e.address != address);
    entries.insert(
        0,
        Entry {
            address: address.to_owned(),
            nickname: nickname.to_owned(),
            tabs,
        },
    );
    if !vault::write(&target(address), key) {
        return Err("Connected, but the system key store could not save this session.".into());
    }
    if entries.len() > MAX_RECENT {
        let old = entries.pop().unwrap();
        if !vault::delete(&target(&old.address)) {
            let _ = vault::delete(&target(address));
            return Err("Could not remove the oldest session. Check the system key store.".into());
        }
    }
    save(&entries)
}

pub(super) fn forget(address: &str) -> Result<(), String> {
    if !vault::delete(&target(address)) {
        return Err("Could not remove the saved key from the system key store.".into());
    }
    let mut entries = History::default().entries;
    entries.retain(|e| e.address != address);
    save(&entries)
}

impl History {
    pub fn update(&mut self, address: &str, nickname: &str, tabs: Vec<String>) -> Result<(), String> {
        self.entries = History::default().entries;
        let Some(entry) = self.entries.iter_mut().find(|e| e.address == address) else {
            return Ok(());
        };
        if !tabs.is_empty() {
            entry.tabs = tabs;
        }
        entry.nickname = nickname.to_owned();
        save(&self.entries)
    }
}

#[cfg(windows)]
mod vault {
    use windows_sys::Win32::Security::Credentials::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    pub fn write(target: &str, key: &str) -> bool {
        let mut name = wide(target);
        let mut user = wide("Mallet");
        let mut bytes = key.as_bytes().to_vec();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            CredentialBlobSize: bytes.len() as u32,
            CredentialBlob: bytes.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: user.as_mut_ptr(),
            ..Default::default()
        };
        unsafe { CredWriteW(&credential, 0) != 0 }
    }

    pub fn read(target: &str) -> Option<String> {
        let mut credential = std::ptr::null_mut();
        unsafe {
            if CredReadW(wide(target).as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) == 0 {
                return None;
            }
            let value = &*credential;
            let key = if !value.CredentialBlob.is_null() && (20..=128).contains(&value.CredentialBlobSize) {
                std::str::from_utf8(std::slice::from_raw_parts(
                    value.CredentialBlob,
                    value.CredentialBlobSize as usize,
                ))
                .ok()
                .map(str::to_owned)
            } else {
                None
            };
            CredFree(credential.cast());
            key
        }
    }

    pub fn delete(target: &str) -> bool {
        (unsafe { CredDeleteW(wide(target).as_ptr(), CRED_TYPE_GENERIC, 0) != 0 })
            || std::io::Error::last_os_error().raw_os_error()
                == Some(windows_sys::Win32::Foundation::ERROR_NOT_FOUND as i32)
    }
}

#[cfg(not(windows))]
mod vault {
    use std::io::Write;
    use std::process::{Command, Stdio};

    fn command(action: &str, target: &str) -> Command {
        let mut cmd = Command::new("secret-tool");
        cmd.arg(action);
        if action == "store" {
            cmd.arg("--label=Mallet multiplayer");
        }
        cmd.args(["application", "mallet", "server", target])
            .stderr(Stdio::null());
        cmd
    }

    pub fn write(target: &str, key: &str) -> bool {
        let Ok(mut child) = command("store", target).stdin(Stdio::piped()).spawn() else {
            return false;
        };
        let wrote = child
            .stdin
            .take()
            .is_some_and(|mut input| input.write_all(key.as_bytes()).is_ok());
        child.wait().is_ok_and(|status| status.success()) && wrote
    }

    pub fn read(target: &str) -> Option<String> {
        let output = command("lookup", target).output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    pub fn delete(target: &str) -> bool {
        command("clear", target).status().is_ok_and(|status| status.success())
    }
}
