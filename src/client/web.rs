use super::WaitingPanel;
use bevy::prelude::*;

pub(super) fn open_url(url: &str) {
    #[wasm_bindgen::prelude::wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = window, js_name = open)]
        fn open(url: &str, target: &str, options: &str);
    }
    open(url, "_blank", "noopener,noreferrer");
}

fn extra_assets() -> bevy::asset::io::AssetSourceBuilder {
    use bevy::asset::io::{AssetSourceBuilder, wasm::HttpWasmAssetReader};
    #[wasm_bindgen::prelude::wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_name = remainsUrl)]
        fn url(path: &str) -> String;
    }
    AssetSourceBuilder::new(|| {
        Box::new(
            HttpWasmAssetReader::new("data/extra").with_request_mapper(|path| url(path).into()),
        )
    })
}

pub(super) struct HostPlugin;

impl Plugin for HostPlugin {
    fn build(&self, app: &mut App) {
        app.register_asset_source("extra", extra_assets());
        app.add_systems(
            PostUpdate,
            reveal_panels.before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
        );
        app.add_systems(Last, check_entry);
        app.add_systems(
            Last,
            (reveal, super::revisit::prepare_land)
                .run_if(entry_ready)
                .after(check_entry),
        );
    }

    // RenderApp and the embedded shaders are installed by DefaultPlugins.
    fn finish(&self, app: &mut App) {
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
}

/// The picture, frame and text share a lifetime. Wait for their actual
/// handles, including aliased bitmaps, without blocking on unrelated downloads.
fn reveal_panels(
    mut commands: Commands,
    server: Res<AssetServer>,
    mut panels: Query<(Entity, &mut Visibility), With<WaitingPanel>>,
    children: Query<&Children>,
    images: Query<&ImageNode>,
) {
    for (root, mut visible) in &mut panels {
        let loading = children.iter_descendants(root).any(|child| {
            images
                .get(child)
                .is_ok_and(|node| server.load_state(node.image.id()).is_loading())
        });
        if loading {
            visible.set_if_neq(Visibility::Hidden);
        } else {
            visible.set_if_neq(Visibility::Inherited);
            commands.entity(root).remove::<WaitingPanel>();
        }
    }
}

// Lighting changes, particles and speculative requests must never stall the simulation.
fn check_entry(
    mut room: ResMut<super::RoomArt>,
    server: Res<AssetServer>,
    sprites: Query<&Sprite, Without<super::particles::Particle>>,
    title: Option<Res<super::title::Title>>,
    panels: Query<(), With<WaitingPanel>>,
    mut input: ResMut<crate::input::UiCapture>,
) {
    let loading = |image: &Handle<Image>| {
        image.path().is_some_and(|p| {
            ["room", "creatures", "skies", "story"]
                .iter()
                .any(|dir| p.path().starts_with(dir))
                && server.load_state(image.id()).is_loading()
        })
    };
    if room.entering {
        room.entering = title.is_none()
            && ((room.pending && !server.load_state(room.active.id()).is_failed())
                || sprites.iter().any(|sprite| loading(&sprite.image)));
    }
    // Publish once after panel visibility settles. Input and the cover use
    // the same answer for the next frame, even if the download finishes in between.
    input.streaming = room.entering || !panels.is_empty();
}

/// The factory session enters the room directly, without a title screen.
fn entry_ready(
    mut shown: Local<bool>,
    title: Option<Res<super::title::Title>>,
    input: Res<crate::input::UiCapture>,
    art: Res<crate::vector::Artwork>,
    assets: Res<AssetServer>,
) -> bool {
    if *shown {
        return false;
    }
    *shown = if title.is_some() {
        ["title/sky", "title/city", "title/logo"]
            .into_iter()
            .all(|id| assets.is_loaded_with_dependencies(art.load(id).id()))
    } else {
        !input.streaming
    };
    *shown
}

fn reveal() {
    #[wasm_bindgen::prelude::wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_name = remainsReady)]
        fn ready();
    }
    ready();
}
