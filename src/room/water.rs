//! Location.recalcWater propagates from a breach to the sides and upwards.
//! Each step visits only the previous wave, never the entire room.
#[cfg(feature = "physics")]
use super::{Room, Tile};

#[derive(Debug, Clone, Default)]
pub struct WaterFlow {
    #[cfg(feature = "physics")]
    frontier: Vec<usize>,
    #[cfg(feature = "physics")]
    next: Vec<usize>,
    #[cfg(feature = "physics")]
    elapsed: f32,
    #[cfg(feature = "client")]
    pub(crate) rows: Vec<u32>,
    /// A newly flooded cell can reuse the original patch of the supplying tile.
    #[cfg(feature = "client")]
    pub(crate) samples: std::collections::BTreeMap<usize, usize>,
}

#[cfg(feature = "physics")]
fn neighbors(i: usize, width: usize, len: usize) -> [Option<usize>; 4] {
    [
        (!i.is_multiple_of(width)).then(|| i - 1),
        (!(i + 1).is_multiple_of(width)).then_some(i + 1),
        (i + width < len).then_some(i + width),
        i.checked_sub(width),
    ]
}

#[cfg(feature = "physics")]
impl Room {
    pub(crate) fn breach(&mut self, i: usize) {
        // Flooded rows include water in the solid cells themselves. They
        // stay flooded when broken, unlike a dry plug holding a pool up.
        if self.tiles[i].water || self.tiles[i].solid {
            return;
        }
        let around = neighbors(i, self.columns as usize, self.tiles.len());
        if around[..3].iter().flatten().any(|&j| self.tiles[j].water) {
            self.flow
                .get_or_insert_with(Default::default)
                .frontier
                .push(i);
        }
    }

    pub(crate) fn water_in_motion(&self) -> bool {
        self.flow
            .as_ref()
            .is_some_and(|flow| !flow.frontier.is_empty())
    }

    pub(crate) fn advance_water(&mut self, frames: f32) {
        let Some(flow) = &mut self.flow else { return };
        if flow.frontier.is_empty() {
            return;
        }
        flow.elapsed += frames;
        while flow.elapsed >= 1. && !flow.frontier.is_empty() {
            flow.elapsed -= 1.;
            if flow.step(&mut self.tiles, self.columns as usize) {
                self.sight.revision = self.sight.revision.wrapping_add(1);
            }
        }
        if flow.frontier.is_empty() {
            flow.elapsed = 0.;
        }
    }
}

#[cfg(feature = "physics")]
impl WaterFlow {
    fn step(&mut self, tiles: &mut [Tile], width: usize) -> bool {
        let mut changed = false;
        for i in self.frontier.drain(..) {
            if tiles[i].solid || tiles[i].water {
                continue;
            }
            let [left, right, above, below] = neighbors(i, width, tiles.len());
            let sources = [left, right, above];
            let contained = [left, right, below]
                .into_iter()
                .all(|n| n.is_some_and(|j| tiles[j].solid || tiles[j].water));
            if contained {
                if let Some(source) = sources.into_iter().flatten().find(|&j| tiles[j].water) {
                    tiles[i].water = true;
                    changed = true;
                    #[cfg(feature = "client")]
                    {
                        let original = self.samples.get(&source).copied().unwrap_or(source);
                        self.samples.insert(i, original);
                        mark(&mut self.rows, i, width, tiles.len());
                    }
                    #[cfg(not(feature = "client"))]
                    let _ = source;
                }
            } else {
                for j in sources.into_iter().flatten() {
                    if tiles[j].water {
                        tiles[j].water = false;
                        changed = true;
                        self.next.push(j);
                        #[cfg(feature = "client")]
                        {
                            self.samples.remove(&j);
                            mark(&mut self.rows, j, width, tiles.len());
                        }
                    }
                }
            }
        }
        std::mem::swap(&mut self.frontier, &mut self.next);
        changed
    }
}

#[cfg(feature = "client")]
fn mark(rows: &mut Vec<u32>, i: usize, width: usize, len: usize) {
    if rows.is_empty() {
        rows.resize(len / width, 0);
    }
    rows[i / width] = rows[i / width].wrapping_add(1);
}
