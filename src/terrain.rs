use crate::room::{Room, TILE, Tile};
use bevy::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Ground,
    Shelf,
}

/// Unit.collisionTile filters one-way tiles before Unit.checkDiagon.
/// Solid terrain always blocks the body.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Platforms {
    All,
    SlopesOnly,
    None,
}

#[derive(Clone, Copy, Debug)]
pub struct Ladder {
    pub x: f32,
    pub facing: i8,
}

pub(crate) struct VerticalContact {
    pub y: f32,
    pub support: Option<Support>,
    pub mat: u8,
    pub slope: i8,
    /// Endpoints of all supporting surfaces at this height, in world coordinates.
    pub span: Vec2,
}

impl VerticalContact {
    pub(crate) fn free(y: f32) -> Self {
        Self {
            y,
            support: None,
            mat: 0,
            slope: 0,
            span: Vec2::ZERO,
        }
    }

    pub(crate) fn shelf(top: Vec2, width: f32, mat: u8) -> Self {
        Self {
            y: top.y,
            support: Some(Support::Shelf),
            mat,
            slope: 0,
            span: top.x + vec2(-0.5, 0.5) * width,
        }
    }
}

// A body touching a tile face occupies only the columns on its own side.
pub(crate) fn body_columns(x: f32, width: f32) -> std::ops::Range<i32> {
    let half = width * 0.5;
    (x - half).floor() as i32..(x + half).ceil() as i32
}

fn leading_column(x: f32, width: f32, right: bool) -> i32 {
    let columns = body_columns(x, width);
    if right {
        columns.end - 1
    } else {
        columns.start
    }
}

fn tile_top(row: i32, cut: u8) -> f32 {
    (row + 1) as f32 - f32::from(cut) * 0.25
}

impl Tile {
    // Tile.setZForm cuts away the upper quarters of an otherwise solid
    // cell. All body sweeps must use the same top face as the floor.
    pub(crate) fn surface_y(self, row: i32) -> f32 {
        tile_top(row, self.cut)
    }

    fn blocks_body(self, row: i32, bottom: f32) -> bool {
        self.solid && bottom < self.surface_y(row)
    }

    pub(crate) fn shaft(self) -> bool {
        !self.solid && self.slope == 0
    }
}

impl Room {
    /// Small gaps beside a ladder belong to that exit. A clear route wide
    /// enough for a standing player is an open fall even beside a ladder.
    pub(crate) fn guarded_exits(&self) -> impl Iterator<Item = VerticalContact> + '_ {
        let width = self.standing_size.map_or(self.player.width, |size| size[0]);
        let supported = |t: &Tile| t.shaft() && (t.shelf || t.ladder != 0);
        let mut x = 0.;
        self.tiles[..self.columns as usize]
            .chunk_by(|a, b| a.shaft() == b.shaft())
            .flat_map(move |opening| {
                let mut edge = x;
                x += opening.len() as f32;
                let bridge = opening
                    .split(supported)
                    .all(|gap| (gap.len() as f32) < width);
                opening
                    .chunk_by(move |a, b| bridge || supported(a) == supported(b))
                    .filter_map(move |run| {
                        let left = edge;
                        let span = run.len() as f32;
                        edge += span;
                        let tile = run
                            .iter()
                            .filter(|tile| supported(tile))
                            .min_by_key(|t| t.cut)?;
                        Some(VerticalContact::shelf(
                            vec2(left + span * 0.5, tile.surface_y(0)),
                            span,
                            tile.mat,
                        ))
                    })
            })
    }

    pub(crate) fn exit_support(&self, x: f32, width: f32) -> Option<VerticalContact> {
        let half = width * 0.5;
        self.guarded_exits()
            .find(|hit| hit.span.x < x + half && hit.span.y > x - half)
    }

    // Unit.checkWater distinguishes swimming from ankle contact. A short
    // body has just the upper probe, including in a flooded crawlspace.
    pub(crate) fn swimming_at(&self, feet: Vec2, height: f32) -> bool {
        self.wet(feet + Vec2::Y * height * 0.75)
    }

    pub(crate) fn wading_at(&self, feet: Vec2, height: f32) -> bool {
        height > 1. && self.wet(feet + Vec2::Y * height * 0.25)
    }

    /// Unit.checkStairs probes one column at the feet, not the entire body.
    /// The offsets for approaching a ladder from above apply only on a ledge.
    pub fn ladder(&self, feet: Vec2, up: bool, side_probe: bool, facing: i8) -> Option<Ladder> {
        self.ladder_for(feet, up, side_probe, facing, self.player.width)
    }

    pub(crate) fn ladder_for(
        &self,
        feet: Vec2,
        up: bool,
        side_probe: bool,
        facing: i8,
        width: f32,
    ) -> Option<Ladder> {
        // Unit.checkStairs clamps the downward probe to the final row.
        // Otherwise the last two pixels lose their grip before outLoc.
        let sample = feet.y + if up { 1. / TILE } else { -2. / TILE };
        let y = sample.floor().max(0.) as i32;
        let side = f32::from(facing) * 0.5;
        for offset in [0.0, -side, side]
            .into_iter()
            .take(if side_probe { 3 } else { 1 })
        {
            let x = (feet.x + offset).floor() as i32;
            let tile = self.tile(x, y);
            if tile.solid || tile.ladder == 0 {
                continue;
            }
            let half = width * 0.5;
            let anchor = x as f32 + if tile.ladder > 0 { 1.0 - half } else { half };
            return Some(Ladder {
                x: anchor,
                facing: tile.ladder,
            });
        }
        None
    }

    pub fn clear(&self, feet: Vec2, height: f32) -> bool {
        self.clear_for(feet, vec2(self.player.width, height))
    }

    pub(crate) fn clear_for(&self, feet: Vec2, size: Vec2) -> bool {
        body_columns(feet.x, size.x).all(|x| self.solid_column(x, feet.y, size.y).next().is_none())
    }

    #[cfg(feature = "physics")]
    pub(crate) fn clear_for_pickup(&self, feet: Vec2, size: Vec2) -> bool {
        body_columns(feet.x, size.x).all(|x| {
            !self
                .solid_column(x, feet.y, size.y)
                .any(|(_, tile)| self.blocks_ray(tile))
        })
    }

    fn solid_column(&self, x: i32, bottom: f32, height: f32) -> impl Iterator<Item = (i32, Tile)> {
        (bottom.floor() as i32..(bottom + height).ceil() as i32).filter_map(move |y| {
            let tile = self.tile(x, y);
            tile.blocks_body(y, bottom).then_some((y, tile))
        })
    }

    pub(crate) fn horizontal_for(&self, feet: Vec2, size: Vec2, dx: f32) -> f32 {
        self.step_for(feet, size, dx, 0.).0.x
    }

    /// The maximum directed displacement during one 128 Hz movement step is
    /// shorter than a tile. Only the leading column can become occupied.
    pub(crate) fn step_for(
        &self,
        feet: Vec2,
        size: Vec2,
        dx: f32,
        rise: f32,
    ) -> (Vec2, Option<(IVec2, u8)>) {
        if dx == 0. {
            return (feet, None);
        }
        let next = feet.x + dx;
        let column = leading_column(next, size.x, dx > 0.);
        let Some((row, tile)) = self.solid_column(column, feet.y, size.y).next() else {
            return (vec2(next, feet.y), None);
        };
        if rise > 0. {
            // Unit.check tests a half-tile ahead at the raised height.
            // A low ceiling or a second wall must still block the step.
            let top = tile.surface_y(row);
            if top > feet.y
                && top - feet.y <= rise
                && self.clear_for(vec2(feet.x, top), size)
                && self.clear_for(vec2(feet.x + dx.signum() * 20. / TILE, top), size)
            {
                return (vec2(next, top), None);
            }
        }
        // Resolve the integer face first. At the left rim (-1) adding
        // the half-width before cancelling 1 loses precision.
        let x = if dx > 0. {
            column as f32 - size.x * 0.5
        } else {
            (column + 1) as f32 + size.x * 0.5
        };
        (vec2(x, feet.y), Some((ivec2(column, row), tile.mat)))
    }

    /// Keep Unit.run's standing reach, but take the lowest opening that
    /// fits. Probing only the head row mistakes a low tunnel for a wall.
    pub(crate) fn climb_step(&self, feet: Vec2, dx: f32, crouch_height: f32) -> Option<Vec2> {
        let next = feet.x + dx;
        let column = leading_column(next, self.player.width, dx > 0.);
        let head = feet.y + self.player.height;
        for row in feet.y.ceil() as i32 - 1..head.ceil() as i32 {
            let step = self.tile(column, row);
            let top = step.surface_y(row);
            if !step.solid || top < feet.y || top >= head {
                continue;
            }
            let target = vec2(next, top);
            if self.clear(feet, top - feet.y + crouch_height) && self.clear(target, crouch_height) {
                return Some(target);
            }
        }
        None
    }

    // A one-way beam does not stop a horizontal sweep. Probe its leading
    // edge separately so a grounded step can still reach the top face.
    pub(crate) fn beam_step(&self, feet: Vec2, next_x: f32, height: f32, rise: f32) -> Option<f32> {
        let column = leading_column(next_x, self.player.width, next_x > feet.x);
        let row = feet.y.floor() as i32;
        let tile = self.tile(column, row);
        let top = tile.surface_y(row);
        (tile.shelf
            && !tile.solid
            && top > feet.y
            && top - feet.y <= rise
            && self.clear(vec2(next_x, top), height))
        .then_some(top)
    }

    /// Tile.getMaxY / Unit.checkDiagon use the middle of the feet. The
    /// leading hoof must not pull a walking body up a whole half-width.
    fn slope_at(&self, x: f32, low: f32, high: f32, size: Vec2) -> Option<VerticalContact> {
        let column = x.floor() as i32;
        let offset = x - column as f32;
        for row in ((low.ceil() as i32 - 1)..=high.floor() as i32).rev() {
            let tile = self.tile(column, row);
            if tile.slope == 0 {
                continue;
            }
            let rise = if tile.slope > 0 { offset } else { 1. - offset };
            let y = row as f32 + rise * tile.surface_y(0);
            if y >= low && y <= high && self.clear_for(vec2(x, y), size) {
                return Some(VerticalContact {
                    slope: tile.slope,
                    ..VerticalContact::shelf(vec2(x, y), size.x, tile.mat)
                });
            }
        }
        None
    }

    /// Follow a one-way staircase at walking speed. The horizontal movement
    /// determines the vertical reach, independently of gravity and tick rate.
    /// Holding Up selects the stairs when there is also a floor underneath.
    pub(crate) fn follow_slope_for(
        &self,
        feet: Vec2,
        size: Vec2,
        dx: f32,
        previous: i8,
        climb: bool,
    ) -> Option<VerticalContact> {
        if previous == 0 && dx == 0. {
            return None;
        }
        let x = feet.x + dx;
        let reach = dx.abs() + f32::EPSILON * feet.y.abs().max(1.);
        let high = feet.y + if previous == 0 && climb { 1. } else { reach };
        if let Some(hit) = self.slope_at(x, feet.y - reach, high, size) {
            let incline = dx * f32::from(hit.slope);
            if previous != 0
                || incline < 0. && hit.y <= feet.y
                || incline > 0.
                    && hit.y >= feet.y
                    && (climb || {
                        // Without a level route, the stairs continue the beam.
                        // Check under the center, not the trailing hoof.
                        let row = feet.y.ceil() as i32 - 1;
                        let below = self.tile(x.floor() as i32, row);
                        !(below.solid || below.shelf) || below.surface_y(row) < feet.y
                    })
            {
                return Some(hit);
            }
        }
        if previous == 0 {
            return None;
        }
        // A step that straddles an endpoint must settle on the adjoining
        // beam or floor, even though its center is outside the last tile.
        let end = feet.y.round();
        let target = vec2(x, end);
        if (feet.y - end).abs() <= reach && self.clear_for(target, size) {
            let hit = self.vertical_for(target, size, 0., false);
            if hit.support.is_some() {
                return Some(hit);
            }
        }
        None
    }

    pub(crate) fn vertical_for(
        &self,
        feet: Vec2,
        size: Vec2,
        dy: f32,
        drop: bool,
    ) -> VerticalContact {
        let platforms = if drop {
            Platforms::None
        } else {
            Platforms::All
        };
        self.vertical_contact(feet, size, dy, platforms)
    }

    pub(crate) fn vertical_contact(
        &self,
        feet: Vec2,
        size: Vec2,
        dy: f32,
        platforms: Platforms,
    ) -> VerticalContact {
        self.sweep_vertical(feet, size, dy, platforms, false)
    }

    pub(crate) fn sweep_vertical(
        &self,
        feet: Vec2,
        size: Vec2,
        dy: f32,
        platforms: Platforms,
        sky: bool,
    ) -> VerticalContact {
        let columns = body_columns(feet.x, size.x);
        let y = feet.y + dy;
        let mut hit = VerticalContact::free(y);
        if dy > 0.0 {
            // A short body can stand wholly inside the empty part of a
            // cut cell. It is not hitting a ceiling when jumping from it.
            let head = feet.y + size.y;
            let end = (y + size.y).ceil() as i32;
            for row in head.floor() as i32..if sky { end.min(self.rows) } else { end } {
                for x in columns.clone() {
                    let cell = self.tile(x, row);
                    if cell.blocks_body(row, feet.y) {
                        hit.mat = cell.mat;
                        hit.y = (row as f32 - size.y).max(feet.y);
                        return hit;
                    }
                }
            }
            return hit;
        }
        for x in columns {
            for row in (y.ceil() as i32 - 1)..=feet.y.floor() as i32 {
                if sky && row >= self.rows {
                    break;
                }
                let cell = self.tile(x, row);
                let top = cell.surface_y(row);
                if top > feet.y
                    || top < hit.y
                    || !(cell.solid || cell.shelf && platforms == Platforms::All)
                {
                    continue;
                }
                if hit.support.is_none() || top > hit.y {
                    hit.span = vec2(x as f32, (x + 1) as f32);
                    hit.y = top;
                    hit.support = Some(Support::Shelf);
                    hit.mat = cell.mat;
                } else {
                    hit.span.x = hit.span.x.min(x as f32);
                    hit.span.y = hit.span.y.max((x + 1) as f32);
                }
                if cell.solid {
                    hit.support = Some(Support::Ground);
                    hit.mat = cell.mat;
                }
            }
        }
        let check_slope = match platforms {
            Platforms::All => true,
            Platforms::SlopesOnly => hit.support.is_none(),
            Platforms::None => false,
        };
        if check_slope
            && let Some(slope) = self.slope_at(feet.x, hit.y, feet.y, size)
            && (hit.support.is_none() || slope.y > hit.y)
        {
            return slope;
        }
        hit
    }

    /// Only the filled portion of a cut tile is a surface.
    #[cfg(feature = "physics")]
    pub(crate) fn solid_at(&self, point: Vec2) -> Option<(IVec2, crate::room::Tile)> {
        let cell = point.floor().as_ivec2();
        let tile = self.tile(cell.x, cell.y);
        (tile.solid && point.y <= tile.surface_y(cell.y)).then_some((cell, tile))
    }

    #[cfg(feature = "physics")]
    pub(crate) fn ray_blocker(&self, point: Vec2) -> Option<crate::room::Tile> {
        let (_, tile) = self.solid_at(point)?;
        self.blocks_ray(tile).then_some(tile)
    }

    /// A floating weapon must not establish a new attack origin across a wall.
    #[cfg(feature = "physics")]
    pub(crate) fn melee_grip(&self, owner: Vec2, grip: Vec2) -> Vec2 {
        let Some(t) = self.first_obstruction(owner, grip) else {
            return grip;
        };
        let reach = grip - owner;
        owner + reach.normalize_or_zero() * (reach.length() * t - 1. / crate::room::TILE).max(0.)
    }

    #[cfg(feature = "physics")]
    fn first_obstruction(&self, from: Vec2, to: Vec2) -> Option<f32> {
        cells(from, to).find_map(|span| {
            let tile = self.tile(span.cell.x, span.cell.y);
            if !self.blocks_ray(tile) {
                return None;
            }
            span.solid_entry(from, to, tile.cut)
        })
    }

    /// Grid traversal for the interaction ray. Ignore the start and end tiles.
    pub fn line_open(&self, from: Vec2, to: Vec2) -> bool {
        self.line_open_to(from, to, None)
    }

    /// A closed door can occupy several tiles before the ray reaches its
    /// center. Ignore only those belonging to the door being operated.
    pub(crate) fn line_open_to(&self, from: Vec2, to: Vec2, target: Option<usize>) -> bool {
        let goal = to.floor().as_ivec2();
        cells(from, to).skip(1).all(|span| {
            let tile = self.tile(span.cell.x, span.cell.y);
            span.cell == goal
                || !self.blocks_ray(tile)
                || target.is_some_and(|i| tile.door_index() == Some(i))
                || !span.crosses_solid(from, to, tile.cut)
        })
    }
}

/// Segment parameters inside one tile. Interaction rays ignore the two
/// endpoints, while bullets also need water and the exact impact point.
pub(crate) struct CellSpan {
    pub cell: IVec2,
    pub enter: f32,
    exit: f32,
}

impl CellSpan {
    pub fn solid_entry(&self, from: Vec2, to: Vec2, cut: u8) -> Option<f32> {
        let top = tile_top(self.cell.y, cut);
        let dy = to.y - from.y;
        if cut == 0 || from.y + dy * self.enter < top {
            return Some(self.enter);
        }
        if dy < 0. && from.y + dy * self.exit < top {
            Some((top - from.y) / dy)
        } else {
            None
        }
    }

    /// A corner touch or an endpoint on the wall face crosses no material.
    pub(crate) fn crosses_solid(&self, from: Vec2, to: Vec2, cut: u8) -> bool {
        self.solid_entry(from, to, cut)
            .is_some_and(|t| t < self.exit)
    }

    /// At a negative-facing boundary floor(hit) would select the old cell.
    pub fn point(&self, at: Vec2) -> Vec2 {
        let lo = self.cell.as_vec2();
        at.clamp(lo, (lo + Vec2::ONE).map(f32::next_down))
    }
}

pub(crate) fn cells(from: Vec2, to: Vec2) -> impl Iterator<Item = CellSpan> {
    let d = to - from;
    let mut cell = from.floor().as_ivec2();
    let goal = to.floor().as_ivec2();
    let step = ivec2(d.x.signum() as i32, d.y.signum() as i32);
    let stride = d.abs().recip();
    let edge = cell.as_vec2() + step.max(IVec2::ZERO).as_vec2();
    let mut next = (edge - from).abs() * stride;
    let mut enter = 0.;
    let mut done = false;
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let current = cell;
        let exit = if cell == goal {
            done = true;
            1.
        } else {
            let axis = usize::from(cell.x == goal.x || (cell.y != goal.y && next.y <= next.x));
            let end = next[axis].min(1.);
            cell[axis] += step[axis];
            next[axis] += stride[axis];
            end
        };
        let span = CellSpan {
            cell: current,
            enter,
            exit,
        };
        enter = exit;
        Some(span)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::Tile;

    const SIZE: Vec2 = Vec2::new(1.25, 1.75);

    // Four diagonal steps over a walkable floor, with a beam at the top.
    fn stairs(slope: i8) -> Room {
        let mut room = Room::test_grid(8, 8);
        room.player.speed = 5.25;
        room.player.acceleration = 1.;
        let tiles = &mut room.tiles;
        for cell in &mut tiles[..8] {
            cell.solid = true;
        }
        for n in 0..4 {
            let x = if slope > 0 { 2 + n } else { 5 - n };
            let step = &mut tiles[(n + 1) * 8 + x];
            step.slope = slope;
            step.mat = 3;
        }
        let end = if slope > 0 { 6..8 } else { 0..2 };
        for x in end {
            tiles[4 * 8 + x].shelf = true;
        }
        room
    }

    #[test]
    fn interaction_rays_ignore_corner_touches_in_both_directions() {
        let mut room = Room::test_grid(2, 2);
        room.tiles[2].solid = true;
        let start = vec2(0.5, 0.5);
        for (end, open) in [(vec2(1.5, 1.5), true), (vec2(1.25, 1.75), false)] {
            assert_eq!(room.line_open(start, end), open);
            assert_eq!(room.line_open(end, start), open);
        }
    }

    #[test]
    fn a_crouching_player_can_reach_the_near_face_of_a_tall_door() {
        let mut room = stairs(1);
        for y in 5..=6 {
            let tile = &mut room.tiles[y * 8 + 4];
            tile.solid = true;
            tile.door = std::num::NonZeroU16::new(2);
        }
        let eye = vec2(2.5, 5.656);
        let center = vec2(4.5, 6.025);
        assert!(!room.line_open(eye, center));
        assert!(room.line_open_to(eye, center, Some(1)));
        assert!(!room.line_open_to(eye, center, Some(0)));
        room.tiles[5 * 8 + 3].solid = true;
        assert!(!room.line_open_to(eye, center, Some(1)));
    }

    #[test]
    fn the_same_cut_face_limits_clearance_walking_and_landing() {
        let mut room = stairs(1);
        room.tiles.fill(Tile::default());
        let size = Vec2::splat(0.5);
        for cut in 0..=3 {
            room.tiles[2 * 8 + 3] = Tile {
                solid: true,
                cut,
                mat: 1,
                ..default()
            };
            let top = 3. - f32::from(cut) * 0.25;
            for side in [-1., 1.] {
                let start = vec2(3.5 - side * 0.75, top);
                let dx = side * 0.125;
                let next = start + Vec2::X * dx;
                assert!(room.clear_for(next, size));
                assert_eq!(room.step_for(start, size, dx, 0.), (next, None));
                let below = vec2(start.x, top.next_down());
                assert!(room.clear_for(below, size));
                assert!(!room.clear_for(below + Vec2::X * dx, size));
                assert_eq!(
                    room.step_for(below, size, dx, 0.),
                    (below, Some((ivec2(3, 2), 1)))
                );
                let hit = room.vertical_for(next + Vec2::Y * 0.125, size, -0.25, false);
                assert_eq!(
                    (hit.y, hit.mat, hit.support),
                    (top, 1, Some(Support::Ground))
                );
            }
        }
    }

    #[test]
    fn shallow_water_requires_a_tall_body_for_the_lower_probe() {
        let mut room = stairs(1);
        room.tiles[8 + 2].water = true;
        let feet = vec2(2.5, 1.5);
        assert!(!room.swimming_at(feet, 1.5) && room.wading_at(feet, 1.5));
        assert!(!room.swimming_at(feet, 1.) && !room.wading_at(feet, 1.));
        assert!(room.swimming_at(feet, 0.5));
    }

    #[test]
    fn a_low_step_needs_clearance_and_only_blocks_sight_below_its_top() {
        let mut room = stairs(1);
        room.tiles[8 + 2] = Tile {
            solid: true,
            cut: 2,
            ..default()
        };
        for side in [-1., 1.] {
            let origin = vec2(2.5 - side * (0.5 + SIZE.x / 2.), 1.);
            let dx = side * 0.04;
            assert_eq!(room.step_for(origin, SIZE, dx, 0.25).0, origin);
            assert_eq!(
                room.step_for(origin, SIZE, dx, 0.5).0,
                vec2(origin.x + dx, 1.5)
            );
        }
        assert!(room.line_open(vec2(1., 1.8), vec2(3.5, 1.6)));
        assert!(!room.line_open(vec2(3.5, 1.4), vec2(1., 1.2)));
        room.tiles[8 * 3 + 2].solid = true;
        let origin = vec2(2. - SIZE.x / 2., 1.);
        assert_eq!(room.step_for(origin, SIZE, 0.04, 0.5).0, origin);
    }

    #[test]
    fn continuous_support_from_floor_to_beam_and_back_in_both_directions() {
        for sign in [-1, 1] {
            let room = stairs(sign);
            let mut feet = vec2(4. - 2.25 * f32::from(sign), 1.);
            let mut previous = 0;
            for uphill in [true, false] {
                let step = room.player.speed * 0.75 / crate::SIMULATION_HZ as f32;
                let dx = step * f32::from(sign) * if uphill { 1. } else { -1. };
                for _ in 0..(4.5 / step).round() as u32 {
                    let x = room.horizontal_for(feet, SIZE, dx);
                    let contact = room
                        .follow_slope_for(feet, SIZE, x - feet.x, previous, uphill)
                        .unwrap_or_else(|| room.vertical_for(vec2(x, feet.y), SIZE, -0.001, false));
                    assert!(contact.support.is_some(), "lost support at {feet:?}");
                    let expected = (3. + (x - 4.) * f32::from(sign)).clamp(1., 5.);
                    assert!((contact.y - expected).abs() < 1e-5, "{feet:?} at {x}");
                    feet = vec2(x, contact.y);
                    previous = contact.slope;
                }
                assert_eq!(previous, 0);
                assert_eq!(feet.y, if uphill { 5. } else { 1. });
            }
        }
    }

    #[test]
    fn walking_follows_stairs_across_a_gap_without_holding_up() {
        for sign in [-1, 1] {
            let mut room = stairs(sign);
            room.tiles[2..6].fill(Tile::default());
            let mut feet = vec2(4. - 2.25 * f32::from(sign), 1.);
            let mut previous = 0;
            for _ in 0..36 {
                let dx = 0.125 * f32::from(sign);
                let hit = room
                    .follow_slope_for(feet, SIZE, dx, previous, false)
                    .unwrap_or_else(|| room.vertical_for(feet + Vec2::X * dx, SIZE, 0., false));
                assert!(hit.support.is_some(), "lost support at {feet:?}");
                feet = vec2(feet.x + dx, hit.y);
                previous = hit.slope;
            }
            assert_eq!(feet.y, 5.);
        }
    }

    #[test]
    fn one_way_steps_allow_underpass_jump_and_drop() {
        let room = stairs(1);
        let floor = vec2(1.99, 1.);
        assert!(room.follow_slope_for(floor, SIZE, 0.03, 0, false).is_none());
        assert!(room.follow_slope_for(floor, SIZE, 0.03, 0, true).is_some());
        let above = vec2(3.5, 2.6);
        let hit = room.vertical_for(above, SIZE, -0.2, false);
        assert_eq!((hit.y, hit.slope, hit.mat), (2.5, 1, 3));
        assert!(room.vertical_for(above, SIZE, -0.2, true).support.is_none());
        let jump = room.vertical_for(vec2(3.5, 2.4), SIZE, 0.2, false);
        assert!(jump.support.is_none());
        assert!(jump.y > 2.5);
    }
}
