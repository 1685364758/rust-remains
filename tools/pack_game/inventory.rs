//! Development-only conversion. No CSV parser is linked into the game.
use super::Writer;
use rust_remains::catalog::{Catalog, Definition, Detail, Kind, Role};
use serde::Deserialize;
use std::{error::Error, path::Path};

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

// Compare identities with the independent source inventory. A substituted
// record must fail even when the total number of entries has not changed.
fn check_coverage(
    catalog: &Catalog,
    mut source: csv::Reader<impl std::io::Read>,
) -> Result<(), Box<dyn Error>> {
    if source
        .headers()?
        .iter()
        .ne(["scope", "kind", "owner", "id"])
    {
        return Err("unexpected source inventory header".into());
    }
    let mut remaining: std::collections::BTreeSet<_> =
        catalog.entries().map(|(id, _)| id).collect();
    for row in source.records() {
        let row = row?;
        let kind = match &row[1] {
            "item" => Kind::Item,
            "weapon" => Kind::Weapon,
            "armor" => Kind::Armor,
            _ => continue,
        };
        let variant = match &row[0] {
            "data" => 0,
            "variant" => row[2].parse()?,
            _ => continue,
        };
        let name = &row[3];
        let Some(id) = catalog.find(kind, name, variant) else {
            return Err(format!("missing definition {kind:?} {name} variant {variant}").into());
        };
        if !remaining.remove(&id) {
            return Err(format!("duplicate source key {kind:?} {name} variant {variant}").into());
        }
    }
    if let Some(id) = remaining.first() {
        return Err(format!("unexpected definition {:?}", catalog.get(*id)).into());
    }
    Ok(())
}

pub(super) fn compile(dir: &Path, game: &mut Writer) -> super::Result<Catalog> {
    let mut input = csv::Reader::from_path(dir.join("inventory.csv"))?;
    let mut entries = Vec::new();
    for row in input.deserialize::<Row>() {
        entries.push(row?.into_definition()?);
    }
    let catalog = Catalog::build(entries)?;
    check_coverage(&catalog, csv::Reader::from_path(dir.join("source.csv"))?)?;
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

#[test]
fn equal_counts_do_not_mask_a_missing_variant() {
    let catalog = Catalog::build(
        [0, 1]
            .into_iter()
            .map(|variant| Definition {
                name: "sample".into(),
                variant,
                role: Role::Equipment,
                alicorn_only: false,
                detail: Detail::NoLabel,
            })
            .collect(),
    )
    .unwrap();
    let good = "scope,kind,owner,id\ndata,weapon,,sample\nvariant,weapon,1,sample\n";
    check_coverage(&catalog, csv::Reader::from_reader(good.as_bytes())).unwrap();
    let substituted = good.replace("variant,weapon,1,sample", "data,item,,sample");
    let err =
        check_coverage(&catalog, csv::Reader::from_reader(substituted.as_bytes())).unwrap_err();
    assert!(err.to_string().contains("missing definition Item sample"));
}
