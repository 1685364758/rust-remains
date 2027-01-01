//! GUI.hpBarBoss is a persistent screen element. Ordinary unit health
//! belongs to the world and follows the same interpolated pose as the unit.
use super::{PlayerView, ViewOf, rect, spawn_readout};
use crate::{
    creature::{Brain, CreatureData, Intangible, Rig, Turret},
    play::{
        Health, Journey, PlayerId, Prop, Transient, Vitals,
        summon::{Shield, pet::Pet},
    },
    room::{HudArt, Room, TILE},
    vector::Artwork,
};
use avian2d::prelude::Position;
use bevy::prelude::*;

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, (attach, (boss, overhead)).chain());
}

#[derive(Component)]
pub(crate) struct BossFrame;

#[derive(Component, Clone, Copy)]
enum Strip {
    Health,
    Frame,
    Field,
}

pub(super) fn spawn_boss(commands: &mut Commands, camera: Entity, art: &Artwork, layout: &HudArt) {
    spawn_readout(
        commands,
        camera,
        (
            Node {
                position_type: PositionType::Absolute,
                left: percent(50.),
                top: px(0.),
                width: px(0.),
                height: px(0.),
                ..default()
            },
            ZIndex(-1),
        ),
    )
    .with_children(|root| {
        for (strip, key) in [
            (Strip::Health, "boss_hp"),
            (Strip::Frame, "boss_frame"),
            (Strip::Field, "boss_hp"),
        ] {
            let [x, y, w, h] = layout.0[key];
            let mut image = ImageNode {
                image_mode: bevy::ui::widget::NodeImageMode::Stretch,
                ..ImageNode::new(art.load(format!("hud/{key}")))
            };
            let node = if matches!(strip, Strip::Field) {
                image.color = Color::srgb(0.4, 0.85, 1.);
                rect(x, y + h + 1., w, h / 3.)
            } else {
                rect(x, y, w, h)
            };
            let mut bar = root.spawn((strip, node, image, Visibility::Hidden));
            if matches!(strip, Strip::Frame) {
                bar.insert(BossFrame);
            }
        }
    });
}

#[derive(Component)]
#[require(Transient)]
struct Overhead {
    source: Entity,
    detail: Detail,
}

// hpBar draws the armor strip under the HP strip. Their outlines share
// one pixel, so the order must not depend on sprite batching.
#[derive(Clone, Copy)]
enum Detail {
    Armor,
    Field,
    Health,
    Star,
}

impl Detail {
    fn key(self) -> &'static str {
        match self {
            Self::Armor | Self::Field => "unit_field",
            Self::Health => "unit_hp",
            Self::Star => "unit_star",
        }
    }

    fn bar(self, source: Entity, art: &Artwork) -> impl Bundle {
        (
            Overhead {
                source,
                detail: self,
            },
            Sprite::from_image(art.load(format!("hud/{}", self.key()))),
            Visibility::Hidden,
        )
    }
}

fn attach(
    mut commands: Commands,
    art: Res<Artwork>,
    room: Res<Room>,
    data: Res<CreatureData>,
    units: Query<(Entity, &Prop, Option<&Brain>), Or<(Added<Brain>, Added<Turret>)>>,
    companions: Query<Entity, Added<Pet>>,
) {
    for source in &companions {
        commands.spawn(Detail::Health.bar(source, &art));
    }
    for (source, prop, brain) in &units {
        let obj = &room.objects[prop.0];
        if room.encounter_boss(prop.0) {
            continue;
        }
        commands.spawn(Detail::Health.bar(source, &art));
        if obj.actor.as_ref().is_some_and(|a| a.hero > 0) {
            commands.spawn(Detail::Star.bar(source, &art));
        }
        let secondary = match brain {
            Some(_) if data.entries[&obj.id].stats.rig == Rig::Alicorn => Some(Detail::Field),
            Some(unit) => unit.armor_health().map(|_| Detail::Armor),
            None => (data.turrets[&obj.id].armor_hp > 0.).then_some(Detail::Armor),
        };
        if let Some(detail) = secondary {
            commands.spawn(detail.bar(source, &art));
        }
    }
}

fn fraction(hp: f32, full: f32) -> Option<f32> {
    (hp > 0. && full > 0.).then(|| (hp / full).min(1.))
}

fn boss(
    room: Res<Room>,
    journey: Res<Journey>,
    layout: Res<HudArt>,
    hud: super::PipDisplay,
    cameras: Query<&PlayerView>,
    roots: Query<&ViewOf>,
    players: Query<&Vitals>,
    units: Query<(&Prop, &Brain, &Health)>,
    mut bars: Query<(&Strip, &ChildOf, &mut Node, &mut Visibility)>,
) {
    let active = journey.scene.boss.and_then(|entity| units.get(entity).ok());
    let width = layout.0["boss_hp"][2];
    for (strip, parent, mut node, mut visible) in &mut bars {
        let ratio = active
            .filter(|_| {
                let view = roots.get(parent.parent()).unwrap();
                let actors = cameras.get(view.0).unwrap();
                (actors.seat != PlayerId::HOST || !hud.menu.open)
                    && players
                        .get(actors.owner)
                        .is_ok_and(|stats| hud.visible(actors.seat, stats))
            })
            .and_then(|(prop, brain, hp)| match strip {
                Strip::Frame => Some(1.),
                Strip::Health if brain.collapsing() => None,
                Strip::Health => fraction(hp.0, room.objects[prop.0].full_health()),
                Strip::Field => brain.field_health().and_then(|(v, max)| fraction(v, max)),
            });
        let Some(ratio) = ratio else {
            visible.set_if_neq(Visibility::Hidden);
            continue;
        };
        if !matches!(strip, Strip::Frame) && node.width != px(width * ratio) {
            node.width = px(width * ratio);
            node.left = px(-width * ratio * 0.5);
        }
        visible.set_if_neq(Visibility::Inherited);
    }
}

fn overhead(
    mut commands: Commands,
    room: Res<Room>,
    data: Res<CreatureData>,
    layout: Res<HudArt>,
    time: Res<Time<Fixed>>,
    units: Query<(
        &Prop,
        AnyOf<(&Brain, &Turret)>,
        &Position,
        Option<&crate::client::PreviousPose>,
        &Health,
        Has<Intangible>,
    )>,
    (companions, owners): (Query<(&Pet, &Shield)>, Query<(&PlayerId, &Vitals)>),
    mut bars: Query<(
        Entity,
        &Overhead,
        &mut Transform,
        &mut Sprite,
        &mut Visibility,
    )>,
) {
    for (entity, bar, transform, mut sprite, mut visible) in &mut bars {
        let (head, ratio, order, alpha) = if let Ok((prop, (brain, gun), pos, prev, hp, buried)) =
            units.get(bar.source)
        {
            let obj = &room.objects[prop.0];
            let (armor, exposed) = if let Some(mount) = gun {
                (
                    mount.armor_health(&data.turrets[&obj.id]),
                    obj.enabled && !mount.retracted(obj),
                )
            } else {
                (
                    brain.and_then(Brain::armor_health),
                    brain.is_some_and(Brain::visible_for_targeting),
                )
            };
            // Unit.visDetails controls the entire clip. UnitAlicorn replaces
            // only its armor child, including when the field is depleted.
            let full = obj.full_health();
            let wounded = hp.0 < full;
            let revealed = wounded
                || obj.actor.as_ref().is_some_and(|a| a.hero > 0)
                || armor.is_some_and(|(v, max)| v < max);
            let ratio = match bar.detail {
                Detail::Health if wounded => fraction(hp.0, full),
                Detail::Health => None,
                Detail::Field => brain
                    .and_then(Brain::field_health)
                    .and_then(|(v, max)| fraction(v, max)),
                Detail::Armor => armor.and_then(|(v, max)| fraction(v, max)),
                Detail::Star => Some(1.),
            };
            let Some(ratio) = ratio.filter(|_| revealed && hp.alive() && !buried && exposed) else {
                visible.set_if_neq(Visibility::Hidden);
                continue;
            };
            let center =
                crate::client::PreviousPose::center(prev, brain, pos.0, time.overstep_fraction());
            (
                center + Vec2::Y * (obj.size[1] * 0.5),
                ratio,
                prop.0,
                brain.map_or(1., Brain::opacity),
            )
        } else if let Ok((pet, body)) = companions.get(bar.source) {
            let Some((head, ratio, alpha)) = owners
                .iter()
                .find(|(id, _)| **id == body.owner)
                .and_then(|(_, stats)| {
                    pet.health_bar(&room, body, stats, time.overstep_fraction())
                })
            else {
                visible.set_if_neq(Visibility::Hidden);
                continue;
            };
            (head, ratio, room.objects.len(), alpha)
        } else {
            commands.entity(entity).despawn();
            continue;
        };
        if sprite.color.alpha() != alpha {
            sprite.color.set_alpha(alpha);
        }
        let [x, y, w, h] = layout.0[bar.detail.key()];
        let offset = vec2(x + w * 0.5, -y - h * 0.5) / TILE;
        // Unit.setHpbarPos clamps the shared origin before positioning
        // the individual strips, including airborne targets at the ceiling.
        let top = head.y + 20. / TILE;
        let at = vec2(head.x, top.min(room.rows as f32 - 20. / TILE)) + offset;
        let order = order * (Detail::Star as usize + 1) + bar.detail as usize;
        transform
            .map_unchanged(|t| &mut t.translation)
            .set_if_neq(at.extend(crate::client::ordered_layer(7., order)));
        let row = ((1. - ratio) * 20.).floor().min(19.);
        let rect = Rect::new(0., row * h, w, row * h + h);
        crate::client::FramePlacement::new(rect, Vec2::ZERO, Vec2::splat(1. / TILE))
            .update(&mut sprite);
        visible.set_if_neq(Visibility::Inherited);
    }
}

#[test]
#[ignore = "requires the compiled tutorial and turret data"]
fn turret_overhead_shows_worn_armor_before_hp_and_hides_in_cover() {
    use Visibility::{Hidden, Inherited};
    use bevy::ecs::system::RunSystemOnce;

    let game = crate::content::test_game();
    let data: CreatureData = game.decode("creatures").unwrap();
    let intro: crate::room::Region = game.decode("region").unwrap();
    let mut obj = intro
        .rooms
        .into_values()
        .flat_map(|r| r.objects)
        .find(|o| o.is_turret())
        .unwrap();
    obj.enabled = true;
    let spec = &data.turrets[&obj.id];
    let full = obj.full_health();
    let mut room = Room::test_grid(8, 8);
    let mut world = World::new();
    world.init_resource::<Time<Fixed>>();
    world.insert_resource(game.decode::<HudArt>("hud").unwrap());
    let mut checks = Vec::new();
    for (hidden, hp, expected) in [
        (0, full, [Hidden, Inherited]),
        (0, full - 1., [Inherited; 2]),
        (1, full - 1., [Hidden; 2]),
    ] {
        let actor = obj.actor.as_mut().unwrap();
        actor.mount.as_mut().unwrap().concealment = hidden;
        let mut mount = Turret::mounted(&obj, spec, "", hp);
        mount.defend(spec, 10., 0, Vec2::X, 1., 0.);
        let prop = Prop(room.objects.len());
        let source = world
            .spawn((prop, Position(Vec2::ONE), Health(hp), mount))
            .id();
        room.objects.push(obj.clone());
        for (detail, visibility) in [Detail::Health, Detail::Armor].into_iter().zip(expected) {
            let bar = world
                .spawn((Overhead { source, detail }, Sprite::default()))
                .id();
            checks.push((bar, visibility));
        }
    }
    world.insert_resource(room);
    world.insert_resource(data);
    world.run_system_once(overhead).unwrap();
    for (entity, expected) in checks {
        assert_eq!(world.get::<Visibility>(entity), Some(&expected));
    }
}
