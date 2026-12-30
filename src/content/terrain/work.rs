//! The asset loader may run on the browser's event loop. Give input and
//! rendering a turn at boundaries where no cache lock or worker is held.
//! Native and synchronous tools use the same pipeline without yielding.
use crate::content::reader;
use bevy::platform::time::Instant;

#[derive(Default)]
pub(super) struct Budget {
    started: Option<Instant>,
}

impl Budget {
    #[cfg(feature = "client")]
    pub(super) fn interactive() -> Self {
        Self {
            started: crate::content::STREAMED.then(Instant::now),
        }
    }

    pub(super) async fn checkpoint(&mut self) {
        if let Some(start) = &mut self.started
            && start.elapsed().as_millis() >= 5
        {
            reader::yield_to_host().await;
            *start = Instant::now();
        }
    }

    /// Native workers own independent destinations. A single worker can
    /// yield between destinations without holding a cache lock.
    pub(super) async fn map<T: Send, R: Send + 'static>(
        &mut self,
        jobs: impl IntoIterator<Item = T>,
        draw: impl Fn(T) -> std::io::Result<R> + Sync,
    ) -> std::io::Result<Vec<R>> {
        let pool = super::AsyncComputeTaskPool::get();
        if pool.thread_num() == 1 {
            let mut results = Vec::new();
            for job in jobs {
                results.push(draw(job)?);
                self.checkpoint().await;
            }
            Ok(results)
        } else {
            let draw = &draw;
            pool.scope(|s| {
                for job in jobs {
                    s.spawn(async move { draw(job) });
                }
            })
            .into_iter()
            .collect()
        }
    }
}
