//! Reads the `sound.Add` calls in a Garry's Mod Lua file without running it.
//!
//! [`lua_sounds`] reads the source as Lua tokens: comments are dropped in every style GMod
//! accepts (`--`, `//`, `--[[ ]]`, `--[==[ ]==]` and `/* */`), and string literals are read
//! with their escapes. A `sound.Add({ ... })` call whose table is made of literals becomes a
//! [`ScriptSound`]. A value that is not a plain literal is unknown: a call whose `name` or
//! `sound` is unknown is skipped, and any other unknown field keeps its default.

use crate::sound::{text_to_soundlevel, Interval, ScriptSound, PITCH_NORM, SOUNDLEVEL_NORM};

/// How deeply tables may nest before a nested table is skipped rather than read.
const MAX_DEPTH: usize = 32;

/// Lua's reserved words, which are never a literal value.
const KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in", "local", "nil",
    "not", "or", "repeat", "return", "then", "true", "until", "while",
];

/// Whether Lua text is worth scanning: it mentions `sound.Add`.
pub fn mentions_sounds(text: &str) -> bool {
    text.contains("sound.Add")
}

/// The sounds the Lua file `file` registers with `sound.Add` using a table of literals, in the
/// order they appear. Nothing is executed, and a call that cannot be read is skipped.
pub fn lua_sounds(file: &str, text: &str) -> Vec<ScriptSound> {
    let tokens = tokenize(text);
    (0..tokens.len())
        .filter_map(|index| {
            let open = add_call_table(&tokens, index)?;
            let mut parser = Parser {
                tokens: &tokens,
                pos: open,
            };
            let table = parser.table(0)?;
            script_sound(&table, file)
        })
        .collect()
}

/// One token of Lua source, with the byte range it was read from.
struct Token {
    kind: Kind,
    start: usize,
    end: usize,
}

/// What a token is.
enum Kind {
    /// An identifier or keyword.
    Name(String),
    /// A string literal, with its escapes read.
    Text(String),
    /// A number literal, as written.
    Number(String),
    /// An operator or punctuation mark.
    Symbol(&'static str),
}

/// What the reader found at one position of the source.
enum Step {
    /// A token, which ends where reading goes on.
    Found(Token),
    /// Space or a comment, after which reading goes on at this position.
    Skip(usize),
    /// A string or block comment that never ends, so the source is not read any further.
    Stop,
}

/// Reads the whole source into tokens. Reading stops early at an unterminated string or
/// comment, keeping the tokens read before it.
fn tokenize(text: &str) -> Vec<Token> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        match read(bytes, pos) {
            Step::Found(token) => {
                pos = token.end;
                tokens.push(token);
            }
            Step::Skip(next) => pos = next,
            Step::Stop => break,
        }
    }
    tokens
}

/// Reads what starts at `pos`.
fn read(bytes: &[u8], pos: usize) -> Step {
    let Some(&byte) = bytes.get(pos) else {
        return Step::Stop;
    };
    let next = bytes.get(pos + 1).copied();
    if byte.is_ascii_whitespace() || byte == 0x0b {
        return Step::Skip(pos + 1);
    }
    if starts_comment(byte, next) {
        return comment_end(bytes, pos).map_or(Step::Stop, Step::Skip);
    }
    if byte == b'"' || byte == b'\'' {
        return short_string(bytes, pos).map_or(Step::Stop, |(text, end)| token_step(Kind::Text(text), pos, end));
    }
    if let Some((level, body)) = long_open(bytes, pos) {
        return long_string(bytes, body, level)
            .map_or(Step::Stop, |(text, end)| token_step(Kind::Text(text), pos, end));
    }
    if byte.is_ascii_digit() || (byte == b'.' && next.is_some_and(|digit| digit.is_ascii_digit())) {
        let end = number_end(bytes, pos);
        return token_step(Kind::Number(text_of(bytes, pos, end)), pos, end);
    }
    if byte.is_ascii_alphabetic() || byte == b'_' {
        let length = bytes
            .get(pos..)
            .unwrap_or_default()
            .iter()
            .take_while(|character| character.is_ascii_alphanumeric() || **character == b'_')
            .count();
        let end = pos + length;
        return token_step(Kind::Name(text_of(bytes, pos, end)), pos, end);
    }
    let (symbol, width) = symbol(bytes, pos);
    token_step(Kind::Symbol(symbol), pos, pos + width)
}

/// A token step over the bytes `start..end`.
fn token_step(kind: Kind, start: usize, end: usize) -> Step {
    Step::Found(Token { kind, start, end })
}

/// The text of the bytes `start..end`, with invalid UTF-8 replaced.
fn text_of(bytes: &[u8], start: usize, end: usize) -> String {
    String::from_utf8_lossy(bytes.get(start..end).unwrap_or_default()).into_owned()
}

/// Whether the two bytes starting a token open a comment: `--`, `//` or `/*`.
fn starts_comment(byte: u8, next: Option<u8>) -> bool {
    matches!((byte, next), (b'-', Some(b'-')) | (b'/', Some(b'/' | b'*')))
}

/// The position just past the comment that starts at `start`, or `None` when a block comment
/// never ends. A line comment ends at the line break.
fn comment_end(bytes: &[u8], start: usize) -> Option<usize> {
    let body = start + 2;
    if bytes.get(start + 1) == Some(&b'*') {
        return find(bytes, body, b"*/").map(|found| found + 2);
    }
    if bytes.get(start + 1) == Some(&b'-') {
        if let Some((level, after)) = long_open(bytes, body) {
            let close = closing_bracket(level);
            return find(bytes, after, &close).map(|found| found + close.len());
        }
    }
    let line_end = bytes
        .get(body..)
        .unwrap_or_default()
        .iter()
        .position(|&byte| byte == b'\n')
        .map_or(bytes.len(), |offset| body + offset);
    Some(line_end)
}

/// The position where `needle` first appears in `bytes` at or after `from`.
fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| from + offset)
}

/// The level of the long bracket that opens at `at` (`[[` is level 0, `[==[` is level 2), and
/// the position of its body.
fn long_open(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    if bytes.get(at) != Some(&b'[') {
        return None;
    }
    let level = bytes.get(at + 1..)?.iter().take_while(|&&byte| byte == b'=').count();
    if bytes.get(at + 1 + level) == Some(&b'[') {
        Some((level, at + level + 2))
    } else {
        None
    }
}

/// The bytes of the closing bracket of the given level, `]]` or `]==]`.
fn closing_bracket(level: usize) -> Vec<u8> {
    let mut closing = vec![b']'];
    closing.resize(level + 1, b'=');
    closing.push(b']');
    closing
}

/// The text of a long string whose body starts at `body`, and the position just past its
/// closing bracket. A line break right after the opening bracket is not part of the text.
fn long_string(bytes: &[u8], body: usize, level: usize) -> Option<(String, usize)> {
    let mut start = body;
    if bytes.get(start) == Some(&b'\r') {
        start += 1;
    }
    if bytes.get(start) == Some(&b'\n') {
        start += 1;
    }
    let close = closing_bracket(level);
    let found = find(bytes, start, &close)?;
    Some((text_of(bytes, start, found), found + close.len()))
}

/// The text of a short string that opens with the quote at `start`, and the position just past
/// its closing quote. A raw line break or the end of the source leaves it unterminated.
fn short_string(bytes: &[u8], start: usize) -> Option<(String, usize)> {
    let quote = *bytes.get(start)?;
    let mut value = Vec::new();
    let mut pos = start + 1;
    loop {
        let byte = *bytes.get(pos)?;
        if byte == quote {
            return Some((String::from_utf8_lossy(&value).into_owned(), pos + 1));
        }
        if byte == b'\n' || byte == b'\r' {
            return None;
        }
        if byte == b'\\' {
            let (decoded, after) = escape(bytes, pos + 1)?;
            value.extend_from_slice(&decoded);
            pos = after;
        } else {
            value.push(byte);
            pos += 1;
        }
    }
}

/// The bytes a backslash escape whose code starts at `pos` stands for, and the position just
/// past it. An unknown escape stands for the byte after the backslash.
fn escape(bytes: &[u8], pos: usize) -> Option<(Vec<u8>, usize)> {
    let byte = *bytes.get(pos)?;
    if byte == b'\n' || byte == b'\r' {
        return Some((vec![b'\n'], line_break_end(bytes, pos)));
    }
    if byte.is_ascii_digit() {
        return Some(decimal_escape(bytes, pos));
    }
    if byte == b'x' {
        return Some(match bytes.get(pos + 1..pos + 3).and_then(hex_pair) {
            Some(code) => (encode(code), pos + 3),
            None => (vec![b'x'], pos + 1),
        });
    }
    match simple_escape(byte) {
        Some(code) => Some((encode(code), pos + 1)),
        None => Some((vec![byte], pos + 1)),
    }
}

/// The position just past the line break that starts at `pos`, taking `\r\n` and `\n\r` as one.
fn line_break_end(bytes: &[u8], pos: usize) -> usize {
    match (bytes.get(pos).copied(), bytes.get(pos + 1).copied()) {
        (Some(first), Some(second)) if (second == b'\n' || second == b'\r') && second != first => pos + 2,
        _ => pos + 1,
    }
}

/// The byte a decimal escape of up to three digits starting at `pos` stands for.
fn decimal_escape(bytes: &[u8], pos: usize) -> (Vec<u8>, usize) {
    let digits = bytes
        .get(pos..)
        .unwrap_or_default()
        .iter()
        .take(3)
        .take_while(|digit| digit.is_ascii_digit())
        .count();
    let code = bytes
        .get(pos..pos + digits)
        .unwrap_or_default()
        .iter()
        .fold(0, |code, &digit| code * 10 + u32::from(digit - b'0'));
    (encode(code), pos + digits)
}

/// The code of two hexadecimal digits.
fn hex_pair(pair: &[u8]) -> Option<u32> {
    match pair {
        [high, low] => Some(char::from(*high).to_digit(16)? * 16 + char::from(*low).to_digit(16)?),
        _ => None,
    }
}

/// The code a single-letter escape such as `\n` stands for.
fn simple_escape(byte: u8) -> Option<u32> {
    match byte {
        b'a' => Some(0x07),
        b'b' => Some(0x08),
        b'f' => Some(0x0c),
        b'n' => Some(0x0a),
        b'r' => Some(0x0d),
        b't' => Some(0x09),
        b'v' => Some(0x0b),
        b'\\' | b'"' | b'\'' => Some(u32::from(byte)),
        _ => None,
    }
}

/// The UTF-8 bytes of the character with the given code.
fn encode(code: u32) -> Vec<u8> {
    let mut buffer = [0; 4];
    char::from_u32(code)
        .unwrap_or(char::REPLACEMENT_CHARACTER)
        .encode_utf8(&mut buffer)
        .as_bytes()
        .to_vec()
}

/// The position just past the number literal that starts at `start`. It takes letters, digits,
/// dots and underscores, and the sign of a decimal exponent.
fn number_end(bytes: &[u8], start: usize) -> usize {
    let hex = bytes
        .get(start..start + 2)
        .is_some_and(|prefix| prefix == b"0x" || prefix == b"0X");
    let mut end = start;
    while let Some(&byte) = bytes.get(end) {
        let exponent_sign = !hex
            && (byte == b'+' || byte == b'-')
            && end > start
            && matches!(bytes.get(end - 1).copied(), Some(b'e' | b'E'));
        if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.' || exponent_sign {
            end += 1;
        } else {
            break;
        }
    }
    end
}

/// The operator or punctuation mark at `pos`, and its width in bytes. A byte that is not one of
/// the marks this reader needs stands for `?`.
fn symbol(bytes: &[u8], pos: usize) -> (&'static str, usize) {
    match (bytes.get(pos).copied(), bytes.get(pos + 1).copied()) {
        (Some(b'='), Some(b'=')) => ("==", 2),
        (Some(b'~'), Some(b'=')) => ("~=", 2),
        (Some(b'<'), Some(b'=')) => ("<=", 2),
        (Some(b'>'), Some(b'=')) => (">=", 2),
        (Some(b'.'), Some(b'.')) => ("..", 2),
        (Some(b':'), Some(b':')) => ("::", 2),
        (Some(byte), _) => (single_symbol(byte), 1),
        _ => ("?", 1),
    }
}

/// The single-byte mark a byte stands for.
fn single_symbol(byte: u8) -> &'static str {
    match byte {
        b'{' => "{",
        b'}' => "}",
        b'[' => "[",
        b']' => "]",
        b'(' => "(",
        b')' => ")",
        b',' => ",",
        b';' => ";",
        b'=' => "=",
        b'.' => ".",
        b':' => ":",
        b'-' => "-",
        _ => "?",
    }
}

/// The token at `index`, when there is one.
fn kind_at(tokens: &[Token], index: usize) -> Option<&Kind> {
    tokens.get(index).map(|token| &token.kind)
}

/// Whether a kind is the symbol `expected`.
fn is_symbol(kind: Option<&Kind>, expected: &str) -> bool {
    matches!(kind, Some(Kind::Symbol(symbol)) if *symbol == expected)
}

/// Whether a kind is the identifier `expected`.
fn is_name(kind: Option<&Kind>, expected: &str) -> bool {
    matches!(kind, Some(Kind::Name(name)) if name == expected)
}

/// The position of the table of the `sound.Add` call that starts at token `index`, when the
/// call is `sound.Add({`, `sound.Add(` with a table after it, or `sound.Add{`. The three tokens
/// must sit together in the source, so `mentions_sounds` agrees with this.
fn add_call_table(tokens: &[Token], index: usize) -> Option<usize> {
    let [sound, dot, add] = tokens.get(index..index + 3)? else {
        return None;
    };
    let together = sound.end == dot.start && dot.end == add.start;
    if !together || !is_name(Some(&sound.kind), "sound") || !is_symbol(Some(&dot.kind), ".") {
        return None;
    }
    if !is_name(Some(&add.kind), "Add") || is_field_of_other_table(tokens, index) {
        return None;
    }
    let mut open = index + 3;
    if is_symbol(kind_at(tokens, open), "(") {
        open += 1;
    }
    is_symbol(kind_at(tokens, open), "{").then_some(open)
}

/// Whether the `sound` at `index` is a field of another table, as in `thing.sound`. The
/// global `_G.sound` is not.
fn is_field_of_other_table(tokens: &[Token], index: usize) -> bool {
    let previous = index.checked_sub(1).and_then(|at| kind_at(tokens, at));
    let before_previous = index.checked_sub(2).and_then(|at| kind_at(tokens, at));
    match previous {
        Some(Kind::Symbol(".")) => !is_name(before_previous, "_G"),
        Some(Kind::Symbol(":")) => true,
        _ => false,
    }
}

/// The value of a table field, as far as it can be read without running the code.
enum Value {
    /// Anything that is not a plain literal.
    Unknown,
    /// A string literal.
    Text(String),
    /// A number, with its text as written; a negative number keeps its minus sign there.
    Number { value: f64, text: String },
    /// A dotted identifier such as `CHAN_STATIC` or `GAME.SNDLVL_NORM`.
    Name(String),
    /// A table constructor.
    Table(Table),
}

/// The fields of a table constructor: the positional values in order, and the named ones.
#[derive(Default)]
struct Table {
    positional: Vec<Value>,
    named: Vec<(String, Value)>,
}

impl Table {
    /// The value last given to `key`, as Lua keeps the last assignment.
    fn field(&self, key: &str) -> Option<&Value> {
        self.named
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }
}

/// Reads the table constructor of a `sound.Add` call. The methods that return an `Option` give
/// `None` when the tokens end before the constructor closes.
struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    /// The kind of the token `offset` places after the current one.
    fn kind(&self, offset: usize) -> Option<&'a Kind> {
        kind_at(self.tokens, self.pos + offset)
    }

    /// Reads the table whose `{` is the current token.
    fn table(&mut self, depth: usize) -> Option<Table> {
        self.pos += 1;
        let mut table = Table::default();
        loop {
            match self.kind(0)? {
                Kind::Symbol("}") => {
                    self.pos += 1;
                    return Some(table);
                }
                Kind::Symbol(",") | Kind::Symbol(";") => self.pos += 1,
                Kind::Symbol("[") if self.named_key().is_none() => self.skip_expression(),
                _ => match self.named_key() {
                    Some((key, width)) => {
                        self.pos += width;
                        let value = self.value(depth)?;
                        table.named.push((key, value));
                    }
                    None => {
                        let value = self.value(depth)?;
                        table.positional.push(value);
                    }
                },
            }
        }
    }

    /// The name of a field written `name =` or `["name"] =`, and how many tokens the key takes.
    fn named_key(&self) -> Option<(String, usize)> {
        match (self.kind(0), self.kind(1), self.kind(2), self.kind(3)) {
            (Some(Kind::Name(name)), Some(Kind::Symbol("=")), _, _) => Some((name.clone(), 2)),
            (Some(Kind::Symbol("[")), Some(Kind::Text(key)), Some(Kind::Symbol("]")), Some(Kind::Symbol("="))) => {
                Some((key.clone(), 4))
            }
            _ => None,
        }
    }

    /// Reads the value of a field. A value that is not followed by the end of its field is
    /// unknown, and the rest of the field is skipped.
    fn value(&mut self, depth: usize) -> Option<Value> {
        let value = self.primary(depth)?;
        if self.at_field_end() {
            return Some(value);
        }
        self.skip_expression();
        Some(Value::Unknown)
    }

    /// Whether the current token ends a field: a comma, a semicolon or the closing brace.
    fn at_field_end(&self) -> bool {
        matches!(self.kind(0), Some(Kind::Symbol("," | ";" | "}")))
    }

    /// Reads a single literal, a nested table or a dotted name. Anything else is unknown and
    /// consumes nothing.
    fn primary(&mut self, depth: usize) -> Option<Value> {
        let kind = self.kind(0)?;
        if depth < MAX_DEPTH && is_symbol(Some(kind), "{") {
            return self.table(depth + 1).map(Value::Table);
        }
        let (value, width) = match kind {
            Kind::Text(text) => (Value::Text(text.clone()), 1),
            Kind::Number(text) => (number_value(text, false), 1),
            Kind::Symbol("-") => match self.kind(1) {
                Some(Kind::Number(text)) => (number_value(text, true), 2),
                _ => (Value::Unknown, 0),
            },
            Kind::Name(name) if !KEYWORDS.contains(&name.as_str()) => return Some(self.path(name)),
            _ => (Value::Unknown, 0),
        };
        self.pos += width;
        Some(value)
    }

    /// Reads a dotted name that starts with `name` at the current token.
    fn path(&mut self, name: &str) -> Value {
        let mut path = name.to_owned();
        self.pos += 1;
        while is_symbol(self.kind(0), ".") {
            let Some(Kind::Name(part)) = self.kind(1) else {
                break;
            };
            path.push('.');
            path.push_str(part);
            self.pos += 2;
        }
        Value::Name(path)
    }

    /// Moves past the rest of the current field, stopping at its comma, semicolon or closing
    /// brace. Brackets and the blocks of function bodies are followed, so a comma inside a call
    /// or a function does not end the field.
    fn skip_expression(&mut self) {
        let mut brackets = 0usize;
        let mut blocks = 0usize;
        while let Some(kind) = self.kind(0) {
            match kind {
                Kind::Symbol("}") if brackets == 0 => return,
                Kind::Symbol(",") | Kind::Symbol(";") if brackets == 0 && blocks == 0 => return,
                Kind::Symbol("(") | Kind::Symbol("[") | Kind::Symbol("{") => brackets += 1,
                Kind::Symbol(")") | Kind::Symbol("]") | Kind::Symbol("}") => brackets = brackets.saturating_sub(1),
                Kind::Name(name) => match name.as_str() {
                    "function" | "if" | "do" | "repeat" => blocks += 1,
                    "end" | "until" => blocks = blocks.saturating_sub(1),
                    _ => {}
                },
                _ => {}
            }
            self.pos += 1;
        }
    }
}

/// The value of a number literal, or unknown when the text is not a number.
fn number_value(text: &str, negative: bool) -> Value {
    match parse_number(text) {
        Some(value) if negative => Value::Number {
            value: -value,
            text: format!("-{text}"),
        },
        Some(value) => Value::Number {
            value,
            text: text.to_owned(),
        },
        None => Value::Unknown,
    }
}

/// The value of a decimal or hexadecimal Lua number, without its sign.
fn parse_number(text: &str) -> Option<f64> {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).ok().map(|value| value as f64);
    }
    let decimal = text
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'e' | b'E' | b'+' | b'-'));
    if decimal {
        text.parse::<f64>().ok()
    } else {
        None
    }
}

/// The sound a `sound.Add` table describes. `None` when its `name` is not a string, or when its
/// `sound` names no wave.
fn script_sound(table: &Table, file: &str) -> Option<ScriptSound> {
    let name = match table.field("name")? {
        Value::Text(name) if !name.trim().is_empty() => name.clone(),
        _ => return None,
    };
    let waves = waves(table.field("sound")?);
    if waves.is_empty() {
        return None;
    }
    Some(ScriptSound {
        name,
        volume: interval(table.field("volume"), 1.0),
        pitch: interval(table.field("pitch"), f64::from(PITCH_NORM)),
        soundlevel: soundlevel(table.field("level")),
        waves,
        channel: channel(table.field("channel")),
        file: file.to_owned(),
    })
}

/// The wave files a `sound` value names, with backslashes made forward slashes. A table keeps
/// its string entries and drops the rest.
fn waves(value: &Value) -> Vec<String> {
    match value {
        Value::Text(wave) => vec![wave_path(wave)],
        Value::Table(list) => list
            .positional
            .iter()
            .filter_map(|item| match item {
                Value::Text(wave) => Some(wave_path(wave)),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A wave path as the engine reads it, with forward slashes.
fn wave_path(text: &str) -> String {
    text.replace('\\', "/")
}

/// The interval a `volume` or `pitch` field gives: one number, or a `{ min, max }` pair of
/// numbers. Anything else is the `default` as a fixed value.
fn interval(field: Option<&Value>, default: f64) -> Interval {
    match field {
        Some(Value::Number { value, .. }) => Interval::fixed(*value),
        Some(Value::Table(pair)) => match pair.positional.as_slice() {
            [Value::Number { value: min, .. }, Value::Number { value: max, .. }] => Interval {
                start: *min,
                range: max - min,
            },
            _ => Interval::fixed(default),
        },
        _ => Interval::fixed(default),
    }
}

/// The sound level a `level` field gives: a number, or an `SNDLVL_` name. Anything else is
/// `SOUNDLEVEL_NORM`.
fn soundlevel(field: Option<&Value>) -> i32 {
    match field {
        Some(Value::Number { value, .. }) => *value as i32,
        Some(Value::Name(name)) => text_to_soundlevel(name),
        _ => SOUNDLEVEL_NORM,
    }
}

/// The channel a `channel` field names as written, such as `CHAN_STATIC` or `6`. Anything else
/// is empty.
fn channel(field: Option<&Value>) -> String {
    match field {
        Some(Value::Number { text, .. }) => text.clone(),
        Some(Value::Name(name)) => name.clone(),
        _ => String::new(),
    }
}
