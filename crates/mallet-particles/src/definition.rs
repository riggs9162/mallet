//! The particle systems of a PCF file as they are written: each with its own settings,
//! its functions and the systems it starts as children.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use glam::Vec3;

use crate::dmx::{self, DmxError, Element, Value};

/// The element type of a particle system.
const SYSTEM_KIND: &str = "DmeParticleSystemDefinition";

/// What a function of a particle system does, and when it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FunctionKind {
    Renderer,
    Operator,
    Initializer,
    Emitter,
    Force,
    Constraint,
}

impl FunctionKind {
    pub const ALL: [Self; 6] = [
        Self::Renderer,
        Self::Operator,
        Self::Initializer,
        Self::Emitter,
        Self::Force,
        Self::Constraint,
    ];

    /// The attribute of a system that lists its functions of this kind.
    fn attribute(self) -> &'static str {
        match self {
            Self::Renderer => "renderers",
            Self::Operator => "operators",
            Self::Initializer => "initializers",
            Self::Emitter => "emitters",
            Self::Force => "forces",
            Self::Constraint => "constraints",
        }
    }

    /// What the kind is called in messages.
    pub fn label(self) -> &'static str {
        match self {
            Self::Renderer => "renderer",
            Self::Operator => "operator",
            Self::Initializer => "initializer",
            Self::Emitter => "emitter",
            Self::Force => "force",
            Self::Constraint => "constraint",
        }
    }
}

/// The settings every function has for fading it in and out, which are 0 nearly always
/// and then are not kept.
const FADES: [&str; 5] = [
    "operator start fadein",
    "operator end fadein",
    "operator start fadeout",
    "operator end fadeout",
    "operator fade oscillate",
];

/// Named settings, looked up without regard to case. A setting that is missing or of
/// another type gives the default, as in the game. A game with its add-ons has thousands of
/// systems with a hundred settings each, so they are kept small: sorted by name in one
/// piece, with names shared by all systems of a file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings(Box<[(Arc<str>, Value)]>);

/// The names used in a file, each kept once.
#[derive(Default)]
struct SharedNames(HashSet<Arc<str>>);

impl SharedNames {
    fn share(&mut self, name: &str) -> Arc<str> {
        if let Some(known) = self.0.get(name) {
            return Arc::clone(known);
        }
        let name: Arc<str> = name.into();
        self.0.insert(Arc::clone(&name));
        name
    }

    /// The settings `kept` picks from an element's attributes.
    fn settings(&mut self, attributes: &HashMap<String, Value>, kept: impl Fn(&str) -> bool) -> Settings {
        let idle = |name: &str, value: &Value| *value == Value::Float(0.0) && FADES.contains(&name);
        let mut settings: Vec<(Arc<str>, Value)> = attributes
            .iter()
            .filter(|(name, value)| kept(name) && !idle(name, value))
            .map(|(name, value)| (self.share(name), value.clone()))
            .collect();
        settings.sort_by(|a, b| a.0.cmp(&b.0));
        Settings(settings.into())
    }
}

impl Settings {
    fn get(&self, name: &str) -> Option<&Value> {
        let at = self.0.binary_search_by(|(known, _)| known.as_ref().cmp(name)).ok()?;
        Some(&self.0[at].1)
    }

    pub fn float(&self, name: &str, default: f32) -> f32 {
        match self.get(name) {
            Some(Value::Float(value)) => *value,
            Some(Value::Int(value)) => *value as f32,
            _ => default,
        }
    }

    pub fn int(&self, name: &str, default: i32) -> i32 {
        match self.get(name) {
            Some(Value::Int(value)) => *value,
            Some(Value::Float(value)) => *value as i32,
            _ => default,
        }
    }

    pub fn bool(&self, name: &str, default: bool) -> bool {
        match self.get(name) {
            Some(Value::Bool(value)) => *value,
            Some(Value::Int(value)) => *value != 0,
            _ => default,
        }
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        match self.get(name) {
            Some(Value::Text(value)) => Some(value),
            _ => None,
        }
    }

    pub fn vector(&self, name: &str, default: Vec3) -> Vec3 {
        match self.get(name) {
            Some(Value::Vector(value)) if value.len() >= 3 => Vec3::new(value[0], value[1], value[2]),
            _ => default,
        }
    }

    pub fn color(&self, name: &str, default: [u8; 4]) -> [u8; 4] {
        match self.get(name) {
            Some(Value::Color(value)) => *value,
            _ => default,
        }
    }

    /// The settings by name, in alphabetical order.
    pub fn sorted(&self) -> Vec<(&str, &Value)> {
        self.0.iter().map(|(name, value)| (name.as_ref(), value)).collect()
    }
}

/// One function of a particle system, such as `Movement Basic`.
#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    pub kind: FunctionKind,
    pub name: Arc<str>,
    pub settings: Settings,
}

/// A system that another starts along with itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Child {
    /// The child's name in lower case.
    pub system: String,
    /// How many seconds after its parent it starts.
    pub delay: f32,
}

/// A particle system as its file describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Definition {
    pub name: String,
    pub settings: Settings,
    pub functions: Vec<Function>,
    pub children: Vec<Child>,
}

impl Definition {
    /// The material the system is drawn with, without `materials/` and the ending.
    pub fn material(&self) -> String {
        let written = self.settings.text("material").unwrap_or("vgui/white");
        let path = written.replace('\\', "/").to_ascii_lowercase();
        let path = path.trim_start_matches('/').trim_start_matches("materials/");
        path.strip_suffix(".vmt").unwrap_or(path).to_owned()
    }

    /// The control points its functions name in their settings, in no order.
    pub fn read_points(&self) -> Vec<usize> {
        let names_point = |name: &str| {
            let name = name.replace('_', " ");
            name.contains("control point")
                && !["parent", "location", "offset", "movement", "rendering", "count", "scale", "from", "normals"]
                    .iter()
                    .any(|other| name.contains(other))
                || name == "input control point number"
        };
        self.functions
            .iter()
            .flat_map(|function| function.settings.sorted())
            .filter(|(name, _)| names_point(name))
            .filter_map(|(_, value)| match value {
                Value::Int(point) => usize::try_from(*point).ok(),
                _ => None,
            })
            .filter(|point| *point < crate::sim::CONTROL_POINTS)
            .collect()
    }

    /// The functions of one kind, in the order they are written.
    pub fn of_kind(&self, kind: FunctionKind) -> impl Iterator<Item = &Function> {
        self.functions.iter().filter(move |function| function.kind == kind)
    }
}

/// Reads the particle systems of a PCF file, in the order they are written.
pub fn read_pcf(data: &[u8]) -> Result<Vec<Definition>, DmxError> {
    let elements = dmx::read(data)?;
    let mut names = SharedNames::default();
    Ok(elements
        .iter()
        .filter(|element| element.kind.eq_ignore_ascii_case(SYSTEM_KIND))
        .map(|element| definition(element, &elements, &mut names))
        .collect())
}

/// The elements an attribute lists.
fn listed<'a>(element: &'a Element, name: &str, elements: &'a [Element]) -> impl Iterator<Item = &'a Element> {
    let values: &[Value] = match element.attributes.get(name) {
        Some(Value::Array(values)) => values,
        _ => &[],
    };
    values.iter().filter_map(|value| match value {
        Value::Element(Some(index)) => elements.get(*index),
        _ => None,
    })
}

fn definition(element: &Element, elements: &[Element], names: &mut SharedNames) -> Definition {
    let lists = |name: &str| name == "children" || FunctionKind::ALL.iter().any(|kind| kind.attribute() == name);
    let mut functions = Vec::new();
    for kind in FunctionKind::ALL {
        functions.extend(listed(element, kind.attribute(), elements).map(|function| Function {
            kind,
            name: match function.attributes.get("functionname") {
                Some(Value::Text(name)) => names.share(name),
                _ => names.share(&function.name),
            },
            settings: names.settings(&function.attributes, |name| name != "functionname"),
        }));
    }
    functions.shrink_to_fit();
    let children = listed(element, "children", elements)
        .filter_map(|child| {
            let Some(Value::Element(Some(system))) = child.attributes.get("child") else {
                return None;
            };
            Some(Child {
                system: elements.get(*system)?.name.to_ascii_lowercase(),
                delay: match child.attributes.get("delay") {
                    Some(Value::Float(delay)) => *delay,
                    _ => 0.0,
                },
            })
        })
        .collect();
    Definition {
        name: element.name.clone(),
        settings: names.settings(&element.attributes, |name| !lists(name)),
        functions,
        children,
    }
}
