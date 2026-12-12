//! Single-flight async request deduplicator built on `tokio::sync::watch`.
//!
//! Ported from `koma-server/core/src/pages/cache.rs`: concurrent callers requesting
//! the same key await the single in-flight fetch, with automatic map cleanup in `Drop`
//! if the leader task is cancelled.

use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::watch;

type Receiver<T> = watch::Receiver<Option<T>>;

pub struct Flights<T>(Mutex<HashMap<String, Receiver<T>>>);

impl<T: Clone> Flights<T> {
    pub fn new() -> Self {
        Self(Mutex::new(HashMap::new()))
    }

    /// Claim leadership for `key`, or wait for an existing in-flight leader to finish.
    /// Returns `Ok(Flight)` if this caller is the leader, or `Err(T)` with the shared result
    /// if an existing leader completed.
    pub async fn claim(&self, key: String) -> Result<Flight<'_, T>, T> {
        loop {
            let mut receiver = {
                let mut entries = self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(receiver) = entries.get(&key) {
                    receiver.clone()
                } else {
                    let (sender, receiver) = watch::channel(None);
                    entries.insert(key.clone(), receiver);
                    return Ok(Flight {
                        flights: self,
                        key,
                        sender: Some(sender),
                    });
                }
            };
            if receiver.changed().await.is_ok()
                && let Some(result) = receiver.borrow_and_update().clone()
            {
                return Err(result);
            }
        }
    }
}

impl<T: Clone> Default for Flights<T> {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Flight<'a, T> {
    flights: &'a Flights<T>,
    key: String,
    sender: Option<watch::Sender<Option<T>>>,
}

impl<T: Clone> Flight<'_, T> {
    /// Complete the flight and broadcast `result` to any waiting callers.
    pub fn finish(mut self, result: T) -> T {
        if let Some(sender) = self.remove()
            && sender.receiver_count() > 0
        {
            let _ = sender.send(Some(result.clone()));
        }
        result
    }
}

impl<T> Flight<'_, T> {
    fn remove(&mut self) -> Option<watch::Sender<Option<T>>> {
        let sender = self.sender.take()?;
        self.flights
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key);
        Some(sender)
    }
}

impl<T> Drop for Flight<'_, T> {
    fn drop(&mut self) {
        self.remove();
    }
}

#[cfg(test)]
mod tests {
    use super::Flights;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test(flavor = "current_thread")]
    async fn deduplicates_concurrent_callers() {
        let flights: Arc<Flights<String>> = Arc::new(Flights::new());
        let calls = Arc::new(AtomicUsize::new(0));

        let f1 = Arc::clone(&flights);
        let c1 = Arc::clone(&calls);
        let h1 = tokio::spawn(async move {
            match f1.claim("k1".into()).await {
                Ok(flight) => {
                    c1.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    flight.finish("ok".to_string())
                }
                Err(v) => v,
            }
        });

        let f2 = Arc::clone(&flights);
        let c2 = Arc::clone(&calls);
        let h2 = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            match f2.claim("k1".into()).await {
                Ok(flight) => {
                    c2.fetch_add(1, Ordering::SeqCst);
                    flight.finish("ok2".to_string())
                }
                Err(v) => v,
            }
        });

        let (r1, r2) = tokio::join!(h1, h2);
        assert_eq!(r1.unwrap(), "ok");
        assert_eq!(r2.unwrap(), "ok");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
