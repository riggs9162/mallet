//! Binary DMX, the container particle files are stored in: a list of elements, each with
//! a type, a name and attributes, which may refer to other elements by number.
//!
//! The files the games ship use encoding version 2. Versions 1 to 5 are read, as the
//! particle editors of later games save 4 and 5. Particle files come from downloaded
//! add-ons too, so every count and offset is checked before it is used.

use std::collections::HashMap;
use std::fmt;

/// The most elements, attributes or array values a file may claim to have.
const MOST_ENTRIES: usize = 1 << 20;
/// What is added to an attribute's type number for an array of that type.
const ARRAY_OFFSET: u8 = 14;
/// The bytes of an element's id.
const ID_SIZE: usize = 16;

/// Why a DMX file could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DmxError {
    /// The file does not start with a DMX header.
    NotDmx,
    /// The file is DMX, but in an encoding that is not read, such as `keyvalues2 1`.
    UnknownEncoding(String),
    /// The file ends early or says something impossible, at this byte.
    Damaged(usize),
}

impl fmt::Display for DmxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotDmx => write!(f, "it is not a particle file"),
            Self::UnknownEncoding(encoding) => write!(f, "it is saved as \"{encoding}\", which cannot be read"),
            Self::Damaged(at) => write!(f, "it is damaged at byte {at}"),
        }
    }
}

impl std::error::Error for DmxError {}

/// The value of an attribute.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// Another element of the file, by number; `None` for no element.
    Element(Option<usize>),
    Int(i32),
    Float(f32),
    Bool(bool),
    Text(Box<str>),
    Color([u8; 4]),
    /// Vectors of two, three and four numbers, angles and quaternions.
    Vector(Box<[f32]>),
    /// Data no particle system uses: raw bytes, ids and matrices.
    Other,
    Array(Box<[Value]>),
}

/// One element of a DMX file.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub kind: String,
    pub name: String,
    /// The attributes by name in lower case, as names are compared without case.
    pub attributes: HashMap<String, Value>,
}

/// Reads the elements of a binary DMX file.
pub fn read(data: &[u8]) -> Result<Vec<Element>, DmxError> {
    let mut reader = Reader { data, at: 0 };
    let header = reader.header()?;
    let version = header.version;
    let has_dictionary = version >= 2;
    let wide_count = version >= 4;
    let wide_index = version >= 5;
    let mut strings = Vec::new();
    if has_dictionary {
        let count = if wide_count { reader.count()? } else { usize::from(reader.u16()?) };
        for _ in 0..count {
            strings.push(reader.text()?);
        }
    }
    let mut names = Names {
        strings,
        has_dictionary,
        wide_index,
    };
    let count = reader.count()?;
    let mut elements = Vec::new();
    for _ in 0..count {
        let kind = names.next(&mut reader)?;
        let name = if wide_count { names.next(&mut reader)? } else { reader.text()? };
        reader.take(ID_SIZE)?;
        elements.push(Element {
            kind,
            name,
            attributes: HashMap::new(),
        });
    }
    for index in 0..count {
        let attributes = reader.count()?;
        for _ in 0..attributes {
            let name = names.next(&mut reader)?.to_ascii_lowercase();
            let kind = reader.u8()?;
            let value = if kind > ARRAY_OFFSET {
                let length = reader.count()?;
                let mut values = Vec::new();
                for _ in 0..length {
                    values.push(reader.value(kind - ARRAY_OFFSET, version, None)?);
                }
                Value::Array(values.into())
            } else {
                reader.value(kind, version, wide_count.then_some(&mut names))?
            };
            elements[index].attributes.insert(name, value);
        }
    }
    Ok(elements)
}

/// What the first line of a DMX file says.
struct Header {
    version: u32,
}

/// The names a file holds once and refers to by number.
struct Names {
    strings: Vec<String>,
    has_dictionary: bool,
    wide_index: bool,
}

impl Names {
    /// The next name: a number into the dictionary, or the text itself in files without one.
    fn next(&mut self, reader: &mut Reader<'_>) -> Result<String, DmxError> {
        if !self.has_dictionary {
            return reader.text();
        }
        let at = reader.at;
        let index = if self.wide_index { reader.u32()? as usize } else { usize::from(reader.u16()?) };
        self.strings.get(index).cloned().ok_or(DmxError::Damaged(at))
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn header(&mut self) -> Result<Header, DmxError> {
        const START: &[u8] = b"<!-- dmx encoding ";
        if !self.data.starts_with(START) {
            return Err(DmxError::NotDmx);
        }
        let end = self.data.iter().take(256).position(|byte| *byte == b'>').ok_or(DmxError::NotDmx)?;
        let line = String::from_utf8_lossy(&self.data[START.len()..end]).into_owned();
        let mut words = line.split_whitespace();
        let (encoding, version) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
        let version = match (encoding, version.parse::<u32>()) {
            ("binary", Ok(version @ 1..=5)) => version,
            _ => return Err(DmxError::UnknownEncoding(format!("{encoding} {version}"))),
        };
        let terminator = self.data[end..].iter().position(|byte| *byte == 0).ok_or(DmxError::Damaged(end))?;
        self.at = end + terminator + 1;
        Ok(Header { version })
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], DmxError> {
        let end = self.at.checked_add(length).ok_or(DmxError::Damaged(self.at))?;
        let bytes = self.data.get(self.at..end).ok_or(DmxError::Damaged(self.at))?;
        self.at = end;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DmxError> {
        let bytes = self.take(N)?;
        Ok(std::array::from_fn(|index| bytes[index]))
    }

    fn u8(&mut self) -> Result<u8, DmxError> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, DmxError> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32, DmxError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn i32(&mut self) -> Result<i32, DmxError> {
        Ok(i32::from_le_bytes(self.array()?))
    }

    fn f32(&mut self) -> Result<f32, DmxError> {
        let value = f32::from_le_bytes(self.array()?);
        Ok(if value.is_finite() { value } else { 0.0 })
    }

    /// A number of things that follow. One that cannot fit in the rest of the file is
    /// refused, so a damaged file does not make Mallet reserve memory for it.
    fn count(&mut self) -> Result<usize, DmxError> {
        let at = self.at;
        let count = usize::try_from(self.i32()?).map_err(|_| DmxError::Damaged(at))?;
        if count > MOST_ENTRIES || count > self.data.len() - self.at {
            return Err(DmxError::Damaged(at));
        }
        Ok(count)
    }

    fn text(&mut self) -> Result<String, DmxError> {
        let rest = &self.data[self.at..];
        let length = rest.iter().position(|byte| *byte == 0).ok_or(DmxError::Damaged(self.at))?;
        self.at += length + 1;
        Ok(String::from_utf8_lossy(&rest[..length]).into_owned())
    }

    fn vector(&mut self, length: usize) -> Result<Value, DmxError> {
        (0..length).map(|_| self.f32()).collect::<Result<_, _>>().map(Value::Vector)
    }

    /// One value of the type numbered `kind`. `names` is given where text is a number
    /// into the dictionary.
    fn value(&mut self, kind: u8, version: u32, names: Option<&mut Names>) -> Result<Value, DmxError> {
        let at = self.at;
        Ok(match kind {
            1 => match self.i32()? {
                -1 => Value::Element(None),
                -2 => {
                    self.text()?;
                    Value::Element(None)
                }
                index => Value::Element(Some(usize::try_from(index).map_err(|_| DmxError::Damaged(at))?)),
            },
            2 => Value::Int(self.i32()?),
            3 => Value::Float(self.f32()?),
            4 => Value::Bool(self.u8()? != 0),
            5 => Value::Text(match names {
                Some(names) => names.next(self)?.into(),
                None => self.text()?.into(),
            }),
            6 => {
                let length = self.count()?;
                self.take(length)?;
                Value::Other
            }
            7 if version < 3 => {
                self.take(ID_SIZE)?;
                Value::Other
            }
            7 => Value::Float(self.i32()? as f32 / 10_000.0),
            8 => Value::Color(self.array()?),
            9 => self.vector(2)?,
            10 | 12 => self.vector(3)?,
            11 | 13 => self.vector(4)?,
            14 => {
                self.take(64)?;
                Value::Other
            }
            _ => return Err(DmxError::Damaged(at)),
        })
    }
}
