//! `KeyGates`: one turn at a time per key (a media source's subtitle
//! cache, its attachment folder), so that work on the same files waits
//! for the work already running instead of racing it. A key's gate is
//! forgotten once nobody holds or waits for it: each gate counts the
//! turns asked for it, and a turn counts itself out when it drops,
//! held or still waiting (a cancelled waiter too; audit, 2026-12-25).

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use tokio::sync::OwnedMutexGuard;

/// A key's turn to run.
type Gate = Arc<tokio::sync::Mutex<()>>;

/// A key's gate and how many turns hold or wait for it.
#[derive(Debug, Default)]
struct GateEntry {
    gate: Gate,
    turns: usize,
}

/// The gates of the keys in use.
#[derive(Debug)]
pub struct KeyGates<K> {
    gates: Mutex<HashMap<K, GateEntry>>,
}

/// A turn held (or waited for, inside [`KeyGates::turn`]): the next
/// waiter for the key goes when it drops.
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
        let gate = self.enter(&key);
        // Counted out when dropped, even if this future is dropped while
        // it waits.
        let mut turn = Turn {
            gates: self,
            key,
            guard: None,
        };
        turn.guard = Some(gate.lock_owned().await);
        turn
    }

    fn gates(&self) -> MutexGuard<'_, HashMap<K, GateEntry>> {
        self.gates
            .lock()
            .expect("no code panics while holding the gate map")
    }

    /// `key`'s gate, with one more turn counted.
    fn enter(&self, key: &K) -> Gate {
        let mut gates = self.gates();
        let entry = gates.entry(key.clone()).or_default();
        entry.turns += 1;
        Arc::clone(&entry.gate)
    }

    /// Counts a turn of `key` out, forgetting the gate after the last.
    fn leave(&self, key: &K) {
        let mut gates = self.gates();
        if let Some(entry) = gates.get_mut(key) {
            entry.turns = entry.turns.saturating_sub(1);
            if entry.turns == 0 {
                gates.remove(key);
            }
        }
    }
}

impl<K: Eq + Hash + Clone> Drop for Turn<'_, K> {
    fn drop(&mut self) {
        drop(self.guard.take());
        self.gates.leave(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::pin;
    use std::task::Context;
    use std::task::Poll;
    use std::task::Waker;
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

    #[tokio::test]
    async fn a_waiter_cancelled_after_the_release_keeps_no_gate() {
        let gates: KeyGates<u8> = KeyGates::default();
        let first = gates.turn(1).await;
        let mut context = Context::from_waker(Waker::noop());
        {
            let mut waiter = pin!(gates.turn(1));
            assert!(
                waiter.as_mut().poll(&mut context).is_pending(),
                "the same key waits"
            );
            // Released: the turn passes to the waiter, which is dropped
            // before it is polled again.
            drop(first);
        }
        assert!(gates.gates().is_empty(), "no gate is kept");
        let again = gates.turn(1);
        let mut again = pin!(again);
        assert!(
            matches!(again.as_mut().poll(&mut context), Poll::Ready(_)),
            "the key is free"
        );
    }
}
