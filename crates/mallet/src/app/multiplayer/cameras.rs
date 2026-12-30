use std::io::Read;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke};
use glam::DVec3;
use mallet_session::presence::{Camera, Roster, Update, EXPIRY, ROUTE, SLOTS};

use super::{Connection, Multiplayer};
use crate::editor::Editor;

const COLORS: [u32; SLOTS] = [
    0x4de1ff, 0xffaa48, 0x91ed62, 0xff78c9, 0xb69aff, 0xff6767, 0x3ee6ab, 0xffe259, 0x80aaff, 0xf3a58e, 0xc3ee45,
    0xd895ff, 0x61ffdc, 0xf58fa6, 0xffda96, 0xcbdeff,
];

fn color(id: usize) -> Color32 {
    let [_, r, g, b] = COLORS[id].to_be_bytes();
    Color32::from_rgb(r, g, b)
}

fn label(id: usize, camera: &Camera) -> String {
    let name = camera.name.trim();
    format!("{} · {}", if name.is_empty() { "Guest" } else { name }, id + 1)
}

fn exchange(connection: &Connection, update: &Update) -> Option<(String, Roster)> {
    let endpoint = connection.endpoint.strip_suffix(mallet_session::ROUTE)?;
    let result = connection
        .agent
        .put(&format!("{endpoint}{ROUTE}"))
        .timeout(Duration::from_secs(3))
        .set("Authorization", &format!("Bearer {}", connection.key))
        .set("Content-Type", "application/json")
        .send_bytes(&serde_json::to_vec(update).ok()?)
        .ok()?;
    if result.status() != 200 {
        return None;
    }
    let revision = result.header("X-Mallet-Revision")?.to_owned();
    if revision.len() != 32 || !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = Vec::new();
    result.into_reader().take(16385).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 16384 {
        return None;
    }
    let roster: Roster = serde_json::from_slice(&bytes).ok()?;
    let mut seen = [false; SLOTS];
    for (id, camera) in &roster.cameras {
        if *id >= SLOTS || seen[*id] || !camera.valid() {
            return None;
        }
        seen[*id] = true;
    }
    (roster.me < SLOTS && seen[roster.me]).then_some((revision, roster))
}

pub(super) struct Cameras {
    send: SyncSender<Camera>,
    receive: Receiver<Option<(String, Roster)>>,
    revision: Option<String>,
    roster: Option<Roster>,
    next: Instant,
    last: Instant,
    waiting: bool,
    unavailable: bool,
}

impl Cameras {
    pub fn new(connection: Connection, ctx: egui::Context) -> Result<Self, String> {
        let token = mallet_session::random_key()?;
        let (send, input) = mpsc::sync_channel(1);
        let (output, receive) = mpsc::channel();
        std::thread::Builder::new()
            .name("Mallet cameras".into())
            .spawn(move || {
                while let Ok(camera) = input.recv() {
                    let update = Update {
                        token: token.clone(),
                        camera,
                    };
                    if output.send(exchange(&connection, &update)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .map_err(|e| e.to_string())?;
        let now = Instant::now();
        Ok(Self {
            send,
            receive,
            revision: None,
            roster: None,
            next: now,
            last: now,
            waiting: false,
            unavailable: false,
        })
    }

    pub fn changed_since(&mut self, revision: &str) -> bool {
        self.revision.take().is_some_and(|latest| latest != revision)
    }

    pub fn tick(&mut self, ctx: &egui::Context, editor: &Editor, name: &str, active: bool, moving: bool) {
        let now = Instant::now();
        if let Ok(result) = self.receive.try_recv() {
            self.waiting = false;
            self.unavailable = result.is_none();
            if let Some((revision, roster)) = result {
                self.revision = Some(revision);
                self.roster = Some(roster);
                self.last = now;
            } else {
                self.next = now + Duration::from_secs(5);
            }
        }
        if self.last.elapsed() >= EXPIRY {
            self.roster = None;
        }
        if !active {
            return;
        }
        if !self.waiting && now >= self.next {
            let preview = if moving || editor.overlay.transform.is_some() || editor.overlay.block.is_some() {
                editor.handle_box().map(|b| [b.min.to_array(), b.max.to_array()])
            } else {
                None
            };
            let camera = Camera {
                preview,
                name: name.trim().to_owned(),
                position: editor.camera.position.to_array(),
                forward: editor.camera.forward().to_array(),
            };
            self.waiting = self.send.try_send(camera).is_ok();
            self.next = now + Duration::from_millis(125);
        }
        if !self.waiting {
            ctx.request_repaint_after(self.next.saturating_duration_since(now));
        }
    }

    pub fn list(&self, ui: &mut egui::Ui) {
        if self.unavailable {
            ui.weak("Camera updates unavailable. Retrying…");
        }
        if let Some(roster) = &self.roster {
            ui.label(format!("Editors online ({})", roster.cameras.len()));
            for (id, camera) in &roster.cameras {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(12., 12.), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 5., color(*id));
                    ui.label(label(*id, camera));
                    if *id == roster.me {
                        ui.weak("(you)");
                    }
                });
            }
        }
    }
}

impl Multiplayer {
    pub(crate) fn draw_cameras(
        &self,
        painter: &Painter,
        rect: Rect,
        editor: &Editor,
        project: impl Fn(DVec3) -> Option<Pos2>,
    ) {
        let Some(session) = &self.session else { return };
        if session.tab != editor.active_tab_id()
            || !self.error.is_empty()
            || !editor
                .document
                .as_ref()
                .is_some_and(|doc| doc.serial() == session.document)
        {
            return;
        }
        let Some(roster) = &session.cameras.roster else { return };
        let mut occupied = Vec::<Rect>::new();
        for (id, camera) in &roster.cameras {
            if *id == roster.me {
                continue;
            }
            let tint = color(*id);
            if let Some([min, max]) = camera.preview {
                let bounds = mallet_vmf::geometry::Bounds {
                    min: min.into(),
                    max: max.into(),
                };
                for [a, b] in crate::scene::box_edges(&bounds) {
                    if let (Some(a), Some(b)) = (project(a), project(b)) {
                        painter.line_segment([a, b], Stroke::new(1.5_f32, tint));
                    }
                }
            }
            let world = DVec3::from_array(camera.position);
            let Some(eye) = project(world).filter(|p| rect.contains(*p)) else {
                continue;
            };
            let dark = Color32::from_black_alpha(220);
            if let Some(aim) = project(world + DVec3::from_array(camera.forward) * 32.) {
                let delta = aim - eye;
                if delta.length_sq() > 0.01 {
                    let arrow = delta.normalized() * 22.;
                    painter.arrow(eye, arrow, Stroke::new(4.0_f32, dark));
                    painter.arrow(eye, arrow, Stroke::new(2.0_f32, tint));
                }
            }
            painter.circle(eye, 5., tint, Stroke::new(1.5_f32, dark));
            let text = painter.layout_no_wrap(label(*id, camera), egui::FontId::proportional(13.), tint);
            let size = text.size() + egui::vec2(12., 6.);
            let mut badge = Rect::from_min_size(eye + egui::vec2(9., -size.y - 7.), size);
            if badge.right() > rect.right() {
                badge = badge.translate(egui::vec2(-size.x - 18., 0.));
            }
            for offset in 0..=SLOTS {
                let shift = (offset as f32) * (size.y + 2.);
                let candidate = badge.translate(egui::vec2(0., if eye.y < rect.center().y { shift } else { -shift }));
                if rect.contains_rect(candidate) && !occupied.iter().any(|r| r.intersects(candidate)) {
                    badge = candidate;
                    break;
                }
            }
            occupied.push(badge);
            let anchor = badge.clamp(eye);
            painter.line_segment([eye, anchor], Stroke::new(1.0_f32, tint));
            painter.rect_filled(badge, 4., dark);
            painter.galley(badge.min + egui::vec2(6., 3.), text, tint);
        }
    }
}
