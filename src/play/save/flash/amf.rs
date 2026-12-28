//! AMF3 subset emitted by ByteArray.writeObject for save records.
//! No executable types. References share storage and may only point backwards.
use std::{collections::BTreeMap, rc::Rc};
type Fields = BTreeMap<String, Value>;
type Result<T> = std::result::Result<T, &'static str>;
#[derive(Clone, Default, Debug)]
pub(crate) enum Value {
    #[default]
    Null,
    Bool(bool),
    Number(f64),
    Text(Rc<str>),
    Record(bool, Rc<Fields>),
}
impl From<bool> for Value {
    fn from(x: bool) -> Self {
        Self::Bool(x)
    }
}
impl From<&str> for Value {
    fn from(x: &str) -> Self {
        Self::Text(x.into())
    }
}
impl From<&String> for Value {
    fn from(x: &String) -> Self {
        x.as_str().into()
    }
}
macro_rules! number {($($t:ty),*)=>{$(impl From<$t> for Value{fn from(x:$t)->Self{Self::Number(x as f64)}})*}}
number!(u8, u16, u32, u64, i32, f32, f64);
impl Value {
    pub fn object() -> Self {
        Self::Record(false, Default::default())
    }
    pub fn array() -> Self {
        Self::Record(true, Default::default())
    }
    pub fn put(&mut self, k: &str, v: impl Into<Self>) {
        let Self::Record(_, map) = self else {
            unreachable!()
        };
        Rc::make_mut(map).insert(k.into(), v.into());
    }
    pub fn fields(&self) -> Result<&Fields> {
        match self {
            Self::Record(_, map) => Ok(map),
            _ => Err("expected Flash record"),
        }
    }
    pub fn get(&self, k: &str) -> &Self {
        self.fields()
            .ok()
            .and_then(|m| m.get(k))
            .unwrap_or(&Self::Null)
    }
    pub fn text(&self) -> &str {
        if let Self::Text(t) = self { t } else { "" }
    }
    pub fn num(&self) -> f64 {
        match self {
            Self::Number(n) => *n,
            Self::Bool(true) => 1.,
            _ => 0.,
        }
    }
    /// Reject invalid counts before a floating-point cast can truncate or saturate them.
    pub(crate) fn unsigned(&self, max: u32) -> Option<u32> {
        match *self {
            Self::Number(n) if (0.0..=f64::from(max)).contains(&n) && n.fract() == 0. => {
                Some(n as u32)
            }
            _ => None,
        }
    }
    pub fn yes(&self) -> bool {
        self.num() != 0.
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![];
        self.write(&mut out);
        out
    }
    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Null => out.push(1),
            Self::Bool(b) => out.push(2 + u8::from(*b)),
            Self::Number(n) => {
                out.push(5);
                out.extend(n.to_be_bytes())
            }
            Self::Text(s) => {
                out.push(6);
                string(out, s)
            }
            Self::Record(array, m) => {
                let mut dense = 0;
                if *array {
                    while m.contains_key(&dense.to_string()) {
                        dense += 1usize
                    }
                    out.push(9);
                    uint(out, (dense << 1) | 1);
                } else {
                    out.extend([10, 11, 1]);
                }
                for (k, v) in m.iter() {
                    if k.parse::<usize>()
                        .is_ok_and(|i| i < dense && i.to_string() == *k)
                    {
                        continue;
                    }
                    string(out, k);
                    v.write(out)
                }
                out.push(1);
                for i in 0..dense {
                    m[&i.to_string()].write(out)
                }
            }
        }
    }
}
fn string(out: &mut Vec<u8>, s: &str) {
    uint(out, (s.len() << 1) | 1);
    out.extend(s.as_bytes())
}
fn uint(out: &mut Vec<u8>, n: usize) {
    for shift in [14, 7] {
        if n >= 1 << shift {
            out.push(((n >> shift) & 127) as u8 | 128)
        }
    }
    out.push((n & 127) as u8);
}
pub(super) fn decode(data: &[u8]) -> Result<Value> {
    let mut d = Decoder {
        data,
        strings: vec![],
        objects: vec![],
        traits: vec![],
        remaining: 200_000,
        expanded: 16 << 20,
    };
    let v = d.value(0)?;
    if !d.data.is_empty() {
        return Err("trailing Flash data");
    }
    Ok(v)
}
struct Decoder<'a> {
    data: &'a [u8],
    strings: Vec<Rc<str>>,
    objects: Vec<Option<Value>>,
    traits: Vec<(bool, Rc<Vec<Rc<str>>>)>,
    remaining: usize,
    expanded: usize,
}
impl Decoder<'_> {
    fn byte(&mut self) -> Result<u8> {
        self.data.split_off_first().copied().ok_or("truncated AMF")
    }
    fn uint(&mut self) -> Result<usize> {
        let mut n = 0;
        for _ in 0..3 {
            let b = self.byte()?;
            n = (n << 7) | usize::from(b & 127);
            if b < 128 {
                return Ok(n);
            }
        }
        Ok((n << 8) | usize::from(self.byte()?))
    }
    fn text(&mut self) -> Result<Rc<str>> {
        let h = self.uint()?;
        let s = if h & 1 == 0 {
            self.strings
                .get(h >> 1)
                .ok_or("bad AMF string index")?
                .clone()
        } else {
            let bytes = self.data.split_off(..h >> 1).ok_or("truncated string")?;
            if bytes.len() > 65535 {
                return Err("oversized Flash string");
            }
            let s: Rc<str> = std::str::from_utf8(bytes)
                .map_err(|_| "invalid UTF8")?
                .into();
            if !s.is_empty() {
                self.strings.push(s.clone())
            }
            s
        };
        self.expanded = self
            .expanded
            .checked_sub(s.len())
            .ok_or("excessive AMF string data")?;
        Ok(s)
    }
    fn value(&mut self, depth: u8) -> Result<Value> {
        self.remaining = self.remaining.checked_sub(1).ok_or("too many AMF values")?;
        if depth > 32 {
            return Err("excessive AMF nesting");
        }
        let tag = self.byte()?;
        Ok(match tag {
            0 | 1 => Value::Null,
            2 | 3 => (tag == 3).into(),
            4 => (((self.uint()? as i32) << 3) >> 3).into(),
            5 => {
                let n = f64::from_be_bytes(
                    *self
                        .data
                        .split_off(..8)
                        .and_then(|s| s.first_chunk::<8>())
                        .ok_or("short number")?,
                );
                if !n.is_finite() {
                    return Err("invalid Flash number");
                }
                n.into()
            }
            6 => Value::Text(self.text()?),
            9 | 10 => self.record(tag == 9, depth + 1)?,
            _ => return Err("unsupported AMF type"),
        })
    }
    fn record(&mut self, array: bool, depth: u8) -> Result<Value> {
        let h = self.uint()?;
        if h & 1 == 0 {
            return self
                .objects
                .get(h >> 1)
                .and_then(Clone::clone)
                .ok_or("invalid or recursive AMF reference");
        }
        let index = self.objects.len();
        self.objects.push(None);
        let mut map = Fields::new();
        let mut dynamic = true;
        if !array {
            let (open, keys) = if h & 2 == 0 {
                self.traits
                    .get(h >> 2)
                    .ok_or("bad trait reference")?
                    .clone()
            } else {
                if h & 4 != 0 || h >> 4 > 128 || !self.text()?.is_empty() {
                    return Err("unsupported AMF class");
                }
                let keys = (0..h >> 4)
                    .map(|_| self.text())
                    .collect::<Result<Vec<_>>>()?;
                let info = (h & 8 != 0, Rc::new(keys));
                self.traits.push(info.clone());
                info
            };
            dynamic = open;
            for k in keys.iter() {
                self.expanded = self
                    .expanded
                    .checked_sub(k.len())
                    .ok_or("large attribute")?;
                map.insert(k.to_string(), self.value(depth)?);
            }
        }
        if dynamic {
            loop {
                let k = self.text()?;
                if k.is_empty() {
                    break;
                }
                if map.insert(k.to_string(), self.value(depth)?).is_some() {
                    return Err("duplicate AMF key");
                }
            }
        }
        if array {
            for i in 0..h >> 1 {
                let v = self.value(depth)?;
                if !matches!(v, Value::Null) {
                    map.insert(i.to_string(), v);
                }
            }
        }
        let v = Value::Record(array, Rc::new(map));
        self.objects[index] = Some(v.clone());
        Ok(v)
    }
}
#[test]
fn reference_and_dense_array() {
    let v = decode(&[
        9, 7, 1, 10, 11, 1, 3, b'x', 4, 123, 1, 10, 1, 0, 3, 1, 10, 2,
    ])
    .unwrap();
    assert_eq!(v.get("2").get("x").num(), 123.);
    assert!(v.get("1").get("x").yes());
    assert!(decode(&[9, 3, 1, 9, 0]).is_err());
    assert!(decode(&[9, 3, 1, 5]).is_err());
}
