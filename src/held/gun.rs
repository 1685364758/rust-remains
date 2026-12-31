//! Weapon.animate selects the body pose. Muzzle light and cases have
//! separate lifetimes in pulse. The inventory alone transfers ammunition.
use super::*;

#[derive(Default, Clone, Copy)]
enum Playback {
    #[default]
    Idle,
    Prep(f32),
    Reload(f32),
    Ready(f32),
    Spent,
}

#[derive(Default)]
struct Body {
    prep: Vec<u32>,
    ready: Vec<u32>,
    reload: Vec<u32>,
    spent: Option<u32>,
    previous: Playback,
    playing: Playback,
    reloading: bool,
}

impl Body {
    fn step(&mut self, dt: f32, charge: f32, firing: bool, loading: bool, empty: bool) {
        // gotoAndPlay("reload") is issued once. Changing ammo mid-reload
        // doesn't restart it. The last frame wraps back to idle at 30 Hz.
        let begin = loading && !self.reloading;
        let can_prepare = !loading && !self.prep.is_empty();
        self.reloading = loading;
        self.previous = self.playing;
        self.playing = if begin {
            Playback::Reload(0.)
        } else if can_prepare && (charge >= self.prep.len() as f32 || firing) {
            match self.playing {
                Playback::Ready(t) => Playback::Ready(t + dt),
                _ => Playback::Ready(0.),
            }
        } else if can_prepare && charge >= 2. {
            Playback::Prep(charge - 1.)
        } else if let Playback::Reload(t) = self.playing
            && (loading || !firing)
            && t + dt < self.reload.len() as f32
        {
            Playback::Reload(t + dt)
        } else if empty && !loading {
            Playback::Spent
        } else {
            Playback::Idle
        };
    }

    // Charge can run backwards. Sample only the current clip, keeping
    // the ready loop's alternating barrel drawings on their original keys.
    fn pose(&self, t: f32) -> Option<(u32, u32, f32)> {
        use Playback::*;
        let (track, phase) = match (self.previous, self.playing) {
            (Prep(a), Prep(b)) => (&self.prep, a.lerp(b, t)),
            (_, Prep(b)) => (&self.prep, b),
            (Reload(a), Reload(b)) if b >= a => (&self.reload, a.lerp(b, t)),
            (_, Reload(b)) => (&self.reload, b),
            (_, Ready(age)) if !self.ready.is_empty() => {
                let node = self.ready[age as usize % self.ready.len()];
                return Some((node, node, 0.));
            }
            (_, Ready(_)) => return self.prep.last().map(|&node| (node, node, 0.)),
            (_, Spent) => return self.spent.map(|node| (node, node, 0.)),
            (_, Idle) => return None,
        };
        let i = phase as usize;
        let from = *track.get(i)?;
        Some((
            from,
            track.get(i + 1).copied().unwrap_or(from),
            phase.fract(),
        ))
    }
}

pub(super) struct Gun {
    body: Body,
    canvas: PoseCanvas,
}

impl Gun {
    pub(super) fn load(art: &Artwork, key: &str) -> Option<Self> {
        let pixels = ["prep", "reload", "spent"]
            .into_iter()
            .find_map(|track| art.canvas_size(&format!("{key}/{track}/0001")))?
            .as_uvec2();
        let body = Body {
            prep: art.track(&format!("{key}/prep/")),
            ready: art.track(&format!("{key}/ready/")),
            reload: art.track(&format!("{key}/reload/")),
            spent: art.frames(&format!("{key}/spent/")).next(),
            ..default()
        };
        Some(Self {
            body,
            canvas: PoseCanvas::new(art, pixels),
        })
    }

    pub(super) fn advance(
        &mut self,
        dt: f32,
        aim: &crate::play::ranged::WeaponAim,
        bag: &Inventory,
    ) {
        let Some(id) = aim.id else { return };
        let (charge, firing) = aim.gun_action();
        self.body.step(
            dt,
            charge,
            firing,
            bag.reload_progress().is_some(),
            bag.loaded(id) == 0,
        );
    }

    pub(super) fn show(&mut self, art: &Artwork, sprite: &mut Sprite, t: f32) -> bool {
        let Some((a, b, phase)) = self.body.pose(t) else {
            return false;
        };
        let sample = art.motion_sample(a, b, phase);
        self.canvas
            .show(art, sprite, sample, self.canvas.size() / (3. * TILE))
    }
}

#[test]
fn gun_body_spins_while_ready_and_reload_has_its_own_clock() {
    let mut body = Body {
        prep: vec![1, 2, 3],
        ready: vec![3, 4],
        reload: vec![5, 6, 7],
        ..default()
    };
    let mut step = |charge, firing, loading| {
        body.step(1., charge, firing, loading, false);
        body.pose(1.).map(|(node, ..)| node)
    };
    assert_eq!(step(2., false, false), Some(2));
    assert_eq!(step(3., false, false), Some(3));
    assert_eq!(step(3., true, false), Some(4));
    assert_eq!(step(2., false, false), Some(2));
    assert_eq!(step(0., false, true), Some(5));
    assert_eq!(step(0., false, true), Some(6));
    assert_eq!(step(0., false, false), Some(7));
    assert_eq!(step(0., false, false), None);
}

#[test]
fn gun_animation_tracks_reversing_charge_and_restarts_reload_without_rewinding() {
    let mut body = Body {
        prep: vec![1, 2, 3],
        reload: vec![4, 5, 6],
        ..default()
    };
    body.step(0.25, 2.75, false, false, false);
    body.step(0.25, 2.5, false, false, false);
    assert_eq!(body.pose(0.5), Some((2, 3, 0.625)));
    body.step(0.5, 0., false, true, false);
    body.step(0.5, 0., false, false, false);
    assert_eq!(body.pose(0.5), Some((4, 5, 0.25)));
    body.step(0.5, 0., false, true, false);
    assert_eq!(body.pose(0.5), Some((4, 5, 0.)));
}

#[test]
#[ignore = "requires the compiled gun drawings"]
fn equipped_tracks_share_a_pivot_and_match_the_weapon_clock() {
    let art = &crate::content::VECTOR;
    let (catalog, data) = crate::content::inventory_tables();
    for (_, def) in catalog.entries() {
        let Some((spec, symbol)) = data.ranged_emitter(def) else {
            continue;
        };
        if !spec.cast.is_empty() {
            continue;
        }
        let key = format!("held/gun/{symbol}/");
        let mut size = None;
        let mut prep = 0;
        for (name, _) in art
            .roots
            .range(key.clone()..)
            .take_while(|(name, _)| name.starts_with(&key))
        {
            let registered = art.sizes[name];
            assert_eq!(*size.get_or_insert(registered), registered, "{name}");
            if name[key.len()..].starts_with("prep/") {
                prep += 1;
            }
        }
        assert_eq!(prep, spec.warmup, "{symbol}");
    }
    let first = art.roots["held/gun/visminigun/ready/0001"];
    assert_ne!(first, art.roots["held/gun/visminigun/ready/0002"]);
    assert!(art.roots.contains_key("held/gun/vissawgun/spent/0001"));
}

#[test]
#[ignore = "requires compiled gun drawings"]
fn first_reload_keeps_idle_until_canvas_registration_on_every_equip() {
    let mut app = drawing_app();
    for symbol in ["visp10mm", "visglau1", "visp10mm"] {
        let art = app.world().resource::<Artwork>();
        let mut gun = Gun::load(art, &format!("held/gun/{symbol}")).unwrap();
        let idle = art.load(format!("held/{symbol}-1"));
        let mut sprite = Sprite::from_image(idle.clone());
        gun.body.step(1., 0., false, true, false);
        assert!(gun.body.pose(1.).is_some());
        assert!(!gun.show(art, &mut sprite, 1.));
        assert_eq!(sprite.image, idle);
        app.world_mut().run_schedule(PreUpdate);
        let art = app.world().resource::<Artwork>();
        assert!(gun.show(art, &mut sprite, 1.));
        assert_ne!(sprite.image, idle);
        assert!(
            app.world()
                .resource::<Assets<Image>>()
                .contains(&sprite.image)
        );
        gun.body.step(60., 0., false, false, false);
        assert!(!gun.show(art, &mut sprite, 1.));
        gun.body.step(1., 0., false, true, false);
        assert!(gun.show(art, &mut sprite, 1.));
    }
}
