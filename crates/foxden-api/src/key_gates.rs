//! `KeyGates`: one turn at a time per key (a media source's subtitle
//! cache, its attachment folder), so that work on the same files waits
//! for the work already running instead of racing it. A key's gate is
//! forgotten once nobody holds or waits for it.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use tokio::sync::OwnedMutexGuard;

/// A key's turn to run.
type Gate = Arc<tokio::sync::Mutex<()>>;

/// The gates of the keys in use.
#[derive(Debug)]
pub struct KeyGates<K> {
    gates: Mutex<HashMap<K, Gate>>,
}

/// A turn held: the next waiter for the key goes when it drops.
pub struct Turn<'a, K: Eq + Hash + Clone> {
    gates: &'a KeyGates<K>,
    key: K,
    guard: Option<OwnedMutexGuard<()>>,
}

impl<K: Eq + Hash + Clone> Default for KeyGates<K> {
    fn default() -> Self {
        Self {
            gates: Mutex::new(HashMap::new()),
        }
    }
}

impl<K: Eq + Hash + Clone> KeyGates<K> {
    /// Waits for `key`'s turn.
    pub async fn turn(&self, key: K) -> Turn<'_, K> {
        let guard = self.gate(&key).lock_owned().await;
        Turn {
            gates: self,
            key,
            guard: Some(guard),
        }
    }

    /// Waits for `key`'s turn on a blocking thread.
    ///
    /// # Panics
    /// When called inside an async context (tokio's rule).
    pub fn blocking_turn(&self, key: K) -> Turn<'_, K> {
        let guard = self.gate(&key).blocking_lock_owned();
        Turn {
            gates: self,
            key,
            guard: Some(guard),
        }
    }

    fn gates(&self) -> MutexGuard<'_, HashMap<K, Gate>> {
        self.gates
            .lock()
            .expect("no code panics while holding the gate map")
    }

    fn gate(&self, key: &K) -> Gate {
        Arc::clone(self.gates().entry(key.clone()).or_default())
    }

    /// Forgets `key`'s gate once nobody else holds or waits for it.
    fn release(&self, key: &K, gate: &Gate) {
        let mut gates = self.gates();
        // The map's copy and `gate` are the only ones left.
        if Arc::strong_count(gate) == 2 {
            gates.remove(key);
        }
    }
}

impl<K: Eq + Hash + Clone> Drop for Turn<'_, K> {
    fn drop(&mut self) {
        if let Some(guard) = self.guard.take() {
            let gate = Arc::clone(OwnedMutexGuard::mutex(&guard));
            drop(guard);
            self.gates.release(&self.key, &gate);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn one_turn_per_key_and_gates_are_forgotten() {
        let gates: Arc<KeyGates<u8>> = Arc::new(KeyGates::default());
        let first = gates.turn(1).await;
        // Another key goes at once.
        drop(gates.turn(2).await);
        let waiting = {
            let gates = Arc::clone(&gates);
            tokio::spawn(async move { drop(gates.turn(1).await) })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!waiting.is_finished(), "the same key waits");
        drop(first);
        waiting.await.expect("the waiter ran");
        assert!(gates.gates().is_empty(), "no gate is kept");
    }
}
