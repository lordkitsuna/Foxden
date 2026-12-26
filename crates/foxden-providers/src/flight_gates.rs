//! `FlightGates`: one piece of outside work per key at a time. A
//! request holds its key's gate while it fetches; a second request for
//! the key waits, then finds what the first kept (a cached copy, a
//! cached answer or failure) instead of asking again.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use tokio::sync::OwnedMutexGuard;

/// Past this many keys with a gate, the gates nobody holds go.
const MAX_GATES: usize = 1024;

/// A gate per key.
#[derive(Debug, Default)]
pub(crate) struct FlightGates {
    gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// A key's gate, held. Dropping it (also with the request it belongs
/// to) lets the next waiter in, and forgets the gate when none waits.
pub(crate) struct HeldGate<'a> {
    gates: &'a FlightGates,
    key: String,
    gate: Arc<tokio::sync::Mutex<()>>,
    guard: Option<OwnedMutexGuard<()>>,
}

impl FlightGates {
    /// Waits for the gate of `key`.
    pub(crate) async fn enter(&self, key: &str) -> HeldGate<'_> {
        let gate = {
            let mut gates = self.gates.lock().unwrap_or_else(PoisonError::into_inner);
            if gates.len() >= MAX_GATES {
                // Gates only the map holds: a request dropped while it
                // waited left its gate behind.
                gates.retain(|_, gate| Arc::strong_count(gate) > 1);
            }
            Arc::clone(gates.entry(key.to_owned()).or_default())
        };
        let guard = Arc::clone(&gate).lock_owned().await;
        HeldGate {
            gates: self,
            key: key.to_owned(),
            gate,
            guard: Some(guard),
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.gates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

impl Drop for HeldGate<'_> {
    fn drop(&mut self) {
        drop(self.guard.take());
        let mut gates = self
            .gates
            .gates
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Only the map's reference and this one: nobody waits.
        let is_kept = gates
            .get(&self.key)
            .is_some_and(|kept| Arc::ptr_eq(kept, &self.gate));
        if is_kept && Arc::strong_count(&self.gate) <= 2 {
            gates.remove(&self.key);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn a_second_request_waits_for_the_first() {
        let gates = Arc::new(FlightGates::default());
        let first = gates.enter("a").await;
        let waiting = {
            let gates = Arc::clone(&gates);
            tokio::spawn(async move {
                let _second = gates.enter("a").await;
            })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished(), "the second waits");
        let other = gates.enter("b").await;
        drop(other);
        drop(first);
        waiting.await.expect("the second gets in");
        assert_eq!(gates.len(), 0, "gates nobody holds are forgotten");
    }
}
