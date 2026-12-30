//! Native reads share one file cursor per pack.
use std::{io, path::Path};

pub(super) struct PackReader(std::sync::Mutex<std::fs::File>);

pub(super) async fn yield_to_host() {}

// Every entry is addressable on disk. Leave speculative names unevaluated.
impl super::Pack {
    #[cfg(feature = "client")]
    pub(crate) fn prefetch(&self, _: impl Iterator<Item = String>) {}

    pub(super) async fn resident(
        &self,
        _: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> io::Result<&Self> {
        Ok(self)
    }
}

impl PackReader {
    pub(super) fn open(path: &Path) -> io::Result<(Self, u64)> {
        let file = std::fs::File::open(path)?;
        let len = file.metadata()?.len();
        Ok((Self(file.into()), len))
    }

    pub(super) fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        use io::{Read, Seek, SeekFrom};
        let mut file = self
            .0
            .lock()
            .map_err(|_| io::Error::other("pack lock poisoned"))?;
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(buf)
    }
}
