use std::io::Read;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke};
use glam::DVec3;
use mallet_session::presence::{Camera, Roster, Update, COLOR_HEADER, EXPIRY, ROUTE, SLOTS};

use super::{Connection, Multiplayer};
use crate::editor::Editor;
use crate::view3d::Camera3D;

const COLORS: [u32; SLOTS] = [
    0x4de1ff, 0xffaa48, 0x91ed62, 0xff78c9, 0xb69aff, 0xff6767, 0x3ee6ab, 0xffe259, 0x80aaff, 0xf3a58e, 0xc3ee45,
    0xd895ff, 0x61ffdc, 0xf58fa6, 0xffda96, 0xcbdeff,
];

fn color(id: usize, camera: &Camera) -> Color32 {
    if let Some([r, g, b]) = camera.color {
        return Color32::from_rgb(r, g, b);
    }
    let [_, r, g, b] = COLORS[id].to_be_bytes();
    Color32::from_rgb(r, g, b)
}

fn label(id: usize, camera: &Camera) -> String {
    let name = camera.name.trim();
    format!("{} · {}", if name.is_empty() { "Guest" } else { name }, id + 1)
}

fn exchange(connection: &Connection, mut update: Update, legacy: &mut bool) -> Option<(String, Roster)> {
    let endpoint = connection.url(ROUTE);
    let tint = match update.camera.color.take() {
        Some([r, g, b]) => format!("{r:02x}{g:02x}{b:02x}"),
        None => "auto".into(),
    };
    let send = |update: &Update| {
        connection
            .agent
            .put(&endpoint)
            .timeout(Duration::from_secs(3))
            .set("Authorization", &format!("Bearer {}", connection.key))
            .set(COLOR_HEADER, &tint)
            .set("Content-Type", "application/json")
            .send_bytes(&serde_json::to_vec(update).expect("camera update is serializable"))
    };
    if *legacy {
        update.camera.lens = None;
    }
    let result = match send(&update) {
        Err(ureq::Error::Status(400, _)) if update.camera.lens.is_some() => {
            update.camera.lens = None;
            let response = send(&update).ok()?;
            *legacy = true;
            response
        }
        other => other.ok()?,
    };
    if result.status() != 200 || !connection.matches_tab(&result) {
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

fn snapshot(view: &Camera3D, name: &str, color: Option<[u8; 3]>) -> Camera {
    Camera {
        color,
        preview: None,
        name: name.trim().to_owned(),
        position: view.position.to_array(),
        forward: view.forward().to_array(),
        lens: Some([view.fov.clamp(1.0, 179.0), view.aspect.clamp(0.1, 10.0)]),
    }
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
                let mut legacy = false;
                while let Ok(camera) = input.recv() {
                    let update = Update {
                        token: token.clone(),
                        camera,
                    };
                    if output.send(exchange(&connection, update, &mut legacy)).is_err() {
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
        self.poll(ctx, active, Duration::from_millis(125), || {
            let mut camera = snapshot(&editor.camera, name, editor.config.guest_color);
            if moving || editor.overlay.transform.is_some() || editor.overlay.block.is_some() {
                camera.preview = editor.handle_box().map(|b| [b.min.to_array(), b.max.to_array()]);
            }
            camera
        });
    }

    pub fn tick_agent(
        &mut self,
        ctx: &egui::Context,
        view: &Camera3D,
        name: &str,
        options: &crate::config::AgentOptions,
    ) {
        self.poll(ctx, true, Duration::from_millis(350), || {
            let mut camera = snapshot(view, name, options.guest_color);
            camera.name.retain(|c| c.is_alphanumeric() || " _-.".contains(c));
            camera.name = camera.name.chars().take(mallet_session::presence::NAME_LIMIT).collect();
            if camera.name.trim().is_empty() {
                camera.name = "MCP".into();
            }
            camera
        });
    }

    pub fn expired(&self) -> bool {
        self.last.elapsed() >= EXPIRY
    }

    pub fn sees(&self, other: &Self) -> bool {
        self.roster
            .as_ref()
            .zip(other.roster.as_ref())
            .is_some_and(|(mine, guest)| mine.cameras.iter().any(|(id, _)| *id == guest.me))
    }

    fn poll(&mut self, ctx: &egui::Context, active: bool, interval: Duration, camera: impl FnOnce() -> Camera) {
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
        if self.expired() {
            self.roster = None;
        }
        if !active {
            return;
        }
        if !self.waiting && now >= self.next {
            self.waiting = self.send.try_send(camera()).is_ok();
            self.next = now + interval;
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
                    ui.painter().circle_filled(rect.center(), 5., color(*id, camera));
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
    fn roster(&self, editor: &Editor) -> Option<&Roster> {
        let session = self.for_tab(editor.active_tab_id())?;
        if !session.error.is_empty() || editor.document.as_ref()?.serial() != session.document {
            return None;
        }
        session.cameras.roster.as_ref()
    }

    pub(crate) fn camera_color(&self, editor: &Editor) -> Option<Color32> {
        let roster = self.roster(editor)?;
        let (_, camera) = roster.cameras.iter().find(|(id, _)| *id == roster.me)?;
        Some(color(roster.me, camera))
    }

    pub(crate) fn draw_cameras(
        &self,
        painter: &Painter,
        rect: Rect,
        editor: &Editor,
        project: impl Fn(DVec3) -> Option<Pos2>,
        segment: impl Fn(DVec3, DVec3) -> Option<[Pos2; 2]>,
    ) {
        let Some(roster) = self.roster(editor) else { return };
        let mut occupied = Vec::<Rect>::new();
        for (id, camera) in &roster.cameras {
            if *id == roster.me {
                continue;
            }
            let tint = color(*id, camera);
            if let Some([min, max]) = camera.preview {
                let bounds = mallet_vmf::geometry::Bounds {
                    min: min.into(),
                    max: max.into(),
                };
                for [a, b] in crate::scene::box_edges(&bounds) {
                    if let Some(line) = segment(a, b) {
                        painter.line_segment(line, Stroke::new(1.5_f32, tint));
                    }
                }
            }
            let world = DVec3::from_array(camera.position);
            if editor.config.view.camera_preview {
                let [fov, aspect] = camera.lens.unwrap_or([editor.camera.fov, editor.camera.aspect]);
                let edges = crate::scene::camera_frustum_edges(
                    world,
                    camera.forward.into(),
                    fov,
                    aspect,
                    editor.config.view.camera_preview_length.max(1.0),
                );
                for [a, b] in edges {
                    if let Some(line) = segment(a, b) {
                        painter.line_segment(line, Stroke::new(1.0_f32, tint));
                    }
                }
            }
            let Some(eye) = project(world).filter(|p| rect.contains(*p)) else {
                continue;
            };
            let brightness = 299 * tint.r() as u32 + 587 * tint.g() as u32 + 114 * tint.b() as u32;
            let backdrop = if brightness < 120_000 {
                Color32::from_white_alpha(240)
            } else {
                Color32::from_black_alpha(220)
            };
            painter.circle(eye, 4., backdrop, Stroke::new(1.5_f32, tint));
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
            painter.rect_filled(badge, 4., backdrop);
            painter.galley(badge.min + egui::vec2(6., 3.), text, tint);
        }
    }
}
