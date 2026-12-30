pub mod presence;
mod storage;

use std::io::Read;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use mallet_vmf::Vmf;
use tiny_http::{Header, Method, Request, Response, Server};

pub const LIMIT: usize = 16 * 1024 * 1024;
pub const ROUTE: &str = "/mallet/v1/map";

pub fn random_key() -> Result<String, String> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes).map_err(|e| e.to_string())?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

pub fn valid_key(key: &str) -> bool {
    (20..=128).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn decode(bytes: &[u8]) -> Result<Vmf, String> {
    if bytes.len() > LIMIT || bytes.contains(&0) {
        return Err("Invalid map or larger than 16 MiB".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "Expected UTF-8 VMF")?;
    let map = Vmf::parse(text).map_err(|_| "Invalid VMF")?;
    map.world().ok_or("Missing map world")?;
    for solid in map.all_entities().flat_map(|entity| entity.solids()) {
        if solid.sides().count() > 256 {
            return Err("Too many faces in one brush".into());
        }
        for face in solid.sides() {
            if face.plane.iter().any(|point| !point.is_finite())
                || face.rotation.is_some_and(|angle| !angle.is_finite())
                || [&face.uaxis, &face.vaxis]
                    .iter()
                    .any(|axis| !axis.axis.is_finite() || !axis.offset.is_finite() || !axis.scale.is_finite())
            {
                return Err("Invalid face coordinates".into());
            }
        }
    }
    Ok(map)
}

struct Room {
    peers: presence::Peers,
    storage: Option<storage::Storage>,
    auth: String,
    revision: String,
    map: Vec<u8>,
}

fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
}

impl Room {
    fn handle(&mut self, mut request: Request) {
        let presence = request.url() == presence::ROUTE;
        let mut roster = Vec::new();
        let status = if !presence && request.url() != ROUTE {
            404
        } else if header(&request, "Authorization") != Some(self.auth.as_str()) {
            401
        } else if presence {
            if request.method() != &Method::Put {
                405
            } else if self.map.is_empty() {
                409
            } else {
                match self.peers.update(&mut request) {
                    Ok(bytes) => {
                        roster = bytes;
                        200
                    }
                    Err(status) => status,
                }
            }
        } else if request.method() == &Method::Put {
            self.publish(&mut request)
        } else if request.method() != &Method::Get {
            405
        } else if self.map.is_empty() || header(&request, "X-Mallet-Revision") == Some(&self.revision) {
            204
        } else {
            200
        };
        let body = if presence {
            &roster[..]
        } else if status == 200 && request.method() == &Method::Get {
            &self.map[..]
        } else {
            &[]
        };
        let mut response = Response::from_data(body)
            .with_status_code(status)
            .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
        if status == 200 || status == 204 {
            response.add_header(Header::from_bytes("X-Mallet-Revision", self.revision.as_bytes()).unwrap());
        }
        let _ = request.respond(response);
    }

    fn publish(&mut self, request: &mut Request) -> u16 {
        if header(request, "X-Mallet-Revision") != Some(&self.revision) {
            return 409;
        }
        let Some(size) = request.body_length().filter(|n| *n <= LIMIT) else {
            return 413;
        };
        let mut bytes = Vec::new();
        if request
            .as_reader()
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() != size
            || decode(&bytes).is_err()
        {
            return 400;
        }
        let Ok(next) = random_key() else { return 500 };
        if let Some(storage) = &self.storage {
            if let Err(error) = storage.save(&next, &bytes) {
                eprintln!("Could not save the shared map: {error}");
                return 507;
            }
        }
        self.revision = next;
        self.map = bytes;
        200
    }
}

/// Dropping the handle stops the listener and releases the room.
pub struct Host {
    _stop: Sender<()>,
}

pub fn host(port: u16, key: &str) -> Result<Host, String> {
    listen(port, key, None)
}

/// Runs a standalone room backed by the current server directory.
pub fn host_persistent(port: u16, key: &str) -> Result<Host, String> {
    let storage = storage::Storage::open().map_err(|e| format!("Cannot open the shared map: {e}"))?;
    listen(port, key, Some(storage))
}

fn listen(port: u16, key: &str, storage: Option<storage::Storage>) -> Result<Host, String> {
    if !valid_key(key) || port == 0 {
        return Err("Use a nonzero port and a 20–128 character key (letters, digits, - or _)".into());
    }
    let saved = storage.as_ref().map(storage::Storage::load).transpose()?.flatten();
    let (revision, map) = saved.unwrap_or_else(|| ("0".into(), Vec::new()));
    let server = Server::http(("0.0.0.0", port)).map_err(|e| e.to_string())?;
    let mut room = Room {
        peers: presence::Peers::default(),
        auth: format!("Bearer {key}"),
        revision,
        map,
        storage,
    };
    let (stop, running) = mpsc::channel();
    std::thread::Builder::new()
        .name("Mallet room".into())
        .spawn(move || {
            while matches!(running.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                match server.recv_timeout(Duration::from_millis(100)) {
                    Ok(Some(request)) => room.handle(request),
                    Ok(None) => (),
                    Err(_) => break,
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Host { _stop: stop })
}
