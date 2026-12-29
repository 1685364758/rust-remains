use super::{Ink, UiFont};
use bevy::{prelude::*, text::FontSource};
use skrifa::bitmap::MaskData;
use std::sync::OnceLock;

pub(super) struct WebFonts {
    latin: u32,
    chinese: Vec<u32>,
    strikes: [(u32, Vec<u8>); 3],
    server: AssetServer,
    fallback: OnceLock<Handle<Font>>,
}

impl WebFonts {
    pub(super) fn new(
        app: &mut App,
        latin: &Handle<Font>,
        chinese: &Handle<Font>,
    ) -> std::io::Result<Self> {
        app.add_systems(Update, extend_fonts.run_if(on_message::<AssetEvent<Font>>));
        let fonts = app.world().resource::<Assets<Font>>();
        let load = |path| crate::content::web_asset(path).map(|bytes| bytes.to_vec());
        Ok(Self {
            latin: fonts.get(latin).unwrap().data.id() as u32,
            chinese: vec![fonts.get(chinese).unwrap().data.id() as u32],
            strikes: [
                (12, load("data/FusionPixel-12.strike")?),
                (14, load("data/WenQuanYi-14.strike")?),
                (16, load("data/WenQuanYi-16.strike")?),
            ],
            server: app.world().resource::<AssetServer>().clone(),
            fallback: OnceLock::new(),
        })
    }

    // Only the subset has matching glyph IDs. Names in the full fallback
    // font retain their vector ink even at these sizes.
    pub(super) fn ink(&self, face: u32, px: f32, id: u16) -> Option<Ink> {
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
    pub(super) fn prepare(&self, image: &mut Image, rect: URect, face: u32, px: f32, id: u16) {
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
    let Some(extra) = ui.web.fallback.get().cloned() else {
        return;
    };
    if !events.read().any(|event| event.is_added(extra.id())) {
        return;
    }
    ui.web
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
