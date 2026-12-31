//! A web read pins only the pages used by that job.
use std::{io, path::Path};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    type Pages;
    #[wasm_bindgen(js_name = remainsOpen)]
    fn open_pack(path: &str) -> Option<Pages>;
    #[wasm_bindgen(js_name = remainsYield)]
    fn yield_to_browser() -> js_sys::Promise;
    #[wasm_bindgen(method, getter)]
    fn length(this: &Pages) -> u32;
    #[wasm_bindgen(method)]
    fn subarray(this: &Pages, start: u32, end: u32) -> js_sys::Uint8Array;
    #[wasm_bindgen(method)]
    fn prefetch(this: &Pages, offset: u32) -> bool;
    #[wasm_bindgen(method)]
    fn select(this: &Pages, offsets: &[u32]) -> js_sys::Promise;
}

pub(super) struct PackReader(Pages);

pub(super) async fn yield_to_host() {
    let _ = yield_to_browser().await;
}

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

impl super::Pack {
    // Missing pages stay speculative. Only already resident images may
    // enter the normal loader while the player is still choosing an exit.
    pub(crate) fn ready_or_prefetch(&self, path: &str) -> bool {
        self.entries
            .get(path)
            .is_some_and(|e| self.file.0.prefetch(e.offset as u32))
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
