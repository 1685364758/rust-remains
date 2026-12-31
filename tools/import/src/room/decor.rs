//! Resolve scenery state changes at import time. Several power states
//! often refer to one image. They share a stamp and a bitmask of states.
use super::*;
use crate::terrain::{Kind, Object, Stamp};
use bank::Bank;

pub(super) struct Scenery<'a> {
    spec: &'a Node,
    pub symbols: Vec<(char, u16)>,
    layer: i32,
}

pub(super) type Catalog<'a> = HashMap<&'a str, Scenery<'a>>;

pub(super) fn collect<'a>(data: &'a Node, rooms: &[Room], movie: &Movie) -> Result<Catalog<'a>> {
    let names: HashSet<_> = rooms
        .iter()
        .flat_map(|r| r.room.named("back"))
        .map(|obj| obj.attr("id"))
        .collect();
    let mut out = Catalog::new();
    for spec in data.named("back") {
        let name = spec.attr("id");
        if !names.contains(name) {
            continue;
        }
        let key = spec.get("tid").unwrap_or(name);
        let symbols: Vec<_> = ['t', 'e', 'l']
            .into_iter()
            .filter_map(|kind| {
                movie
                    .symbols
                    .get(&format!("back_{key}_{kind}"))
                    .map(|&n| (kind, n))
            })
            .collect();
        ensure!(!symbols.is_empty(), "missing background {name}");
        let layer = if spec.get("er").is_some() {
            -2
        } else {
            spec.get("s").unwrap_or("0").parse()?
        };
        out.insert(
            name,
            Scenery {
                spec,
                symbols,
                layer,
            },
        );
    }
    Ok(out)
}

#[derive(Hash, PartialEq, Eq)]
struct Drawing {
    id: u16,
    frame: u16,
    scale: [u64; 2],
    opacity: u64,
    flipped: bool,
}

#[derive(Clone, Copy)]
struct Image {
    stamp: Stamp,
    left: f64,
    top: f64,
    width: f64,
}

#[derive(Default)]
pub(super) struct Cache {
    images: HashMap<Drawing, Option<Image>>,
    fog: Option<Object>,
}

impl Cache {
    pub fn haze(&mut self, bank: &mut Bank, movie: &Movie) -> Result<Object> {
        if let Some(fog) = self.fog {
            return Ok(fog);
        }
        let id = movie.symbols["back_pink_t"];
        let mut img = natural(&movie.image(id, 1)?);
        opacity(&mut img, 0.3);
        let [l, _, t, _] = movie.bounds(id, false)?;
        let fog = Object {
            kind: Kind::Haze,
            states: 7,
            stamp: bank.stamp(img)?,
            x: l.round_ties_even() as i32,
            y: (520. + t).round_ties_even() as i32,
            mirror_x: None,
        };
        self.fog = Some(fog);
        Ok(fog)
    }

    fn image(&mut self, bank: &mut Bank, movie: &Movie, key: Drawing) -> Result<Option<Image>> {
        if let Some(img) = self.images.get(&key) {
            return Ok(*img);
        }
        let img = movie.image(key.id, key.frame)?;
        if bbox(&img).is_none() {
            self.images.insert(key, None);
            return Ok(None);
        }
        // FFDec adds symmetric margins to some filtered timelines.
        let [l, r, t, b] = movie.bounds(key.id, false)?;
        let width = f64::from(img.width()) / ZOOM;
        let height = f64::from(img.height()) / ZOOM;
        let mut left = (l + r - width) / 2.;
        let top = (t + b - height) / 2.;
        let [sx, sy] = key.scale.map(f64::from_bits);
        let mut sprite = resize(
            &img,
            (width * sx).round_ties_even() as u32,
            (height * sy).round_ties_even() as u32,
        );
        if key.flipped {
            imageops::flip_horizontal_in_place(&mut sprite);
            left = -left - width;
        }
        let alpha = f64::from_bits(key.opacity);
        if alpha != 1. {
            opacity(&mut sprite, alpha);
        }
        let result = Image {
            stamp: bank.stamp(sprite)?,
            left,
            top,
            width,
        };
        self.images.insert(key, Some(result));
        Ok(Some(result))
    }

    pub fn draw(
        &mut self,
        bank: &mut Bank,
        movie: &Movie,
        room: &Node,
        decor: &Catalog,
        mode: i32,
        mural_frame: i32,
    ) -> Result<Vec<Object>> {
        let mut rng = Choices::new();
        let mut items = Vec::new();
        // Choose frames in author order before stable sorting by depth.
        for obj in room.named("back") {
            let name = obj.attr("id");
            let source = decor
                .get(name)
                .with_context(|| format!("missing decoration {name}"))?;
            let spec = source.spec;
            let mirror = spec.attr("mirr") == "2" && rng.coin();
            let fixed = spec.get("fr").or_else(|| match mode.cmp(&0) {
                std::cmp::Ordering::Greater => spec.get("lon"),
                std::cmp::Ordering::Less => spec.get("loff"),
                std::cmp::Ordering::Equal => None,
            });
            let mut frame = if let Some(value) = fixed {
                value.parse()?
            } else if let Some(&('t', id)) = source.symbols.first() {
                rng.frame(count(movie, id))
            } else {
                1
            };
            if let Some(v) = obj.get("fr") {
                frame = v.parse()?;
            } else if name == "qgraff" {
                frame = mural_frame;
            }
            if let Some(state) = obj.get("lon") {
                let state = state.parse::<i32>()?;
                if state != 1
                    && let Some(v) = spec.get(if state > 1 { "lon" } else { "loff" })
                {
                    frame = v.parse()?;
                }
            }
            items.push((source, obj, frame, mirror));
        }
        items.sort_by_key(|(source, _, _, _)| source.layer);
        let mut objects = Vec::new();
        for (source, obj, frame, mirror) in items {
            let spec = source.spec;
            let tile = f64::from(TILE);
            let mut x = obj.attr("x").parse::<f64>()? * tile;
            let y = obj.attr("y").parse::<f64>()? * tile;
            let sx: f64 = obj.value("w", 1.)?;
            let sy: f64 = obj.value("h", 1.)?;
            let mut span = obj.value("w", spec.value("x2", 1.)?)? * tile;
            if span <= 0. {
                span = tile;
            }
            if mirror {
                x += span;
            }
            let alpha: f64 = obj.value("a", spec.value("alpha", 1.)?)?;
            for &(kind, n) in &source.symbols {
                let len = count(movie, n);
                let mut variants = IndexMap::<u16, u8>::new();
                for (state, key) in [(1, ""), (2, "lon"), (4, "loff")] {
                    let selected = spec.get(key).unwrap_or("0").parse::<i32>()?;
                    let index = if selected == 0 { frame } else { selected }
                        .clamp(1, i32::from(len)) as u16;
                    *variants.entry(index).or_default() |= state;
                }
                for (index, states) in variants {
                    let key = Drawing {
                        id: n,
                        frame: index,
                        scale: [sx.to_bits(), sy.to_bits()],
                        opacity: if kind == 'e' {
                            1f64.to_bits()
                        } else {
                            alpha.to_bits()
                        },
                        flipped: mirror && obj.get("w").is_none(),
                    };
                    let Some(img) = self.image(bank, movie, key)? else {
                        continue;
                    };
                    // Posters retain their reading direction when the room
                    // is mirrored. Keep a second origin for those stamps.
                    let mirror_x = (!matches!(spec.attr("mirr"), "1" | "2"))
                        .then(|| (x + span - (img.left + img.width) * sx).round_ties_even() as i32);
                    objects.push(Object {
                        kind: source.plane(kind),
                        states,
                        stamp: img.stamp,
                        x: (x + img.left * sx).round_ties_even() as i32,
                        y: (y + img.top * sy).round_ties_even() as i32,
                        mirror_x,
                    });
                }
            }
        }
        Ok(objects)
    }
}

impl Scenery<'_> {
    fn plane(&self, kind: char) -> Kind {
        match kind {
            'e' => Kind::Erase,
            'l' => Kind::Light,
            _ if self.layer > 0 && self.symbols.iter().any(|s| s.0 == 'l') => Kind::Lamp,
            _ if self.layer > 0 => Kind::Near,
            _ if self.layer == -2 && self.spec.attr("blend") == "overlay" => Kind::CutoutOverlay,
            _ if self.layer == -2 => Kind::Cutout,
            _ if self.spec.attr("blend") == "multiply" => Kind::BackMultiply,
            _ => Kind::Back,
        }
    }
}

// The previous compiler started a fresh MT19937 stream with the integer
// seed 0 for each room. Preserve its choice order, including draws made
// before an authored frame overrides the result.
struct Choices {
    state: [u32; 624],
    index: usize,
}

impl Choices {
    fn new() -> Self {
        let mut s = [0u32; 624];
        s[0] = 19650218;
        let mix = |v: u32, m: u32| (v ^ (v >> 30)).wrapping_mul(m);
        for i in 1..624 {
            s[i] = mix(s[i - 1], 1812433253).wrapping_add(i as u32);
        }
        let mut index = 1;
        for (rounds, mul) in [(624, 1664525), (623, 1566083941)] {
            for _ in 0..rounds {
                s[index] ^= mix(s[index - 1], mul);
                if rounds == 623 {
                    s[index] = s[index].wrapping_sub(index as u32);
                }
                index += 1;
                if index == 624 {
                    s[0] = s[623];
                    index = 1;
                }
            }
        }
        s[0] = 0x80000000;
        Self {
            state: s,
            index: 624,
        }
    }
    fn word(&mut self) -> u32 {
        if self.index == 624 {
            for i in 0..624 {
                let bits = (self.state[i] & 0x80000000) | (self.state[(i + 1) % 624] & 0x7fffffff);
                self.state[i] = self.state[(i + 397) % 624]
                    ^ (bits >> 1)
                    ^ if bits & 1 == 0 { 0 } else { 0x9908b0df };
            }
            self.index = 0;
        }
        let mut y = self.state[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c5680;
        y ^= (y << 15) & 0xefc60000;
        y ^ (y >> 18)
    }

    fn coin(&mut self) -> bool {
        // A 53-bit uniform variate consumes two words.
        let first = self.word();
        self.word();
        first < 0x80000000
    }
    fn frame(&mut self, count: u16) -> i32 {
        let count = u32::from(count);
        assert!(count > 0);
        loop {
            let value = self.word() >> count.leading_zeros();
            if value < count {
                return value as i32 + 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn choice_sequence_includes_held_frames_and_mirroring() {
        let mut rng = Choices::new();
        assert_eq!([rng.coin(), rng.coin(), rng.coin()], [false, false, true]);
        let mut rng = Choices::new();
        assert_eq!([rng.frame(10), rng.frame(10), rng.frame(10)], [7, 7, 1]);
    }
}
