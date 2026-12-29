//! Template coordinates run down from the top left, before scene reflection.
use super::{
    format::{Cell, DOOR, FRAME, SHELF, SOLID},
    invalid,
};
use std::io;

impl Cell {
    // Tile.inForm has a single front slot. A beam replaces the base
    // surface; installing a hatch clears it, but keeps the shelf.
    pub(super) fn face(self) -> u8 {
        if self.flags & DOOR != 0 {
            0
        } else if self.beam != 0 {
            self.beam
        } else {
            self.front
        }
    }

    pub(super) fn framed(self) -> bool {
        self.flags & FRAME != 0
    }
}

/// Location.setDoor runs before mainFrame. Only generated passages affect
/// the initial contours. Damage to an existing room uses separate marks.
pub(super) fn carve(
    cells: &mut [Cell],
    cols: usize,
    mirrored: bool,
    apertures: &[[i32; 2]],
) -> io::Result<()> {
    let rows = cells.len() / cols;
    for &[x, y] in apertures {
        let (x, y) = (x as usize, y as usize);
        if x >= cols || y >= rows {
            return Err(invalid("terrain aperture outside room"));
        }
        let x = if mirrored { cols - 1 - x } else { x };
        let cell = &mut cells[(rows - 1 - y) * cols + x];
        if cell.flags & DOOR == 0 {
            cell.flags &= !(SOLID | FRAME);
            cell.front = 0;
            cell.lining = 0;
        }
    }
    for cell in cells.iter_mut().filter(|cell| cell.framed()) {
        cell.cut = 0;
        cell.beam = 0;
    }
    Ok(())
}

/// Location.tileKontur and Grafon.setMCT, in clip order TL, TR, BL, BR.
pub(super) fn corners(
    cells: &[Cell],
    cols: usize,
    index: usize,
    front: bool,
    sky: bool,
) -> [u8; 4] {
    let cell = cells[index];
    let solid = cell.flags & SOLID != 0;
    if front && !solid {
        return [1; 4];
    }
    let (x, y) = (index % cols, index / cols);
    let rows = cells.len() / cols;
    let occupied = |dx, dy| {
        let i = x.wrapping_add_signed(dx);
        let j = y.wrapping_add_signed(dy);
        if i >= cols || j >= rows {
            return true;
        }
        let next = cells[j * cols + i];
        if solid {
            // Even an open door joins the outline. Behind a solid block
            // only the cardinal neighbours extend onto walls and shelves.
            next.flags & (SOLID | DOOR) != 0
                || !front && (dx == 0 || dy == 0) && (next.back != 0 || next.flags & SHELF != 0)
        } else {
            next.flags & (SOLID | SHELF) != 0 || next.back == cell.back || sky && next.back != 0
        }
    };
    // The five mask frames are one-based. Only two joined sides need
    // the diagonal to distinguish filled from concave corners.
    [(-1, -1), (1, -1), (-1, 1), (1, 1)].map(|(dx, dy)| match (occupied(0, dy), occupied(dx, 0)) {
        (true, true) if occupied(dx, dy) => 1,
        (true, true) => 2,
        (false, true) => 3,
        (true, false) => 4,
        (false, false) => 5,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_sides_and_missing_diagonal_select_distinct_frames() {
        let mut grid = [Cell::default(); 9];
        for i in [1, 3, 4] {
            grid[i].flags = SOLID;
        }
        assert_eq!(corners(&grid, 3, 4, true, false), [2, 4, 3, 5]);
        grid[0].flags = SOLID;
        assert_eq!(corners(&grid, 3, 4, true, false), [1, 4, 3, 5]);
        // The exterior of a room always counts as filled.
        assert_eq!(corners(&grid, 3, 0, true, false), [1; 4]);
    }

    #[test]
    fn solid_backing_joins_shelves_and_walls_only_along_edges() {
        let mut grid = [Cell::default(); 9];
        grid[4].flags = SOLID;
        grid[1].flags = DOOR;
        grid[3].flags = SHELF;
        grid[0].back = 1;
        grid[5].back = 2;
        grid[2].flags = DOOR;
        assert_eq!(corners(&grid, 3, 4, true, false), [4, 4, 5, 5]);
        assert_eq!(corners(&grid, 3, 4, false, false), [2, 1, 3, 3]);
    }

    #[test]
    fn exposed_walls_join_other_backings_only_under_sky() {
        let mut grid = [Cell::default(); 9];
        grid[4].back = 1;
        grid[1].flags = DOOR;
        grid[3].flags = SHELF;
        grid[5].back = 2;
        grid[6].flags = SOLID;
        grid[7].back = 1;
        grid[8].back = 2;
        assert_eq!(corners(&grid, 3, 4, false, false), [3, 5, 1, 4]);
        assert_eq!(corners(&grid, 3, 4, false, true), [3, 3, 1, 1]);
    }

    #[test]
    fn passage_restores_the_authored_beam_and_wall_before_contouring() {
        let rim = Cell {
            front: 1,
            beam: 2,
            back: 3,
            lining: 4,
            cut: 10,
            flags: SOLID | SHELF | FRAME,
        };
        for (mirror, opened, frames) in [(false, 3, [4, 1, 4, 1]), (true, 5, [1, 4, 1, 4])] {
            let mut grid = [rim; 6];
            carve(&mut grid, 3, mirror, &[[0, 0]]).unwrap();
            let gap = grid[opened];
            assert_eq!((gap.front, gap.beam, gap.back, gap.cut), (0, 2, 3, 10));
            assert_eq!(gap.lining, 0);
            assert_eq!(gap.flags, SHELF);
            assert_eq!(gap.face(), 2);
            let hatch = Cell {
                flags: SHELF | DOOR,
                ..gap
            };
            assert_eq!(hatch.face(), 0);
            let wall = grid[4];
            assert!(wall.framed());
            assert_eq!((wall.front, wall.beam, wall.lining, wall.cut), (1, 0, 4, 0));
            assert_eq!(corners(&grid, 3, 4, true, false), frames);
        }
    }

    #[test]
    fn invalid_apertures_cannot_wrap_to_another_row() {
        for pos in [[-1, 0], [0, -1], [3, 1], [1, 2]] {
            let mut grid = [Cell::default(); 6];
            assert!(carve(&mut grid, 3, true, &[pos]).is_err());
        }
    }
}
