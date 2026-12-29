use bevy::prelude::*;

pub(super) fn prepare_sprites(app: &mut App) {
    app.add_systems(Last, check_entry).add_systems(
        First,
        pause_entry
            .after(crate::pip::PipInput)
            .before(bevy::time::TimeSystems),
    );
    use bevy::{
        asset::io::embedded::EmbeddedAssetRegistry,
        ecs::schedule::ScheduleCleanupPolicy,
        render::{
            Render, RenderApp, RenderSystems, render_asset::prepare_assets, texture::GpuImage,
        },
        shader::ShaderRef,
        sprite_render::{Material2d, SpriteMeshMaterial},
    };

    // Firefox 162 on Windows adds firstInstance twice when a let aliases
    // the vertex builtin. A function-local var keeps the full index intact.
    // Limit this to Bevy's embedded sprite vertex shader, before its first load.
    let ShaderRef::Path(path) = SpriteMeshMaterial::vertex_shader() else {
        unreachable!("expected Bevy's embedded sprite shader");
    };
    let shaders = app.world().resource::<EmbeddedAssetRegistry>();
    let shader = shaders.remove_asset(path.path()).expect("sprite shader");
    let source = std::str::from_utf8(shader.value()).unwrap();
    let (before, after) = source
        .split_once("let instance_index = vertex.instance_index;")
        .expect("recheck sprite indexing after changing Bevy");
    let source = format!("{before}var instance_index = vertex.instance_index;{after}");
    shaders.insert_asset(path.path().to_owned(), path.path(), source.into_bytes());

    // Upload new poses before their sprite materials bind them. Otherwise
    // the first frame of each new pose can disappear on WebGPU.
    let render = app.sub_app_mut(RenderApp);
    render
        .remove_systems_in_set(
            Render,
            prepare_assets::<GpuImage>,
            ScheduleCleanupPolicy::RemoveSystemsOnly,
        )
        .expect("image preparation system");
    render.add_systems(
        Render,
        prepare_assets::<GpuImage>
            .after(RenderSystems::ExtractCommands)
            .before(RenderSystems::PrepareAssets),
    );
}

// Only the room transition is a barrier. Lighting changes, particles and
// speculative requests must never stall the simulation.
fn check_entry(
    mut room: ResMut<super::RoomArt>,
    server: Res<AssetServer>,
    sprites: Query<&Sprite>,
    ui: Query<&ImageNode>,
    title: Option<Res<super::title::Title>>,
) {
    if !room.entering {
        return;
    }
    let loading = |image: &Handle<Image>| {
        image.path().is_some_and(|p| {
            ["room", "creatures", "skies", "story"]
                .iter()
                .any(|dir| p.path().starts_with(dir))
                && matches!(
                    server.load_state(image.id()),
                    bevy::asset::LoadState::Loading
                )
        })
    };
    room.entering = title.is_none()
        && ((room.pending && !server.load_state(room.active.id()).is_failed())
            || sprites.iter().any(|sprite| loading(&sprite.image))
            || ui.iter().any(|node| loading(&node.image)));
}

fn pause_entry(
    room: Res<super::RoomArt>,
    mut menu: ResMut<crate::pip::Menu>,
    mut time: ResMut<Time<Virtual>>,
) {
    if room.entering {
        menu.pause_title(&mut time);
    }
}

/// The browser covers the canvas while packs and title textures load.
pub(super) fn reveal(
    mut shown: Local<bool>,
    art: Res<crate::vector::Artwork>,
    assets: Res<AssetServer>,
    first: Res<crate::room::Room>,
    mut rooms: ResMut<super::RoomArt>,
) {
    if *shown {
        return;
    }
    #[wasm_bindgen::prelude::wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_name = remainsReady)]
        fn ready();
    }
    if ["title/sky", "title/city", "title/logo"]
        .into_iter()
        .all(|id| assets.is_loaded_with_dependencies(art.load(id).id()))
    {
        *shown = true;
        ready();
        // The title starts with the tutorial entrance already resolved.
        // Use the same single prediction slot as an approaching exit.
        rooms.prefetch(&first, &assets);
    }
}
