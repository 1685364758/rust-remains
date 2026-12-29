//! Streaming compiler output. A failed build leaves the last good pack intact.
use super::{
    Entry, Index, MAX_DIRECTORY, MAX_ENTRY, Pack, SIGNATURE, bitmap, invalid, pcm, valid_name,
};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub struct Writer {
    file: BufWriter<File>,
    target: PathBuf,
    previous: Option<Pack>,
    entries: Index,
    blocks: std::collections::HashMap<(u32, u32, u32), u64>,
    offset: u64,
}

impl Writer {
    pub fn create(target: impl AsRef<Path>) -> io::Result<Self> {
        let target = target.as_ref().to_owned();
        let file = BufWriter::new(
            File::options()
                .create(true)
                .truncate(true)
                .read(true)
                .write(true)
                .open(target.with_extension("rrpack.tmp"))?,
        );
        Ok(Self {
            file,
            previous: Pack::open(&target).ok(),
            target,
            entries: Index::new(),
            blocks: Default::default(),
            offset: 0,
        })
    }

    pub fn stored_bytes(&self) -> u64 {
        self.offset
    }

    pub fn encode(&mut self, name: &str, value: &impl serde::Serialize) -> io::Result<()> {
        let data = postcard::to_allocvec(value).map_err(|e| invalid(format!("{name}: {e}")))?;
        self.add(name, &data)
    }

    /// Pack a source entry. Pack::read reverses the optional PCM predictor.
    pub fn add(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        if !pcm::applies(name) {
            return self.compress(name, bytes);
        }
        let encoded = pcm::encode(bytes)?;
        self.compress(name, &encoded)?;
        if pcm::decode(encoded)? != bytes {
            return Err(invalid(format!("sound round trip changed {name}")));
        }
        Ok(())
    }

    fn compress(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        // Compare the exact codec input, including the PCM predictor header.
        // A changed encoder layout therefore invalidates its own cached entries.
        if let Some(pack) = &self.previous
            && let Ok((entry, block)) = pack.block(name)
            && entry.stored < entry.decoded
            && entry.decoded as usize == bytes.len()
            && entry.inflate(name, &block).is_ok_and(|raw| raw == bytes)
        {
            return self.insert(name, &block, bytes.len());
        }
        let compressed = zstd::bulk::compress(bytes, 9)?;
        if compressed.len() < bytes.len() {
            self.insert(name, &compressed, bytes.len())
        } else {
            self.store(name, bytes)
        }
    }

    /// Both sprites and terrain stamps can reuse a previous lossless image.
    /// A cache miss or a corrupt entry only costs a fresh encode.
    pub fn bitmap(&mut self, name: &str, width: u32, height: u32, pixels: &[u8]) -> io::Result<()> {
        let matches = |bytes: &[u8]| {
            bitmap::decode(bytes)
                .is_ok_and(|(w, h, rgba)| (w, h) == (width, height) && rgba == pixels)
        };
        if let Some(pack) = &self.previous
            && let Ok(bytes) = pack.read(name)
            && matches(&bytes)
        {
            return self.store(name, &bytes);
        }
        let bytes = bitmap::encode(width, height, pixels)?;
        if !matches(&bytes) {
            return Err(invalid(format!("bitmap round trip changed {name}")));
        }
        self.store(name, &bytes)
    }

    /// Already compressed music and bitmaps bypass a second codec pass.
    pub fn store(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.insert(name, bytes, bytes.len())
    }

    fn insert(&mut self, name: &str, bytes: &[u8], size: usize) -> io::Result<()> {
        if !valid_name(name) || self.entries.contains_key(name) || size > MAX_ENTRY {
            return Err(invalid(format!("invalid or duplicate entry {name}")));
        }
        let mut entry = Entry {
            offset: self.offset,
            stored: bytes.len() as u32,
            decoded: size as u32,
            checksum: crc32fast::hash(bytes),
        };
        let key = (entry.stored, entry.decoded, entry.checksum);
        // CRC is only a candidate lookup. Share offsets after an exact match.
        if let Some(&offset) = self.blocks.get(&key) {
            let mut previous = vec![0; bytes.len()];
            self.file.seek(SeekFrom::Start(offset))?;
            self.file.get_mut().read_exact(&mut previous)?;
            self.file.seek(SeekFrom::Start(self.offset))?;
            if previous == bytes {
                entry.offset = offset;
            }
        }
        if entry.offset == self.offset {
            self.file.write_all(bytes)?;
            self.blocks.insert(key, self.offset);
            self.offset += bytes.len() as u64;
        }
        self.entries.insert(name.to_owned(), entry);
        Ok(())
    }

    /// Reorder compressed blocks once, after deduplication. Aliases share the
    /// first (highest priority) location, including in the web slice index.
    pub fn arrange<K: Ord>(&mut self, order: impl Fn(&str) -> K) -> io::Result<()> {
        let mut entries: Vec<_> = self.entries.iter_mut().collect();
        entries.sort_by_cached_key(|(name, _)| order(name));
        self.file.seek(SeekFrom::Start(0))?;
        let mut source = Vec::with_capacity(self.offset as usize);
        self.file.get_mut().read_to_end(&mut source)?;
        self.file.rewind()?;
        let mut offsets = std::collections::HashMap::new();
        let mut cursor = 0;
        for (_, entry) in entries {
            if let Some(&offset) = offsets.get(&entry.offset) {
                entry.offset = offset;
                continue;
            }
            let start = entry.offset as usize;
            self.file
                .write_all(&source[start..start + entry.stored as usize])?;
            offsets.insert(entry.offset, cursor);
            entry.offset = cursor;
            cursor += u64::from(entry.stored);
        }
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<()> {
        let directory = postcard::to_allocvec(&self.entries).map_err(|e| invalid(e.to_string()))?;
        if self.entries.is_empty() || directory.len() > MAX_DIRECTORY {
            return Err(invalid("empty or oversized pack directory"));
        }
        self.file.write_all(&directory)?;
        self.file
            .write_all(&crc32fast::hash(&directory).to_le_bytes())?;
        self.file
            .write_all(&(directory.len() as u32).to_le_bytes())?;
        self.file.write_all(SIGNATURE)?;
        self.file.flush()?;
        drop(self.file);
        drop(self.previous);
        fs::rename(self.target.with_extension("rrpack.tmp"), self.target)
    }
}
