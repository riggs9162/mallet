//! Runs the material proxies that move, pulse and recolour a material over time.
//!
//! A VMT's `Proxies` block lists small programs the game runs every frame. Each reads
//! numbers or material variables and writes a material variable. [`Motion`] holds the
//! ones the editor can run without a game: those driven by time alone.

use std::collections::HashMap;
use std::f64::consts::TAU;

use mallet_kv::Block;

use crate::material::{material_color, material_pair, TextureTransform, DEFAULT_EMISSIVE_SCROLL};

/// The most proxies of one material the editor runs.
const MAX_STEPS: usize = 256;
/// The exponent that turns a colour on screen into an amount of light.
const SCREEN_GAMMA: f64 = 2.2;

/// A material variable's value.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Value {
    Number(f64),
    Vector([f64; 3]),
    Matrix(Placement),
}

/// A texture transform in the precision the proxies work in: `uv' = matrix * uv +
/// offset`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placement {
    matrix: [[f64; 2]; 2],
    offset: [f64; 2],
}

impl Placement {
    const IDENTITY: Self = Self {
        matrix: [[1.0, 0.0], [0.0, 1.0]],
        offset: [0.0, 0.0],
    };

    fn from_transform(transform: TextureTransform) -> Self {
        Self {
            matrix: transform.matrix.map(|row| row.map(f64::from)),
            offset: transform.offset.map(f64::from),
        }
    }

    /// The transform for a graphics card. Textures repeat, so only the fraction of the
    /// offset is kept, which stays exact however long the editor has been open.
    fn transform(self) -> TextureTransform {
        TextureTransform {
            matrix: self.matrix.map(|row| row.map(|value| value as f32)),
            offset: self.offset.map(|value| value.rem_euclid(1.0) as f32),
        }
    }

    /// Scales about `center`, turns about it by `degrees`, then moves by `translate`, as
    /// the `TextureTransform` proxy builds its matrix.
    fn from_parts(center: [f64; 2], scale: [f64; 2], degrees: f64, translate: [f64; 2]) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let matrix = [[cos * scale[0], -sin * scale[1]], [sin * scale[0], cos * scale[1]]];
        let offset = std::array::from_fn(|row| {
            center[row] + translate[row] - matrix[row][0] * center[0] - matrix[row][1] * center[1]
        });
        Self { matrix, offset }
    }
}

/// What a proxy reads: a number written in the VMT, or a variable, or one component of
/// a vector variable.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Input {
    Number(f64),
    Variable(usize, Option<usize>),
}

/// Where a proxy writes: a variable, or one component of a vector variable.
type Target = (usize, Option<usize>);

/// The sums the arithmetic proxies do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sum {
    Add,
    Subtract,
    Multiply,
    Divide,
}

/// One proxy, as the game's own source runs it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// `Sine`: swings between `least` and `most` once every `period` seconds.
    Sine {
        period: Input,
        most: Input,
        least: Input,
        offset: Input,
        result: Target,
    },
    /// `LinearRamp`: grows by `rate` a second from `initial`.
    Ramp { rate: Input, initial: Input, result: Target },
    /// `CurrentTime`.
    Time { result: Target },
    /// `Add`, `Subtract`, `Multiply` and `Divide`.
    Sum {
        sum: Sum,
        first: Input,
        second: Input,
        result: Target,
    },
    /// `Equals`: copies a value.
    Copy { source: Input, result: Target },
    /// `Clamp`.
    Clamp {
        least: Input,
        most: Input,
        source: Input,
        result: Target,
    },
    /// `Abs`.
    Absolute { source: Input, result: Target },
    /// `Frac`.
    Fraction { source: Input, result: Target },
    /// `TextureScroll` on a transform: moves the texture `rate` of its size a second
    /// along `angle`, drawn `scale` times as often.
    Scroll {
        rate: f64,
        angle: f64,
        scale: f64,
        result: usize,
    },
    /// `TextureTransform`: builds a transform from variables.
    Transform {
        center: Option<usize>,
        scale: Option<usize>,
        rotate: Option<usize>,
        translate: Option<usize>,
        result: usize,
    },
}

impl Step {
    /// The variables the step reads, and the one it writes.
    fn variables(self) -> ([Option<usize>; 4], Target) {
        let slot = |input: Input| match input {
            Input::Variable(slot, _) => Some(slot),
            Input::Number(_) => None,
        };
        match self {
            Self::Sine {
                period,
                most,
                least,
                offset,
                result,
            } => ([slot(period), slot(most), slot(least), slot(offset)], result),
            Self::Ramp { rate, initial, result } => ([slot(rate), slot(initial), None, None], result),
            Self::Time { result } => ([None; 4], result),
            Self::Sum {
                first, second, result, ..
            } => ([slot(first), slot(second), None, None], result),
            Self::Copy { source, result } | Self::Absolute { source, result } | Self::Fraction { source, result } => {
                ([slot(source), None, None, None], result)
            }
            Self::Clamp {
                least,
                most,
                source,
                result,
            } => ([slot(least), slot(most), slot(source), None], result),
            Self::Scroll { result, .. } => ([None; 4], (result, None)),
            Self::Transform {
                center,
                scale,
                rotate,
                translate,
                result,
            } => ([center, scale, rotate, translate], (result, None)),
        }
    }
}

/// The proxies of a material that the editor runs, with the variables they work on.
#[derive(Debug, Clone, PartialEq)]
pub struct Motion {
    steps: Vec<Step>,
    variables: Vec<Value>,
    base: Option<usize>,
    second: Option<usize>,
    alpha: Option<usize>,
    color: Option<usize>,
    glow: Option<usize>,
    emissive_tint: Option<usize>,
    emissive_strength: Option<usize>,
    emissive_scroll: Option<usize>,
    time: Option<usize>,
}

/// What a material's proxies have made of it at one moment. `None` for what no proxy
/// drives.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Moved {
    /// `$basetexturetransform`, or `$bumptransform` on water.
    pub base: Option<TextureTransform>,
    /// `$texture2transform`.
    pub second: Option<TextureTransform>,
    /// `$alpha`, from 0 to 1.
    pub alpha: Option<f32>,
    /// `$color`, as an amount of light.
    pub color: Option<[f32; 3]>,
    /// `$selfillumtint`.
    pub glow: Option<[f32; 3]>,
    /// `$emissiveblendtint`, as an amount of light.
    pub emissive_tint: Option<[f32; 3]>,
    /// `$emissiveblendstrength`, from 0 to 1.
    pub emissive_strength: Option<f32>,
    /// `$emissiveblendscrollvector`.
    pub emissive_scroll: Option<[f32; 2]>,
    /// `$time`, which the shader's scroll goes by in place of the clock when it is above 0.
    pub time: Option<f64>,
}

impl Moved {
    /// Whether a proxy drives a value of the material's emissive blend.
    pub fn drives_emissive(&self) -> bool {
        self.emissive_tint.is_some() || self.emissive_strength.is_some() || self.emissive_scroll.is_some()
    }
}

/// Collects the variables proxies name, giving each a slot and the value the VMT starts
/// it with.
struct Variables<'a> {
    block: &'a Block,
    slots: HashMap<String, usize>,
    values: Vec<Value>,
    written: Vec<bool>,
    /// The variables whose value the editor cannot know: those a proxy it does not run
    /// writes, and those worked out from them.
    unknown: Vec<bool>,
}

impl Variables<'_> {
    /// The slot of the variable `name`, without any `[n]` component.
    fn slot(&mut self, name: &str) -> usize {
        let key = name.trim().to_ascii_lowercase();
        if let Some(slot) = self.slots.get(&key) {
            return *slot;
        }
        let value = self.block.get(&key).and_then(initial_value).unwrap_or(match key.as_str() {
            "$color" | "$color2" | "$selfillumtint" | "$emissiveblendtint" => Value::Vector([1.0; 3]),
            "$emissiveblendscrollvector" => {
                let [x, y] = DEFAULT_EMISSIVE_SCROLL.map(f64::from);
                Value::Vector([x, y, 0.0])
            }
            "$alpha" => Value::Number(1.0),
            name if name.ends_with("transform") => Value::Matrix(Placement::IDENTITY),
            _ => Value::Number(0.0),
        });
        self.values.push(value);
        self.written.push(false);
        self.unknown.push(false);
        self.slots.insert(key, self.values.len() - 1);
        self.values.len() - 1
    }

    /// A variable a proxy names as `$name` or `$name[n]`.
    fn variable(&mut self, text: &str) -> Option<(usize, Option<usize>)> {
        let text = text.trim();
        if !text.starts_with('$') {
            return None;
        }
        match text.split_once('[') {
            Some((name, index)) => {
                let component = index.trim_end_matches(']').trim().parse::<usize>().ok().filter(|index| *index < 3)?;
                Some((self.slot(name), Some(component)))
            }
            None => Some((self.slot(text), None)),
        }
    }

    /// What a proxy reads from `key`: a number, a variable, or `default` when the key is
    /// left out.
    fn input(&mut self, proxy: &Block, key: &str, default: f64) -> Input {
        let Some(text) = proxy.get(key) else {
            return Input::Number(default);
        };
        match text.trim().parse::<f64>() {
            Ok(number) if number.is_finite() => Input::Number(number),
            _ => self
                .variable(text)
                .map_or(Input::Number(default), |(slot, component)| Input::Variable(slot, component)),
        }
    }

    /// The variable a proxy writes its result to, marked as written.
    fn target(&mut self, proxy: &Block, key: &str) -> Option<Target> {
        let target = self.variable(proxy.get(key)?)?;
        self.written[target.0] = true;
        Some(target)
    }

    /// The variable `key` of a proxy names, if it names one.
    fn named(&mut self, proxy: &Block, key: &str) -> Option<usize> {
        let text = proxy.get(key)?;
        self.variable(text).map(|(slot, _)| slot)
    }

    /// The slot of `name` when a proxy writes it and what it writes is known.
    fn driven(&self, name: &str) -> Option<usize> {
        self.slots
            .get(name)
            .copied()
            .filter(|slot| self.written[*slot] && !self.unknown[*slot])
    }

    /// Marks what a proxy the editor does not run would have written as unknown.
    fn skip(&mut self, proxy: &Block) {
        for key in ["resultvar", "texturescrollvar"] {
            if let Some((slot, _)) = proxy.get(key).and_then(|text| self.variable(text)) {
                self.unknown[slot] = true;
            }
        }
    }

    /// Takes in a step: when it reads an unknown variable its result is unknown too and
    /// the step is dropped, otherwise a step that writes a whole variable makes it known.
    fn admit(&mut self, step: Step) -> Option<Step> {
        let (reads, (slot, component)) = step.variables();
        if reads.iter().flatten().any(|read| self.unknown[*read]) {
            self.unknown[slot] = true;
            return None;
        }
        if component.is_none() {
            self.unknown[slot] = false;
        }
        (!self.unknown[slot]).then_some(step)
    }
}

/// The value a VMT gives a variable: a number, a vector in brackets, or a transform.
fn initial_value(text: &str) -> Option<Value> {
    let text = text.trim();
    if let Ok(number) = text.parse::<f64>() {
        return number.is_finite().then_some(Value::Number(number));
    }
    if text.starts_with('[') || text.starts_with('{') {
        if let Some(color) = material_color(text) {
            return Some(Value::Vector(color.map(f64::from)));
        }
        return material_pair(text).map(|[x, y]| Value::Vector([f64::from(x), f64::from(y), 0.0]));
    }
    TextureTransform::parse(text).map(|transform| Value::Matrix(Placement::from_transform(transform)))
}

impl Motion {
    /// Reads the proxies of a material's block. `None` when none of them drives
    /// something the editor shows. Proxies the editor cannot run, such as those that ask
    /// the game about a player or an entity, are left out; what they would have written,
    /// and whatever is worked out from that, keeps the value the VMT gives it.
    /// `base` is the variable that places the texture the material is drawn with.
    pub(crate) fn read(block: &Block, base: &str) -> Option<Self> {
        let mut variables = Variables {
            block,
            slots: HashMap::new(),
            values: Vec::new(),
            written: Vec::new(),
            unknown: Vec::new(),
        };
        let mut steps = Vec::new();
        for proxy in block.blocks_named("proxies").flat_map(Block::blocks).take(MAX_STEPS) {
            match read_step(proxy, &mut variables) {
                Some(step) => steps.extend(variables.admit(step)),
                None => variables.skip(proxy),
            }
        }
        let motion = Self {
            base: variables.driven(base),
            second: variables.driven("$texture2transform"),
            alpha: variables.driven("$alpha"),
            color: variables.driven("$color"),
            glow: variables.driven("$selfillumtint"),
            emissive_tint: variables.driven("$emissiveblendtint"),
            emissive_strength: variables.driven("$emissiveblendstrength"),
            emissive_scroll: variables.driven("$emissiveblendscrollvector"),
            time: variables.driven("$time"),
            steps,
            variables: variables.values,
        };
        let shows = [
            motion.base,
            motion.second,
            motion.alpha,
            motion.color,
            motion.glow,
            motion.emissive_tint,
            motion.emissive_strength,
            motion.emissive_scroll,
        ];
        shows.iter().any(Option::is_some).then_some(motion)
    }

    /// Whether a proxy drives `$basetexturetransform`.
    pub fn moves_base(&self) -> bool {
        self.base.is_some()
    }

    /// Whether a proxy drives `$color`.
    pub fn colors(&self) -> bool {
        self.color.is_some()
    }

    /// Whether a proxy drives `$emissiveblendstrength`, so a glow that starts dark can
    /// light up.
    pub fn drives_emissive_strength(&self) -> bool {
        self.emissive_strength.is_some()
    }

    /// Runs the proxies as they stand `seconds` after the game started.
    pub fn at(&self, seconds: f64) -> Moved {
        let mut values = self.variables.clone();
        for step in &self.steps {
            run_step(*step, seconds, &mut values);
        }
        let matrix = |slot: Option<usize>| match values[slot?] {
            Value::Matrix(placement) => Some(placement.transform()),
            _ => None,
        };
        let vector = |slot: Option<usize>| Some(vector_of(values[slot?]).map(|channel| channel.max(0.0)));
        Moved {
            base: matrix(self.base),
            second: matrix(self.second),
            alpha: self.alpha.map(|slot| number_of(values[slot], None).clamp(0.0, 1.0) as f32),
            color: vector(self.color).map(|color| color.map(|channel| channel.powf(SCREEN_GAMMA) as f32)),
            glow: vector(self.glow).map(|glow| glow.map(|channel| channel as f32)),
            emissive_tint: vector(self.emissive_tint).map(|tint| tint.map(|channel| channel as f32)),
            emissive_strength: self
                .emissive_strength
                .map(|slot| number_of(values[slot], None).clamp(0.0, 1.0) as f32),
            emissive_scroll: self
                .emissive_scroll
                .map(|slot| pair_of(values[slot]).map(|rate| rate as f32)),
            time: self.time.map(|slot| number_of(values[slot], None)),
        }
    }
}

/// Reads one proxy block; `None` for those the editor does not run.
fn read_step(proxy: &Block, variables: &mut Variables<'_>) -> Option<Step> {
    let number = |key: &str, default: f64| {
        proxy
            .get(key)
            .and_then(|text| text.trim().parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .unwrap_or(default)
    };
    let name = proxy.name.to_ascii_lowercase();
    let sum = match name.as_str() {
        "add" => Some(Sum::Add),
        "subtract" => Some(Sum::Subtract),
        "multiply" => Some(Sum::Multiply),
        "divide" => Some(Sum::Divide),
        _ => None,
    };
    if let Some(sum) = sum {
        return Some(Step::Sum {
            sum,
            first: variables.input(proxy, "srcvar1", 0.0),
            second: variables.input(proxy, "srcvar2", 0.0),
            result: variables.target(proxy, "resultvar")?,
        });
    }
    match name.as_str() {
        "sine" => Some(Step::Sine {
            period: variables.input(proxy, "sineperiod", 1.0),
            most: variables.input(proxy, "sinemax", 1.0),
            least: variables.input(proxy, "sinemin", 0.0),
            offset: variables.input(proxy, "timeoffset", 0.0),
            result: variables.target(proxy, "resultvar")?,
        }),
        "linearramp" => Some(Step::Ramp {
            rate: variables.input(proxy, "rate", 1.0),
            initial: variables.input(proxy, "initialvalue", 0.0),
            result: variables.target(proxy, "resultvar")?,
        }),
        "currenttime" => Some(Step::Time {
            result: variables.target(proxy, "resultvar")?,
        }),
        "equals" => Some(Step::Copy {
            source: variables.input(proxy, "srcvar1", 0.0),
            result: variables.target(proxy, "resultvar")?,
        }),
        "clamp" => Some(Step::Clamp {
            least: variables.input(proxy, "min", 0.0),
            most: variables.input(proxy, "max", 1.0),
            source: variables.input(proxy, "srcvar1", 0.0),
            result: variables.target(proxy, "resultvar")?,
        }),
        "abs" => Some(Step::Absolute {
            source: variables.input(proxy, "srcvar1", 0.0),
            result: variables.target(proxy, "resultvar")?,
        }),
        "frac" => Some(Step::Fraction {
            source: variables.input(proxy, "srcvar1", 0.0),
            result: variables.target(proxy, "resultvar")?,
        }),
        "texturescroll" => {
            let (result, _) = variables.target(proxy, "texturescrollvar")?;
            matches!(variables.values[result], Value::Matrix(_)).then(|| Step::Scroll {
                rate: number("texturescrollrate", 1.0),
                angle: number("texturescrollangle", 0.0),
                scale: number("texturescale", 1.0),
                result,
            })
        }
        "texturetransform" => {
            let (result, _) = variables.target(proxy, "resultvar")?;
            matches!(variables.values[result], Value::Matrix(_)).then(|| Step::Transform {
                center: variables.named(proxy, "centervar"),
                scale: variables.named(proxy, "scalevar"),
                rotate: variables.named(proxy, "rotatevar"),
                translate: variables.named(proxy, "translatevar"),
                result,
            })
        }
        _ => None,
    }
}

/// A value as one number: a vector gives its first component, or the one asked for.
fn number_of(value: Value, component: Option<usize>) -> f64 {
    match value {
        Value::Number(number) => number,
        Value::Vector(vector) => vector[component.unwrap_or(0)],
        Value::Matrix(_) => 0.0,
    }
}

/// A value as a vector: a number counts for every component.
fn vector_of(value: Value) -> [f64; 3] {
    match value {
        Value::Number(number) => [number; 3],
        Value::Vector(vector) => vector,
        Value::Matrix(_) => [0.0; 3],
    }
}

/// A value as the two numbers a transform takes for its centre, scale or move.
fn pair_of(value: Value) -> [f64; 2] {
    let [x, y, _] = vector_of(value);
    [x, y]
}

fn read(input: Input, values: &[Value]) -> f64 {
    match input {
        Input::Number(number) => number,
        Input::Variable(slot, component) => number_of(values[slot], component),
    }
}

/// Writes a number as the game's proxies do: into one component of a vector, into all
/// of them, or as the variable's value.
fn write((slot, component): Target, number: f64, values: &mut [Value]) {
    values[slot] = match (values[slot], component) {
        (Value::Vector(mut vector), Some(component)) => {
            vector[component] = number;
            Value::Vector(vector)
        }
        (Value::Vector(_), None) => Value::Vector([number; 3]),
        (Value::Matrix(placement), _) => Value::Matrix(placement),
        (Value::Number(_), _) => Value::Number(number),
    };
}

fn run_step(step: Step, seconds: f64, values: &mut [Value]) {
    match step {
        Step::Sine {
            period,
            most,
            least,
            offset,
            result,
        } => {
            let period = Some(read(period, values)).filter(|period| *period != 0.0).unwrap_or(1.0);
            let (most, least) = (read(most, values), read(least, values));
            let swing = (TAU * (seconds - read(offset, values)) / period).sin() * 0.5 + 0.5;
            write(result, (most - least) * swing + least, values);
        }
        Step::Ramp { rate, initial, result } => {
            write(result, read(rate, values) * seconds + read(initial, values), values);
        }
        Step::Time { result } => write(result, seconds, values),
        Step::Sum {
            sum,
            first,
            second,
            result,
        } => {
            let (first, second) = (read(first, values), read(second, values));
            let number = match sum {
                Sum::Add => first + second,
                Sum::Subtract => first - second,
                Sum::Multiply => first * second,
                Sum::Divide if second != 0.0 => first / second,
                Sum::Divide => first,
            };
            write(result, number, values);
        }
        Step::Copy { source, result } => write(result, read(source, values), values),
        Step::Clamp {
            least,
            most,
            source,
            result,
        } => {
            let (least, most) = (read(least, values), read(most, values));
            let (least, most) = (least.min(most), least.max(most));
            write(result, read(source, values).clamp(least, most), values);
        }
        Step::Absolute { source, result } => write(result, read(source, values).abs(), values),
        Step::Fraction { source, result } => write(result, read(source, values).rem_euclid(1.0), values),
        Step::Scroll {
            rate,
            angle,
            scale,
            result,
        } => {
            let (sin, cos) = angle.to_radians().sin_cos();
            values[result] = Value::Matrix(Placement {
                matrix: [[scale, 0.0], [0.0, scale]],
                offset: [(seconds * cos * rate).rem_euclid(1.0), (seconds * sin * rate).rem_euclid(1.0)],
            });
        }
        Step::Transform {
            center,
            scale,
            rotate,
            translate,
            result,
        } => {
            let pair = |slot: Option<usize>, default: [f64; 2]| slot.map_or(default, |slot| pair_of(values[slot]));
            let scale = match scale.map(|slot| values[slot]) {
                Some(Value::Number(number)) => [number; 2],
                Some(value) => pair_of(value),
                None => [1.0; 2],
            };
            let degrees = rotate.map_or(0.0, |slot| number_of(values[slot], None));
            values[result] = Value::Matrix(Placement::from_parts(
                pair(center, [0.5; 2]),
                scale,
                degrees,
                pair(translate, [0.0; 2]),
            ));
        }
    }
}
