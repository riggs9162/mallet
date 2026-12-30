//! Each shared tab owns a separate map revision, camera feed and transfer queue.
mod cameras;
mod recent;

use std::io::Read;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use mallet_session::{valid_tab, Host, LIMIT, MAIN, MAX_TABS, ROUTE};
use url::{Host as UrlHost, Url};

use crate::dock_layout::{DockPane, DockSide, PanePlace};
use crate::editor::Editor;
use crate::shared_instances::{Bundle, SharedMap};

#[derive(Clone)]
struct Connection {
    agent: ureq::Agent,
    endpoint: String,
    name: String,
    key: String,
}

struct Reply {
    published: bool,
    revision: String,
    map: Option<SharedMap>,
}

impl Connection {
    fn address(address: &str) -> Result<Url, String> {
        let url = Url::parse(address.trim()).map_err(|_| "Enter a full server URL")?;
        let local = matches!(url.host(), Some(UrlHost::Ipv4(ip)) if ip.is_private() || ip.is_loopback());
        if !(url.scheme() == "https" || url.scheme() == "http" && local)
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
        {
            return Err("Use an HTTPS server address or an HTTP private IPv4 address with port".into());
        }
        Ok(url)
    }

    fn new(address: &str, key: &str) -> Result<Self, String> {
        let mut url = Self::address(address)?;
        if !mallet_session::valid_key(key) {
            return Err("Use a 20–128 character key (letters, digits, - or _)".into());
        }
        url.set_path(ROUTE);
        Ok(Self {
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(30))
                .build(),
            endpoint: url.into(),
            name: MAIN.into(),
            key: key.to_owned(),
        })
    }

    fn url(&self, route: &str) -> String {
        let base = self.endpoint.trim_end_matches(ROUTE);
        if self.name == MAIN {
            format!("{base}{route}")
        } else {
            format!("{base}{route}?tab={}", self.name)
        }
    }

    fn matches_tab(&self, response: &ureq::Response) -> bool {
        response.header("X-Mallet-Tab").unwrap_or(MAIN) == self.name
    }

    fn list(&self) -> Result<Vec<String>, String> {
        let response = self
            .agent
            .get(&format!("{}?tabs", self.endpoint))
            .set("Authorization", &format!("Bearer {}", self.key))
            .call();
        let response = match response {
            Ok(response) if response.status() == 200 => response,
            Err(ureq::Error::Status(401, _)) => return Err("Incorrect room key".into()),
            Err(ureq::Error::Status(404, _)) => {
                let response = self
                    .agent
                    .get(&self.endpoint)
                    .set("Authorization", &format!("Bearer {}", self.key))
                    .call()
                    .map_err(|_| "Could not reach a Mallet server")?;
                return match (response.status(), response.header("X-Mallet-Revision")) {
                    (200, Some(_)) => Ok(vec![MAIN.to_owned()]),
                    (204, Some("0")) => Ok(Vec::new()),
                    _ => Err("Unexpected server response".into()),
                };
            }
            _ => return Err("Could not list shared tabs. Check the address and server.".into()),
        };
        let names: Vec<String> =
            serde_json::from_reader(response.into_reader().take(4096)).map_err(|_| "Invalid shared tab list")?;
        if names.len() > MAX_TABS || !names.iter().all(|n| valid_tab(n)) {
            return Err("Invalid shared tab list".into());
        }
        Ok(names)
    }

    fn exchange(
        &self,
        base: &str,
        upload: Option<SharedMap>,
        previous: Option<&Arc<Bundle>>,
    ) -> Result<Reply, String> {
        self.transfer(base, upload, previous, false)
    }

    /// Only ongoing edits may rebase. Explicit replacements still require confirmation.
    fn transfer(
        &self,
        base: &str,
        mut upload: Option<SharedMap>,
        previous: Option<&Arc<Bundle>>,
        refresh: bool,
    ) -> Result<Reply, String> {
        let request = self
            .agent
            .request(if upload.is_some() { "PUT" } else { "GET" }, &self.url(ROUTE))
            .set("Authorization", &format!("Bearer {}", self.key))
            .set("X-Mallet-Revision", base);
        let published = upload.is_some();
        let response = if let Some(map) = &mut upload {
            let text = map.encode()?;
            request
                .set("Content-Type", "application/octet-stream")
                .send_bytes(text.as_bytes())
        } else {
            request.call()
        };
        let response = match response {
            Ok(r) if r.status() == 200 || (r.status() == 204 && upload.is_none()) => r,
            Err(ureq::Error::Status(401, _)) => return Err("Incorrect room key".into()),
            Err(ureq::Error::Status(409, _)) if base == "0" => {
                return Err("That name was just taken. Share again to review the replacement.".into())
            }
            Err(ureq::Error::Status(409, _)) if refresh && published => {
                return self.exchange(base, None, previous);
            }
            Err(ureq::Error::Status(409, _)) => return Err("Another edit arrived first. Your copy is safe.".into()),
            Err(ureq::Error::Status(429, _)) => return Err("The server has reached its shared tab limit".into()),
            Err(ureq::Error::Status(404, _)) => return Err("Update the server to use named tabs".into()),
            Err(ureq::Error::Status(413, _)) => return Err("Map exceeds the server upload limit".into()),
            Err(ureq::Error::Status(507, _)) => {
                return Err("Server save failed. Save locally and check server storage.".into())
            }
            Err(ureq::Error::Status(400, _)) => return Err("Server rejected the map".into()),
            Err(ureq::Error::Transport(e)) => return Err(format!("Connection failed: {}", e.kind())),
            _ => return Err("Unexpected server response. Check the address and proxy.".into()),
        };
        if !self.matches_tab(&response) {
            return Err("Wrong shared tab returned by server".into());
        }
        let revision = response
            .header("X-Mallet-Revision")
            .ok_or("Missing server revision")?
            .to_owned();
        if revision == "0" {
            return Err("This tab is empty. Share a map first.".into());
        }
        if revision.len() != 32 || !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Invalid server revision".into());
        }
        let map = if published {
            upload
        } else if response.status() == 204 && revision == base {
            None
        } else {
            let mut bytes = Vec::new();
            response
                .into_reader()
                .take(LIMIT as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "Map download failed")?;
            Some(SharedMap::decode(&bytes, previous)?)
        };
        Ok(Reply { revision, map, published })
    }
}

struct Pending {
    sent: Vec<(u64, u64)>,
    result: Receiver<Result<Reply, String>>,
    changes: u64,
}

struct Session {
    cameras: cameras::Cameras,
    agents: std::collections::HashMap<String, cameras::Cameras>,
    connection: Connection,
    error: String,
    tab: u64,
    document: u64,
    changes: u64,
    revision: String,
    next: Instant,
    pending: Option<Pending>,
    retry: bool,
    baseline: Option<mallet_vmf::Vmf>,
    bundle: Option<Arc<Bundle>>,
}

impl Session {
    /// Returns whether the guest overlay takes the place of the local MCP marker.
    fn tick_agent(&mut self, ctx: &egui::Context, editor: &Editor) -> bool {
        let mut visible = false;
        self.agents.retain(|id, camera| {
            !camera.expired() || editor.active_agent_cameras(self.tab).any(|(key, _, _)| key == id)
        });
        for (id, name, view) in editor.active_agent_cameras(self.tab) {
            if !self.agents.contains_key(id) {
                let Ok(camera) = cameras::Cameras::new(self.connection.clone(), ctx.clone()) else {
                    continue;
                };
                self.agents.insert(id.to_owned(), camera);
            }
            if let Some(camera) = self.agents.get_mut(id) {
                camera.tick_agent(ctx, view, name, &editor.config.agents);
                visible |= self.cameras.sees(camera);
            }
        }
        visible || (editor.config.agents.share_camera && self.agents.is_empty())
    }

    fn request(&mut self, ctx: &egui::Context, upload: Option<SharedMap>, changes: u64, sent: Vec<(u64, u64)>) {
        let (sender, result) = mpsc::channel();
        let connection = self.connection.clone();
        let base = self.revision.clone();
        let bundle = self.bundle.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(connection.transfer(&base, upload, bundle.as_ref(), true));
            ctx.request_repaint();
        });
        self.pending = Some(Pending { result, changes, sent });
    }

    fn tick(&mut self, ctx: &egui::Context, editor: &mut Editor) -> Result<(), String> {
        let joining = self.document == 0;
        let active = joining
            || self.tab == editor.active_tab_id()
            || editor
                .document
                .as_ref()
                .and_then(|d| d.shared_child.as_ref())
                .is_some_and(|link| link.parent == self.document);
        let dragging = active && ctx.input(|i| i.pointer.any_down()) && !editor.camera.mouse_look();
        let typing = active && ctx.wants_keyboard_input();
        let doc = if joining {
            editor.document.as_ref()
        } else {
            editor.tab_document(self.tab)
        }
        .ok_or("Shared tab closed")?;
        if !joining && doc.serial() != self.document {
            return Err("Shared document was replaced".into());
        }
        let changes = doc.history.changes();
        if let Some(pending) = &self.pending {
            if dragging || typing {
                return Ok(());
            }
            let reply = match pending.result.try_recv() {
                Ok(reply) => reply?,
                Err(TryRecvError::Empty) => return Ok(()),
                Err(_) => return Err("Transfer interrupted".into()),
            };
            if let Some(map) = reply.map {
                self.bundle = map.bundle.clone();
                if joining {
                    self.retry = false;
                    self.baseline = Some(map.vmf.clone());
                    editor.open_shared(map);
                    self.tab = editor.active_tab_id();
                    let doc = editor.tab_document(self.tab).ok_or("Shared tab closed")?;
                    self.document = doc.serial();
                    self.changes = doc.history.changes();
                } else {
                    if reply.published {
                        if !pending.sent.is_empty() {
                            editor.receive_shared(self.document, &map, None, &pending.sent)?;
                        }
                        self.retry = false;
                        self.changes = pending.changes;
                    } else {
                        let base = self.baseline.as_ref().filter(|_| self.retry || changes != self.changes);
                        let retry = editor.receive_shared(self.document, &map, base, &[])?;
                        let doc = editor.tab_document(self.tab).ok_or("Shared tab closed")?;
                        self.retry = retry;
                        self.changes = doc.history.changes();
                    }
                    self.baseline = Some(map.vmf);
                }
            }
            self.revision = reply.revision;
            self.pending = None;
            self.next = Instant::now() + Duration::from_millis(if active { 750 } else { 2000 });
            ctx.request_repaint();
        } else if !dragging
            && (self.retry || changes != self.changes || editor.edited_children(self.document).next().is_some())
        {
            let mut map = SharedMap::from_document(doc, false);
            let mut sent = Vec::new();
            for child in editor.edited_children(self.document) {
                if let Some(link) = &child.shared_child {
                    map.edits.push((link.name.clone(), child.vmf.clone()));
                    sent.push((child.serial(), child.history.changes()));
                }
            }
            self.request(ctx, Some(map), changes, sent);
        } else if !dragging && !typing && (self.cameras.changed_since(&self.revision) || Instant::now() >= self.next) {
            self.request(ctx, None, changes, Vec::new());
        }
        if self.pending.is_none() && !dragging && !typing {
            ctx.request_repaint_after(self.next.saturating_duration_since(Instant::now()));
        }
        Ok(())
    }
}

/// Pins confirmation to both the local source and the exact revision seen on the server.
struct ShareTarget {
    name: String,
    source: String,
    document: u64,
    changes: u64,
    revision: String,
}

impl ShareTarget {
    fn source_map<'a>(&self, editor: &'a Editor) -> Result<&'a crate::document::Document, String> {
        editor
            .document
            .as_ref()
            .filter(|doc| doc.serial() == self.document && doc.history.changes() == self.changes)
            .ok_or_else(|| "The active map changed. Share it again to review the new copy.".into())
    }
}

enum ServerEvent {
    Checked(ShareTarget),
    Replaced(String),
    Attached(String, usize),
    Connected {
        connection: Connection,
        names: Vec<String>,
        warning: Option<String>,
    },
    Forgotten,
}

#[derive(Default)]
pub(super) struct Multiplayer {
    pub open: bool,
    nickname: String,
    color_dirty: bool,
    address: String,
    key: String,
    port: String,
    error: String,
    host: Option<Host>,
    server: Option<Connection>,
    listing: Option<Receiver<Result<ServerEvent, String>>>,
    history: recent::History,
    saved: bool,
    previous_tabs: Vec<String>,
    names: Vec<String>,
    new_name: String,
    replacement: Option<ShareTarget>,
    sessions: Vec<Session>,
}

impl Multiplayer {
    fn for_tab(&self, id: u64) -> Option<&Session> {
        self.sessions.iter().find(|s| s.document != 0 && s.tab == id)
    }

    pub(super) fn badge(&self, id: u64, parent: Option<u64>) -> Option<(&str, bool)> {
        self.for_tab(id)
            .or_else(|| {
                self.sessions
                    .iter()
                    .find(|s| s.document != 0 && Some(s.document) == parent)
            })
            .map(|s| (s.connection.name.as_str(), !s.error.is_empty()))
    }

    fn run(&mut self, ctx: &egui::Context, work: impl FnOnce() -> Result<ServerEvent, String> + Send + 'static) {
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(work());
            ctx.request_repaint();
        });
        self.listing = Some(receiver);
        self.error.clear();
    }

    fn refresh(&mut self, ctx: &egui::Context, reconnect: bool) -> Result<(), String> {
        let address = Connection::address(&self.address)?.origin().ascii_serialization();
        let key = self.key.clone();
        let nickname = self.nickname.clone();
        let remember = self.server.is_none() && self.history.remember;
        self.run(ctx, move || {
            let key = if reconnect { recent::recall(&address)? } else { key };
            let connection = Connection::new(&address, &key)?;
            let names = connection.list()?;
            let warning = if remember {
                recent::remember(&address, &nickname, &key).err()
            } else {
                None
            };
            Ok(ServerEvent::Connected {
                connection,
                names,
                warning,
            })
        });
        Ok(())
    }

    fn recent_sessions(&mut self, ui: &mut egui::Ui) {
        if self.history.entries.is_empty() {
            return;
        }
        ui.strong("Recent sessions");
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("recent_servers")
            .max_height(172.)
            .show(ui, |ui| {
                for entry in &self.history.entries {
                    ui.push_id(&entry.address, |ui| {
                        ui.label(&entry.address);
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Reconnect").clicked() {
                                action = Some((entry.clone(), true));
                            }
                            if ui
                                .small_button("Forget")
                                .on_hover_text("Remove this server and its saved key from this device")
                                .clicked()
                            {
                                action = Some((entry.clone(), false));
                            }
                            if !entry.nickname.is_empty() {
                                ui.weak(&entry.nickname);
                            }
                        });
                    });
                }
            });
        if let Some((entry, connect)) = action {
            self.key.clear();
            if connect {
                self.address = entry.address;
                if !entry.nickname.is_empty() {
                    self.nickname = entry.nickname;
                }
                self.history.remember = true;
                if let Err(error) = self.refresh(ui.ctx(), true) {
                    self.error = error;
                }
            } else {
                if self.address == entry.address {
                    self.address.clear();
                }
                self.run(ui.ctx(), move || {
                    recent::forget(&entry.address).map(|_| ServerEvent::Forgotten)
                });
            }
        }
        ui.separator();
    }

    fn remember_tabs(&mut self) {
        if !self.saved {
            return;
        }
        let tabs = self
            .sessions
            .iter()
            .filter(|s| s.document != 0)
            .map(|s| s.connection.name.clone())
            .collect();
        if let Err(error) = self.history.update(&self.address, &self.nickname, tabs) {
            self.error = error;
        }
    }

    /// Avoid publishing a map with no base folder to resolve its child files.
    fn publishable(editor: &Editor) -> Result<(), String> {
        let doc = editor.document.as_ref().ok_or("Open a map first")?;
        if doc.shared_child.is_some() {
            return Err(
                "This instance belongs to its parent. Save and reopen a local copy to share separately.".into(),
            );
        }
        if doc.path.is_none() && doc.bundle.is_none() && doc.vmf.entities().any(mallet_vmf::instance::is_instance) {
            return Err(
                "Save the parent beside its instances first, or use Share linked VMFs on the shared tab.".into(),
            );
        }
        Ok(())
    }

    fn host_lan(&mut self, ctx: &egui::Context, editor: &Editor) -> Result<(), String> {
        Self::publishable(editor)?;
        let port = self.port.parse::<u16>().map_err(|_| "Enter a port from 1 to 65535")?;
        let key = mallet_session::random_key()?;
        let host = mallet_session::host(port, &key)?;
        self.address = format!("http://127.0.0.1:{port}");
        self.key = key;
        self.server = Some(Connection::new(&self.address, &self.key)?);
        self.host = Some(host);
        self.start(ctx, editor, MAIN.to_owned(), true)
    }

    /// Rechecks the room even if the cached tab list predates another guest's upload.
    fn share(&mut self, ctx: &egui::Context, editor: &Editor, name: String) -> Result<(), String> {
        Self::publishable(editor)?;
        if !valid_tab(&name) {
            return Err("Use 1–32 letters, digits, hyphens or underscores".into());
        }
        let doc = editor.document.as_ref().ok_or("Open a map first")?;
        let mut target = ShareTarget {
            name: name.clone(),
            source: doc.file_name(),
            document: doc.serial(),
            changes: doc.history.changes(),
            revision: "0".into(),
        };
        let mut connection = self.server.clone().ok_or("Connect to a server first")?;
        connection.name = name;
        self.run(ctx, move || {
            if connection.list()?.contains(&connection.name) {
                target.revision = connection.exchange("0", None, None)?.revision;
            }
            Ok(ServerEvent::Checked(target))
        });
        Ok(())
    }

    /// The normal revision check refuses an overwrite if another guest edits during confirmation.
    fn replace(&mut self, ctx: &egui::Context, editor: &Editor, target: ShareTarget) -> Result<(), String> {
        let map = SharedMap::from_document(target.source_map(editor)?, true);
        let mut connection = self.server.clone().ok_or("Disconnected")?;
        connection.name = target.name;
        self.run(ctx, move || {
            connection.exchange(&target.revision, Some(map), None)?;
            Ok(ServerEvent::Replaced(connection.name))
        });
        Ok(())
    }

    /// Repairs a previously shared parent without replacing it with a local map.
    fn attach_instances(&mut self, ctx: &egui::Context, editor: &Editor) -> Result<(), String> {
        let session = self
            .for_tab(editor.active_tab_id())
            .ok_or("Join the shared tab first")?;
        let doc = editor.document.as_ref().ok_or("Open a map first")?;
        if !session.error.is_empty()
            || session.retry
            || session.changes != doc.history.changes()
            || editor.edited_children(session.document).next().is_some()
        {
            return Err("Wait for this tab to finish syncing first".into());
        }
        let Some(path) = rfd::FileDialog::new()
            .set_title("Share linked VMFs from this local parent map")
            .add_filter("Local parent map", &["vmf", "mallet"])
            .pick_file()
        else {
            return Ok(());
        };
        let connection = session.connection.clone();
        let base = session.revision.clone();
        let mut map = SharedMap::from_document(doc, false);
        self.run(ctx, move || {
            let count = map.attach(&path)?;
            connection.exchange(&base, Some(map), None)?;
            Ok(ServerEvent::Attached(connection.name, count))
        });
        Ok(())
    }

    fn confirm_replacement(&mut self, ctx: &egui::Context, editor: &Editor) {
        let Some(target) = &self.replacement else { return };
        let modal = egui::Modal::new(egui::Id::new("replace_shared_tab")).show(ctx, |ui| {
            ui.set_width(360.);
            ui.heading(format!("Replace shared tab “{}”?", target.name));
            ui.label(format!(
                "Replace the server copy with {} for everyone in this room?",
                target.source
            ));
            ui.label(format!("Server: {}", self.address));
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "This cannot be undone. Save a local copy of the old map first if you need it.",
            );
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    Some(false)
                } else if ui.button("Replace shared tab").clicked() {
                    Some(true)
                } else {
                    None
                }
            })
            .inner
        });
        if modal.should_close() || modal.inner == Some(false) {
            self.replacement = None;
        } else if modal.inner == Some(true) {
            if let Some(target) = self.replacement.take() {
                if let Err(error) = self.replace(ctx, editor, target) {
                    self.error = error;
                }
            }
        }
    }

    fn start(&mut self, ctx: &egui::Context, editor: &Editor, name: String, share: bool) -> Result<(), String> {
        if !valid_tab(&name) {
            return Err("Use 1–32 letters, digits, hyphens or underscores".into());
        }
        if self.sessions.iter().any(|s| s.connection.name == name) {
            return Err("This shared tab is already open".into());
        }
        if self.sessions.len() >= MAX_TABS {
            return Err("Close another shared tab first".into());
        }
        let mut connection = self.server.clone().ok_or("Connect to a server first")?;
        connection.name = name;
        let mut session = Session {
            cameras: cameras::Cameras::new(connection.clone(), ctx.clone())?,
            agents: Default::default(),
            connection,
            error: String::new(),
            tab: editor.active_tab_id(),
            document: 0,
            changes: 0,
            revision: "0".into(),
            next: Instant::now(),
            pending: None,
            retry: false,
            baseline: None,
            bundle: None,
        };
        let upload = if share {
            Some(SharedMap::from_document(
                editor.document.as_ref().ok_or("Open a map first")?,
                true,
            ))
        } else {
            None
        };
        session.request(ctx, upload, 0, Vec::new());
        self.error.clear();
        self.sessions.push(session);
        Ok(())
    }

    pub(super) fn indicator(&mut self, ui: &mut egui::Ui) {
        if self.server.is_some() {
            let count = self.sessions.len();
            let paused = self.sessions.iter().filter(|s| !s.error.is_empty()).count();
            let label = if paused > 0 {
                format!("Multiplayer · {paused} paused")
            } else {
                format!("Multiplayer · {count}")
            };
            if ui.button(label).clicked() {
                self.open = true;
            }
        }
    }

    fn update(&mut self, ctx: &egui::Context, editor: &mut Editor, moving: bool) {
        if let Some(receiver) = &self.listing {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => Some(Err("Connection interrupted".into())),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                self.listing = None;
                match result {
                    Ok(ServerEvent::Checked(target)) => {
                        if let Err(error) = target.source_map(editor) {
                            self.error = error;
                        } else if target.revision == "0" {
                            if let Err(error) = self.start(ctx, editor, target.name, true) {
                                self.error = error;
                            }
                        } else {
                            self.open = true;
                            self.replacement = Some(target);
                        }
                    }
                    Ok(ServerEvent::Attached(name, count)) => {
                        editor.message = format!("Shared {count} instance files on {name}");
                        if let Some(session) = self.sessions.iter_mut().find(|s| s.connection.name == name) {
                            session.next = Instant::now();
                        }
                    }
                    Ok(ServerEvent::Replaced(name)) => {
                        self.new_name.clear();
                        editor.message = format!("Replaced shared tab {name}");
                        if let Some(session) = self.sessions.iter_mut().find(|s| s.connection.name == name) {
                            session.next = Instant::now();
                        } else if let Err(error) = self.start(ctx, editor, name, false) {
                            self.error = format!("Replaced the map. {error}");
                        }
                    }
                    Ok(ServerEvent::Forgotten) => self.history = recent::History::default(),
                    Ok(ServerEvent::Connected {
                        connection,
                        names,
                        warning,
                    }) => {
                        if self.server.is_none() {
                            self.address = connection.endpoint.trim_end_matches(ROUTE).to_owned();
                            self.key = connection.key.clone();
                            self.saved = self.history.remember && warning.is_none();
                            if self.saved {
                                self.history = recent::History::default();
                                self.previous_tabs = self
                                    .history
                                    .entries
                                    .iter()
                                    .find(|e| e.address == self.address)
                                    .map(|e| e.tabs.iter().filter(|n| names.contains(n)).cloned().collect())
                                    .unwrap_or_default();
                            }
                            if let Some(warning) = warning {
                                self.error = warning;
                            }
                        }
                        self.server = Some(connection);
                        self.names = names;
                        if self.names.is_empty() && self.new_name.is_empty() {
                            self.new_name = MAIN.into();
                        }
                    }
                    Err(error) => self.error = error,
                }
            }
        }
        let count = self.sessions.len();
        self.sessions
            .retain(|s| s.document == 0 || editor.tab_document(s.tab).is_some_and(|doc| doc.serial() == s.document));
        let mut changed = self.sessions.len() != count;
        editor.agent_overlay_tab = None;
        for session in &mut self.sessions {
            if !session.error.is_empty() {
                continue;
            }
            let active = session.document != 0 && session.tab == editor.active_tab_id();
            session.cameras.tick(ctx, editor, &self.nickname, active, moving);
            if session.document != 0 && session.tick_agent(ctx, editor) && active {
                editor.agent_overlay_tab = Some(session.tab);
            }
            let joining = session.document == 0;
            if let Err(error) = session.tick(ctx, editor) {
                session.error = error;
                self.open = true;
            } else if joining && session.document != 0 {
                changed = true;
                let name = &session.connection.name;
                if !self.names.contains(name) {
                    self.names.push(name.clone());
                    self.names.sort();
                }
                if self.new_name.trim().eq_ignore_ascii_case(name) {
                    self.new_name.clear();
                }
            }
        }
        self.sessions.retain(|s| {
            if s.document == 0 && !s.error.is_empty() {
                self.error = format!("{} · {}", s.connection.name, s.error);
                false
            } else {
                true
            }
        });
        if changed {
            self.remember_tabs();
        }
    }

    fn browser(&mut self, ui: &mut egui::Ui, editor: &mut Editor) {
        if self.host.is_some() {
            ui.label(format!("Hosting on LAN · http://<your LAN IPv4>:{}", self.port));
        } else {
            ui.label(&self.address);
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Copy room key").clicked() {
                ui.ctx().copy_text(self.key.clone());
            }
            if ui
                .add_enabled(self.listing.is_none(), egui::Button::new("Refresh tabs"))
                .clicked()
            {
                if let Err(error) = self.refresh(ui.ctx(), false) {
                    self.error = error;
                }
            }
        });
        ui.separator();
        if !self.previous_tabs.is_empty() && self.sessions.is_empty() {
            if ui
                .button(format!("Reopen previous tabs ({})", self.previous_tabs.len()))
                .on_hover_text(self.previous_tabs.join(", "))
                .clicked()
            {
                for name in std::mem::take(&mut self.previous_tabs) {
                    if let Err(error) = self.start(ui.ctx(), editor, name, false) {
                        self.error = error;
                    }
                }
            }
        }
        ui.strong("Shared tabs");
        let mut join = None;
        let mut leave = None;
        let mut replace = None;
        let can_share = self.listing.is_none() && editor.document.is_some();
        let mut replace_button = |ui: &mut egui::Ui, name: &String| {
            if ui.add_enabled(can_share, egui::Button::new("Replace...").small())
                .on_hover_text("Replace this shared map with a copy of the active map")
                .clicked()
            {
                replace = Some(name.clone());
            }
        };
        let mut names = self.names.clone();
        for session in &self.sessions {
            if !names.contains(&session.connection.name) {
                names.push(session.connection.name.clone());
            }
        }
        if names.is_empty() {
            ui.weak("No maps shared yet. Share the active map below.");
        }
        egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
            for name in names {
                ui.push_id(&name, |ui| {
                    let Some(session) = self.sessions.iter_mut().find(|s| s.connection.name == name) else {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Join").clicked() {
                                join = Some(name.clone());
                            }
                            ui.label(&name);
                            replace_button(ui, &name);
                        });
                        return;
                    };
                    if session.document == 0 {
                        ui.horizontal_wrapped(|ui| {
                            ui.spinner();
                            ui.label(format!("Opening {name}…"));
                        });
                        return;
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .selectable_label(session.tab == editor.active_tab_id(), &name)
                            .clicked()
                        {
                            if let Some(index) = editor.tabs().iter().position(|tab| tab.id == session.tab) {
                                let _ = editor.switch_tab(index);
                            }
                        }
                        if session.error.is_empty() {
                            ui.weak(if session.tab == editor.active_tab_id() {
                                "Active"
                            } else {
                                "Open"
                            });
                        } else if ui.button("Rejoin in new tab").clicked() {
                            session.error.clear();
                            session.document = 0;
                            session.revision = "0".into();
                            session.request(ui.ctx(), None, 0, Vec::new());
                        }
                        if session.tab != editor.active_tab_id() {
                            replace_button(ui, &name);
                        }
                        if ui
                            .small_button("Leave")
                            .on_hover_text("Stop syncing this tab and keep its local copy")
                            .clicked()
                        {
                            leave = Some(name.clone());
                        }
                    });
                    if !session.error.is_empty() {
                        ui.colored_label(ui.visuals().warn_fg_color, &session.error);
                    }
                });
            }
        });
        if let Some(name) = leave {
            self.sessions.retain(|s| s.connection.name != name);
            self.remember_tabs();
        }
        if let Some(name) = join {
            if let Err(error) = self.start(ui.ctx(), editor, name, false) {
                self.error = error;
            }
        }
        ui.separator();
        ui.label("Share a copy of the active map");
        if let Some(doc) = &editor.document {
            if let Some(link) = &doc.shared_child {
                ui.label(&link.name);
                ui.weak(match self.badge(editor.active_tab_id(), Some(link.parent)) {
                    Some((_, true)) => "Sync paused. Save a local copy before rejoining.",
                    Some(_) if link.synced != doc.history.changes() => "Syncing instance edits…",
                    Some(_) => "Instance synced. Keep the parent tab open.",
                    None => "Parent disconnected. This is a local copy.",
                });
            } else if let Some(bundle) = &doc.bundle {
                ui.weak(format!(
                    "{} linked VMFs included. Use Edit Instance to sync changes live.",
                    bundle.len()
                ));
            } else if doc.vmf.entities().any(mallet_vmf::instance::is_instance) {
                ui.weak("Sharing includes linked VMFs saved under the map folder. Save child maps first.");
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.new_name)
                    .hint_text("New tab name")
                    .char_limit(32)
                    .desired_width((ui.available_width() - 126.).max(95.)),
            );
            let taken = self
                .names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(self.new_name.trim()));
            let label = if taken { "Replace tab..." } else { "Share as new tab" };
            if ui
                .add_enabled(self.listing.is_none(), egui::Button::new(label))
                .clicked()
            {
                replace = Some(self.new_name.trim().to_ascii_lowercase());
            }
        });
        if let Some(name) = replace {
            if let Err(error) = self.share(ui.ctx(), editor, name) {
                self.error = error;
            }
        }
        ui.weak("1–32 letters, digits, hyphens or underscores. Names are lowercase.");
        if self.for_tab(editor.active_tab_id()).is_some()
            && editor
                .document
                .as_ref()
                .is_some_and(|doc| doc.vmf.entities().any(mallet_vmf::instance::is_instance))
        {
            ui.separator();
            ui.strong("Shared instances");
            ui.weak("Edit Instance syncs automatically. Sharing from disk replaces linked files for everyone, including live edits.");
            if ui
                .add_enabled(self.listing.is_none(), egui::Button::new("Share linked VMFs..."))
                .clicked()
            {
                if let Err(error) = self.attach_instances(ui.ctx(), editor) {
                    self.error = error;
                }
            }
        }
        if let Some(session) = self.for_tab(editor.active_tab_id()) {
            ui.separator();
            session.cameras.list(ui);
        }
        ui.separator();
        if ui
            .button(if self.host.is_some() {
                "Stop LAN server for everyone"
            } else {
                "Disconnect all tabs"
            })
            .clicked()
        {
            self.remember_tabs();
            self.saved = false;
            self.previous_tabs.clear();
            self.sessions.clear();
            self.names.clear();
            self.listing = None;
            self.replacement = None;
            self.server = None;
            self.host = None;
            self.key.clear();
            self.error.clear();
            self.new_name.clear();
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, editor: &mut Editor, moving: bool) {
        self.update(ctx, editor, moving);
        if self.color_dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.color_dirty = false;
            editor.save_config();
        }
        if !self.open && self.replacement.is_none() {
            return;
        }
        let mut open = true;
        let pane = DockPane::Multiplayer;
        let right = PanePlace::Docked(DockSide::Right);
        super::dialogs::show(
            ctx,
            pane,
            "Multiplayer",
            Some(&mut open),
            |window| window.default_width(410.).min_width(245.).resizable(true).vscroll(true),
            |ui| {
                let docked = editor.config.interface.docks.place_of(pane) == right;
                if ui.small_button(if docked { "Undock" } else { "Dock right" }).clicked() {
                    let place = if docked { PanePlace::Floating } else { right };
                    if super::docks::put_pane(editor, pane, place) {
                        editor.save_config();
                        ctx.request_repaint();
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label("Nickname");
                    let nickname = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.nickname)
                                .hint_text("Guest")
                                .desired_width(ui.available_width())
                                .char_limit(mallet_session::presence::NAME_LIMIT),
                        )
                        .on_hover_text("Up to 24 letters, numbers, spaces, dots, underscores or hyphens");
                    self.nickname.retain(|c| c.is_alphanumeric() || " _-.".contains(c));
                    if nickname.lost_focus() {
                        self.remember_tabs();
                    }
                });
                let current = self.camera_color(editor).map(|c| [c.r(), c.g(), c.b()]);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Your color");
                    if guest_color_picker(ui, &mut editor.config.guest_color, current) {
                        self.color_dirty = true;
                        ctx.request_repaint();
                    }
                });
                if !self.error.is_empty() {
                    ui.colored_label(ui.visuals().warn_fg_color, &self.error);
                }
                if self.server.is_some() {
                    self.browser(ui, editor);
                    return;
                }
                if self.listing.is_some() {
                    ui.spinner();
                    ui.label("Connecting…");
                    return;
                }
                self.recent_sessions(ui);
                if self.listing.is_some() {
                    return;
                }
                ui.label("Anyone with the room key can read and edit all shared tabs.");
                ui.separator();
                ui.heading("Connect to a server");
                ui.add(
                    egui::TextEdit::singleline(&mut self.address)
                        .hint_text("https://maps.example.org")
                        .desired_width(f32::INFINITY),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.key)
                        .password(true)
                        .hint_text("Room key")
                        .desired_width(f32::INFINITY),
                );
                ui.checkbox(&mut self.history.remember, "Remember this session")
                    .on_hover_text("Save the room key in the system key store after a successful connection.");
                if ui.button("Connect").clicked() {
                    if let Err(error) = self.refresh(ctx, false) {
                        self.error = error;
                    }
                }
                ui.separator();
                ui.heading("Host on LAN");
                ui.label("Unencrypted. Use only on a trusted private network.");
                if self.port.is_empty() {
                    self.port = "28470".into();
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label("TCP port");
                    ui.add(egui::TextEdit::singleline(&mut self.port).desired_width(65.0));
                    if ui.button("Host active map").clicked() {
                        if let Err(error) = self.host_lan(ctx, editor) {
                            self.error = error;
                        }
                    }
                });
            },
        );
        self.open = open;
        self.confirm_replacement(ctx, editor);
    }
}

pub(super) fn guest_color_picker(
    ui: &mut egui::Ui,
    choice: &mut Option<[u8; 3]>,
    current: Option<[u8; 3]>,
) -> bool {
    let before = *choice;
    let mut rgb = before.or(current).unwrap_or([77, 225, 255]);
    if ui.color_edit_button_srgb(&mut rgb).on_hover_text("Choose a guest color").changed() {
        *choice = Some(rgb);
    }
    if ui.selectable_label(choice.is_none(), "Auto").on_hover_text("Use the assigned guest color").clicked() {
        *choice = None;
    }
    before != *choice
}
