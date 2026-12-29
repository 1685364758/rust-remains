//! Development-only conversion. No CSV parser is linked into the game.
use super::Writer;
use rust_remains::catalog::{Catalog, Definition, Detail, Kind, Role};
use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    kind: Kind,
    id: Box<str>,
    variant: u8,
    role: Role,
    alicorn: u8,
    preview: String,
    symbol: Box<str>,
    frame: u16,
    scale: f32,
}

impl Row {
    fn into_definition(self) -> Result<Definition, String> {
        if self.role.kind() != self.kind || self.alicorn > 1 {
            return Err(format!("invalid role or restriction for {}", self.id));
        }
        let detail = match self.preview.as_str() {
            "model" | "label" => Detail::Image {
                symbol: self.symbol,
                frame: self.frame,
                scale: self.scale,
            },
            "unresolved" if !self.symbol.is_empty() => Detail::Unresolved(self.symbol),
            "outfit" => Detail::Outfit,
            "internal" => Detail::Internal,
            "hidden" => Detail::Hidden,
            "absent" => Detail::NoLabel,
            other => return Err(format!("unknown detail {other} for {}", self.id)),
        };
        Ok(Definition {
            name: self.id,
            variant: self.variant,
            role: self.role,
            alicorn_only: self.alicorn == 1,
            detail,
        })
    }
}

pub(super) fn compile(dir: &Path, game: &mut Writer) -> super::Result<Catalog> {
    let mut input = csv::Reader::from_path(dir.join("inventory.csv"))?;
    let mut entries = Vec::new();
    for row in input.deserialize::<Row>() {
        entries.push(row?.into_definition()?);
    }
    let catalog = Catalog::build(entries)?;
    let bytes = catalog.encode()?;
    if Catalog::decode(&bytes)? != catalog {
        return Err("inventory round trip changed content".into());
    }
    game.add("inventory", &bytes)?;
    for (_, entry) in catalog.entries() {
        if let Detail::Unresolved(symbol) = &entry.detail {
            eprintln!("Unresolved preview for {} -> {symbol}", entry.name);
        }
    }
    println!(
        "Verified {} records in {} bytes",
        catalog.entries().len(),
        bytes.len()
    );
    Ok(catalog)
}
