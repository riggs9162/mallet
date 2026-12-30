use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tiny_http::Request;

pub const ROUTE: &str = "/mallet/v1/presence";
/// A six-digit RGB value or "auto". Omission keeps older clients' strict camera format.
pub const COLOR_HEADER: &str = "X-Mallet-Color";
pub const SLOTS: usize = 16;
pub const NAME_LIMIT: usize = 24;
pub const EXPIRY: Duration = Duration::from_secs(8);

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Camera {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
    pub position: [f64; 3],
    pub forward: [f64; 3],
    /// Horizontal field of view in degrees and viewport width divided by height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<[[f64; 3]; 2]>,
}

impl Camera {
    pub fn valid(&self) -> bool {
        let length = self.forward.iter().map(|n| n * n).sum::<f64>();
        self.name.chars().count() <= NAME_LIMIT
            && self.name.chars().all(|c| c.is_alphanumeric() || " _-.".contains(c))
            && self.position.iter().all(|n| n.abs() <= 1_000_000.0)
            && (0.99..=1.01).contains(&length)
            && self
                .lens
                .is_none_or(|[fov, aspect]| (1.0..=179.0).contains(&fov) && (0.1..=10.0).contains(&aspect))
            && self.preview.is_none_or(|[min, max]| {
                (0..3).all(|i| min[i] >= -1_000_000.0 && max[i] <= 1_000_000.0 && min[i] <= max[i])
            })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    pub token: String,
    pub camera: Camera,
}

#[derive(Deserialize, Serialize)]
pub struct Roster {
    pub me: usize,
    pub cameras: Vec<(usize, Camera)>,
}

struct Peer {
    update: Update,
    seen: Instant,
}

#[derive(Default)]
pub(super) struct Peers {
    slots: [Option<Peer>; SLOTS],
}

impl Peers {
    pub fn update(&mut self, request: &mut Request) -> Result<Vec<u8>, u16> {
        let size = request.body_length().filter(|n| *n <= 1024).ok_or(413u16)?;
        let mut bytes = vec![0; size];
        request.as_reader().read_exact(&mut bytes).map_err(|_| 400u16)?;
        let mut update: Update = serde_json::from_slice(&bytes).map_err(|_| 400u16)?;
        let color = super::header(request, COLOR_HEADER);
        update.camera.color = match color {
            None | Some("auto") => None,
            Some(hex) if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
                let [_, r, g, b] = u32::from_str_radix(hex, 16).map_err(|_| 400u16)?.to_be_bytes();
                Some([r, g, b])
            }
            _ => return Err(400),
        };
        if update.token.len() != 32 || !update.token.bytes().all(|b| b.is_ascii_hexdigit()) || !update.camera.valid() {
            return Err(400);
        }
        let now = Instant::now();
        for slot in &mut self.slots {
            if slot
                .as_ref()
                .is_some_and(|peer| now.duration_since(peer.seen) >= EXPIRY)
            {
                *slot = None;
            }
        }
        let me = self
            .slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|peer| peer.update.token == update.token))
            .or_else(|| self.slots.iter().position(Option::is_none))
            .ok_or(429u16)?;
        let supports_lens = update.camera.lens.is_some();
        self.slots[me] = Some(Peer { update, seen: now });
        let cameras: Vec<_> = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(id, slot)| {
                let mut camera = slot.as_ref()?.update.camera.clone();
                if color.is_none() {
                    camera.color = None;
                }
                if !supports_lens {
                    camera.lens = None;
                }
                Some((id, camera))
            })
            .collect();
        serde_json::to_vec(&Roster { me, cameras }).map_err(|_| 500)
    }
}
