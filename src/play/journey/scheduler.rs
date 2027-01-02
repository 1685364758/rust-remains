//! Only a departure or an incoming transfer wakes a room. Player movement
//! changes the allowed age, never the time of the last event.
use super::RoomKey;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

pub(super) const OTHER_ROOMS: usize = 20 - 1;

fn distance(from: RoomKey, to: RoomKey) -> u64 {
    from.into_iter()
        .zip(to)
        .map(|(a, b)| u64::from(a.abs_diff(b)))
        .sum()
}

fn lifetime(distance: u64) -> u64 {
    let seconds = match distance {
        1 => 20,
        2 => 10,
        _ => 5,
    };
    seconds * crate::SIMULATION_HZ as u64
}

#[derive(Default)]
pub(super) struct RoomSchedule {
    tick: u64,
    occupied: BTreeSet<RoomKey>,
    touched: BTreeMap<RoomKey, u64>,
    ranked: Vec<RoomKey>,
    ranked_for: Option<(Option<RoomKey>, usize)>,
    next_expiry: u64,
}

#[derive(Default)]
pub(super) struct Batch {
    pub(super) suspended: Vec<RoomKey>,
    rooms: [RoomKey; OTHER_ROOMS],
    len: usize,
}

impl Batch {
    pub(super) fn keys(&self) -> &[RoomKey] {
        &self.rooms[..self.len]
    }
}

impl RoomSchedule {
    pub(super) fn occupied(&self, key: RoomKey) -> bool {
        self.occupied.contains(&key)
    }

    #[cfg(any(test, feature = "coop"))]
    pub(super) fn set_occupied(&mut self, key: RoomKey, live: bool) {
        if live {
            self.occupied.insert(key);
            self.touched.remove(&key);
            self.ranked_for = None;
        } else {
            self.occupied.remove(&key);
            self.touch(key);
        }
    }

    pub(super) fn active(&self) -> bool {
        !self.touched.is_empty()
    }

    pub(super) fn touch(&mut self, key: RoomKey) {
        self.touched.insert(key, self.tick);
        self.ranked_for = None;
    }

    pub(super) fn contains(&self, key: RoomKey) -> bool {
        self.touched.contains_key(&key)
    }

    #[cfg(test)]
    pub(super) fn sleep(&mut self, key: RoomKey) {
        self.touched.remove(&key);
        self.ranked_for = None;
    }

    pub(super) fn enter(&mut self, from: RoomKey, to: RoomKey) {
        self.touched.remove(&to);
        self.touch(from);
    }

    // Snapshot before advancing so a falling object cannot step twice on a
    // boundary. Expired and over-cap rooms have no place in a waiting queue.
    pub(super) fn begin(&mut self, at: RoomKey) -> Batch {
        self.select(Some(at), OTHER_ROOMS)
    }

    // No common coordinate system links a field location to the clinic.
    // Rooms there use the far tier and only slots left by the current land.
    pub(super) fn select(&mut self, at: Option<RoomKey>, limit: usize) -> Batch {
        let mut batch = Batch::default();
        if self.ranked_for != Some((at, limit)) || self.tick >= self.next_expiry {
            let range = |key| {
                let primary = at.map_or(u64::MAX, |at| distance(key, at));
                self.occupied
                    .iter()
                    .fold(primary, |d, &other| d.min(distance(key, other)))
            };
            self.ranked.clear();
            self.touched.retain(|&key, &mut touched| {
                if Some(key) == at || self.occupied.contains(&key) {
                    return false;
                }
                if touched + lifetime(range(key)) <= self.tick {
                    batch.suspended.push(key);
                    return false;
                }
                self.ranked.push(key);
                true
            });
            self.ranked.sort_unstable_by_key(|&key| {
                (
                    range(key),
                    at.is_some_and(|at| key[2] != at[2]),
                    Reverse(self.touched[&key]),
                    key,
                )
            });
            if self.ranked.len() > limit {
                for key in self.ranked.drain(limit..) {
                    self.touched.remove(&key);
                    batch.suspended.push(key);
                }
            }
            self.next_expiry = self
                .touched
                .iter()
                .map(|(&key, &touched)| touched + lifetime(range(key)))
                .min()
                .unwrap_or(u64::MAX);
            self.ranked_for = Some((at, limit));
        }
        self.tick += 1;
        batch.len = self.ranked.len();
        batch.rooms[..batch.len].copy_from_slice(&self.ranked);
        batch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_changes_the_deadline_without_refreshing_or_waking_rooms() {
        let mut rooms = RoomSchedule::default();
        let at = [0, 0, 0];
        let (near, middle, far) = ([1, 0, 0], [2, 0, 0], [3, 0, 0]);
        let hz = crate::SIMULATION_HZ as u64;
        for key in [near, middle, far] {
            rooms.touch(key);
        }
        let mut expired = Vec::new();
        for t in 0..=20 * hz {
            let batch = rooms.begin(at);
            expired.extend_from_slice(&batch.suspended);
            assert_eq!(batch.keys().contains(&near), t < 20 * hz);
            assert_eq!(batch.keys().contains(&middle), t < 10 * hz);
            assert_eq!(batch.keys().contains(&far), t < 5 * hz);
        }
        assert_eq!(expired, [far, middle, near]);
        assert!(!rooms.active());

        rooms.touch(near);
        for _ in 0..6 * hz {
            rooms.begin(at);
        }
        rooms.enter(at, [-2, 0, 0]);
        assert_eq!(rooms.begin([-2, 0, 0]).keys(), &[at]);
        rooms.enter([-2, 0, 0], at);
        assert!(!rooms.begin(at).keys().contains(&near));
        rooms.touch(near);
        assert_eq!(rooms.begin(at).keys()[0], near);
    }

    #[test]
    fn over_capacity_rooms_sleep_until_touched_again() {
        let mut rooms = RoomSchedule::default();
        let at = [0, 0, 0];
        for x in (-25..=25).rev() {
            rooms.touch([x, 0, 0]);
        }
        rooms.touch([0, 0, 1]);
        rooms.touch([0, -1, 0]);
        rooms.touch([0, 1, 0]);
        let first = rooms.begin(at);
        assert_eq!(first.keys().len(), 19);
        assert_eq!(first.suspended.len(), 34);
        assert_eq!(
            &first.keys()[..4],
            &[[-1, 0, 0], [0, -1, 0], [0, 1, 0], [1, 0, 0]]
        );
        let same = rooms.begin(at);
        assert!(same.suspended.is_empty());
        assert_eq!(first.keys(), same.keys());
        rooms.sleep([1, 0, 0]);
        assert_eq!(rooms.begin(at).keys().len(), 18);
        rooms.touch([1, 0, 0]);
        assert_eq!(rooms.begin(at).keys()[0], [1, 0, 0]);
        rooms.enter(at, [18, 0, 0]);
        assert!(!rooms.begin([18, 0, 0]).keys().contains(&[19, 0, 0]));
        rooms.touch([19, 0, 0]);
        let next = rooms.begin([18, 0, 0]);
        assert_eq!(next.keys()[0], [19, 0, 0]);
        assert!(!next.keys().contains(&[18, 0, 0]));
        // A just-vacated room is closer than the negative-x survivors.
        assert!(next.keys().contains(&at));
        assert_eq!(next.keys().len(), 19);
    }
}
