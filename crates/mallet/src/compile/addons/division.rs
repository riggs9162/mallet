//! Divides a map's files into add-ons: first into groups, by what needs what, then each
//! group into parts below the size limit. A file stays in the add-on it was in before.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use super::gma;
use super::settings::{Settings, OTHER_GAMES, SHARED};
use super::state::{AddonRecord, State};

/// The bytes set aside in each add-on for its header.
const HEADER_ROOM: u64 = 4096;

/// A file that goes into an add-on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddonFile {
    /// Its path in the game, lower case with forward slashes.
    pub path: String,
    pub source: PathBuf,
    /// The name of the content source it comes from.
    pub origin: String,
    pub size: u64,
    /// When it was last changed, in milliseconds since 1970.
    pub modified: u64,
    /// Whether the map names it itself.
    pub named: bool,
    /// Whether it belongs with the files of other games.
    pub separate: bool,
}

impl AddonFile {
    fn cost(&self) -> u64 {
        gma::cost(&self.path, self.size)
    }

    /// What the files that make no sense apart have in common: a model's own files have
    /// their path up to the ending, any other file has its whole path.
    fn unit(&self) -> &str {
        let name_at = self.path.rfind('/').map_or(0, |slash| slash + 1);
        match self.path[name_at..].find('.') {
            Some(dot) if self.path.starts_with("models/") => &self.path[..name_at + dot],
            _ => &self.path,
        }
    }
}

/// An add-on to be: some of the files, by their places in the list that was divided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Addon {
    /// The name of its `.gma` file without the ending.
    pub name: String,
    pub group: String,
    pub part: usize,
    pub files: Vec<usize>,
}

/// The name of an add-on: the map, the group and, from the second on, the part.
fn addon_name(map: &str, group: &str, part: usize) -> String {
    match part {
        1 => format!("{map}_{group}"),
        _ => format!("{map}_{group}_{part}"),
    }
}

/// The files each file needs, by their places.
fn adjacency(count: usize, needs: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut needed = vec![Vec::new(); count];
    for &(user, file) in needs {
        needed[user].push(file);
    }
    needed
}

/// Everything that can be reached from `starts` through `needed` without passing a file
/// `stop` holds back. The starts themselves are always part of it.
fn reachable(starts: &[usize], needed: &[Vec<usize>], stop: impl Fn(usize) -> bool) -> BTreeSet<usize> {
    let mut found: BTreeSet<usize> = starts.iter().copied().collect();
    let mut pending: Vec<usize> = starts.to_vec();
    while let Some(file) = pending.pop() {
        for &next in &needed[file] {
            if !stop(next) && found.insert(next) {
                pending.push(next);
            }
        }
    }
    found
}

/// The bytes of everything each model the map names needs, for picking the first groups.
pub fn model_sizes(files: &[AddonFile], needs: &[(usize, usize)]) -> Vec<(String, u64)> {
    let needed = adjacency(files.len(), needs);
    let mut taken = HashSet::new();
    let mut models: Vec<usize> = (0..files.len())
        .filter(|&file| files[file].named && !files[file].separate && files[file].path.starts_with("models/"))
        .collect();
    models.sort_by(|&a, &b| files[a].path.cmp(&files[b].path));
    models
        .into_iter()
        .map(|model| {
            let size = reachable(&[model], &needed, |_| false)
                .into_iter()
                .filter(|&file| !files[file].separate && taken.insert(file))
                .map(|file| files[file].cost())
                .sum();
            (files[model].path.clone(), size)
        })
        .collect()
}

/// The group of each file, without regard to where it was before.
///
/// A file goes to the group that always claims it, or to the one for other games. Any
/// other file that the map names goes to the first group whose pattern matches, and what
/// it needs goes with it. A file that ends up with several groups is shared.
fn natural_groups(files: &[AddonFile], needs: &[(usize, usize)], settings: &Settings) -> Vec<String> {
    let needed = adjacency(files.len(), needs);
    let pinned: Vec<Option<&str>> = files.iter().map(|file| settings.always(&file.path)).collect();
    let mut starts: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, file) in files.iter().enumerate() {
        match pinned[index] {
            Some(group) => starts.entry(group).or_default().push(index),
            None if file.named => starts.entry(settings.group_of(&file.path)).or_default().push(index),
            None => {}
        }
    }
    let mut groups: Vec<Vec<&str>> = vec![Vec::new(); files.len()];
    for (group, starts) in starts {
        for file in reachable(&starts, &needed, |file| pinned[file].is_some()) {
            groups[file].push(group);
        }
    }
    files
        .iter()
        .enumerate()
        .map(|(index, file)| match (pinned[index], groups[index].as_slice()) {
            (Some(group), _) => group,
            _ if file.separate => OTHER_GAMES,
            (_, [group]) => group,
            _ => SHARED,
        })
        .map(str::to_owned)
        .collect()
}

/// The files of one add-on while a group is being divided.
#[derive(Debug, Default)]
struct Part {
    files: Vec<usize>,
    size: u64,
}

/// One group being divided into parts.
struct Divider<'a> {
    files: &'a [AddonFile],
    needed: &'a [Vec<usize>],
    needed_by: &'a [Vec<usize>],
    limit: u64,
    /// How full a part may get, so that its files can grow later.
    roomy: u64,
    /// How full a part may get with files that go with those in it.
    related: u64,
    parts: BTreeMap<usize, Part>,
    /// The part of each file placed so far.
    places: HashMap<usize, usize>,
}

impl Divider<'_> {
    fn put(&mut self, part: usize, files: &[usize]) {
        let place = self.parts.entry(part).or_default();
        for &file in files {
            place.files.push(file);
            place.size += self.files[file].cost();
            self.places.insert(file, part);
        }
    }

    fn take(&mut self, part: usize, files: &[usize]) {
        let place = self.parts.entry(part).or_default();
        place.files.retain(|file| !files.contains(file));
        place.size = place.files.iter().map(|&file| self.files[file].cost()).sum();
        for file in files {
            self.places.remove(file);
        }
    }

    /// Takes files out of the parts that grew over the limit, until each fits: those that
    /// changed or are larger first, as their add-on has to be uploaded again anyway. Gives
    /// what was taken out.
    fn relieve(&mut self, changed: &HashSet<usize>) -> Vec<usize> {
        let mut out = Vec::new();
        for part in self.parts.keys().copied().collect::<Vec<_>>() {
            while self.parts[&part].size > self.limit {
                let mut units: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
                for &file in &self.parts[&part].files {
                    units.entry(self.files[file].unit()).or_default().push(file);
                }
                if units.len() < 2 {
                    break;
                }
                let size = |files: &[usize]| files.iter().map(|&file| self.files[file].cost()).sum::<u64>();
                let unit = units
                    .into_values()
                    .max_by_key(|files| (files.iter().any(|file| changed.contains(file)), size(files)))
                    .unwrap_or_default();
                self.take(part, &unit);
                out.extend(unit);
            }
        }
        out
    }

    /// Divides files into bundles that belong together: each file nothing else among them
    /// needs, with what it needs and no earlier bundle has.
    fn bundles(&self, files: &[usize]) -> Vec<Vec<usize>> {
        let among: HashSet<usize> = files.iter().copied().collect();
        let is_top = |file: usize| !self.needed_by[file].iter().any(|user| among.contains(user));
        let mut ordered: Vec<usize> = files.to_vec();
        ordered.sort_by(|&a, &b| {
            let key = |file: usize| (!is_top(file), self.files[file].path.as_str());
            key(a).cmp(&key(b))
        });
        let mut taken: HashSet<usize> = HashSet::new();
        let mut bundles = Vec::new();
        for file in ordered {
            if taken.contains(&file) {
                continue;
            }
            let bundle: Vec<usize> = reachable(&[file], self.needed, |next| {
                !among.contains(&next) || taken.contains(&next)
            })
            .into_iter()
            .collect();
            taken.extend(&bundle);
            bundles.push(bundle);
        }
        bundles
    }

    /// The part that holds most of the files that need these files or are needed by them.
    fn related_part(&self, files: &[usize]) -> Option<usize> {
        let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
        for &file in files {
            for other in self.needed[file].iter().chain(&self.needed_by[file]) {
                if let Some(&part) = self.places.get(other) {
                    *counts.entry(part).or_default() += 1;
                }
            }
        }
        counts.into_iter().max_by_key(|&(_, count)| count).map(|(part, _)| part)
    }

    /// Puts files that belong together into one part: the one with the files they go with,
    /// or the last one with room, or a new one. Files too large for one add-on together are
    /// divided.
    fn place(&mut self, files: &[usize]) {
        let size: u64 = files.iter().map(|&file| self.files[file].cost()).sum();
        let fits = |part: &Part, limit: u64| part.size + size <= limit;
        let related = self
            .related_part(files)
            .filter(|part| fits(&self.parts[part], self.related));
        let part = related.or_else(|| {
            let with_room = |(part, place): (&usize, &Part)| fits(place, self.roomy).then_some(*part);
            self.parts.iter().rev().find_map(with_room)
        });
        if let Some(part) = part {
            self.put(part, files);
            return;
        }
        let mut units: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for &file in files {
            units.entry(self.files[file].unit()).or_default().push(file);
        }
        if size <= self.limit || units.len() < 2 {
            let next = self.parts.keys().next_back().map_or(1, |last| last + 1);
            self.put(next, files);
            return;
        }
        for unit in units.into_values() {
            self.place(&unit);
        }
    }
}

/// Divides `files` into the add-ons of the map `map`.
///
/// `needs` says which file needs which. With `keep_groups`, a file that an add-on in
/// `state` holds stays there. Without, it only stays when it would be put into the same
/// group again, as after a change of the groups.
pub fn divide(
    map: &str,
    files: &[AddonFile],
    needs: &[(usize, usize)],
    settings: &Settings,
    state: &State,
    keep_groups: bool,
) -> Vec<Addon> {
    let needed = adjacency(files.len(), needs);
    let turned: Vec<(usize, usize)> = needs.iter().map(|&(user, file)| (file, user)).collect();
    let needed_by = adjacency(files.len(), &turned);
    let mut groups = natural_groups(files, needs, settings);

    let mut before: HashMap<&str, &AddonRecord> = HashMap::new();
    for record in state.addons.values() {
        for path in record.files.keys() {
            before.insert(path, record);
        }
    }
    let mut kept: BTreeMap<(String, usize), Vec<usize>> = BTreeMap::new();
    let mut fresh: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut changed = HashSet::new();
    for (index, file) in files.iter().enumerate() {
        let record = before.get(file.path.as_str());
        if let Some(record) = record {
            let is_separate = record.group == OTHER_GAMES;
            if keep_groups && settings.has_group(&record.group) && is_separate == file.separate {
                groups[index].clone_from(&record.group);
            }
            if record.files.get(&file.path).is_none_or(|known| known.size != file.size) {
                changed.insert(index);
            }
        }
        match record.filter(|record| record.group == groups[index]) {
            Some(record) => kept
                .entry((groups[index].clone(), record.part))
                .or_default()
                .push(index),
            None => fresh.entry(groups[index].clone()).or_default().push(index),
        }
    }

    let names: BTreeSet<String> = groups.iter().cloned().collect();
    let mut addons = Vec::new();
    let limit = settings.limit() - HEADER_ROOM;
    let roomy = limit - limit / 20;
    for group in names {
        let was_there = kept.keys().any(|(name, _)| *name == group);
        let mut divider = Divider {
            files,
            needed: &needed,
            needed_by: &needed_by,
            limit,
            roomy,
            related: if was_there { limit } else { roomy },
            parts: BTreeMap::new(),
            places: HashMap::new(),
        };
        for ((_, part), files) in kept.iter().filter(|((name, _), _)| *name == group) {
            divider.put(*part, files);
        }
        let mut waiting = divider.relieve(&changed);
        waiting.extend(fresh.remove(&group).unwrap_or_default());
        for bundle in divider.bundles(&waiting) {
            divider.place(&bundle);
        }
        for (part, mut place) in divider.parts {
            if place.files.is_empty() {
                continue;
            }
            place.files.sort_by(|&a, &b| files[a].path.cmp(&files[b].path));
            addons.push(Addon {
                name: addon_name(map, &group, part),
                group: group.clone(),
                part,
                files: place.files,
            });
        }
    }
    addons
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::addons::settings::Group;
    use crate::compile::addons::state::FileRecord;

    fn file(path: &str, size: u64, named: bool) -> AddonFile {
        AddonFile {
            path: path.to_owned(),
            source: PathBuf::from(path),
            origin: "content".to_owned(),
            size,
            modified: 1,
            named,
            separate: false,
        }
    }

    fn settings(limit: u64) -> Settings {
        Settings {
            size_limit_mb: limit,
            ..Settings::suggested("m", &[])
        }
    }

    fn remembered(files: &[AddonFile], addons: &[Addon]) -> State {
        let mut state = State::default();
        for addon in addons {
            let records = addon.files.iter().map(|&index| {
                let file = &files[index];
                let record = FileRecord {
                    size: file.size,
                    checksum: 0,
                    modified: file.modified,
                    source: file.source.clone(),
                };
                (file.path.clone(), record)
            });
            let record = AddonRecord {
                group: addon.group.clone(),
                part: addon.part,
                size: 0,
                fingerprint: String::new(),
                uploaded: None,
                files: records.collect(),
            };
            state.addons.insert(addon.name.clone(), record);
        }
        state
    }

    fn addon_of<'a>(files: &[AddonFile], addons: &'a [Addon], path: &str) -> &'a str {
        let holders: Vec<&Addon> = addons
            .iter()
            .filter(|addon| addon.files.iter().any(|&index| files[index].path == path))
            .collect();
        assert_eq!(holders.len(), 1, "{path} is in {} add-ons", holders.len());
        &holders[0].name
    }

    #[test]
    fn files_follow_what_needs_them_and_shared_ones_go_apart() {
        let mut files = vec![
            file("maps/m.bsp", 10, true),
            file("models/a.mdl", 10, true),
            file("models/a.vvd", 10, false),
            file("materials/models/a.vmt", 10, false),
            file("materials/both.vtf", 10, false),
            file("materials/wall.vmt", 10, true),
            file("materials/game.vmt", 10, false),
            file("materials/pinned.vtf", 10, false),
        ];
        files[6].separate = true;
        let needs = [(1, 2), (1, 3), (3, 4), (5, 4), (1, 6), (6, 7)];
        let mut settings = settings(1);
        settings.groups[1] = Group {
            name: "kit".to_owned(),
            matches: Vec::new(),
            always: vec!["materials/pinned*".to_owned()],
        };
        let addons = divide("m", &files, &needs, &settings, &State::default(), false);
        for (path, addon) in [
            ("maps/m.bsp", "m_map"),
            ("models/a.vvd", "m_models"),
            ("materials/models/a.vmt", "m_models"),
            ("materials/both.vtf", "m_shared"),
            ("materials/wall.vmt", "m_materials"),
            ("materials/game.vmt", "m_other_games"),
            ("materials/pinned.vtf", "m_kit"),
        ] {
            assert_eq!(addon_of(&files, &addons, path), addon, "{path}");
        }
    }

    #[test]
    fn large_groups_are_divided_without_tearing_models_apart() {
        let mut files = Vec::new();
        let mut needs = Vec::new();
        for model in 0..10 {
            let first = files.len();
            files.push(file(&format!("models/set/{model}.mdl"), 100_000, true));
            files.push(file(&format!("models/set/{model}.vvd"), 100_000, false));
            files.push(file(&format!("materials/set/{model}.vtf"), 100_000, false));
            needs.extend([(first, first + 1), (first, first + 2)]);
        }
        files.push(file("models/set/huge.mdl", 3_000_000, true));
        let addons = divide("m", &files, &needs, &settings(1), &State::default(), false);
        let sizes = |addon: &Addon| addon.files.iter().map(|&index| files[index].cost()).sum::<u64>();
        assert!(addons
            .iter()
            .all(|addon| sizes(addon) <= 1_000_000 || addon.files.len() == 1));
        assert_eq!(addons.iter().map(|addon| addon.files.len()).sum::<usize>(), files.len());
        for model in 0..10 {
            let addon = addon_of(&files, &addons, &format!("models/set/{model}.mdl"));
            assert_eq!(addon_of(&files, &addons, &format!("models/set/{model}.vvd")), addon);
            assert_eq!(addon_of(&files, &addons, &format!("materials/set/{model}.vtf")), addon);
        }
    }

    #[test]
    fn files_stay_where_they_were() {
        let mut files = vec![
            file("models/a.mdl", 300_000, true),
            file("models/b.mdl", 300_000, true),
            file("models/c.mdl", 300_000, true),
            file("models/d.mdl", 300_000, true),
            file("materials/a.vtf", 10, false),
        ];
        let mut needs = vec![(0, 4)];
        let settings = settings(1);
        let before = divide("m", &files, &needs, &settings, &State::default(), false);
        assert_eq!(addon_of(&files, &before, "models/a.mdl"), "m_models");
        assert_eq!(addon_of(&files, &before, "models/d.mdl"), "m_models_2");
        let state = remembered(&files, &before);

        files.push(file("models/0.mdl", 300_000, true));
        files.push(file("materials/wall.vmt", 10, true));
        needs.push((6, 4));
        let after = divide("m", &files, &needs, &settings, &state, true);
        for path in [
            "models/a.mdl",
            "models/b.mdl",
            "models/c.mdl",
            "models/d.mdl",
            "materials/a.vtf",
        ] {
            assert_eq!(
                addon_of(&files, &after, path),
                addon_of(&files, &before, path),
                "{path}"
            );
        }
        assert_eq!(addon_of(&files, &after, "models/0.mdl"), "m_models_2");
        let regrouped = divide("m", &files, &needs, &settings, &state, false);
        assert_eq!(addon_of(&files, &regrouped, "materials/a.vtf"), "m_shared");
        assert_eq!(addon_of(&files, &regrouped, "models/d.mdl"), "m_models_2");

        files[0].size = 800_000;
        let grown = divide("m", &files, &needs, &settings, &state, true);
        assert_eq!(addon_of(&files, &grown, "models/b.mdl"), "m_models");
        assert_ne!(addon_of(&files, &grown, "models/a.mdl"), "m_models");
    }
}
