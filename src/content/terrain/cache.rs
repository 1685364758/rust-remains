//! Shared across asset loads. Decoded images and untinted material bands
//! use separate quotas so one-off strips cannot evict shared textures.
//! Decode and paint outside the cache lock.
use super::{
    Materials, Pack, Stamp, invalid,
    material::{Job, Mask},
};
use crate::content::bitmap;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    sync::{Arc, Mutex, OnceLock},
};

const MIB: usize = 1024 * 1024;
pub(super) const BAND_BYTES: usize = 20 * MIB;
type Pixels = Arc<Vec<u8>>;
type Pending = Arc<OnceLock<io::Result<Pixels>>>;

struct Store<K> {
    pages: HashMap<K, (u64, Pixels)>,
    pending: HashMap<K, Pending>,
    recency: BTreeMap<u64, K>,
    size: usize,
    clock: u64,
}

impl<K> Default for Store<K> {
    fn default() -> Self {
        Self {
            pages: HashMap::new(),
            pending: HashMap::new(),
            recency: BTreeMap::new(),
            size: 0,
            clock: 0,
        }
    }
}

impl<K: Eq + std::hash::Hash> Store<K> {
    fn get(&mut self, key: &K) -> Option<Pixels> {
        let (last, data) = self.pages.get_mut(key)?;
        self.clock += 1;
        let key = self.recency.remove(last).unwrap();
        *last = self.clock;
        self.recency.insert(self.clock, key);
        Some(data.clone())
    }
}

#[derive(Default)]
pub(super) struct Cache {
    images: Mutex<Store<Stamp>>,
    bands: Mutex<Store<Arc<Job>>>,
    masks: Mutex<HashMap<u8, Arc<Mask>>>,
}

impl Cache {
    pub(super) fn mask(&self, pack: &Pack, id: u8) -> io::Result<Arc<Mask>> {
        if let Some(mask) = self.masks.lock().unwrap().get(&id) {
            return Ok(mask.clone());
        }
        let data = pack.read(&format!("terrain/mask/{id}"))?;
        let mask = Arc::new(Mask::decode(&data)?);
        Ok(self.masks.lock().unwrap().entry(id).or_insert(mask).clone())
    }

    pub(super) async fn images(
        &self,
        pack: &Pack,
        stamps: HashSet<Stamp>,
        budget: &mut super::Budget,
    ) -> io::Result<HashMap<Stamp, Pixels>> {
        // Pin hits for this draw before loading misses can evict them.
        let mut pages = HashMap::with_capacity(stamps.len());
        let mut jobs = Vec::new();
        {
            let mut images = self.images.lock().unwrap();
            for stamp in stamps {
                if let Some(image) = images.get(&stamp) {
                    pages.insert(stamp, image);
                } else {
                    jobs.push(stamp);
                }
            }
        }
        budget.checkpoint().await;
        if !jobs.is_empty() {
            jobs.sort_unstable_by_key(|s| std::cmp::Reverse(s.width.saturating_mul(s.height)));
            #[cfg(target_arch = "wasm32")]
            let pack = pack
                .resident(jobs.iter().map(|s| format!("terrain/stamp/{}", s.index)))
                .await?;
            pages.extend(
                budget
                    .map(jobs, |stamp| {
                        let pixels = cached(&self.images, 44 * MIB, stamp, || {
                            let bytes = pack.read(&format!("terrain/stamp/{}", stamp.index))?;
                            let (w, h, image) = bitmap::decode(&bytes)?;
                            if (w as usize, h as usize) != (stamp.width, stamp.height) {
                                return Err(invalid("invalid terrain image dimensions"));
                            }
                            Ok(image)
                        })?;
                        Ok((stamp, pixels))
                    })
                    .await?,
            );
        }
        Ok(pages)
    }

    pub(super) fn paint(&self, job: &Arc<Job>, bank: &Materials) -> io::Result<Pixels> {
        cached(&self.bands, BAND_BYTES, job.clone(), || Ok(job.draw(bank)))
    }
}

fn cached<K: Clone + Eq + std::hash::Hash>(
    cache: &Mutex<Store<K>>,
    limit: usize,
    key: K,
    load: impl FnOnce() -> io::Result<Vec<u8>>,
) -> io::Result<Pixels> {
    let mut store = cache.lock().unwrap();
    if let Some(data) = store.get(&key) {
        return Ok(data);
    }
    store.clock += 1;
    let now = store.clock;
    // Competing rooms share this attempt only. The loader runs outside
    // the store lock and a failed read stays retryable.
    let pending = store.pending.entry(key.clone()).or_default().clone();
    drop(store);
    let result = pending.get_or_init(|| {
        let loaded = load();
        let mut store = cache.lock().unwrap();
        store.pending.remove(&key);
        let bytes = Arc::new(loaded?);
        if bytes.capacity() <= limit {
            while store.size + bytes.capacity() > limit {
                let (_, oldest) = store.recency.pop_first().unwrap();
                store.size -= store.pages.remove(&oldest).unwrap().1.capacity();
            }
            store.size += bytes.capacity();
            store.recency.insert(now, key.clone());
            store.pages.insert(key, (now, bytes.clone()));
        }
        Ok(bytes)
    });
    result
        .as_ref()
        .map(Arc::clone)
        .map_err(|e| io::Error::new(e.kind(), e.to_string()))
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn rooms_share_a_decode_and_can_retry_a_failed_read() {
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };
    let store = Mutex::new(Store::default());
    let err = cached(&store, 4, 1, || Err(io::ErrorKind::UnexpectedEof.into())).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);

    let start = Barrier::new(2);
    let decodes = AtomicUsize::new(0);
    let request = || {
        start.wait();
        cached(&store, 4, 1, || {
            decodes.fetch_add(1, Ordering::Relaxed);
            Ok(vec![0; 4])
        })
        .unwrap()
    };
    std::thread::scope(|scope| {
        let other = scope.spawn(request);
        assert!(Arc::ptr_eq(&request(), &other.join().unwrap()));
    });
    assert_eq!(decodes.into_inner(), 1);
}
