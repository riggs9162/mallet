//! How the I/O system finds the entities an output targets, as the game does it: by
//! targetname, then by classname when no entity has that name, with `*` at the end
//! standing for any text. Names starting with `!`, such as `!activator`, name entities
//! that are only known while the game runs.

use crate::{Connection, Entity, Vmf};

/// The targets that are only known while the game runs, with what each stands for.
pub const RUNTIME_TARGETS: &[(&str, &str)] = &[
    ("!self", "The entity this output belongs to."),
    ("!activator", "The entity that set the chain off, such as the player who pressed the button."),
    ("!caller", "The entity that fired this output."),
    ("!player", "The player. In multiplayer, the first player who joined."),
    ("!pvsplayer", "The first player who can see the entity that fired this output."),
    ("!picker", "Whatever the player is looking at. Meant for testing."),
];

/// Classes the game makes itself, so a map never holds one and a target naming one is
/// decided in game: `player` reaches every player.
pub const GAME_CLASSES: &[&str] = &["player", "worldspawn"];

/// What a target stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetKind {
    /// No target was given.
    Empty,
    /// A name starting with `!`, or a class the game makes itself, decided while the game
    /// runs.
    Runtime,
    /// A name ending in `*`: every name or class starting with the text before it.
    Prefix(String),
    /// One name or class, in lower case.
    Exact(String),
}

/// A target as an output or a keyvalue writes it, ready to be matched against entities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetPattern {
    pub kind: TargetKind,
}

impl TargetPattern {
    /// Reads a target. Case and the spaces around it do not matter.
    pub fn new(target: &str) -> Self {
        let target = target.trim().to_ascii_lowercase();
        let kind = if target.is_empty() {
            TargetKind::Empty
        } else if target.starts_with('!') || GAME_CLASSES.contains(&target.as_str()) {
            TargetKind::Runtime
        } else if let Some(prefix) = target.strip_suffix('*') {
            TargetKind::Prefix(prefix.to_owned())
        } else {
            TargetKind::Exact(target)
        };
        Self { kind }
    }

    /// Whether the target is only known while the game runs.
    pub fn is_runtime(&self) -> bool {
        self.kind == TargetKind::Runtime
    }

    /// Whether the target ends in `*`.
    pub fn is_wildcard(&self) -> bool {
        matches!(self.kind, TargetKind::Prefix(_))
    }

    /// Whether `text`, a targetname or classname, is one the target stands for.
    pub fn matches_text(&self, text: &str) -> bool {
        match &self.kind {
            TargetKind::Empty | TargetKind::Runtime => false,
            TargetKind::Prefix(prefix) => {
                !text.is_empty()
                    && text.len() >= prefix.len()
                    && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
            }
            TargetKind::Exact(name) => text.eq_ignore_ascii_case(name),
        }
    }

    /// Whether the entity's targetname is one the target stands for.
    pub fn matches_name(&self, entity: &Entity) -> bool {
        entity.get("targetname").is_some_and(|name| self.matches_text(name))
    }

    /// The ids of the entities the target reaches in `vmf`: those with a matching
    /// targetname, or those with a matching classname when no name matches.
    pub fn resolve(&self, vmf: &Vmf) -> Vec<u32> {
        if matches!(self.kind, TargetKind::Empty | TargetKind::Runtime) {
            return Vec::new();
        }
        let named: Vec<u32> = vmf
            .entities()
            .filter(|entity| self.matches_name(entity))
            .filter_map(Entity::id)
            .collect();
        if !named.is_empty() {
            return named;
        }
        vmf.entities()
            .filter(|entity| self.matches_text(entity.classname()))
            .filter_map(Entity::id)
            .collect()
    }
}

/// Whether a field of an output holds a character the map file cannot carry, such as a
/// quotation mark, which ends the text early, or a line break. Either stops Hammer and the
/// compilers reading the map.
pub fn has_unsafe_text(connection: &Connection) -> bool {
    [&connection.output, &connection.target, &connection.input, &connection.parameter]
        .iter()
        .any(|field| mallet_kv::is_unsafe_text(field))
}

/// The parts of an `AddOutput` parameter, `output target:input:parameter:delay:refires`,
/// when it adds an output. A parameter with no colon sets a keyvalue instead and gives
/// `None`.
pub fn parse_add_output(parameter: &str) -> Option<Connection> {
    let (output, rest) = parameter.trim().split_once(char::is_whitespace)?;
    if !rest.contains(':') {
        return None;
    }
    let mut fields = rest.trim().split(':');
    let mut next = || fields.next().unwrap_or("").trim().to_owned();
    let (target, input, parameter, delay, refires) = (next(), next(), next(), next(), next());
    Some(Connection {
        output: output.to_owned(),
        target,
        input: if input.is_empty() { "Use".to_owned() } else { input },
        parameter,
        delay: delay.parse().unwrap_or(0.0),
        refires: refires.parse().unwrap_or(-1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: &str = r#"
world
{
	"id" "1"
	"classname" "worldspawn"
}
entity
{
	"id" "2"
	"classname" "func_door"
	"targetname" "door_a"
}
entity
{
	"id" "3"
	"classname" "func_door"
	"targetname" "Door_B"
}
entity
{
	"id" "4"
	"classname" "prop_dynamic"
	"targetname" "func_door"
}
entity
{
	"id" "5"
	"classname" "light"
}
"#;

    fn resolve(target: &str) -> Vec<u32> {
        TargetPattern::new(target).resolve(&Vmf::parse(MAP).unwrap())
    }

    #[test]
    fn names_match_before_classes() {
        assert_eq!(resolve("door_a"), [2]);
        assert_eq!(resolve("DOOR_B"), [3]);
        assert_eq!(resolve("func_door"), [4]);
        assert_eq!(resolve("light"), [5]);
    }

    #[test]
    fn a_trailing_star_matches_the_start_of_names_then_classes() {
        assert_eq!(resolve("door_*"), [2, 3]);
        assert_eq!(resolve("prop_*"), [4]);
        assert_eq!(resolve("*_a"), Vec::<u32>::new());
        assert_eq!(resolve("nothing*"), Vec::<u32>::new());
    }

    #[test]
    fn runtime_and_empty_targets_reach_nothing_in_the_map() {
        assert!(TargetPattern::new("!Activator").is_runtime());
        assert_eq!(resolve("!self"), Vec::<u32>::new());
        assert!(TargetPattern::new("player").is_runtime());
        assert_eq!(resolve("  "), Vec::<u32>::new());
    }

    #[test]
    fn add_output_parameters_read_as_outputs() {
        let added = parse_add_output("OutValue car:skin").unwrap();
        assert_eq!((added.output.as_str(), added.target.as_str(), added.input.as_str()), ("OutValue", "car", "skin"));
        assert_eq!((added.delay, added.refires), (0.0, -1));
        let full = parse_add_output("OnUser1 !self:Kill::2.5:1").unwrap();
        assert_eq!((full.delay, full.refires), (2.5, 1));
        assert_eq!(parse_add_output("OnUser1 relay:").unwrap().input, "Use");
        assert!(parse_add_output("targetname new_name").is_none());
    }
}
