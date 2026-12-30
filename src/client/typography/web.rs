use super::{Ink, UiFont};
use bevy::{
    prelude::*,
    text::{FontAtlasKey, FontSource},
};
use skrifa::bitmap::MaskData;
use std::{io, sync::OnceLock};

fn asset_bytes(key: &str) -> io::Result<Vec<u8>> {
    #[wasm_bindgen::prelude::wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_name = remainsAsset)]
        fn asset(path: &str) -> Option<js_sys::Uint8Array>;
    }
    asset(key)
        .map(|bytes| bytes.to_vec())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, key.to_owned()))
}

pub(super) struct Faces {
    latin: u32,
    chinese: Vec<u32>,
    strikes: [(u32, Vec<u8>); 3],
    server: AssetServer,
    fallback: OnceLock<Handle<Font>>,
}

impl UiFont {
    pub(super) fn install_faces(app: &mut App) -> io::Result<()> {
        let mut fonts = app.world_mut().resource_mut::<Assets<Font>>();
        let mut load =
            |path| -> io::Result<_> { Ok(fonts.add(Font::from_bytes(asset_bytes(path)?))) };
        let sans = load("data/Arimo.ttf")?;
        let cjk = load("data/NotoSerifSC.ttf")?;
        let symbols = load("data/NotoSansSymbols.ttf")?;
        let extra = load("data/NotoSansEthiopic.ttf")?;
        let faces = Faces::new(app, &sans, &cjk)?;
        let body = FontSource::list([sans, cjk, symbols, extra]);
        let console = FontSource::list([FontSource::default(), body.clone()]);
        app.insert_resource(UiFont {
            body,
            console,
            prompt: default(),
            faces,
        });
        Ok(())
    }

    pub(super) fn rasterizer(
        &self,
        _: &Assets<Font>,
        key: FontAtlasKey,
        size: f32,
        texture: AssetId<Image>,
    ) -> impl Fn(u16, Option<URect>, &mut Assets<Image>) -> Option<Ink> {
        move |id, mask, images| {
            let ink = self.faces.ink(key.id, size, id);
            if ink.is_none()
                && let Some(rect) = mask
            {
                self.faces.prepare(
                    &mut images.get_mut(texture).unwrap(),
                    rect,
                    key.id,
                    size,
                    id,
                );
            }
            ink
        }
    }
}

impl Faces {
    fn new(app: &mut App, latin: &Handle<Font>, chinese: &Handle<Font>) -> std::io::Result<Self> {
        app.add_systems(Update, extend_fonts.run_if(on_message::<AssetEvent<Font>>));
        let fonts = app.world().resource::<Assets<Font>>();
        Ok(Self {
            latin: fonts.get(latin).unwrap().data.id() as u32,
            chinese: vec![fonts.get(chinese).unwrap().data.id() as u32],
            strikes: [
                (12, asset_bytes("data/FusionPixel-12.strike")?),
                (14, asset_bytes("data/WenQuanYi-14.strike")?),
                (16, asset_bytes("data/WenQuanYi-16.strike")?),
            ],
            server: app.world().resource::<AssetServer>().clone(),
            fallback: OnceLock::new(),
        })
    }

    // Only the subset has matching glyph IDs. Names in the full fallback
    // font retain their vector ink even at these sizes.
    fn ink(&self, face: u32, px: f32, id: u16) -> Option<Ink> {
        if face != self.chinese[0] {
            return None;
        }
        let (_, bytes) = self.strikes.iter().find(|(size, _)| *size == px as u32)?;
        let cell = bytes.as_chunks::<36>().0.get(id as usize)?;
        let (width, height) = (cell[0] as u32, cell[1] as u32);
        if width == 0 || height == 0 {
            return None;
        }
        let mask = MaskData {
            bpp: 1,
            is_packed: true,
            data: &cell[4..],
        };
        Some(Ink {
            width,
            height,
            offset: vec2(cell[2] as i8 as f32, -(cell[3] as i8 as f32)),
            coverage: mask.decode(width, height).ok()?,
        })
    }

    // Only newly rasterized glyphs reach this point. Correct coverage before
    // deriving outlines so adjacent spans have the same edge contrast.
    fn prepare(&self, image: &mut Image, rect: URect, face: u32, px: f32, id: u16) {
        if id == 0 {
            self.fallback
                .get_or_init(|| self.server.load("extra://NotoSerifSC.ttf"));
            return;
        }
        if px > 16. || (face != self.latin && !self.chinese.contains(&face)) {
            return;
        }
        let stride = 4 * image.width() as usize;
        let data = image.data.as_mut().unwrap();
        let mono = face == self.latin && (11.0..14.0).contains(&px);
        let gamma = if face == self.latin { 2.4 } else { 1.6 };
        for y in rect.min.y..rect.max.y {
            let start = y as usize * stride + rect.min.x as usize * 4;
            for pixel in data[start..start + rect.width() as usize * 4].chunks_exact_mut(4) {
                pixel[3] = if mono {
                    if pixel[3] >= 128 { 255 } else { 0 }
                } else {
                    (255. * (pixel[3] as f32 / 255.).powf(gamma)).round() as u8
                };
            }
        }
    }
}

// A name typed by the player or imported from a save may be outside the
// compiled vocabulary. Keep rendering the normal faces while it downloads.
fn extend_fonts(
    mut events: MessageReader<AssetEvent<Font>>,
    fonts: Res<Assets<Font>>,
    mut ui: ResMut<UiFont>,
    mut labels: Query<&mut TextFont>,
) {
    let Some(extra) = ui.faces.fallback.get().cloned() else {
        return;
    };
    if !events.read().any(|event| event.is_added(extra.id())) {
        return;
    }
    ui.faces
        .chinese
        .push(fonts.get(&extra).unwrap().data.id() as u32);
    let body = FontSource::list([ui.body.clone(), extra.into()]);
    let console = FontSource::list([FontSource::default(), body.clone()]);
    for mut label in &mut labels {
        if label.font == ui.body {
            label.font = body.clone();
        } else if label.font == ui.console {
            label.font = console.clone();
        }
    }
    ui.body = body;
    ui.console = console;
}
