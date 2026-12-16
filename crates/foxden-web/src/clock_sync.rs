//! `ClockSync`: the server's clock as the browser sees it, measured with
//! `GET /GetUtcTime` as jellyfin-web does (NTP's offset and delay), from
//! the sample of the last eight with the shortest round trip.

use std::collections::VecDeque;

use crate::utc_time::UtcTime;

/// Samples kept.
const KEPT: usize = 8;

/// One `GetUtcTime` exchange.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockSample {
    /// When the browser sent the request (its clock).
    pub sent: UtcTime,
    /// `RequestReceptionTime` (the server's clock).
    pub server_received: UtcTime,
    /// `ResponseTransmissionTime` (the server's clock).
    pub server_answered: UtcTime,
    /// When the browser had the answer (its clock).
    pub received: UtcTime,
}

impl ClockSample {
    /// The server's clock minus the browser's, in milliseconds.
    fn offset(&self) -> f64 {
        ((self.server_received - self.sent) + (self.server_answered - self.received)) / 2.0
    }

    /// The time on the wire both ways, in milliseconds.
    fn round_trip(&self) -> f64 {
        (self.received - self.sent) - (self.server_answered - self.server_received)
    }
}

/// The measured difference between the two clocks.
#[derive(Debug, Clone, Default)]
pub struct ClockSync {
    samples: VecDeque<ClockSample>,
}

impl ClockSync {
    pub fn add(&mut self, sample: ClockSample) {
        if self.samples.len() == KEPT {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    fn best(&self) -> Option<&ClockSample> {
        self.samples
            .iter()
            .min_by(|one, other| one.round_trip().total_cmp(&other.round_trip()))
    }

    /// The server's clock minus the browser's, in milliseconds (0 before
    /// any sample).
    pub fn offset(&self) -> f64 {
        self.best().map_or(0.0, ClockSample::offset)
    }

    /// The best sample's round trip, in milliseconds: the ping reported
    /// to the group.
    pub fn round_trip(&self) -> Option<f64> {
        self.best().map(ClockSample::round_trip)
    }

    /// A browser moment on the server's clock.
    pub fn to_server(&self, local: UtcTime) -> UtcTime {
        local + self.offset()
    }

    /// A server moment on the browser's clock.
    pub fn to_local(&self, server: UtcTime) -> UtcTime {
        server - self.offset()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(sent: f64, offset: f64, wire: f64) -> ClockSample {
        ClockSample {
            sent: UtcTime(sent),
            server_received: UtcTime(sent + wire / 2.0 + offset),
            server_answered: UtcTime(sent + wire / 2.0 + offset + 1.0),
            received: UtcTime(sent + wire + 1.0),
        }
    }

    #[test]
    fn the_shortest_round_trip_wins() {
        let mut clock = ClockSync::default();
        assert!(
            (clock.offset()).abs() < f64::EPSILON,
            "no samples, no offset"
        );
        clock.add(sample(1000.0, 5000.0, 40.0));
        // A slow exchange, its answer delayed one way: a worse estimate.
        let mut skewed = sample(2000.0, 5000.0, 40.0);
        skewed.received = skewed.received + 400.0;
        clock.add(skewed);
        assert!((clock.offset() - 5000.0).abs() < 0.01, "{}", clock.offset());
        assert_eq!(clock.round_trip(), Some(40.0));
        assert_eq!(clock.to_local(UtcTime(15_000.0)), UtcTime(10_000.0));
        for at in 0..KEPT {
            #[expect(clippy::cast_precision_loss, reason = "a small count")]
            clock.add(sample(3000.0 + at as f64, 7000.0, 100.0));
        }
        assert!(
            (clock.offset() - 7000.0).abs() < 0.01,
            "old samples dropped: {}",
            clock.offset()
        );
    }
}
