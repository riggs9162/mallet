pub mod presence;
mod storage;

use std::collections::BTreeMap;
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

pub const MAIN: &str = "main";
pub const MAX_TABS: usize = 12;

pub fn valid_tab(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
}

struct Room {
    tabs: BTreeMap<String, SharedTab>,
    storage: Option<storage::Storage>,
    auth: String,
}

struct SharedTab {
    peers: presence::Peers,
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
    fn new(key: &str, storage: Option<storage::Storage>) -> Result<Self, String> {
        if !valid_key(key) {
            return Err("Use a 20-128 character key (letters, digits, - or _)".into());
        }
        let tabs = storage
            .as_ref()
            .map(storage::Storage::load)
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            tabs,
            auth: format!("Bearer {key}"),
            storage,
        })
    }

    fn handle(&mut self, mut request: Request) {
        let (path, query) = request.url().split_once('?').unwrap_or((request.url(), ""));
        if path == ROUTE && query == "tabs" && request.method() == &Method::Get {
            let names: Vec<_> = self.tabs.keys().collect();
            return reply(request, 200, serde_json::to_vec(&names).unwrap());
        }
        let presence = path == presence::ROUTE;
        if !presence && path != ROUTE {
            return reply(request, 404, Vec::new());
        }
        let name = if query.is_empty() {
            MAIN
        } else {
            query.strip_prefix("tab=").unwrap_or("")
        };
        if !valid_tab(name) {
            return reply(request, 400, Vec::new());
        }
        let name = name.to_owned();
        if !self.tabs.contains_key(&name) && self.tabs.len() >= MAX_TABS && request.method() == &Method::Put {
            return reply(request, 429, Vec::new());
        }
        let mut empty = SharedTab {
            peers: presence::Peers::default(),
            revision: "0".into(),
            map: Vec::new(),
        };
        let tab = self.tabs.get_mut(&name).unwrap_or(&mut empty);
        let mut roster = Vec::new();
        let status = if presence {
            if request.method() != &Method::Put {
                405
            } else if tab.map.is_empty() {
                409
            } else {
                match tab.peers.update(&mut request) {
                    Ok(bytes) => {
                        roster = bytes;
                        200
                    }
                    Err(status) => status,
                }
            }
        } else if request.method() == &Method::Put {
            tab.publish(&mut request, self.storage.as_ref(), &name)
        } else if request.method() != &Method::Get {
            405
        } else if tab.map.is_empty() || header(&request, "X-Mallet-Revision") == Some(&tab.revision) {
            204
        } else {
            200
        };
        let body = if presence {
            &roster[..]
        } else if status == 200 && request.method() == &Method::Get {
            &tab.map[..]
        } else {
            &[]
        };
        let mut response = Response::from_data(body)
            .with_status_code(status)
            .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
        if status == 200 || status == 204 {
            response.add_header(Header::from_bytes("X-Mallet-Revision", tab.revision.as_bytes()).unwrap());
        }
        response.add_header(Header::from_bytes("X-Mallet-Tab", name.as_bytes()).unwrap());
        let _ = request.respond(response);
        if !empty.map.is_empty() {
            self.tabs.insert(name, empty);
        }
    }
}

impl SharedTab {
    fn publish(&mut self, request: &mut Request, storage: Option<&storage::Storage>, name: &str) -> u16 {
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
        if let Some(storage) = storage {
            if let Err(error) = storage.save(name, &next, &bytes) {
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
    listen(port, vec![Room::new(key, None)?])
}

/// Runs a standalone server backed by the current server directory.
pub fn host_persistent(port: u16, key: &str) -> Result<Host, String> {
    host_rooms(port, key, None)
}

/// The original key retains the server root. The optional second key selects shared/.
pub fn host_rooms(port: u16, key: &str, shared_key: Option<&str>) -> Result<Host, String> {
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let storage = storage::Storage::open(root.clone()).map_err(|e| format!("Cannot open the original room: {e}"))?;
    let mut rooms = vec![Room::new(key, Some(storage))?];
    if let Some(shared) = shared_key {
        if shared == key || !valid_key(shared) {
            return Err("MALLET_SHARED_KEY must be a valid room key different from MALLET_KEY".into());
        }
        let directory = root.join("shared");
        std::fs::create_dir_all(&directory).map_err(|e| format!("Cannot create shared room: {e}"))?;
        let storage = storage::Storage::open(directory).map_err(|e| format!("Cannot open shared room: {e}"))?;
        rooms.push(Room::new(shared, Some(storage))?);
    }
    listen(port, rooms)
}

fn reply(request: Request, status: u16, body: Vec<u8>) {
    let _ = request.respond(
        Response::from_data(body)
            .with_status_code(status)
            .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap()),
    );
}

fn dispatch(rooms: &mut [Room], request: Request) {
    let auth = header(&request, "Authorization");
    match rooms.iter_mut().find(|room| Some(room.auth.as_str()) == auth) {
        Some(room) => room.handle(request),
        None => reply(request, 401, Vec::new()),
    }
}

fn listen(port: u16, mut rooms: Vec<Room>) -> Result<Host, String> {
    if port == 0 {
        return Err("Use a nonzero port".into());
    }
    let server = Server::http(("0.0.0.0", port)).map_err(|e| e.to_string())?;
    let (stop, running) = mpsc::channel();
    std::thread::Builder::new()
        .name("Mallet room".into())
        .spawn(move || {
            while matches!(running.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                match server.recv_timeout(Duration::from_millis(100)) {
                    Ok(Some(request)) => dispatch(&mut rooms, request),
                    Ok(None) => (),
                    Err(_) => break,
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Host { _stop: stop })
}
