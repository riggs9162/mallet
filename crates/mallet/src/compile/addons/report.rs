//! The report on a map's add-ons and the Lua file that makes players download them.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

use mallet_content::plain_io_error;

use super::division::AddonFile;
use super::file_count;
use super::settings::{Settings, Treatment, OTHER_GAMES};
use crate::compile::pack::{Missing, Origin, OriginKind};

/// How many of an add-on's largest files the report lists.
const LARGEST_LISTED: usize = 10;
/// What stands in the Lua file where an add-on has no Workshop id yet.
const PLACEHOLDER: &str = "WORKSHOP_ID";

/// How an add-on compares with the last run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    New,
    Changed,
    Unchanged,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::New => "new",
            Status::Changed => "changed",
            Status::Unchanged => "unchanged",
        }
    }
}

/// One add-on as the report shows it.
pub struct AddonReport {
    pub name: String,
    pub group: String,
    pub files: Vec<AddonFile>,
    /// The size of its `.gma` file.
    pub size: u64,
    pub status: Status,
    /// Whether it differs from what was last marked as uploaded.
    pub needs_upload: bool,
    pub workshop_id: Option<String>,
}

/// A file that is in no add-on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftFile {
    pub path: String,
    pub origin: String,
    pub size: u64,
}

/// Everything a run found out.
pub struct Report<'a> {
    pub map: &'a str,
    pub dry_run: bool,
    pub settings: &'a Settings,
    pub settings_file: &'a Path,
    pub output: &'a Path,
    pub addons: &'a [AddonReport],
    /// The add-ons of the last run that hold nothing the map needs any more.
    pub gone: &'a [String],
    /// Every content source with its files and bytes.
    pub sources: Vec<(Origin, usize, u64)>,
    pub refused: &'a [LeftFile],
    /// The files that replace one of the game's own.
    pub replacing: &'a [LeftFile],
    pub left_out: &'a [LeftFile],
    pub empty: &'a [LeftFile],
    pub missing: &'a [Missing],
    /// The files packed or embedded into the map, with the kind of source each is from.
    pub in_map: &'a [(LeftFile, Option<OriginKind>)],
}

/// A number of bytes in a unit that suits it.
fn file_size(bytes: u64) -> String {
    if bytes < 100_000 {
        format!("{:.1} KB", bytes as f64 / 1e3)
    } else {
        format!("{:.1} MB", bytes as f64 / 1e6)
    }
}

/// A heading with a table of files below it, or nothing without files.
fn file_table(text: &mut String, heading: &str, note: &str, files: &[LeftFile]) {
    if files.is_empty() {
        return;
    }
    let _ = writeln!(
        text,
        "\n## {heading}\n\n{note}\n\n| File | From | Size |\n| --- | --- | ---: |"
    );
    for file in files {
        let _ = writeln!(text, "| `{}` | {} | {} |", file.path, file.origin, file_size(file.size));
    }
}

impl Report<'_> {
    /// Writes the report and the Lua file into the output folder, and gives the report's
    /// place.
    pub fn write(&self) -> Result<PathBuf, String> {
        let save = |name: String, text: String| {
            let path = self.output.join(name);
            fs::write(&path, text)
                .map(|()| path.clone())
                .map_err(|error| format!("Could not write {}: {}", path.display(), plain_io_error(&error)))
        };
        save(format!("{}_workshop.lua", self.map), self.lua())?;
        save(format!("{}_report.md", self.map), self.text())
    }

    /// The Lua file: a server that runs the map has its players download the add-ons.
    fn lua(&self) -> String {
        let mut text = format!(
            "--- Makes players download the add-ons of {} before they join. Belongs in lua/autorun/server.\n\n\
             if ( game.GetMap() != \"{}\" ) then\n    return\nend\n",
            self.map,
            self.map.to_ascii_lowercase()
        );
        for addon in self.addons {
            let id = addon.workshop_id.as_deref().unwrap_or(PLACEHOLDER);
            let id: String = id
                .chars()
                .filter(char::is_ascii_graphic)
                .filter(|&c| c != '"' && c != '\\')
                .collect();
            let note = if addon.group == OTHER_GAMES {
                ", files of other games"
            } else {
                ""
            };
            let _ = write!(
                text,
                "\n-- {}.gma, {}{note}\nresource.AddWorkshop(\"{id}\")\n",
                addon.name,
                file_size(addon.size)
            );
        }
        text
    }

    fn text(&self) -> String {
        let mut text = String::new();
        let total: u64 = self.addons.iter().map(|addon| addon.size).sum();
        let files: usize = self.addons.iter().map(|addon| addon.files.len()).sum();
        let _ = writeln!(text, "# Workshop add-ons of {}\n", self.map);
        if self.dry_run {
            let _ = writeln!(text, "This was a dry run: no add-on was written.\n");
        }
        let _ = writeln!(
            text,
            "{} add-ons with {}, {} in all. The limit is {} MB for each. Settings: `{}`\n",
            self.addons.len(),
            file_count(files),
            file_size(total),
            self.settings.size_limit_mb,
            self.settings_file.display()
        );
        self.write_overview(&mut text);
        self.write_upload(&mut text);
        self.write_sources(&mut text);
        self.write_other_games(&mut text);
        self.write_missing(&mut text);
        file_table(
            &mut text,
            "Files only the map can hold",
            "Garry's Mod allows no such file in an add-on, and they are not in the map either. Put a Pack content step \
             with \"Only what add-ons cannot hold\" before the add-ons step.",
            self.refused,
        );
        file_table(
            &mut text,
            "Files that replace the game's own",
            "The game ships another file under each of these paths. In an add-on they would replace it on every map, so \
             they belong into this map, where the same Pack content step puts them. To ship one in an add-on all the \
             same, name it under `always` of a group.",
            self.replacing,
        );
        file_table(
            &mut text,
            "Left out",
            "These are in no add-on and do not go into the map: the settings leave out their source, or they are files of \
             other games that replace one of the game's own, which then shows instead, or that no add-on can hold. Set \
             a game to `include` under `sources` to have them packed into the map.",
            self.left_out,
        );
        file_table(
            &mut text,
            "Empty files",
            "An add-on cannot hold a file without content.",
            self.empty,
        );
        self.write_map(&mut text);
        for addon in self.addons {
            self.write_addon(&mut text, addon);
        }
        text
    }

    fn write_overview(&self, text: &mut String) {
        let _ = writeln!(
            text,
            "| Add-on | Files | Size | Since the last run | Upload |\n| --- | ---: | ---: | --- | --- |"
        );
        for addon in self.addons {
            let upload = match (addon.needs_upload, addon.workshop_id.is_some()) {
                (false, _) => "up to date",
                (true, true) => "update it",
                (true, false) => "needed",
            };
            let _ = writeln!(
                text,
                "| {} | {} | {} | {} | {upload} |",
                addon.name,
                addon.files.len(),
                file_size(addon.size),
                addon.status.label()
            );
        }
        for name in self.gone {
            let _ = writeln!(text, "| {name} | 0 | | no longer needed | |");
        }
    }

    fn write_upload(&self, text: &mut String) {
        let waiting: Vec<&AddonReport> = self.addons.iter().filter(|addon| addon.needs_upload).collect();
        if waiting.is_empty() || self.dry_run {
            return;
        }
        let _ = writeln!(
            text,
            "\n## To upload\n\nMallet uploads nothing. These commands do it, run in the game's `bin` folder. A new add-on \
             needs an icon, a baseline JPEG of 512 x 512 pixels. Afterwards put its id under `workshop_ids` in the \
             settings, and choose Mark as uploaded in the compile window.\n\n```"
        );
        for addon in waiting {
            let file = self.output.join(&addon.name).with_extension("gma");
            let _ = match &addon.workshop_id {
                Some(id) => writeln!(text, "gmpublish.exe update -addon \"{}\" -id \"{id}\"", file.display()),
                None => writeln!(
                    text,
                    "gmpublish.exe create -addon \"{}\" -icon \"icon.jpg\"",
                    file.display()
                ),
            };
        }
        let _ = writeln!(
            text,
            "```\n\nThe Workshop rules on Garry's Mod's wiki give a size of around 4 GB as the limit for one add-on, \
             advise against add-ons in several parts, and forbid files of paid games."
        );
    }

    /// The files of other games, by game, with what the settings do with them.
    fn write_other_games(&self, text: &mut String) {
        let games: Vec<&(Origin, usize, u64)> = self
            .sources
            .iter()
            .filter(|(origin, _, _)| origin.kind == OriginKind::OtherGame)
            .collect();
        if games.is_empty() {
            return;
        }
        let _ = writeln!(
            text,
            "\n## Files of other games\n\nThe Workshop rules forbid files of paid games, and it is up to you whether these \
             may be shipped. Under `sources` in the settings, each game can be set to `include`, `separate` (an add-on of \
             their own) or `leave_out`."
        );
        for (origin, count, size) in games {
            let treatment = match self.settings.treatment(origin) {
                Treatment::Include => "among the other files",
                Treatment::Separate => "in the add-on for other games",
                Treatment::LeaveOut => "left out",
            };
            let _ = writeln!(
                text,
                "\n### {}\n\n{}, {}, {treatment}. From `{}`\n",
                origin.name,
                file_count(*count),
                file_size(*size),
                origin.folder
            );
            let shipped = self
                .addons
                .iter()
                .flat_map(|addon| &addon.files)
                .filter(|file| file.origin == origin.name);
            for file in shipped {
                let _ = writeln!(text, "- `{}`, {}", file.path, file_size(file.size));
            }
        }
    }

    fn write_sources(&self, text: &mut String) {
        let _ = writeln!(
            text,
            "\n## Where the files come from\n\nLook for add-ons made by others here: the Workshop forbids uploading them \
             again.\n\n| Source | Kind | Files | Size | Folder |\n| --- | --- | ---: | ---: | --- |"
        );
        let mut sources: Vec<&(Origin, usize, u64)> = self.sources.iter().collect();
        sources.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.name.cmp(&b.0.name)));
        for (origin, count, size) in sources {
            let kind = match origin.kind {
                OriginKind::Game => "game folder",
                OriginKind::Addon => "add-on",
                OriginKind::Mount => "mounted folder",
                OriginKind::OtherGame => "other game",
                OriginKind::Folder => "folder",
            };
            let _ = writeln!(
                text,
                "| {} | {kind} | {count} | {} | `{}` |",
                origin.name,
                file_size(*size),
                origin.folder
            );
        }
    }

    fn write_missing(&self, text: &mut String) {
        if self.missing.is_empty() {
            return;
        }
        let _ = writeln!(
            text,
            "\n## Files that were not found\n\nThe map or a file it uses names these, and neither the content folders nor \
             the game has them.\n\n| File | Named by |\n| --- | --- |"
        );
        for missing in self.missing {
            let _ = match &missing.needed_by {
                Some(file) => writeln!(text, "| `{}` | `{file}` |", missing.path),
                None => writeln!(text, "| `{}` | the map |", missing.path),
            };
        }
    }

    /// The files in the map itself, those of other games first.
    fn write_map(&self, text: &mut String) {
        let is_game = |kind: &Option<OriginKind>| *kind == Some(OriginKind::OtherGame);
        let (games, others): (Vec<_>, Vec<_>) = self.in_map.iter().partition(|(_, kind)| is_game(kind));
        let plain = |files: Vec<&(LeftFile, Option<OriginKind>)>| -> Vec<LeftFile> {
            files.into_iter().map(|(file, _)| file.clone()).collect()
        };
        file_table(
            text,
            "Files of other games in the map itself",
            "They were packed or embedded into the map and are shipped with it. It is up to you whether they may be.",
            &plain(games),
        );
        file_table(
            text,
            "Other files in the map itself",
            "They were packed or embedded into the map and stay there, so no add-on holds them. Cubemaps are not listed.",
            &plain(others),
        );
    }

    fn write_addon(&self, text: &mut String, addon: &AddonReport) {
        let _ = writeln!(
            text,
            "\n## {}.gma\n\n{}, {}, {}.\n",
            addon.name,
            file_count(addon.files.len()),
            file_size(addon.size),
            addon.status.label()
        );
        let mut origins: BTreeMap<&str, (usize, u64)> = BTreeMap::new();
        for file in &addon.files {
            let origin = origins.entry(&file.origin).or_default();
            origin.0 += 1;
            origin.1 += file.size;
        }
        let mut origins: Vec<(&str, (usize, u64))> = origins.into_iter().collect();
        origins.sort_by(|a, b| b.1 .1.cmp(&a.1 .1).then_with(|| a.0.cmp(b.0)));
        let origins: Vec<String> = origins
            .into_iter()
            .map(|(name, (count, size))| format!("{name} ({}, {})", file_count(count), file_size(size)))
            .collect();
        let _ = writeln!(
            text,
            "From {}.\n\n| Largest files | Size |\n| --- | ---: |",
            origins.join(", ")
        );
        let mut files: Vec<&AddonFile> = addon.files.iter().collect();
        files.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
        for file in files.into_iter().take(LARGEST_LISTED) {
            let _ = writeln!(text, "| `{}` | {} |", file.path, file_size(file.size));
        }
    }
}
