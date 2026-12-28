//! Immutable asset packs. Only the directory stays resident. An entry can be
//! read without inflating its neighbours or touching the player's profile.
pub mod bitmap;
#[cfg(feature = "client")]
mod media;
pub mod terrain;
mod writer;
#[cfg(feature = "client")]
pub(crate) use media::{BitmapLoader, Media, RoomImages, mount};
pub use writer::Writer;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, ErrorKind, Read, Seek, SeekFrom},
    path::Path,
    sync::Mutex,
};

// Packed entries, Postcard directory, then CRC32 + directory size + signature.
// Offsets are 64-bit so adding regions does not impose a 4 GiB archive limit.
const SIGNATURE: &[u8; 8] = b"RMNPAK\0\x01";
const FOOTER: usize = 16;
const MAX_DIRECTORY: usize = 16 * 1024 * 1024;
const MAX_ENTRY: usize = 256 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
struct Entry {
    offset: u64,
    stored: u32,
    decoded: u32,
    checksum: u32,
}

type Index = BTreeMap<String, Entry>;

pub struct Pack {
    file: Mutex<File>,
    entries: Index,
}

fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, reason.into())
}

fn valid_name(key: &str) -> bool {
    !key.contains(['\\', ':', '\0']) && !key.split('/').any(|v| matches!(v, "" | "." | ".."))
}

pub const GAMEPLAY: &str = "gameplay.rrpack";
pub const GRAPHICS: &str = "graphics.rrpack";
pub const TERRAIN: &str = "terrain.rrpack";
pub const AUDIO: &str = "audio.rrpack";

/// Title order, with the default language first.
pub const LANGUAGES: [&str; 3] = ["zh", "en", "ru"];

pub fn language_code(code: &str) -> Option<&'static str> {
    LANGUAGES.into_iter().find(|&known| known == code)
}

pub fn language_path(code: &str) -> String {
    format!("lang/{code}.rrpack")
}

pub fn package_paths() -> impl Iterator<Item = String> {
    [GAMEPLAY, TERRAIN, GRAPHICS, AUDIO]
        .into_iter()
        .map(str::to_owned)
        .chain(LANGUAGES.map(language_path))
}

#[cfg(test)]
pub(crate) const TEST_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/.build/play");

#[cfg(test)]
pub(crate) fn test_game() -> &'static Pack {
    static GAME: std::sync::LazyLock<Pack> =
        std::sync::LazyLock::new(|| Pack::game(TEST_ROOT).unwrap());
    &GAME
}

#[cfg(all(test, feature = "physics"))]
pub(crate) static LIBRARIES: std::sync::LazyLock<
    BTreeMap<String, crate::room::expedition::Library>,
> = std::sync::LazyLock::new(|| test_game().decode("libraries").unwrap());

impl Pack {
    #[cfg(all(test, feature = "physics"))]
    pub(crate) fn test_inventory(&self) -> (crate::catalog::Catalog, crate::pip_data::PipData) {
        let catalog = crate::catalog::Catalog::decode(&self.read("inventory").unwrap()).unwrap();
        (catalog, self.decode("pip").unwrap())
    }

    pub fn graphics(root: impl AsRef<Path>) -> io::Result<Self> {
        Self::open(root.as_ref().join(GRAPHICS))
    }

    pub fn terrain(root: impl AsRef<Path>) -> io::Result<Self> {
        Self::open(root.as_ref().join(TERRAIN))
    }

    pub fn contents(&self) -> impl Iterator<Item = (&str, u32, u32)> {
        self.entries
            .iter()
            .map(|(key, entry)| (key.as_str(), entry.stored, entry.decoded))
    }

    pub fn game(root: impl AsRef<Path>) -> io::Result<Self> {
        Self::open(root.as_ref().join(GAMEPLAY))
    }

    pub fn language(root: impl AsRef<Path>, code: &str) -> io::Result<Self> {
        let code = language_code(code).ok_or_else(|| invalid("unsupported language"))?;
        Self::open(root.as_ref().join(language_path(code)))
    }

    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let end = file.seek(SeekFrom::End(-(FOOTER as i64)))?;
        let mut footer = [0; FOOTER];
        file.read_exact(&mut footer)?;
        let checksum = u32::from_le_bytes(footer[..4].try_into().unwrap());
        let size = u32::from_le_bytes(footer[4..8].try_into().unwrap()) as usize;
        if &footer[8..] != SIGNATURE || size > MAX_DIRECTORY || size as u64 > end {
            return Err(invalid("invalid or unsupported content pack"));
        }
        let limit = end - size as u64;
        file.seek(SeekFrom::Start(limit))?;
        let mut bytes = vec![0; size];
        file.read_exact(&mut bytes)?;
        if crc32fast::hash(&bytes) != checksum {
            return Err(invalid("corrupt pack directory"));
        }
        let entries: Index = postcard::from_bytes(&bytes).map_err(|e| invalid(e.to_string()))?;
        for (name, entry) in &entries {
            if !valid_name(name)
                || entry.offset > limit
                || u64::from(entry.stored) > limit - entry.offset
                || entry.stored > entry.decoded
                || entry.decoded as usize > MAX_ENTRY
            {
                return Err(invalid(format!("invalid entry {name}")));
            }
        }
        Ok(Self {
            file: Mutex::new(file),
            entries,
        })
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    pub fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| io::Error::new(ErrorKind::NotFound, name.to_owned()))?;
        let mut data = vec![0; entry.stored as usize];
        {
            // Windows file handles share a cursor. Lock only the seek/read pair.
            // Verification, decompression and image decoding run independently.
            let mut file = self
                .file
                .lock()
                .map_err(|_| io::Error::other("pack lock poisoned"))?;
            file.seek(SeekFrom::Start(entry.offset))?;
            file.read_exact(&mut data)?;
        }
        entry.unpack(name, data)
    }

    /// Regions stay encoded until travel. Read each blob in one pass rather
    /// than deserializing every byte as a separate sequence element.
    pub fn lands(&self) -> io::Result<BTreeMap<String, Vec<u8>>> {
        let data = self.read("lands")?;
        let regions: BTreeMap<String, &[u8]> =
            postcard::from_bytes(&data).map_err(|e| invalid(format!("lands: {e}")))?;
        Ok(regions
            .into_iter()
            .map(|(id, bytes)| (id, bytes.to_vec()))
            .collect())
    }

    pub fn decode<T: DeserializeOwned>(&self, name: &str) -> io::Result<T> {
        postcard::from_bytes(&self.read(name)?).map_err(|e| invalid(format!("{name}: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corruption_is_detected_on_the_affected_read() -> io::Result<()> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(".build/temp");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("content-test-{}.rrpack", std::process::id()));
        let mut writer = Writer::create(&path)?;
        writer.store("music/clip", b"payload")?;
        writer.add("scene", &[3; 1024])?;
        let size = writer.stored_bytes();
        writer.add("another/scene", &[3; 1024])?;
        assert_eq!(writer.stored_bytes(), size);
        writer.store("tail", b"end")?;
        assert!(writer.store("scene", b"duplicate").is_err());
        writer.finish()?;

        let mut bytes = std::fs::read(&path)?;
        bytes[0] ^= 1;
        std::fs::write(&path, &bytes)?;
        let pack = Pack::open(&path)?;
        assert_eq!(pack.read("scene")?, [3; 1024]);
        assert_eq!(pack.read("another/scene")?, [3; 1024]);
        assert_eq!(pack.read("tail")?, b"end");
        assert_eq!(
            pack.read("music/clip").unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(pack.read("absent").unwrap_err().kind(), ErrorKind::NotFound);
        drop(pack);
        let index = bytes.len() - FOOTER - 1;
        bytes[index] ^= 1;
        std::fs::write(&path, bytes)?;
        assert!(Pack::open(&path).is_err());
        std::fs::remove_file(path)
    }
}

impl Entry {
    fn unpack(&self, name: &str, mut data: Vec<u8>) -> io::Result<Vec<u8>> {
        if crc32fast::hash(&data) != self.checksum {
            return Err(invalid(format!("corrupt packed asset {name}")));
        }
        if self.decoded != self.stored {
            data = zstd::bulk::decompress(&data, self.decoded as usize)?;
            if data.len() != self.decoded as usize {
                return Err(invalid(format!("wrong decoded length for {name}")));
            }
        }
        Ok(data)
    }
}
