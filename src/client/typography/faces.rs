//! Windows uses GDI hints and embedded CJK strikes. Linux uses system fonts.
use super::{Ink, UiFont};
use bevy::{
    prelude::*,
    text::{FontAtlasKey, FontSource},
};
use skrifa::{
    FontRef, GlyphId,
    bitmap::{BitmapData, BitmapFormat, BitmapGlyph, BitmapStrikes},
};
#[cfg(windows)]
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Faces {
    cjk: Option<Handle<Font>>,
    #[cfg(windows)]
    families: HashMap<u32, &'static str>,
}

impl UiFont {
    pub(super) fn install_faces(app: &mut App) -> std::io::Result<()> {
        #[cfg(windows)]
        Self::install_windows_faces(app);
        #[cfg(target_os = "linux")]
        {
            let body = FontSource::list([
                FontSource::sans_serif(),
                FontSource::family("Noto Sans CJK SC"),
                FontSource::default(),
            ]);
            let console = FontSource::list([FontSource::monospace(), body.clone()]);
            app.insert_resource(Self {
                body,
                console: console.clone(),
                prompt: console,
                faces: default(),
            });
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        app.insert_resource(Self {
            body: default(),
            console: default(),
            prompt: default(),
            faces: default(),
        });
        Ok(())
    }

    #[cfg(windows)]
    fn install_windows_faces(app: &mut App) {
        use std::{env, fs, path::PathBuf};

        let dir =
            PathBuf::from(env::var_os("WINDIR").expect("Windows system folder")).join("Fonts");
        let mut fonts = app.world_mut().resource_mut::<Assets<Font>>();
        let mut families = HashMap::new();
        let mut load = |names: &[&str]| {
            names.iter().find_map(|name| {
                let data = fs::read(dir.join(name)).ok()?;
                let font = Font::from_bytes(data);
                let family = match *name {
                    "arial.ttf" => Some("Arial"),
                    "tahoma.ttf" => Some("Tahoma"),
                    "segoeui.ttf" => Some("Segoe UI"),
                    "lucon.ttf" => Some("Lucida Console"),
                    "consola.ttf" => Some("Consolas"),
                    _ => None,
                };
                if let Some(family) = family {
                    families.insert(font.data.id() as u32, family);
                }
                Some(fonts.add(font))
            })
        };
        // Keep Latin, Cyrillic and counters on the same face even in mixed labels.
        let sans = load(&["arial.ttf", "tahoma.ttf", "segoeui.ttf"]).unwrap_or_default();
        let mut body = vec![sans];
        // The device fields have no embedded CJK. Follow the Windows
        // simplified-Chinese font link order for the sans-serif face.
        let cjk = load(&["simsun.ttc", "msyh.ttc", "simhei.ttf", "Deng.ttf"]);
        body.extend(cjk.iter().cloned());
        body.extend(load(&["seguisym.ttf"]));
        body.extend(load(&["ebrima.ttf"]));
        let body = FontSource::list(body);
        // The menu buttons and advice in MainMenu use Lucida Console.
        // Keep the normal fallback chain for Chinese and missing faces.
        let console = FontSource::list(
            load(&["lucon.ttf"])
                .map(FontSource::Handle)
                .into_iter()
                .chain([body.clone()]),
        );
        let prompt = load(&["consola.ttf"])
            .map(FontSource::Handle)
            .unwrap_or_else(|| console.clone());
        app.insert_resource(Self {
            body,
            console,
            prompt,
            faces: Faces { cjk, families },
        });
    }

    pub(super) fn rasterizer(
        &self,
        fonts: &Assets<Font>,
        key: FontAtlasKey,
        size: f32,
        _: AssetId<Image>,
    ) -> impl Fn(u16, Option<URect>, &mut Assets<Image>) -> Option<Ink> {
        #[cfg(windows)]
        let native = self
            .faces
            .families
            .get(&key.id)
            .and_then(|family| super::gdi::Face::new(family, size as i32));
        let reference = self
            .faces
            .cjk
            .as_ref()
            .and_then(|id| fonts.get(id))
            .filter(|f| f.data.id() as u32 == key.id)
            .and_then(|font| FontRef::from_index(font.data.as_ref(), key.index).ok());
        let strike = reference
            .as_ref()
            .and_then(|r| BitmapStrikes::with_format(r, BitmapFormat::Ebdt))
            .and_then(|strikes| strikes.iter().find(|s| s.ppem() == size));
        move |id, _, _| {
            #[cfg(windows)]
            if let Some(native) = &native {
                return native.glyph(id);
            }
            let p = strike.as_ref()?.get(GlyphId::new(id.into()))?;
            Some(Ink {
                width: p.width,
                height: p.height,
                coverage: glyph_mask(&p)?,
                offset: vec2(p.inner_bearing_x, -p.inner_bearing_y),
            })
        }
    }
}

// A strike can contain a blank, zero-width entry. Keep Bevy's glyph
// and advance if there is no ink or the strike is truncated.
fn glyph_mask(glyph: &BitmapGlyph<'_>) -> Option<Vec<u8>> {
    let BitmapData::Mask(mask) = &glyph.data else {
        return None;
    };
    if glyph.width == 0 || glyph.height == 0 {
        return None;
    }
    mask.decode(glyph.width, glyph.height).ok()
}

#[test]
fn glyph_mask_ignores_blank_bitmap_entries() {
    use skrifa::bitmap::{MaskData, Origin};
    let mut glyph = BitmapGlyph {
        data: BitmapData::Mask(MaskData {
            bpp: 1,
            is_packed: false,
            data: &[],
        }),
        width: 0,
        height: 12,
        bearing_x: 0.,
        bearing_y: 0.,
        inner_bearing_x: 0.,
        inner_bearing_y: 0.,
        ppem_x: 12.,
        ppem_y: 12.,
        advance: None,
        placement_origin: Origin::TopLeft,
    };
    assert!(glyph_mask(&glyph).is_none());
    glyph.width = 12;
    glyph.height = 0;
    assert!(glyph_mask(&glyph).is_none());
}
