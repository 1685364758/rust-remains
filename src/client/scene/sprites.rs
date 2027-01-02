//! One set of drawables per visible room, shared by all cameras in it.
use crate::{
    client::{
        Screen,
        glow::{Aura, Dash},
        screen::FlashBlend,
    },
    play::vision::Shade,
};
use bevy::{
    camera::visibility::{NoFrustumCulling, RenderLayers},
    ecs::{
        archetype::ArchetypeId, change_detection::Tick, entity::EntityHashMap, query::QueryData,
    },
    prelude::*,
    sprite::Anchor,
};

#[derive(QueryData)]
struct Primitive {
    id: Entity,
    transform: Ref<'static, Transform>,
    visibility: Option<Ref<'static, Visibility>>,
    parent: Option<Ref<'static, ChildOf>>,
    layers: Option<Ref<'static, RenderLayers>>,
    sprite: Option<Ref<'static, Sprite>>,
    anchor: Option<Ref<'static, Anchor>>,
    screen: Option<Ref<'static, SpriteMaterial<Screen>>>,
    flash: Option<Ref<'static, SpriteMaterial<FlashBlend>>>,
    dash: Option<Ref<'static, SpriteMaterial<Dash>>>,
    mesh: Option<Ref<'static, Mesh2d>>,
    paint: Option<Ref<'static, MeshMaterial2d<ColorMaterial>>>,
    glow: Option<Ref<'static, MeshMaterial2d<Aura>>>,
    shade: Option<Ref<'static, MeshMaterial2d<Shade>>>,
    uncull: Option<Ref<'static, NoFrustumCulling>>,
}

type Primitives = QueryState<Primitive, Or<(With<Sprite>, With<Mesh2d>, With<Children>)>>;

#[derive(Default)]
pub(super) struct Sprites {
    query: Option<Primitives>,
    copies: EntityHashMap<Proxy>,
    layer: usize,
}

struct Proxy {
    entity: Entity,
    archetype: ArchetypeId,
    published: Option<Tick>,
}

impl Sprites {
    pub(super) fn publish(&mut self, room: &mut World, shell: &mut World, layer: usize) {
        let now = room.increment_change_tick();
        let query = self.query.get_or_insert_with(|| room.query_filtered());
        query.update_archetypes(room);
        let mut frame = Frame {
            room,
            shell,
            query,
            copies: &mut self.copies,
            layer,
            moved: self.layer != layer,
            now,
        };
        for source in query.iter_manual(room) {
            if source.sprite.is_some() || source.mesh.is_some() {
                frame.draw(source);
            }
        }
        self.layer = layer;
        // All surviving children now have their new parents.
        self.copies.retain(|_, proxy| {
            if proxy.published == Some(now) {
                return true;
            }
            if let Ok(entity) = shell.get_entity_mut(proxy.entity) {
                entity.despawn();
            }
            false
        });
    }

    pub(super) fn clear(&mut self, shell: &mut World) {
        self.query = None;
        for (_, proxy) in self.copies.drain() {
            if let Ok(entity) = shell.get_entity_mut(proxy.entity) {
                entity.despawn();
            }
        }
    }
}

struct Frame<'a> {
    room: &'a World,
    shell: &'a mut World,
    query: &'a Primitives,
    copies: &'a mut EntityHashMap<Proxy>,
    layer: usize,
    moved: bool,
    now: Tick,
}

impl Frame<'_> {
    fn draw(&mut self, source: PrimitiveItem<'_, '_>) -> Entity {
        if let Some(proxy) = self.copies.get(&source.id)
            && proxy.published == Some(self.now)
        {
            return proxy.entity;
        }
        // Keep local transforms, including the tiny Z scale used to order
        // child passes. Only ancestors of actual drawables need a proxy.
        let query = self.query;
        let room = self.room;
        let parent = source
            .parent
            .as_ref()
            .and_then(|link| query.get_manual(room, link.parent()).ok())
            .map(|ancestor| self.draw(ancestor));
        let now = self.now;
        let shell = &mut *self.shell;
        let archetype = room.entity(source.id).archetype().id();
        let proxy = self.copies.entry(source.id).or_insert_with(|| Proxy {
            entity: shell.spawn_empty().id(),
            archetype,
            published: None,
        });
        // A component can only disappear when the entity changes archetype.
        if proxy.archetype != archetype {
            proxy.archetype = archetype;
            proxy.published = None;
        }
        let id = proxy.entity;
        let changed = |tick: Tick| {
            proxy
                .published
                .is_none_or(|last| tick.is_newer_than(last, now))
        };
        if proxy.published.is_none()
            || source
                .parent
                .is_some_and(|link| changed(link.last_changed()))
        {
            if let Some(parent) = parent {
                shell.entity_mut(id).insert(ChildOf(parent));
            } else if shell.get::<ChildOf>(id).is_some() {
                shell.entity_mut(id).remove::<ChildOf>();
            }
        }
        if self.moved
            || proxy.published.is_none()
            || source
                .layers
                .as_ref()
                .is_some_and(|v| changed(v.last_changed()))
        {
            // Offset both the common layer and each private layer. A ripple
            // can outlive the camera that saw it before the players split.
            let layers = match source.layers {
                Some(layers) => layers.iter().map(|n| self.layer + n).collect(),
                None => RenderLayers::layer(self.layer),
            };
            shell.entity_mut(id).insert(layers);
        }
        proxy.copy(shell, now, Some(source.transform));
        if source.visibility.is_some() {
            proxy.copy(shell, now, source.visibility);
        } else if proxy.published.is_none() {
            shell.entity_mut(id).insert(Visibility::Inherited);
        }
        // Bevy creates the sprite quad in the window on Added<Sprite>.
        // Re-publishing after an archetype change must leave that mesh alone.
        if source.sprite.is_none() {
            proxy.copy(shell, now, source.mesh);
        }
        proxy.copy(shell, now, source.sprite);
        proxy.copy(shell, now, source.anchor);
        proxy.copy(shell, now, source.screen);
        proxy.copy(shell, now, source.flash);
        proxy.copy(shell, now, source.dash);
        proxy.copy(shell, now, source.paint);
        proxy.copy(shell, now, source.glow);
        proxy.copy(shell, now, source.shade);
        proxy.copy(shell, now, source.uncull);
        proxy.published = Some(now);
        id
    }
}

impl Proxy {
    fn copy<C: Component + Clone>(&self, shell: &mut World, now: Tick, value: Option<Ref<'_, C>>) {
        if let Some(value) = value {
            if self
                .published
                .is_none_or(|last| value.last_changed().is_newer_than(last, now))
            {
                shell
                    .entity_mut(self.entity)
                    .insert(value.into_inner().clone());
            }
        } else if self.published.is_none() && shell.get::<C>(self.entity).is_some() {
            shell.entity_mut(self.entity).remove::<C>();
        }
    }
}

#[test]
fn moving_a_view_keeps_local_children_and_isolates_private_passes() {
    let mut room = World::new();
    let mut shell = World::new();
    let parent = room
        .spawn((Transform::from_xyz(4., 2., 1.), Visibility::Hidden))
        .id();
    let local = Transform::from_xyz(1., 0., 0.01);
    let sprite = room
        .spawn((
            ChildOf(parent),
            Sprite::default(),
            local,
            Anchor::TOP_LEFT,
            SpriteMaterial::<Screen>(Handle::default()),
        ))
        .id();
    let mask = room
        .spawn((
            Mesh2d::default(),
            MeshMaterial2d::<Shade>(Handle::default()),
            RenderLayers::layer(2),
        ))
        .id();
    let mut sprites = Sprites::default();
    sprites.publish(&mut room, &mut shell, 3);
    let body = sprites.copies[&parent].entity;
    let pass = sprites.copies[&sprite].entity;
    let shade = sprites.copies[&mask].entity;
    assert_eq!(shell.get::<ChildOf>(pass).unwrap().parent(), body);
    assert_eq!(shell.get::<Visibility>(body), Some(&Visibility::Hidden));
    assert_eq!(shell.get::<Transform>(pass), Some(&local));
    assert_eq!(shell.get::<Anchor>(pass), Some(&Anchor::TOP_LEFT));
    assert!(shell.get::<SpriteMaterial<Screen>>(pass).is_some());
    assert!(shell.get::<MeshMaterial2d<Shade>>(shade).is_some());
    assert_eq!(
        shell.get::<RenderLayers>(pass),
        Some(&RenderLayers::layer(3))
    );
    assert_eq!(
        shell.get::<RenderLayers>(shade),
        Some(&RenderLayers::layer(5))
    );

    let stamp = shell
        .entity(pass)
        .get_ref::<Sprite>()
        .unwrap()
        .last_changed();
    shell.increment_change_tick();
    sprites.publish(&mut room, &mut shell, 6);
    assert_eq!(
        shell.get::<RenderLayers>(pass),
        Some(&RenderLayers::layer(6))
    );
    assert_eq!(
        shell.get::<RenderLayers>(shade),
        Some(&RenderLayers::layer(8))
    );
    assert_eq!(
        shell
            .entity(pass)
            .get_ref::<Sprite>()
            .unwrap()
            .last_changed(),
        stamp
    );

    // Bevy adds the sprite quad in the window world only, on Added<Sprite>.
    shell.entity_mut(pass).insert(Mesh2d::default());
    room.entity_mut(sprite)
        .remove::<(ChildOf, SpriteMaterial<Screen>)>();
    room.despawn(mask);
    sprites.publish(&mut room, &mut shell, 6);
    assert!(shell.get_entity(body).is_err());
    assert!(shell.get_entity(shade).is_err());
    assert!(shell.entity(pass).get::<ChildOf>().is_none());
    assert!(shell.get::<SpriteMaterial<Screen>>(pass).is_none());
    assert!(shell.get::<Mesh2d>(pass).is_some());
    sprites.clear(&mut shell);
    assert!(shell.get_entity(pass).is_err());
}
