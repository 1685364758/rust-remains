//! Grounded Up gestures and cover share UnitPlayer's t_up clock.
use super::*;
use crate::room::CoverKind;

const ENTER_FRAMES: f32 = 20.;
const EXIT_FRAMES: f32 = 10.;
const INSET: f32 = 10. / TILE;

#[derive(Debug, Clone, Copy)]
enum Phase {
    Enter(f32),
    Still,
    Exit(f32),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Cover {
    kind: CoverKind,
    prop: Option<Entity>,
    anchor: f32,
    phase: Phase,
}

/// Per-step view of the active props. No positions from dormant room data.
#[derive(Component, Clone, Default)]
pub(crate) struct Surfaces {
    pub shelves: Vec<Shelf>,
    pub cover: Option<CoverProp>,
    pub contact_tolerance: f32,
    pub strong_quake: bool,
    pub sky_above: bool,
    pub cliff_below: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct CoverProp {
    pub kind: CoverKind,
    pub entity: Entity,
    pub center: Vec2,
    pub width: f32,
}

impl Cover {
    fn find(feet: Vec2, room: &Room, surfaces: &Surfaces, facing: &mut i8) -> Option<Self> {
        let (kind, prop, anchor) = if let Some(&CoverProp {
            kind,
            entity,
            center,
            width,
        }) = surfaces.cover.as_ref()
        {
            let x = if kind == CoverKind::Edge {
                *facing = if feet.x > center.x { 1 } else { -1 };
                center.x + f32::from(*facing) * (width * 0.5 - INSET)
            } else {
                center.x
            };
            (kind, Some(entity), x)
        } else {
            if !recess(room, feet) {
                return None;
            }
            (CoverKind::Recess, None, feet.x.round())
        };
        Some(Self {
            kind,
            prop,
            anchor,
            phase: Phase::Enter(0.),
        })
    }

    // UnitPlayer.control returns during a transition or after turning
    // behind cover, before processing either attacks or runForever.
    pub(super) fn blocks_actions(self, input: &Controls) -> bool {
        !matches!(self.phase, Phase::Still)
            || input.active(Action::Left)
            || input.active(Action::Right)
    }

    fn valid(self, room: &Room, feet: Vec2, surfaces: &Surfaces) -> bool {
        match self.prop {
            Some(id) => surfaces
                .cover
                .as_ref()
                .is_some_and(|prop| prop.entity == id),
            None => recess(room, vec2(self.anchor, feet.y)),
        }
    }

    pub(super) fn sample(self, pose: &mut Pose) {
        let (clip, hold) = match self.kind {
            CoverKind::Recess => (Clip::CoverRecess, 9.),
            CoverKind::Edge => (Clip::CoverEdge, 19.),
            CoverKind::Center => (Clip::CoverCenter, 19.),
        };
        // The un label shares the stopped frame with the end of the entrance.
        let frame = match self.phase {
            Phase::Enter(t) => t.min(hold),
            Phase::Still => hold,
            Phase::Exit(t) => hold + t,
        };
        pose.clip = clip;
        pose.elapsed = frame / REFERENCE_HZ;
        pose.eye = 1;
        pose.walk_phase = 0;
        pose.walk_wait = 0.;
    }

    #[cfg(feature = "client")]
    fn behind(self) -> bool {
        match self.phase {
            Phase::Enter(t) => t >= ENTER_FRAMES * 0.5,
            Phase::Still => true,
            Phase::Exit(t) => t < EXIT_FRAMES * 0.5,
        }
    }
}

fn recess(room: &Room, feet: Vec2) -> bool {
    [-0.5, 0.5].into_iter().all(|dx| {
        let tile = room.tile(
            (feet.x + dx).floor() as i32,
            (feet.y + INSET).floor() as i32,
        );
        tile.cover && !tile.broken
    })
}

impl Player {
    /// Platform and cover handles are local to the physics world.
    #[cfg(all(feature = "client", feature = "coop"))]
    pub(crate) fn remap_support(&mut self, mut id: impl FnMut(Entity) -> Entity) {
        if let Some((entity, _)) = &mut self.riding {
            *entity = id(*entity);
        }
        self.step_down = self.step_down.map(&mut id);
        if let Some(cover) = &mut self.cover {
            cover.prop = cover.prop.map(id);
        }
    }

    pub fn in_cover(&self) -> bool {
        self.cover
            .is_some_and(|c| !matches!(c.phase, Phase::Exit(_)))
    }

    pub fn raised(&self) -> bool {
        self.up_frames > 10.
    }

    #[cfg(feature = "physics")]
    pub(crate) fn cover_prop(&self) -> Option<Entity> {
        self.cover.and_then(|c| c.prop)
    }

    #[cfg(feature = "client")]
    pub(crate) fn behind_cover(&self) -> Option<CoverKind> {
        self.cover.filter(|c| c.behind()).map(|c| c.kind)
    }

    pub(crate) fn cover_blocks_actions(&self, input: &Controls) -> bool {
        self.cover.is_some_and(|cover| cover.blocks_actions(input))
    }

    #[cfg(feature = "physics")]
    pub(crate) fn route_cover_input(&self, input: &mut Controls) {
        use Action::*;
        let Some(c) = self.cover else { return };
        if matches!(c.phase, Phase::Exit(0.)) {
            // Ctr.clearAll leaves E, Y and Shift alone. Swallow the exit
            // chord through release so a held Space cannot start a jump.
            input.consume(&[
                Left,
                Right,
                Up,
                Down,
                Jump,
                Punch,
                Dash,
                Attack,
                Telekinesis,
                Reload,
                Defend,
                Magic,
                Throw,
                Pet,
                QuickHeal,
                QuickMana,
                SelectNext,
                SelectPrevious,
            ]);
        }
        if c.blocks_actions(input) {
            input.suppress_step();
        }
    }

    pub(super) fn cover_step(
        &mut self,
        room: &Room,
        input: &Controls,
        dt: f32,
        surfaces: &Surfaces,
        switching: bool,
    ) {
        use Action::*;
        // UnitPlayer.control excludes rat form from both halves of the
        // Up gesture, including a release after the potion wears off.
        if self.rat {
            self.up_frames = 0.;
            return;
        }
        let turn = input.active(Left) || input.active(Right);
        let frames = dt * REFERENCE_HZ;
        if let Some(mut cover) = self.cover {
            self.up_frames = 0.;
            if self.support.is_none() || !cover.valid(room, self.feet, surfaces) {
                self.cover = None;
                return;
            }
            cover.phase = match cover.phase {
                Phase::Enter(t) if t + frames < ENTER_FRAMES => Phase::Enter(t + frames),
                Phase::Exit(t) if t + frames < EXIT_FRAMES => Phase::Exit(t + frames),
                Phase::Exit(_) => {
                    self.cover = None;
                    return;
                }
                _ if input.active(Up) || input.active(Down) || input.active(Jump) => {
                    Phase::Exit(0.)
                }
                _ if !turn && input.pressed(Dash) => {
                    self.cover = None;
                    return;
                }
                _ => {
                    if turn && cover.kind != CoverKind::Edge {
                        let right = if self.exertion.disoriented {
                            Left
                        } else {
                            Right
                        };
                        self.facing = if input.active(right) { 1 } else { -1 };
                    }
                    Phase::Still
                }
            };
            self.cover = Some(cover);
            return;
        }

        let released = input.released(Up);
        let held = self.up_frames;
        self.up_frames = if self.support.is_some() && input.held(Up) {
            // Rising from a crouch is already a long gesture.
            if self.crouched {
                10. + frames
            } else {
                held + frames
            }
        } else {
            0.
        };
        if !released
            || input.held(Up)
            || held > 7.
            || held == 0. && !input.pressed(Up)
            || turn
            || input.active(Down)
            || input.active(Jump)
            || input.active(Punch)
            || input.pressed(Dash)
            || switching
        {
            return;
        }
        // A press and release may be delivered together. Let grip see that
        // pulse first when there is a climbable rung at our feet.
        if input.pressed(Up)
            && self.fetter.is_none()
            && room.ladder(self.feet, true, false, self.facing).is_some()
        {
            return;
        }
        self.try_cover(room, surfaces);
    }

    pub(crate) fn try_cover(&mut self, room: &Room, surfaces: &Surfaces) {
        if self.support.is_none()
            || self.crouched
            || self.ladder != 0
            || self.velocity.x.abs() >= 5. * SOURCE_SPEED
            || self.strike.is_some()
            || self.cover.is_some()
        {
            return;
        }
        self.cover = Cover::find(self.feet, room, surfaces, &mut self.facing);
        if self.cover.is_some() {
            self.velocity.x = 0.;
        } else {
            self.armor_requested = true;
        }
    }

    #[cfg(feature = "physics")]
    pub(crate) fn lifted(&mut self, prop: Entity) {
        // The lift is accepted after the motor, before this tick's observers.
        if self.cover_prop() == Some(prop) {
            self.cover = None;
            self.pose.clip = Clip::Idle;
            self.pose.elapsed = 0.;
        }
    }

    pub(super) fn align_cover(&mut self) {
        if let Some(Cover {
            anchor,
            phase: Phase::Enter(t),
            ..
        }) = self.cover
        {
            // The original sets dx to four, then the next grounded movement
            // brakes by two. Keep terrain sweeps and the three-pixel deadband.
            let dx = anchor - self.feet.x;
            self.velocity.x = if t > 0. && dx.abs() > 3. / TILE {
                dx.signum() * 2. * SOURCE_SPEED
            } else {
                0.
            };
        }
    }

    pub(super) fn check_cover(&mut self) {
        if let Some(c) = self.cover
            && (self.support.is_none()
                || matches!(c.phase, Phase::Still) && (self.feet.x - c.anchor).abs() > INSET)
        {
            self.cover = None;
        }
    }
}
