//! Weapon.animate selects the body pose. Muzzle light and cases have
//! separate lifetimes in pulse. The inventory alone transfers ammunition.
use super::*;
use crate::vector::Artwork;

#[derive(Default, Clone, Copy)]
enum Playback {
    #[default]
    Idle,
    Reload(f32),
    Ready(f32),
}

#[derive(Default)]
struct Body {
    prep: Vec<u32>,
    ready: Vec<u32>,
    reload: Vec<u32>,
    spent: Option<u32>,
    playing: Playback,
    reloading: bool,
}

impl Body {
    fn step(
        &mut self,
        dt: f32,
        charge: usize,
        firing: bool,
        loading: bool,
        empty: bool,
    ) -> Option<u32> {
        // gotoAndPlay("reload") is issued once. Changing ammo mid-reload
        // doesn't restart it. The last frame wraps back to idle at 30 Hz.
        let begin = loading && !self.reloading;
        self.reloading = loading;
        self.playing = if begin {
            Playback::Reload(0.)
        } else if !self.prep.is_empty() && !loading && (charge >= self.prep.len() || firing) {
            match self.playing {
                Playback::Ready(t) => Playback::Ready(t + dt),
                _ => Playback::Ready(0.),
            }
        } else if charge > 1 && !loading && !self.prep.is_empty() {
            self.playing = Playback::Idle;
            return self.prep.get(charge - 1).copied();
        } else if let Playback::Reload(t) = self.playing
            && (loading || !firing)
            && t + dt < self.reload.len() as f32
        {
            Playback::Reload(t + dt)
        } else {
            Playback::Idle
        };
        match self.playing {
            Playback::Ready(t) if !self.ready.is_empty() => {
                Some(self.ready[t as usize % self.ready.len()])
            }
            Playback::Ready(_) => self.prep.last().copied(),
            Playback::Reload(t) => self.reload.get(t as usize).copied(),
            Playback::Idle if empty && !loading => self.spent,
            Playback::Idle => None,
        }
    }
}

pub(super) struct Gun {
    body: Body,
    pixels: UVec2,
    pose: Option<u32>,
    // Recycle a single target per equipped gun, including its nested
    // barrel loop. Identical vector nodes require no redraw.
    canvas: Handle<Image>,
    drawn: Option<u32>,
}

impl Gun {
    pub(super) fn load(art: &Artwork, key: &str, loading: bool) -> Option<Self> {
        let pixels = ["prep", "reload", "spent"]
            .into_iter()
            .find_map(|track| art.canvas_size(&format!("{key}/{track}/0001")))?
            .as_uvec2();
        let body = Body {
            prep: art.track(&format!("{key}/prep/")),
            ready: art.track(&format!("{key}/ready/")),
            reload: art.track(&format!("{key}/reload/")),
            spent: art.frames(&format!("{key}/spent/")).next(),
            reloading: loading,
            ..default()
        };
        Some(Self {
            body,
            pixels,
            pose: None,
            canvas: art.animation_canvas(pixels),
            drawn: None,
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
        self.pose = self.body.step(
            dt,
            charge,
            firing,
            bag.reload_progress().is_some(),
            bag.loaded(id) == 0,
        );
    }

    pub(super) fn show(&mut self, art: &Artwork, sprite: &mut Sprite) -> bool {
        let Some(node) = self.pose else { return false };
        let stage = self.pixels.as_vec2();
        // AssetServer::add queues registration. Keep the idle sprite and
        // its matching glow mask together until the first frame can draw.
        if self.drawn.is_none() && !art.canvas_ready(&self.canvas) {
            return false;
        }
        if self.drawn != Some(node) {
            art.draw_frame(&self.canvas, node, self.pixels, stage);
            self.drawn = Some(node);
        }
        if sprite.image != self.canvas {
            sprite.image.clone_from(&self.canvas);
            sprite.custom_size = Some(stage / (3. * TILE));
        }
        true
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
    assert_eq!(body.step(1., 2, false, false, false), Some(2));
    assert_eq!(body.step(1., 3, false, false, false), Some(3));
    assert_eq!(body.step(1., 3, true, false, false), Some(4));
    assert_eq!(body.step(1., 2, false, false, false), Some(2));
    assert_eq!(body.step(1., 0, false, true, false), Some(5));
    assert_eq!(body.step(1., 0, false, true, false), Some(6));
    assert_eq!(body.step(1., 0, false, false, false), Some(7));
    assert_eq!(body.step(1., 0, false, false, false), None);
}

#[test]
#[ignore = "requires the compiled gun drawings"]
fn equipped_tracks_share_a_pivot_and_match_the_weapon_clock() {
    let art = crate::vector::scene::Library::decode(
        &crate::content::Pack::graphics(crate::content::TEST_ROOT)
            .unwrap()
            .read("vector")
            .unwrap(),
    )
    .unwrap();
    let (catalog, data) = crate::content::test_game().test_inventory();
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
    use bevy::render::RenderApp;
    let library = crate::vector::scene::Library::decode(
        &crate::content::Pack::graphics(crate::content::TEST_ROOT)
            .unwrap()
            .read("vector")
            .unwrap(),
    )
    .unwrap();
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Image>();
    app.insert_sub_app(RenderApp, bevy::app::SubApp::new());
    crate::vector::install(&mut app, library).unwrap();
    app.remove_sub_app(RenderApp);
    for _ in 0..2 {
        let art = app.world().resource::<Artwork>();
        let mut gun = Gun::load(art, "held/gun/visp10mm", false).unwrap();
        let idle = art.load("held/visp10mm-1");
        let mut sprite = Sprite::from_image(idle.clone());
        gun.pose = gun.body.step(1., 0, false, true, false);
        assert!(gun.pose.is_some());
        assert!(!gun.show(art, &mut sprite));
        assert_eq!(sprite.image, idle);
        app.world_mut().run_schedule(PreUpdate);
        let art = app.world().resource::<Artwork>();
        assert!(gun.show(art, &mut sprite));
        assert_eq!(sprite.image, gun.canvas);
        assert!(
            app.world()
                .resource::<Assets<Image>>()
                .contains(&sprite.image)
        );
        gun.pose = gun.body.step(60., 0, false, false, false);
        assert!(!gun.show(art, &mut sprite));
        gun.pose = gun.body.step(1., 0, false, true, false);
        assert!(gun.show(art, &mut sprite));
    }
}
