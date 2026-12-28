//! Streaming compiler output. A failed build leaves the last good pack intact.
use super::{Entry, Index, MAX_DIRECTORY, MAX_ENTRY, SIGNATURE, invalid, valid_name};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub struct Writer {
    file: BufWriter<File>,
    target: PathBuf,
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
            target,
            entries: Index::new(),
            blocks: Default::default(),
            offset: 0,
        })
    }

    pub fn stored_bytes(&self) -> u64 {
        self.offset
    }

    /// Postcard tables, terrain pages and PCM audio compress independently.
    pub fn add(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let compressed = zstd::bulk::compress(bytes, 9)?;
        if compressed.len() < bytes.len() {
            self.insert(name, &compressed, bytes.len())
        } else {
            self.store(name, bytes)
        }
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
        fs::rename(self.target.with_extension("rrpack.tmp"), self.target)
    }
}
