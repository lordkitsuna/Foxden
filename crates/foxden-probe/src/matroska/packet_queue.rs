//! `PacketQueue`: the demuxer's packets in file order, where the frames
//! of a laced block that no duration times wait for their track's next
//! block (and every packet after them waits with them).

use std::collections::VecDeque;

use crate::packet::Packet;

/// A queued packet.
#[derive(Debug)]
struct Entry {
    packet: Packet,
    /// A frame whose time is not known yet.
    held: bool,
}

/// Whether a queued frame waits for its time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Ready,
    Held,
}

/// The time given to a held frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameTime {
    pub pts: Option<i64>,
    pub duration: Option<i64>,
}

/// Packets in file order; none leaves before the held frames ahead of it.
#[derive(Debug, Default)]
pub struct PacketQueue {
    entries: VecDeque<Entry>,
    /// The bytes of the queued packets' data.
    bytes: usize,
    /// How many entries are held.
    held: usize,
}

impl PacketQueue {
    /// Queues `packet` after the others.
    pub fn push(&mut self, packet: Packet, hold: Hold) {
        self.bytes = self.bytes.saturating_add(packet.data.len());
        let held = hold == Hold::Held;
        if held {
            self.held += 1;
        }
        self.entries.push_back(Entry { packet, held });
    }

    /// The first packet, unless it waits for its time.
    pub fn pop(&mut self) -> Option<Packet> {
        if self.entries.front()?.held {
            return None;
        }
        let entry = self.entries.pop_front()?;
        self.bytes = self.bytes.saturating_sub(entry.packet.data.len());
        Some(entry.packet)
    }

    /// Whether any frame waits for its time.
    pub fn is_holding(&self) -> bool {
        self.held > 0
    }

    /// The bytes of the queued packets' data.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Drops every packet.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
        self.held = 0;
    }

    /// Keeps only the packets of `streams`.
    pub fn retain_streams(&mut self, streams: &[usize]) {
        self.entries
            .retain(|entry| streams.contains(&entry.packet.stream_index));
        self.bytes = 0;
        self.held = 0;
        for entry in &self.entries {
            self.bytes = self.bytes.saturating_add(entry.packet.data.len());
            self.held += usize::from(entry.held);
        }
    }

    /// Gives the held frames of `stream`, in order, the times of `times`
    /// (frames past its end keep no time), and lets them go.
    pub fn release(&mut self, stream: usize, times: &[FrameTime]) {
        let mut times = times.iter();
        for entry in &mut self.entries {
            if !entry.held || entry.packet.stream_index != stream {
                continue;
            }
            let time = times.next().copied().unwrap_or(FrameTime {
                pts: None,
                duration: None,
            });
            entry.packet.pts = time.pts;
            entry.packet.duration = time.duration;
            entry.held = false;
            self.held -= 1;
        }
    }

    /// Lets every held frame go with the time it was queued with.
    pub fn release_rest(&mut self) {
        for entry in &mut self.entries {
            entry.held = false;
        }
        self.held = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(stream_index: usize, data: &[u8]) -> Packet {
        Packet {
            stream_index,
            pts: None,
            dts: None,
            duration: None,
            keyframe: true,
            data: data.to_vec(),
        }
    }

    #[test]
    fn held_frames_keep_later_packets_back() {
        let mut queue = PacketQueue::default();
        queue.push(packet(0, b"a"), Hold::Ready);
        queue.push(packet(1, b"held"), Hold::Held);
        queue.push(packet(0, b"b"), Hold::Ready);
        queue.push(packet(1, b"held"), Hold::Held);
        assert_eq!(queue.pop().map(|packet| packet.data), Some(b"a".to_vec()));
        assert_eq!(queue.pop(), None, "a held frame is next");
        assert!(queue.is_holding(), "two held");
        assert_eq!(queue.bytes(), 9, "the bytes still queued");
        let times = [FrameTime {
            pts: Some(10),
            duration: Some(5),
        }];
        queue.release(1, &times);
        assert!(!queue.is_holding(), "all released");
        let mut found = Vec::new();
        while let Some(packet) = queue.pop() {
            found.push((packet.stream_index, packet.pts, packet.duration));
        }
        assert_eq!(
            found,
            [(1, Some(10), Some(5)), (0, None, None), (1, None, None)],
            "file order kept; a frame past the times gets none"
        );
        assert_eq!(queue.bytes(), 0, "emptied");
    }

    #[test]
    fn dropped_streams_take_their_held_frames() {
        let mut queue = PacketQueue::default();
        queue.push(packet(1, b"held"), Hold::Held);
        queue.push(packet(0, b"a"), Hold::Ready);
        queue.retain_streams(&[0]);
        assert!(!queue.is_holding(), "the held stream is gone");
        assert_eq!(queue.bytes(), 1, "one byte left");
        assert_eq!(queue.pop().map(|packet| packet.stream_index), Some(0));
    }
}
