//! Adaptive jitter buffer for inbound voice.
//!
//! Packets are ordered by an extended (wrap-safe) sequence number. The target
//! depth adapts to observed reordering/loss so a clean network keeps latency
//! low while a jumpy one trades latency for continuity.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Default)]
pub struct JitterStats {
    pub received: u64,
    pub lost: u64,
    pub late: u64,
    pub reordered: u64,
    pub played: u64,
    pub depth: usize,
    pub target: usize,
    /// Highest latency seen, in packets of 20 ms.
    pub peak_latency_packets: usize,
}

#[derive(Debug)]
pub struct JitterBuffer {
    packets: BTreeMap<i64, Vec<u8>>,
    next: Option<i64>,
    highest: i64,
    /// The 16-bit sequence that `highest` was derived from.
    anchor_seq: u16,
    primed: bool,
    target: i64,
    min_target: i64,
    max_target: i64,
    stats: JitterStats,
}

impl JitterBuffer {
    pub fn new(target_packets: usize) -> Self {
        let target = target_packets.clamp(1, 20) as i64;
        JitterBuffer {
            packets: BTreeMap::new(),
            next: None,
            highest: 0,
            anchor_seq: 0,
            primed: false,
            target,
            min_target: 1,
            max_target: 12,
            stats: JitterStats {
                target: target as usize,
                ..Default::default()
            },
        }
    }

    pub fn stats(&self) -> JitterStats {
        JitterStats {
            depth: self.packets.len(),
            target: self.target as usize,
            ..self.stats
        }
    }

    pub fn target_packets(&self) -> i64 {
        self.target
    }

    pub fn clear(&mut self) {
        self.packets.clear();
        self.next = None;
        self.primed = false;
        self.highest = 0;
        self.anchor_seq = 0;
    }

    /// Extend a 16-bit sequence number to a monotonic counter.
    fn extend(&mut self, seq: u16) -> i64 {
        if !self.primed {
            self.primed = true;
            self.anchor_seq = seq;
            self.highest = seq as i64;
            return self.highest;
        }
        let mut diff = seq as i64 - self.anchor_seq as i64;
        if diff > 32_768 {
            diff -= 65_536;
        } else if diff < -32_768 {
            diff += 65_536;
        }
        let ext = self.highest + diff;
        if ext > self.highest {
            self.highest = ext;
            self.anchor_seq = seq;
        }
        ext
    }

    pub fn push(&mut self, seq: u16, payload: Vec<u8>) -> bool {
        let ext = self.extend(seq);
        if self.next.is_none() {
            self.next = Some(ext);
        }
        if ext < self.next.unwrap_or(ext) {
            self.stats.late += 1;
            return false;
        }
        if self.packets.contains_key(&ext) {
            self.stats.late += 1;
            return false;
        }
        if self.packets.keys().next().is_some_and(|k| ext < *k) {
            self.stats.reordered += 1;
            // A packet arrived below the current head: tighten the target a bit.
            self.target = (self.target - 1).max(self.min_target);
        }
        self.packets.insert(ext, payload);
        self.stats.received += 1;
        let latency = (self.packets.len() as i64 - self.target).max(0) as usize;
        self.stats.peak_latency_packets = self.stats.peak_latency_packets.max(latency);

        // Grow the target if the buffer keeps running dry.
        if self.packets.len() as i64 > self.target + 3 {
            self.target = (self.target + 1).min(self.max_target);
        }
        true
    }

    /// Take the next in-order payload, if it is due.
    pub fn pop(&mut self) -> Option<(i64, Vec<u8>)> {
        let next = self.next?;
        if let Some(payload) = self.packets.remove(&next) {
            self.next = Some(next + 1);
            self.stats.played += 1;
            return Some((next, payload));
        }
        // The expected packet is missing. Wait while the buffer is still shallow,
        // otherwise skip ahead and count the gap as loss.
        if self.packets.is_empty() {
            return None;
        }
        let first = *self.packets.keys().next()?;
        // Skip the gap when it is wider than the target depth, or when more
        // packets arrived past it than the buffer is meant to hold: at that
        // point the missing packet is not merely late, it is lost.
        if first - next > self.target || self.packets.len() as i64 > self.target {
            let gap = (first - next) as u64;
            self.stats.lost += gap;
            self.next = Some(first);
            self.target = (self.target + 1).min(self.max_target);
            return self.pop();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reorders_and_plays_in_sequence() {
        let mut jb = JitterBuffer::new(2);
        assert!(jb.push(1, vec![1]));
        assert!(jb.push(3, vec![3]));
        assert!(jb.push(2, vec![2]));
        let mut seen = Vec::new();
        // Push 4 so the buffer has enough depth to release.
        jb.push(4, vec![4]);
        while let Some((_, p)) = jb.pop() {
            seen.push(p[0]);
        }
        assert_eq!(&seen, &[1, 2, 3, 4]);
    }

    #[test]
    fn skips_permanent_gaps() {
        let mut jb = JitterBuffer::new(1);
        jb.push(10, vec![10]);
        // Packet 11 never arrives; 12..16 do.
        for seq in 12..=16u16 {
            jb.push(seq, vec![seq as u8]);
        }
        let mut seen = Vec::new();
        for _ in 0..10 {
            if let Some((_, p)) = jb.pop() {
                seen.push(p[0]);
            }
        }
        assert!(seen.contains(&10));
        assert!(seen.contains(&16), "must not stall forever on a lost packet");
        assert!(jb.stats().lost >= 1);
    }

    #[test]
    fn handles_sequence_wraparound() {
        let mut jb = JitterBuffer::new(1);
        jb.push(65_534, vec![1]);
        jb.push(65_535, vec![2]);
        jb.push(0, vec![3]);
        jb.push(1, vec![4]);
        let mut seen = Vec::new();
        for _ in 0..4 {
            if let Some((_, p)) = jb.pop() {
                seen.push(p[0]);
            }
        }
        assert_eq!(seen, vec![1, 2, 3, 4]);
    }

    #[test]
    fn drops_late_duplicates() {
        let mut jb = JitterBuffer::new(1);
        assert!(jb.push(5, vec![5]));
        assert!(!jb.push(5, vec![5]));
        assert_eq!(jb.stats().late, 1);
    }
}
