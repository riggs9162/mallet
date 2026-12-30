//! One shared map per server. Every upload names the revision its edits started from.
mod cameras;

use std::io::Read;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;
use mallet_session::{Host, LIMIT, ROUTE};
use mallet_vmf::Vmf;
use url::{Host as UrlHost, Url};

use crate::editor::Editor;

#[derive(Clone)]
struct Connection {
    agent: ureq::Agent,
    endpoint: String,
    key: String,
}

struct Reply {
    revision: String,
    map: Option<Vmf>,
}

impl Connection {
    fn new(address: &str, key: &str) -> Result<Self, String> {
        let mut url = Url::parse(address.trim()).map_err(|_| "Enter a full server URL")?;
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
            key: key.to_owned(),
        })
    }

    fn exchange(&self, base: &str, upload: Option<Vmf>) -> Result<Reply, String> {
        let request = self
            .agent
            .request(if upload.is_some() { "PUT" } else { "GET" }, &self.endpoint)
            .set("Authorization", &format!("Bearer {}", self.key))
            .set("X-Mallet-Revision", base);
        let response = if let Some(map) = &upload {
            let text = map.to_text();
            if text.len() > LIMIT {
                return Err("Map exceeds the 16 MiB VMF limit".into());
            }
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
                return Err("Room already has a map. Join it instead.".into())
            }
            Err(ureq::Error::Status(409, _)) => return Err("Another edit arrived first. Your copy is safe.".into()),
            Err(ureq::Error::Status(413, _)) => return Err("Map exceeds the server upload limit".into()),
            Err(ureq::Error::Status(507, _)) => {
                return Err("Server save failed. Save locally and check server storage.".into())
            }
            Err(ureq::Error::Status(400, _)) => return Err("Server rejected the map".into()),
            Err(ureq::Error::Transport(e)) => return Err(format!("Connection failed: {}", e.kind())),
            _ => return Err("Unexpected server response. Check the address and proxy.".into()),
        };
        let revision = response
            .header("X-Mallet-Revision")
            .ok_or("Missing server revision")?
            .to_owned();
        if revision == "0" {
            return Err("Room empty. Share a map first.".into());
        }
        if revision.len() != 32 || !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Invalid server revision".into());
        }
        let map = if upload.is_some() {
            if base == "0" {
                upload
            } else {
                None
            }
        } else if response.status() == 204 && revision == base {
            None
        } else {
            let mut bytes = Vec::new();
            response
                .into_reader()
                .take(LIMIT as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "Map download failed")?;
            Some(mallet_session::decode(&bytes)?)
        };
        Ok(Reply { revision, map })
    }
}

struct Pending {
    result: Receiver<Result<Reply, String>>,
    changes: u64,
}

struct Session {
    cameras: cameras::Cameras,
    connection: Connection,
    host: Option<Host>,
    tab: u64,
    document: u64,
    changes: u64,
    revision: String,
    next: Instant,
    pending: Option<Pending>,
}

impl Session {
    fn request(&mut self, ctx: &egui::Context, upload: Option<Vmf>, changes: u64) {
        let (sender, result) = mpsc::channel();
        let connection = self.connection.clone();
        let base = self.revision.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(connection.exchange(&base, upload));
            ctx.request_repaint();
        });
        self.pending = Some(Pending { result, changes });
    }

    fn tick(&mut self, ctx: &egui::Context, editor: &mut Editor) -> Result<(), String> {
        if self.tab != editor.active_tab_id() && self.document != 0 {
            if !editor.tabs().iter().any(|tab| tab.id == self.tab) {
                return Err("Shared tab closed".into());
            }
            return Ok(());
        }
        let dragging = ctx.input(|i| i.pointer.any_down()) && !editor.camera.mouse_look();
        let doc = editor.document.as_ref().ok_or("No active map")?;
        if self.document != 0 && doc.serial() != self.document {
            return Err("Shared document was replaced".into());
        }
        let changes = doc.history.changes();
        if let Some(pending) = &self.pending {
            if dragging || ctx.wants_keyboard_input() {
                return Ok(());
            }
            let reply = match pending.result.try_recv() {
                Ok(reply) => reply?,
                Err(TryRecvError::Empty) => return Ok(()),
                Err(_) => return Err("Transfer interrupted".into()),
            };
            self.changes = pending.changes;
            if let Some(map) = reply.map {
                if self.document == 0 {
                    editor.open_shared(map);
                } else if changes == self.changes {
                    editor.receive_shared(map);
                } else {
                    return Err("Edits overlapped. Your local copy is safe.".into());
                }
                let doc = editor.document.as_ref().unwrap();
                self.document = doc.serial();
                self.tab = editor.active_tab_id();
                self.changes = doc.history.changes();
            }
            self.revision = reply.revision;
            self.pending = None;
            self.next = Instant::now() + Duration::from_millis(750);
            ctx.request_repaint();
        } else if !dragging && changes != self.changes {
            self.request(ctx, Some(doc.vmf.clone()), changes);
        } else if !dragging
            && !ctx.wants_keyboard_input()
            && (self.cameras.changed_since(&self.revision) || Instant::now() >= self.next)
        {
            self.request(ctx, None, changes);
        }
        if self.pending.is_none() && !dragging && !ctx.wants_keyboard_input() {
            ctx.request_repaint_after(self.next.saturating_duration_since(Instant::now()));
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Multiplayer {
    pub open: bool,
    nickname: String,
    address: String,
    key: String,
    port: String,
    error: String,
    session: Option<Session>,
}

impl Multiplayer {
    fn start(&mut self, ctx: &egui::Context, editor: &Editor, lan: bool, share: bool) -> Result<(), String> {
        let host = if lan {
            let port = self.port.parse::<u16>().map_err(|_| "Enter a port from 1 to 65535")?;
            let key = mallet_session::random_key()?;
            let host = mallet_session::host(port, &key)?;
            self.address = format!("http://127.0.0.1:{port}");
            self.key = key;
            Some(host)
        } else {
            None
        };
        let connection = Connection::new(&self.address, &self.key)?;
        let mut session = Session {
            cameras: cameras::Cameras::new(connection.clone(), ctx.clone())?,
            connection,
            host,
            tab: editor.active_tab_id(),
            document: 0,
            changes: 0,
            revision: "0".into(),
            next: Instant::now(),
            pending: None,
        };
        let upload = if share {
            Some(editor.document.as_ref().ok_or("Open a map first")?.vmf.clone())
        } else {
            None
        };
        session.request(ctx, upload, 0);
        self.error.clear();
        self.session = Some(session);
        Ok(())
    }

    pub(super) fn indicator(&mut self, ui: &mut egui::Ui) {
        if let Some(session) = &self.session {
            let label = if !self.error.is_empty() {
                "Sync paused"
            } else if session.pending.is_some() {
                "Syncing…"
            } else {
                "Multiplayer"
            };
            if ui.button(label).clicked() {
                self.open = true;
            }
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, editor: &mut Editor, moving: bool) {
        if let Some(session) = &mut self.session {
            let active = self.error.is_empty()
                && session.tab == editor.active_tab_id()
                && editor
                    .document
                    .as_ref()
                    .is_some_and(|doc| doc.serial() == session.document);
            session.cameras.tick(ctx, editor, &self.nickname, active, moving);
        }
        if let Some(session) = &mut self.session {
            if self.error.is_empty() {
                if let Err(error) = session.tick(ctx, editor) {
                    self.error = error;
                    self.open = true;
                    if session.document == 0 && session.host.is_none() {
                        self.session = None;
                    }
                }
            }
        }
        if !self.open {
            return;
        }
        let mut open = true;
        egui::Window::new("Multiplayer").open(&mut open).resizable(false).show(ctx, |ui| {
            ui.set_width(390.0);
            ui.horizontal(|ui| {
                ui.label("Nickname");
                ui.add(egui::TextEdit::singleline(&mut self.nickname)
                    .hint_text("Guest")
                    .char_limit(mallet_session::presence::NAME_LIMIT))
                    .on_hover_text("Up to 24 letters, numbers, spaces, dots, underscores or hyphens");
                self.nickname.retain(|c| c.is_alphanumeric() || " _-.".contains(c));
            });
            if !self.error.is_empty() {
                ui.colored_label(ui.visuals().warn_fg_color, &self.error);
            }
            if let Some(session) = &mut self.session {
                if session.host.is_some() {
                    ui.label(format!("Hosting on LAN • TCP {}", self.port));
                    ui.label(format!("Share http://<your LAN IPv4>:{} and the room key.", self.port));
                } else {
                    ui.label(&self.address);
                }
                if ui.button("Copy room key").clicked() { ctx.copy_text(self.key.clone()); }
                ui.separator();
                if !self.error.is_empty() {
                    ui.label("Rejoin in a new tab to keep both versions. Copy local edits across manually.");
                    if ui.button("Rejoin in new tab").clicked() {
                        self.error.clear();
                        session.document = 0;
                        session.revision = "0".into();
                        session.request(ctx, None, 0);
                    }
                } else if session.document == 0 {
                    ui.label("Connecting…");
                } else if session.tab != editor.active_tab_id() {
                    if ui.button("Return to shared tab to resume sync").clicked() {
                        if let Some(index) = editor.tabs().iter().position(|tab| tab.id == session.tab) {
                            let _ = editor.switch_tab(index);
                        }
                    }
                } else {
                    ui.label("Sharing this tab. Save locally to keep a copy.");
                    ui.label("Incoming revisions reset undo history.");
                }
                session.cameras.list(ui);
                if ui.button(if session.host.is_some() { "Stop LAN server" } else { "Disconnect" }).clicked() {
                    self.session = None;
                    self.error.clear();
                    self.key.clear();
                }
                return;
            }
            ui.label("Share with trusted editors only. Changes sync automatically in a new tab. Overlapping edits pause sync.");
            ui.separator();
            ui.heading("Connect to a server");
            ui.add(egui::TextEdit::singleline(&mut self.address).hint_text("https://maps.example.org").desired_width(f32::INFINITY));
            ui.add(egui::TextEdit::singleline(&mut self.key).password(true).hint_text("Room key").desired_width(f32::INFINITY));
            ui.horizontal(|ui| {
                for (title, share) in [("Join map", false), ("Share active map to empty server", true)] {
                    if ui.button(title).clicked() {
                        if let Err(error) = self.start(ctx, editor, false, share) { self.error = error; }
                    }
                }
            });
            ui.separator();
            ui.heading("Host on LAN");
            ui.label("Unencrypted. Use only on a trusted private network.");
            if self.port.is_empty() { self.port = "28470".into(); }
            ui.horizontal(|ui| {
                ui.label("TCP port");
                ui.add(egui::TextEdit::singleline(&mut self.port).desired_width(65.0));
                if ui.button("Host active map").clicked() {
                    if let Err(error) = self.start(ctx, editor, true, true) { self.error = error; }
                }
            });
        });
        self.open = open;
    }
}
