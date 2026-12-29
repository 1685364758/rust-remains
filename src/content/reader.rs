//! Native files share a cursor. A web read pins only the pages used by that job.
use std::{io, path::Path};

#[cfg(not(target_arch = "wasm32"))]
pub(super) struct PackReader(std::sync::Mutex<std::fs::File>);

#[cfg(not(target_arch = "wasm32"))]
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

#[cfg(target_arch = "wasm32")]
pub(crate) fn web_asset(key: &str) -> io::Result<js_sys::Uint8Array> {
    #[wasm_bindgen::prelude::wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_name = remainsAsset)]
        fn asset(path: &str) -> Option<js_sys::Uint8Array>;
    }
    asset(key).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, key.to_owned()))
}

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
extern "C" {
    type Pages;
    #[wasm_bindgen(js_name = remainsOpen)]
    fn open_pack(path: &str) -> Option<Pages>;
    #[wasm_bindgen(method, getter)]
    fn length(this: &Pages) -> u32;
    #[wasm_bindgen(method)]
    fn subarray(this: &Pages, start: u32, end: u32) -> js_sys::Uint8Array;
    #[wasm_bindgen(method)]
    fn select(this: &Pages, offsets: &[u32]) -> js_sys::Promise;
}

#[cfg(target_arch = "wasm32")]
pub(super) struct PackReader(Pages);

#[cfg(target_arch = "wasm32")]
impl PackReader {
    pub(super) fn open(path: &Path) -> io::Result<(Self, u64)> {
        let data = open_pack(path.to_str().ok_or_else(|| super::invalid("pack path"))?)
            .ok_or_else(|| super::invalid(format!("missing {}", path.display())))?;
        let len = data.length().into();
        Ok((Self(data), len))
    }

    pub(super) fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        // Directory bounds have already been checked against this array's length.
        let start = offset as u32;
        self.0
            .subarray(start, start + buf.len() as u32)
            .copy_to(buf);
        Ok(())
    }
}

#[cfg(target_arch = "wasm32")]
impl super::Pack {
    pub(crate) fn prefetch(&self, keys: impl Iterator<Item = String>) {
        let offsets: Vec<_> = keys
            .filter_map(|key| self.entries.get(&key).map(|e| e.offset as u32))
            .collect();
        let _ = self.file.0.select(&offsets);
    }

    pub(super) async fn resident(
        &self,
        keys: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> io::Result<Self> {
        let offsets = keys
            .into_iter()
            .map(|key| self.entry(key.as_ref()).map(|e| e.offset as u32))
            .collect::<io::Result<Vec<_>>>()?;
        let pages = self
            .file
            .0
            .select(&offsets)
            .await
            .map_err(|e| io::Error::other(format!("loading pack pages: {e:?}")))?;
        Ok(Self {
            file: PackReader(pages.unchecked_into()),
            entries: self.entries.clone(),
        })
    }
}
