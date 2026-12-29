//! Build the web font set from the same language packs the browser will load.
use rust_remains::{
    content::{LANGUAGES, Pack},
    room::Language,
    story::data::{Part, Texts},
};
use skera::{Plan, SubsetFlags, subset_font};
use skrifa::{
    FontRef, MetadataProvider,
    raw::{TableProvider, collections::IntSet},
};
use std::{collections::BTreeSet, env, fs, path::Path};
use write_fonts::{
    FontBuilder,
    from_obj::ToOwnedTable,
    tables::{hhea::Hhea, os2::Os2},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn characters(packs: &Path) -> Result<BTreeSet<char>> {
    let mut chars = BTreeSet::from_iter((' '..='~').chain('А'..='я').chain("Ёё†∞ʘ×".chars()));
    let mut add = |s: &str| chars.extend(s.chars().filter(|c| !c.is_control()));
    for lang in LANGUAGES {
        let pack = Pack::language(packs, lang)?;
        let Language(labels, _, remarks, alternate) = pack.decode("ui")?;
        let story: Texts = pack.decode("story")?;
        for (label, _) in labels.values() {
            add(label);
        }
        for s in alternate.other.values().chain(story.mouse.values()) {
            add(s);
        }
        for line in remarks.values().flatten() {
            add(&line.text);
            if let Some(s) = &line.feminine {
                add(s);
            }
        }
        for line in story.lines.values().flatten() {
            for part in line
                .parts
                .iter()
                .chain(line.unfiltered.as_deref().unwrap_or_default())
            {
                if let Part::Text(s) | Part::Highlight(s) = part {
                    add(s);
                }
            }
        }
        for (_, note) in story.notes.values() {
            add(note);
        }
    }
    Ok(chars)
}

// The CJK em box extends 880 units above the baseline and 120 below it.
// Use the same line metrics for pure Chinese and mixed lines in compact UI fields.
fn align_chinese(data: &[u8]) -> Result<Vec<u8>> {
    let font = FontRef::new(data)?;
    let mut hhea: Hhea = font.hhea()?.to_owned_table();
    let mut os: Os2 = font.os2()?.to_owned_table();
    (os.s_typo_ascender, os.s_typo_descender, os.s_typo_line_gap) = (880, -120, 0);
    hhea.ascender = os.s_typo_ascender.into();
    hhea.descender = os.s_typo_descender.into();
    hhea.line_gap = os.s_typo_line_gap.into();
    Ok(FontBuilder::new()
        .add_table(&hhea)?
        .add_table(&os)?
        .copy_missing_tables(font)
        .build())
}

// Keep the independently licensed pixel fonts separate from Noto. Key the
// masks by the final subset's glyph IDs, so shaping and advances stay intact.
fn strikes(cjk: &FontRef, cache: &Path, dir: &Path) -> Result<()> {
    use swash::scale::{Render, ScaleContext, Source};

    let mut context = ScaleContext::new();
    let render = Render::new(&[Source::Outline]);
    for name in ["FusionPixel-12", "WenQuanYi-14", "WenQuanYi-16"] {
        let bytes = fs::read(cache.join(format!("{name}.ttf")))?;
        let source = swash::FontRef::from_index(&bytes, 0).ok_or("invalid pixel font")?;
        // Both sources draw one dot per 100 design units. The nominal em
        // of the 14/16 px outlines includes additional line spacing.
        let size = source.metrics(&[]).units_per_em as f32 / 100.;
        let mut scaler = context.builder(source).size(size).hint(false).build();
        let cmap = source.charmap();
        let mut cells = vec![[0u8; 36]; cjk.maxp()?.num_glyphs() as usize];
        for (code, id) in cjk.charmap().mappings() {
            if !matches!(code, 0x3000..=0x303f | 0x3400..=0x9fff | 0xff01..=0xff60) {
                continue;
            }
            let glyph = cmap.map(code);
            if glyph == 0 {
                continue;
            }
            let Some(image) = render.render(&mut scaler, glyph) else {
                continue;
            };
            let p = image.placement;
            if p.width > 16 || p.height > 16 {
                return Err(format!("{name} U+{code:04X} exceeds a 16px cell").into());
            }
            let cell = &mut cells[id.to_u32() as usize];
            cell[..4].copy_from_slice(&[p.width as u8, p.height as u8, p.left as u8, p.top as u8]);
            for (i, alpha) in image.data.iter().enumerate() {
                if *alpha >= 128 {
                    cell[4 + i / 8] |= 0x80 >> (i % 8);
                }
            }
        }
        fs::write(dir.join(format!("{name}.strike")), cells.as_flattened())?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let [packs, cache, output] = env::args_os()
        .skip(1)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| "usage: rr-web-fonts PACKS FONT_CACHE OUTPUT")?;
    let mut remaining = characters(Path::new(&packs))?;
    let dir = Path::new(&output);
    fs::create_dir_all(dir.join("extra"))?;
    for name in [
        "Arimo",
        "NotoSerifSC",
        "NotoSansSymbols",
        "NotoSansEthiopic",
    ] {
        let file = format!("{name}.ttf");
        let input = fs::read(Path::new(&cache).join(&file))?;
        let font = FontRef::new(&input)?;
        let cmap = font.charmap();
        let mut codes: IntSet<u32> = remaining
            .iter()
            .copied()
            .filter(|&ch| cmap.map(ch).is_some())
            .map(u32::from)
            .collect();
        if name == "Arimo" {
            // Keep accented Latin, Greek and Cyrillic available for player names.
            codes.insert_range(0x00a0..=0x052f);
        }
        let plan = Plan::new(
            &IntSet::empty(),
            &codes,
            &font,
            SubsetFlags::SUBSET_FLAGS_NOTDEF_OUTLINE | SubsetFlags::SUBSET_FLAGS_NO_HINTING,
            &IntSet::empty(),
            &IntSet::all(),
            &IntSet::all(),
            &IntSet::all(),
            &IntSet::all(),
        );
        let mut data = subset_font(&font, &plan)?;
        if name == "NotoSerifSC" {
            data = align_chinese(&data)?;
            strikes(&FontRef::new(&data)?, Path::new(&cache), dir)?;
            // Names outside the vocabulary use the same baseline as the initial subset.
            fs::write(dir.join("extra").join(&file), align_chinese(&input)?)?;
        }
        let subset = FontRef::new(&data)?;
        let cmap = subset.charmap();
        remaining.retain(|&ch| cmap.map(ch).is_none());
        println!("{file}: {} -> {} bytes", input.len(), data.len());
        fs::write(dir.join(file), data)?;
    }
    if !remaining.is_empty() {
        return Err(format!("Missing web glyphs: {remaining:?}").into());
    }
    Ok(())
}
