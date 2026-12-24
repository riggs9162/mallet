//! The map's logic: every output of every entity, the entities it reaches and what is
//! wrong with it. Worked out once per change to the map and shared by the Object
//! Properties window, the Map Logic window, the Entity Report, Check for Problems, the
//! connection lines in the views and the MCP tools, so all of them agree.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use mallet_content::{EntityClass, GameData, Port};
use mallet_vmf::io::{has_unsafe_text, parse_add_output, TargetKind, TargetPattern};
use mallet_vmf::{Connection, Entity, Vmf};

use crate::editor::Editor;

/// Inputs every entity takes, whether or not its FGD class lists them.
pub const UNIVERSAL_INPUTS: &[(&str, &str, &str)] = &[
    ("Kill", "void", "Removes the entity from the game."),
    ("KillHierarchy", "void", "Removes the entity and everything parented to it."),
    ("AddOutput", "string", "Adds an output, or sets a keyvalue, while the game runs."),
    ("FireUser1", "void", "Fires this entity's OnUser1 output."),
    ("FireUser2", "void", "Fires this entity's OnUser2 output."),
    ("FireUser3", "void", "Fires this entity's OnUser3 output."),
    ("FireUser4", "void", "Fires this entity's OnUser4 output."),
    ("Use", "void", "The same as a player pressing use on the entity."),
    ("SetParent", "target_destination", "Parents the entity to another."),
    ("SetParentAttachment", "string", "Moves the entity to an attachment of its parent."),
    ("SetParentAttachmentMaintainOffset", "string", "Parents to an attachment and keeps the distance to it."),
    ("ClearParent", "void", "Removes the entity from its parent."),
    ("Color", "color255", "Tints the entity."),
    ("Alpha", "integer", "Sets how see-through the entity is, 0 to 255."),
    ("SetTeam", "integer", "Changes the entity's team."),
    ("SetDamageFilter", "target_destination", "Sets the filter that decides what can damage the entity."),
    ("EnableDamageForces", "void", "Lets damage push the entity."),
    ("DisableDamageForces", "void", "Stops damage pushing the entity."),
    ("EnableShadow", "void", "Turns the entity's shadow on."),
    ("DisableShadow", "void", "Turns the entity's shadow off."),
    ("DispatchEffect", "string", "Plays an effect at the entity."),
    ("DispatchResponse", "string", "Makes the entity speak a response."),
    ("AddContext", "string", "Adds a response context."),
    ("RemoveContext", "string", "Removes a response context."),
    ("ClearContext", "void", "Removes every response context."),
    ("RunScriptCode", "string", "Runs a line of script on the entity."),
    ("RunScriptFile", "string", "Runs a script file on the entity."),
    ("CallScriptFunction", "string", "Calls a function of the entity's script."),
];

/// Outputs every entity fires, whether or not its FGD class lists them.
pub const UNIVERSAL_OUTPUTS: &[(&str, &str)] = &[
    ("OnUser1", "Fires when the entity gets the FireUser1 input."),
    ("OnUser2", "Fires when the entity gets the FireUser2 input."),
    ("OnUser3", "Fires when the entity gets the FireUser3 input."),
    ("OnUser4", "Fires when the entity gets the FireUser4 input."),
    ("OnKilled", "Fires when the entity is removed."),
];

static REVISION: AtomicU64 = AtomicU64::new(1);

/// Notes that the map may have changed, so the next [`Editor::logic`] works it out anew.
pub fn map_changed() {
    REVISION.fetch_add(1, Ordering::Relaxed);
}

/// How bad an issue is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// The output works but something about it looks unintended.
    Warning,
    /// The output does nothing, or breaks the map file.
    Error,
}

/// What is wrong with an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IssueKind {
    NoTarget,
    NoInput,
    MissingTarget,
    UnknownOutput,
    UnknownInput,
    MissingParameter,
    BadParameter,
    UnsafeText,
}

impl IssueKind {
    pub fn severity(self) -> Severity {
        match self {
            Self::NoTarget | Self::NoInput | Self::MissingTarget | Self::UnsafeText => Severity::Error,
            Self::UnknownOutput | Self::UnknownInput | Self::MissingParameter | Self::BadParameter => Severity::Warning,
        }
    }
}

/// One thing wrong with an output, in words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub kind: IssueKind,
    pub text: String,
}

/// One output of one entity, with what it reaches.
#[derive(Clone, Debug, PartialEq)]
pub struct Wire {
    /// The entity whose output it is.
    pub source: u32,
    /// Its place among the source's outputs.
    pub row: usize,
    pub connection: Connection,
    /// The entities in the map the target reaches. `!self` reaches the source.
    pub targets: Vec<u32>,
    /// Whether the target is only known while the game runs.
    pub runtime: bool,
    /// Whether the target names something inside an instance.
    pub instanced: bool,
    /// The parameter type of the input on the target's class, when game data knows it.
    pub input_kind: Option<String>,
    /// Whether the output passes a value of its own when the parameter is left empty.
    pub passes_value: bool,
    pub issues: Vec<Issue>,
}

impl Wire {
    /// The worst of the wire's issues.
    pub fn severity(&self) -> Option<Severity> {
        self.issues.iter().map(|issue| issue.kind.severity()).max()
    }

    /// The wire's issues, one to a line.
    pub fn issue_text(&self) -> String {
        self.issues.iter().map(|issue| issue.text.as_str()).collect::<Vec<_>>().join("\n")
    }
}

/// What an entity is called in lists: its name and class, or its class and id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    pub classname: String,
}

impl Label {
    fn of(entity: &Entity) -> Self {
        Self {
            name: entity.get("targetname").unwrap_or("").trim().to_owned(),
            classname: entity.classname().to_owned(),
        }
    }

    /// The name, or the class and id for an entity with no name.
    pub fn short(&self, id: u32) -> String {
        if self.name.is_empty() {
            format!("{} #{id}", self.classname)
        } else {
            self.name.clone()
        }
    }
}

/// Every output in a map, findable by the entity it comes from and the entities it
/// reaches.
#[derive(Debug, Default)]
pub struct LogicIndex {
    pub wires: Vec<Wire>,
    outgoing: HashMap<u32, Vec<usize>>,
    incoming: HashMap<u32, Vec<usize>>,
    labels: HashMap<u32, Label>,
    /// Every targetname in the map with how many entities have it, sorted.
    pub names: Vec<(String, usize)>,
}

impl LogicIndex {
    /// The outputs of entity `id`, in file order.
    pub fn outputs_of(&self, id: u32) -> impl Iterator<Item = &Wire> {
        self.outgoing.get(&id).into_iter().flatten().map(|index| &self.wires[*index])
    }

    /// The outputs anywhere in the map that reach entity `id`.
    pub fn inputs_of(&self, id: u32) -> impl Iterator<Item = &Wire> {
        self.incoming.get(&id).into_iter().flatten().map(|index| &self.wires[*index])
    }

    /// What entity `id` is called.
    pub fn label(&self, id: u32) -> Option<&Label> {
        self.labels.get(&id)
    }

    /// What entity `id` is called in a list.
    pub fn short_label(&self, id: u32) -> String {
        self.label(id).map_or_else(|| format!("entity {id}"), |label| label.short(id))
    }

    /// How many outputs have an issue.
    pub fn issue_count(&self) -> usize {
        self.wires.iter().filter(|wire| !wire.issues.is_empty()).count()
    }

    /// Whether entity `id` takes part in the map's logic: it fires an output or one
    /// reaches it.
    pub fn involves(&self, id: u32) -> bool {
        self.outgoing.contains_key(&id) || self.incoming.contains_key(&id)
    }

    /// Works out the index of `vmf`. Without `game_data` only the targets are checked.
    pub fn build(vmf: &Vmf, game_data: Option<&GameData>) -> Self {
        let names = Names::new(vmf);
        let mut index = Self {
            names: names.counts(),
            ..Self::default()
        };
        for entity in vmf.entities() {
            let Some(source) = entity.id() else { continue };
            index.labels.insert(source, Label::of(entity));
            let source_class = game_data.and_then(|data| data.class(entity.classname()));
            for (row, connection) in entity.connections().into_iter().enumerate() {
                let wire = check(vmf, &names, game_data, source, source_class, row, connection);
                let at = index.wires.len();
                index.outgoing.entry(source).or_default().push(at);
                for target in &wire.targets {
                    index.incoming.entry(*target).or_default().push(at);
                }
                index.wires.push(wire);
            }
        }
        index
    }
}

/// The map's names and classes, for finding what a target reaches without walking every
/// entity.
struct Names {
    names: BTreeMap<String, Vec<u32>>,
    classes: BTreeMap<String, Vec<u32>>,
    /// The names of the map's instances, which prefix or end the names inside them.
    instances: Vec<String>,
}

impl Names {
    fn new(vmf: &Vmf) -> Self {
        let mut names: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        let mut classes: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        let mut instances = Vec::new();
        for entity in vmf.entities() {
            let Some(id) = entity.id() else { continue };
            let name = entity.get("targetname").unwrap_or("").trim().to_ascii_lowercase();
            let class = entity.classname().trim().to_ascii_lowercase();
            if class == "func_instance" && !name.is_empty() {
                instances.push(name.clone());
            }
            if !name.is_empty() {
                names.entry(name).or_default().push(id);
            }
            if !class.is_empty() {
                classes.entry(class).or_default().push(id);
            }
        }
        Self {
            names,
            classes,
            instances,
        }
    }

    fn counts(&self) -> Vec<(String, usize)> {
        self.names.iter().map(|(name, ids)| (name.clone(), ids.len())).collect()
    }

    fn find(map: &BTreeMap<String, Vec<u32>>, kind: &TargetKind) -> Vec<u32> {
        match kind {
            TargetKind::Exact(name) => map.get(name).cloned().unwrap_or_default(),
            TargetKind::Prefix(prefix) => map
                .range(prefix.clone()..)
                .take_while(|(name, _)| name.starts_with(prefix.as_str()))
                .flat_map(|(_, ids)| ids.iter().copied())
                .collect(),
            TargetKind::Empty | TargetKind::Runtime => Vec::new(),
        }
    }

    /// The entities a target reaches: by name, or by class when no name matches.
    fn resolve(&self, pattern: &TargetPattern) -> Vec<u32> {
        let named = Self::find(&self.names, &pattern.kind);
        if named.is_empty() {
            Self::find(&self.classes, &pattern.kind)
        } else {
            named
        }
    }

    /// Whether a target names something inside one of the map's instances, which carry
    /// the instance's name before or after their own, joined by a dash.
    fn in_instance(&self, target: &str) -> bool {
        let target = target.trim().to_ascii_lowercase();
        self.instances.iter().any(|instance| {
            target
                .strip_prefix(instance.as_str())
                .is_some_and(|rest| rest.starts_with('-'))
                || target
                    .strip_suffix(instance.as_str())
                    .is_some_and(|rest| rest.ends_with('-'))
        })
    }
}

/// The input or output called `name` among `ports`, ignoring case.
fn port<'a>(ports: &'a [Port], name: &str) -> Option<&'a Port> {
    ports.iter().find(|port| port.name.eq_ignore_ascii_case(name.trim()))
}

/// The parameter type of a universal input.
fn universal_input(name: &str) -> Option<&'static str> {
    UNIVERSAL_INPUTS
        .iter()
        .find(|(input, _, _)| input.eq_ignore_ascii_case(name.trim()))
        .map(|(_, kind, _)| *kind)
}

fn is_universal_output(name: &str) -> bool {
    UNIVERSAL_OUTPUTS.iter().any(|(output, _)| output.eq_ignore_ascii_case(name.trim()))
}

/// Whether a parameter type takes no value.
fn is_void(kind: &str) -> bool {
    kind.is_empty() || kind.eq_ignore_ascii_case("void")
}

/// What is wrong with `value` as a parameter of type `kind`, if anything.
pub fn parameter_problem(kind: &str, value: &str) -> Option<String> {
    let value = value.trim();
    let numbers = |count: std::ops::RangeInclusive<usize>| {
        let parts: Vec<&str> = value.split_whitespace().collect();
        count.contains(&parts.len()) && parts.iter().all(|part| part.parse::<f64>().is_ok())
    };
    let ok = match kind.to_ascii_lowercase().as_str() {
        "integer" | "int" => value.parse::<i64>().is_ok() || value.parse::<f64>().is_ok_and(|number| number.fract() == 0.0),
        "float" => value.parse::<f64>().is_ok(),
        "bool" | "boolean" => matches!(value.to_ascii_lowercase().as_str(), "0" | "1" | "true" | "false" | "yes" | "no"),
        "color255" => numbers(3..=4),
        "vector" | "angle" | "origin" => numbers(3..=3),
        _ => true,
    };
    (!ok).then(|| format!("\"{value}\" is not {}", kind_words(kind)))
}

/// A parameter type in words, with its article.
pub fn kind_words(kind: &str) -> &'static str {
    match kind.to_ascii_lowercase().as_str() {
        "integer" | "int" => "a whole number",
        "float" => "a number",
        "bool" | "boolean" => "0 or 1",
        "color255" => "a colour of three numbers from 0 to 255",
        "vector" | "origin" => "three numbers",
        "angle" => "three angles",
        "target_destination" | "target_source" | "target_name_or_class" | "ehandle" => "the name of an entity",
        "void" | "" => "nothing",
        _ => "a text value",
    }
}

#[allow(clippy::too_many_arguments)]
fn check(
    vmf: &Vmf,
    names: &Names,
    game_data: Option<&GameData>,
    source: u32,
    source_class: Option<&EntityClass>,
    row: usize,
    connection: Connection,
) -> Wire {
    let pattern = TargetPattern::new(&connection.target);
    let runtime = pattern.is_runtime();
    let to_self = connection.target.trim().eq_ignore_ascii_case("!self");
    let targets = if to_self { vec![source] } else { names.resolve(&pattern) };
    let instanced = targets.is_empty() && names.in_instance(&connection.target);
    let proxy = |text: &str| text.trim().to_ascii_lowercase().starts_with("instance:");
    let mut issues = Vec::new();
    let mut issue = |kind: IssueKind, text: String| issues.push(Issue { kind, text });

    if has_unsafe_text(&connection) {
        issue(
            IssueKind::UnsafeText,
            "A quotation mark or line break in an output can stop Hammer and the compilers reading the map".to_owned(),
        );
    }
    match &pattern.kind {
        TargetKind::Empty => issue(IssueKind::NoTarget, "No target entity is set".to_owned()),
        TargetKind::Prefix(prefix) if targets.is_empty() && !instanced => issue(
            IssueKind::MissingTarget,
            format!("No name or class in the map starts with \"{prefix}\""),
        ),
        TargetKind::Exact(_) if targets.is_empty() && !instanced => issue(
            IssueKind::MissingTarget,
            format!("Nothing in the map is called \"{}\"", connection.target.trim()),
        ),
        _ => {}
    }
    if connection.input.trim().is_empty() {
        issue(IssueKind::NoInput, "No input is set".to_owned());
    }

    let output_port = source_class.and_then(|class| port(&class.outputs, &connection.output));
    let output_known = output_port.is_some() || is_universal_output(&connection.output) || proxy(&connection.output);
    if let (Some(class), false) = (source_class, output_known) {
        issue(
            IssueKind::UnknownOutput,
            format!("{} has no output called {}", class.name, connection.output.trim()),
        );
    }
    let passes_value = output_port.is_some_and(|port| !is_void(&port.kind));

    let mut input_kind = universal_input(&connection.input).map(str::to_owned);
    if let (Some(data), false, false) = (game_data, connection.input.trim().is_empty(), proxy(&connection.input)) {
        let classes: Vec<Option<&EntityClass>> = targets
            .iter()
            .filter_map(|id| vmf.entity_by_id(*id))
            .map(|target| data.class(target.classname()))
            .collect();
        let found = classes
            .iter()
            .flatten()
            .find_map(|class| port(&class.inputs, &connection.input));
        if let Some(found) = found {
            input_kind = Some(found.kind.clone());
        } else if input_kind.is_none() && !classes.is_empty() && classes.iter().all(Option::is_some) {
            let mut class_names: Vec<&str> = classes.iter().flatten().map(|class| class.name.as_str()).collect();
            class_names.sort_unstable();
            class_names.dedup();
            issue(
                IssueKind::UnknownInput,
                format!("{} has no input called {}", class_names.join(", "), connection.input.trim()),
            );
        }
    }
    if let Some(kind) = input_kind.as_deref().filter(|kind| !is_void(kind)) {
        let parameter = connection.parameter.trim();
        if parameter.is_empty() {
            if source_class.is_some() && output_port.is_some() && !passes_value {
                issue(
                    IssueKind::MissingParameter,
                    format!(
                        "{} takes {}, and {} passes none",
                        connection.input.trim(),
                        kind_words(kind),
                        connection.output.trim()
                    ),
                );
            }
        } else if let Some(problem) = parameter_problem(kind, parameter) {
            issue(IssueKind::BadParameter, format!("{} takes {}: {problem}", connection.input.trim(), kind_words(kind)));
        }
    }
    Wire {
        source,
        row,
        connection,
        targets,
        runtime,
        instanced,
        input_kind,
        passes_value,
        issues,
    }
}

/// An output in words: what happens when it fires.
pub fn sentence(connection: &Connection) -> String {
    let mut text = format!(
        "When {} fires, send {} to {}",
        or_blank(&connection.output),
        or_blank(&connection.input),
        or_blank(&connection.target)
    );
    if !connection.parameter.trim().is_empty() {
        text.push_str(&format!(" with \"{}\"", connection.parameter.trim()));
    }
    if connection.delay > 0.0 {
        text.push_str(&format!(" after {}", seconds(connection.delay)));
    }
    match connection.refires {
        1 => text.push_str(", once only"),
        count if count > 1 => text.push_str(&format!(", at most {count} times")),
        _ => {}
    }
    if connection.input.trim().eq_ignore_ascii_case("AddOutput") {
        if let Some(added) = parse_add_output(&connection.parameter) {
            text.push_str(&format!(
                ". That adds: when {} fires, send {} to {}",
                added.output, added.input, added.target
            ));
        }
    }
    text.push('.');
    text
}

fn or_blank(text: &str) -> &str {
    if text.trim().is_empty() {
        "…"
    } else {
        text.trim()
    }
}

/// A delay as mappers say it, such as `0.5 s`.
pub fn seconds(delay: f64) -> String {
    format!("{} s", (delay * 1000.0).round() / 1000.0)
}

impl Editor {
    /// The open map's logic, worked out again only after the map or the game data
    /// changed.
    pub fn logic(&self) -> Arc<LogicIndex> {
        let Some(document) = &self.document else {
            return Arc::default();
        };
        let data = self.game_data.as_ref().map_or(0, |data| Arc::as_ptr(data) as usize);
        let key = (document.serial(), REVISION.load(Ordering::Relaxed), data);
        let mut cache = self.logic_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((cached, index)) = cache.as_ref() {
            if *cached == key {
                return Arc::clone(index);
            }
        }
        let index = Arc::new(LogicIndex::build(&document.vmf, self.game_data.as_deref()));
        *cache = Some((key, Arc::clone(&index)));
        index
    }

    /// Replaces the outputs of several entities as one undoable step.
    pub fn set_outputs_on(&mut self, outputs: Vec<(u32, Vec<Connection>)>) -> Result<(), String> {
        let mut edits = Vec::new();
        for (id, connections) in outputs {
            let entity = self.entity(id).ok_or_else(|| format!("no entity has id {id}"))?;
            if entity.connections() != connections {
                edits.push(mallet_vmf::edit::Edit::SetConnections {
                    entity: id,
                    connections,
                });
            }
        }
        match edits.len() {
            0 => Ok(()),
            1 => self.apply_edit(&edits.remove(0)),
            _ => self.apply_edit(&mallet_vmf::edit::Edit::Batch(edits)),
        }
    }
}

/// The key the cached index was worked out for: the document, the map revision and the
/// game data.
pub type LogicCache = std::sync::Mutex<Option<((u64, u64, usize), Arc<LogicIndex>)>>;

#[cfg(test)]
mod tests {
    use super::*;

    const FGD: &str = r#"
@PointClass = logic_relay : "Relay"
[
	targetname(target_source) : "Name"
	input Trigger(void) : "Fires OnTrigger."
	output OnTrigger(void) : "Fired by Trigger."
]
@PointClass = math_counter : "Counter"
[
	targetname(target_source) : "Name"
	input Add(integer) : "Adds to the count."
	input SetColor(color255) : "Sets a colour."
	output OutValue(integer) : "Fires with the count."
]
"#;

    fn map(outputs: &[&str]) -> Vmf {
        let connections: String = outputs.iter().map(|output| format!("\t\t{output}\n")).collect();
        let text = format!(
            r#"world
{{
	"id" "1"
	"classname" "worldspawn"
}}
entity
{{
	"id" "2"
	"classname" "logic_relay"
	"targetname" "relay"
	connections
	{{
{connections}	}}
}}
entity
{{
	"id" "3"
	"classname" "math_counter"
	"targetname" "count_a"
}}
entity
{{
	"id" "4"
	"classname" "math_counter"
	"targetname" "count_b"
}}
entity
{{
	"id" "5"
	"classname" "func_instance"
	"targetname" "lift"
}}
"#
        );
        Vmf::parse(&text).unwrap()
    }

    fn kinds(outputs: &[&str]) -> Vec<Vec<IssueKind>> {
        let data = GameData::parse(FGD).unwrap();
        LogicIndex::build(&map(outputs), Some(&data))
            .wires
            .iter()
            .map(|wire| wire.issues.iter().map(|issue| issue.kind).collect())
            .collect()
    }

    #[test]
    fn sound_outputs_have_no_issues() {
        let found = kinds(&[
            r#""OnTrigger" "count_a,Add,1,0,-1""#,
            r#""OnTrigger" "count_*,Add,2,0,-1""#,
            r#""OnTrigger" "math_counter,Add,3,0,-1""#,
            r#""OnTrigger" "!activator,Anything,,0,-1""#,
            r#""OnTrigger" "!self,Trigger,,0,-1""#,
            r#""OnTrigger" "lift-door,Open,,0,-1""#,
            r#""OnUser1" "count_a,Kill,,0,-1""#,
            r#""OnTrigger" "count_a,SetColor,255 0 0,0,-1""#,
        ]);
        assert!(found.iter().all(Vec::is_empty), "{found:?}");
    }

    #[test]
    fn mistakes_are_found() {
        let found = kinds(&[
            r#""OnTrigger" "nobody,Add,1,0,-1""#,
            r#""OnTrigger" "count_a,Explode,,0,-1""#,
            r#""OnBanana" "count_a,Add,1,0,-1""#,
            r#""OnTrigger" "count_a,Add,,0,-1""#,
            r#""OnTrigger" "count_a,Add,lots,0,-1""#,
            r#""OnTrigger" ",Add,1,0,-1""#,
            r#""OnTrigger" "nothing*,Add,1,0,-1""#,
        ]);
        assert_eq!(
            found,
            [
                vec![IssueKind::MissingTarget],
                vec![IssueKind::UnknownInput],
                vec![IssueKind::UnknownOutput],
                vec![IssueKind::MissingParameter],
                vec![IssueKind::BadParameter],
                vec![IssueKind::NoTarget],
                vec![IssueKind::MissingTarget],
            ]
        );
    }

    #[test]
    fn outputs_are_found_from_both_ends() {
        let index = LogicIndex::build(&map(&[r#""OnTrigger" "count_*,Add,1,0,-1""#, r#""OnTrigger" "!self,Trigger,,0,-1""#]), None);
        assert_eq!(index.outputs_of(2).count(), 2);
        assert_eq!(index.wires[0].targets, [3, 4]);
        assert_eq!(index.inputs_of(4).count(), 1);
        assert_eq!(index.inputs_of(2).count(), 1);
        assert!(!index.involves(5));
        assert_eq!(index.short_label(3), "count_a");
    }

    #[test]
    fn parameters_are_checked_by_type() {
        assert!(parameter_problem("integer", "12").is_none());
        assert!(parameter_problem("integer", "1.5").is_some());
        assert!(parameter_problem("float", "1.5").is_none());
        assert!(parameter_problem("bool", "maybe").is_some());
        assert!(parameter_problem("color255", "255 128 0").is_none());
        assert!(parameter_problem("color255", "red").is_some());
        assert!(parameter_problem("string", "anything at all").is_none());
    }
}
