//! Apply local changes to a newer room revision using the last acknowledged map.

use std::collections::{HashMap, HashSet};

use mallet_kv::{Block, Item};
use mallet_vmf::Vmf;

/// A conflicting local version needs a separate recovery tab.
pub struct Merged {
    pub map: Vmf,
    pub recover: bool,
}

/// Compare the serialized properties so rounding a plane on the wire is not an edit.
pub fn merge(base: &Vmf, local: &Vmf, remote: &Vmf) -> Merged {
    if local == base || local == remote {
        return Merged {
            map: remote.clone(),
            recover: false,
        };
    }
    if remote == base {
        return Merged {
            map: local.clone(),
            recover: false,
        };
    }
    let mut recover = false;
    let items = combine(&base.to_items(), &local.to_items(), &remote.to_items(), &mut recover);
    if unique_ids(&items, &mut HashSet::new()) {
        if let Ok(map) = Vmf::from_items(items) {
            if map.world().is_some() {
                return Merged { map, recover };
            }
        }
    }
    Merged {
        map: remote.clone(),
        recover: true,
    }
}

/// Prevent two simultaneous additions or ownership changes from duplicating an ID.
fn unique_ids(items: &[Item], seen: &mut HashSet<(bool, u32)>) -> bool {
    for item in items {
        let Item::Block(block) = item else { continue };
        let kind = block.name.to_ascii_lowercase();
        if matches!(kind.as_str(), "world" | "entity" | "solid" | "side" | "group") {
            if let Some(id) = block.get("id").and_then(|v| v.trim().parse().ok()) {
                if !seen.insert((kind == "side", id)) {
                    return false;
                }
            }
        }
        if !unique_ids(&block.items, seen) {
            return false;
        }
    }
    true
}

/// Repeated keys and opaque metadata are compared together to preserve their order.
fn key(item: &Item) -> String {
    match item {
        Item::Pair(pair) => format!("key:{}", pair.key.to_ascii_lowercase()),
        Item::Block(block) => format!(
            "block:{}:{}",
            block.name.to_ascii_lowercase(),
            block.get("id").unwrap_or("")
        ),
    }
}

fn index(items: &[Item]) -> HashMap<String, Vec<&Item>> {
    let mut groups = HashMap::new();
    for item in items {
        groups.entry(key(item)).or_insert_with(Vec::new).push(item);
    }
    groups
}

/// Keep the server's ordering and splice in only local edits. Brushes are atomic so
/// two transforms cannot accidentally produce a malformed solid.
fn combine(base: &[Item], local: &[Item], remote: &[Item], recover: &mut bool) -> Vec<Item> {
    let before = index(base);
    let ours = index(local);
    let theirs = index(remote);
    let mut changes = HashMap::new();
    for name in before.keys().chain(ours.keys().filter(|k| !before.contains_key(*k))) {
        let b = before.get(name).map_or(&[][..], Vec::as_slice);
        let l = ours.get(name).map_or(&[][..], Vec::as_slice);
        let r = theirs.get(name).map_or(&[][..], Vec::as_slice);
        if l == b || l == r {
            continue;
        }
        if r == b {
            changes.insert(name, l.iter().map(|item| (*item).clone()).collect::<Vec<Item>>());
            continue;
        }
        if let ([Item::Block(old)], [Item::Block(left)], [Item::Block(right)]) = (b, l, r) {
            if old.name.eq_ignore_ascii_case("world") || old.name.eq_ignore_ascii_case("entity") {
                let items = combine(&old.items, &left.items, &right.items, recover);
                changes.insert(
                    name,
                    vec![Item::Block(Block {
                        name: right.name.clone(),
                        items,
                    })],
                );
                continue;
            }
        }
        *recover = true;
    }
    let mut result = Vec::with_capacity(remote.len());
    for item in remote {
        if let Some(updated) = changes.get_mut(&key(item)) {
            result.append(updated);
        } else {
            result.push(item.clone());
        }
    }
    for item in local {
        if let Some(updated) = changes.get_mut(&key(item)) {
            result.append(updated);
        }
    }
    result
}
