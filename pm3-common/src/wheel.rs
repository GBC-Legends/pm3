//! A hierarchical timer wheel, like tokio's: many timers with 1 ms
//! resolution, inserted and cancelled in O(1), and the next deadline known
//! exactly so the owner can sleep until it.
//!
//! Six levels of 64 slots. A slot of level 0 is 1 ms wide, of level 1 64 ms,
//! then about 4.1 s, 4.4 min, 4.7 h and 12.4 days; level 5 as a whole spans
//! 2^36 ms (about 795 days). A timer sits in the lowest level whose slot
//! tells it apart from the wheel's current time, and moves down a level each
//! time the wheel reaches its slot, until it fires from level 0. Timers
//! further away than the wheel spans wait in an overflow list, which is
//! looked at again whenever the top level wraps around.
//!
//! The wheel is plain data: the owner tells it what time it is with
//! [`Wheel::advance`]. Time is in milliseconds on a monotonic clock and never
//! goes backwards for the wheel.

use std::cell::Cell;
use std::collections::BTreeSet;

const LEVELS: usize = 6;
const SLOTS: usize = 64;
/// Bits of the deadline each level looks at.
const BITS: u32 = 6;
/// What the levels span together: 2^36 ms.
const RANGE: u64 = 1 << (BITS * LEVELS as u32);
/// The end of a slot list.
const NIL: u32 = u32::MAX;

/// A timer in a [`Wheel`], to cancel it. Ids of fired or cancelled timers
/// are never mistaken for later ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TimerId(u64);

#[derive(Debug, Clone, Copy)]
enum Place {
    Free,
    Slot {
        level: u8,
        slot: u8,
    },
    /// In `outside`: overdue when inserted, or past the wheel's range.
    Outside,
}

#[derive(Debug)]
struct Entry<T> {
    payload: Option<T>,
    deadline: u64,
    /// Insertion order, to fire timers with the same deadline in it.
    seq: u64,
    /// Bumped when the entry is freed, so old ids stop matching.
    generation: u32,
    /// Neighbours in the slot list; `next` also links the free list.
    prev: u32,
    next: u32,
    place: Place,
}

/// Timers carrying a `T` each.
#[derive(Debug)]
pub struct Wheel<T> {
    /// Every timer due at or before this has fired.
    elapsed: u64,
    entries: Vec<Entry<T>>,
    free: u32,
    heads: [[u32; SLOTS]; LEVELS],
    tails: [[u32; SLOTS]; LEVELS],
    /// One bit per slot that holds timers.
    occupied: [u64; LEVELS],
    /// Timers outside the levels, by (deadline, seq, entry): those already
    /// due when inserted, and the overflow list beyond the wheel's range.
    outside: BTreeSet<(u64, u64, u32)>,
    seq: u64,
    len: usize,
    /// [`Wheel::next_deadline`] remembered until the timers change.
    earliest: Cell<Option<Option<u64>>>,
    /// Entries taken out of a slot (kept to save allocations).
    scratch: Vec<u32>,
}

impl<T> Wheel<T> {
    /// An empty wheel whose time is `start_ms`.
    pub fn new(start_ms: u64) -> Self {
        Wheel {
            elapsed: start_ms,
            entries: Vec::new(),
            free: NIL,
            heads: [[NIL; SLOTS]; LEVELS],
            tails: [[NIL; SLOTS]; LEVELS],
            occupied: [0; LEVELS],
            outside: BTreeSet::new(),
            seq: 0,
            len: 0,
            earliest: Cell::new(Some(None)),
            scratch: Vec::new(),
        }
    }

    /// Timers waiting to fire.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The wheel's time: the last `now` given to [`Wheel::advance`].
    pub fn now(&self) -> u64 {
        self.elapsed
    }

    /// Adds a timer firing at `deadline_ms`; one already due fires on the
    /// next [`Wheel::advance`].
    pub fn insert(&mut self, deadline_ms: u64, payload: T) -> TimerId {
        let seq = self.seq;
        self.seq += 1;
        let entry = Entry {
            payload: Some(payload),
            deadline: deadline_ms,
            seq,
            generation: 0,
            prev: NIL,
            next: NIL,
            place: Place::Free,
        };
        let key = if self.free == NIL {
            assert!(self.entries.len() < NIL as usize, "too many timers");
            self.entries.push(entry);
            self.entries.len() - 1
        } else {
            let key = self.free as usize;
            let slot = &mut self.entries[key];
            self.free = slot.next;
            *slot = Entry {
                generation: slot.generation,
                ..entry
            };
            key
        };
        self.place(key);
        self.len += 1;
        if let Some(earliest) = self.earliest.get() {
            let d = earliest.map_or(deadline_ms, |e| e.min(deadline_ms));
            self.earliest.set(Some(Some(d)));
        }
        TimerId(u64::from(self.entries[key].generation) << 32 | key as u64)
    }

    /// Removes a timer that has not fired yet, returning its payload.
    pub fn cancel(&mut self, id: TimerId) -> Option<T> {
        let key = (id.0 & u64::from(u32::MAX)) as usize;
        let entry = self.entries.get(key)?;
        if entry.generation != (id.0 >> 32) as u32 {
            return None;
        }
        let deadline = entry.deadline;
        match entry.place {
            Place::Free => return None,
            Place::Slot { level, slot } => self.unlink(key, level.into(), slot.into()),
            Place::Outside => {
                self.outside.remove(&(deadline, entry.seq, key as u32));
            }
        }
        if self.earliest.get() == Some(Some(deadline)) {
            self.earliest.set(None);
        }
        Some(self.release(key))
    }

    /// The earliest deadline of all timers, exact to the millisecond.
    pub fn next_deadline(&self) -> Option<u64> {
        if let Some(known) = self.earliest.get() {
            return known;
        }
        let wheel = self.next_slot().map(|(level, slot, start)| {
            if level == 0 {
                return start;
            }
            // A slot above level 0 holds a range of deadlines: look at each.
            let mut min = u64::MAX;
            let mut key = self.heads[level][slot];
            while key != NIL {
                let entry = &self.entries[key as usize];
                min = min.min(entry.deadline);
                key = entry.next;
            }
            min
        });
        let outside = self.outside.first().map(|&(d, _, _)| d);
        let earliest = match (wheel, outside) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self.earliest.set(Some(earliest));
        earliest
    }

    /// Moves the wheel's time to `now_ms` and adds every timer due by then
    /// (deadline <= now) to `out`, in deadline order and, for equal
    /// deadlines, in the order they were inserted.
    pub fn advance(&mut self, now_ms: u64, out: &mut Vec<(TimerId, T)>) {
        let now = now_ms.max(self.elapsed);
        loop {
            // Timers that were overdue when inserted come before the rest.
            if let Some(&(d, _, key)) = self.outside.first()
                && d <= self.elapsed
            {
                self.outside.pop_first();
                self.fire(key, out);
                continue;
            }
            if let Some((level, slot, start)) = self.next_slot()
                && start <= now
            {
                self.elapsed = start;
                self.take_slot(level, slot);
                let mut keys = std::mem::take(&mut self.scratch);
                // Due now: all of level 0, and those of a higher slot whose
                // deadline is its first millisecond. The rest move down.
                keys.retain(|&key| {
                    let due = self.entries[key as usize].deadline == start;
                    if !due {
                        self.place(key as usize);
                    }
                    due
                });
                keys.sort_unstable_by_key(|&key| self.entries[key as usize].seq);
                for &key in &keys {
                    self.fire(key, out);
                }
                keys.clear();
                self.scratch = keys;
                continue;
            }
            // The top level wraps: overflow timers within the new range
            // enter the wheel.
            if let Some(&(d, _, _)) = self.outside.first() {
                let epoch = d & !(RANGE - 1);
                if epoch <= now {
                    self.elapsed = self.elapsed.max(epoch);
                    while let Some(&(d, _, key)) = self.outside.first() {
                        if d >= epoch + RANGE {
                            break;
                        }
                        self.outside.pop_first();
                        if d <= self.elapsed {
                            self.fire(key, out);
                        } else {
                            self.place(key as usize);
                        }
                    }
                    continue;
                }
            }
            break;
        }
        self.elapsed = now;
        self.earliest.set(None);
    }

    /// Puts a timer where its deadline belongs, seen from `elapsed`.
    fn place(&mut self, key: usize) {
        let entry = &mut self.entries[key];
        let d = entry.deadline;
        // The highest bit in which the deadline differs from now picks the
        // level; slot bits below it do not matter.
        let masked = (self.elapsed ^ d) | (SLOTS as u64 - 1);
        if d <= self.elapsed || masked >= RANGE {
            entry.place = Place::Outside;
            self.outside.insert((d, entry.seq, key as u32));
            return;
        }
        let level = ((63 - masked.leading_zeros()) / BITS) as usize;
        let slot = ((d >> (BITS * level as u32)) & (SLOTS as u64 - 1)) as usize;
        let tail = self.tails[level][slot];
        entry.place = Place::Slot {
            level: level as u8,
            slot: slot as u8,
        };
        entry.prev = tail;
        entry.next = NIL;
        if tail == NIL {
            self.heads[level][slot] = key as u32;
        } else {
            self.entries[tail as usize].next = key as u32;
        }
        self.tails[level][slot] = key as u32;
        self.occupied[level] |= 1 << slot;
    }

    fn unlink(&mut self, key: usize, level: usize, slot: usize) {
        let (prev, next) = (self.entries[key].prev, self.entries[key].next);
        if prev == NIL {
            self.heads[level][slot] = next;
        } else {
            self.entries[prev as usize].next = next;
        }
        if next == NIL {
            self.tails[level][slot] = prev;
        } else {
            self.entries[next as usize].prev = prev;
        }
        if self.heads[level][slot] == NIL {
            self.occupied[level] &= !(1 << slot);
        }
    }

    /// Empties a slot into `scratch`.
    fn take_slot(&mut self, level: usize, slot: usize) {
        let mut key = self.heads[level][slot];
        while key != NIL {
            self.scratch.push(key);
            key = self.entries[key as usize].next;
        }
        self.heads[level][slot] = NIL;
        self.tails[level][slot] = NIL;
        self.occupied[level] &= !(1 << slot);
    }

    /// The first occupied slot and the time it starts. Levels are in time
    /// order, and every occupied slot of a level lies ahead of `elapsed`.
    fn next_slot(&self) -> Option<(usize, usize, u64)> {
        let level = self.occupied.iter().position(|&bits| bits != 0)?;
        let slot = self.occupied[level].trailing_zeros() as usize;
        let shift = BITS * level as u32;
        let base = self.elapsed & !((1u64 << (shift + BITS)) - 1);
        let start = base + ((slot as u64) << shift);
        debug_assert!(start > self.elapsed || (level == 0 && start >= self.elapsed));
        Some((level, slot, start))
    }

    fn release(&mut self, key: usize) -> T {
        let entry = &mut self.entries[key];
        entry.place = Place::Free;
        entry.generation = entry.generation.wrapping_add(1);
        entry.next = self.free;
        self.free = key as u32;
        self.len -= 1;
        entry.payload.take().expect("a live timer has a payload")
    }

    fn fire(&mut self, key: u32, out: &mut Vec<(TimerId, T)>) {
        let id = TimerId(u64::from(self.entries[key as usize].generation) << 32 | u64::from(key));
        let payload = self.release(key as usize);
        out.push((id, payload));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn fired<T: Copy>(wheel: &mut Wheel<T>, now: u64) -> Vec<T> {
        let mut out = Vec::new();
        wheel.advance(now, &mut out);
        out.into_iter().map(|(_, p)| p).collect()
    }

    #[test]
    fn insert_and_cancel() {
        let mut wheel = Wheel::new(1000);
        assert_eq!((wheel.len(), wheel.next_deadline()), (0, None));
        let a = wheel.insert(1010, 'a');
        let b = wheel.insert(1005, 'b');
        let c = wheel.insert(5000, 'c');
        assert_eq!((wheel.len(), wheel.next_deadline()), (3, Some(1005)));
        assert_eq!(wheel.cancel(b), Some('b'));
        assert_eq!(wheel.cancel(b), None);
        assert_eq!(wheel.next_deadline(), Some(1010));
        assert_eq!(fired(&mut wheel, 1009), Vec::<char>::new());
        assert_eq!(fired(&mut wheel, 1010), vec!['a']);
        // A fired timer's id no longer cancels anything, even when its entry
        // is reused.
        assert_eq!(wheel.cancel(a), None);
        let d = wheel.insert(1020, 'd');
        assert_ne!(a, d);
        assert_eq!(wheel.cancel(a), None);
        assert_eq!(wheel.next_deadline(), Some(1020));
        assert_eq!(wheel.cancel(c), Some('c'));
        assert_eq!(wheel.cancel(d), Some('d'));
        assert!(wheel.is_empty());
        assert_eq!(wheel.next_deadline(), None);
        assert_eq!(fired(&mut wheel, 1_000_000), Vec::<char>::new());
        assert_eq!(wheel.now(), 1_000_000);
    }

    #[test]
    fn every_level_and_cascade() {
        // One timer per level, each a bit past a slot boundary so it has to
        // cascade all the way down to fire at the exact millisecond.
        let start = 123_456;
        let mut wheel = Wheel::new(start);
        let delays: Vec<u64> = (0..LEVELS as u32)
            .map(|l| (1u64 << (BITS * l)) * 3 + 7)
            .collect();
        for (i, delay) in delays.iter().enumerate() {
            wheel.insert(start + delay, i);
        }
        for (i, delay) in delays.iter().enumerate() {
            let deadline = start + delay;
            assert_eq!(wheel.next_deadline(), Some(deadline), "level {i}");
            assert_eq!(
                fired(&mut wheel, deadline - 1),
                Vec::<usize>::new(),
                "level {i}"
            );
            assert_eq!(fired(&mut wheel, deadline), vec![i], "level {i}");
        }
        assert!(wheel.is_empty());
    }

    #[test]
    fn overflow_past_the_wheel() {
        let start = RANGE - 1000;
        let mut wheel = Wheel::new(start);
        let days = |n: u64| n * 86_400_000;
        let far = [
            start + days(13),
            start + days(800),
            start + 3 * RANGE + 5,
            start + RANGE,
        ];
        for (i, &d) in far.iter().enumerate() {
            wheel.insert(d, i);
        }
        let mut sorted = far.to_vec();
        sorted.sort_unstable();
        for &d in &sorted {
            assert_eq!(wheel.next_deadline(), Some(d));
            assert_eq!(fired(&mut wheel, d - 1), Vec::<usize>::new());
            let i = far.iter().position(|&x| x == d).unwrap();
            assert_eq!(fired(&mut wheel, d), vec![i]);
        }
        // One big jump fires them all, in order.
        let mut wheel = Wheel::new(0);
        for (i, &d) in far.iter().enumerate() {
            wheel.insert(d, i);
        }
        assert_eq!(fired(&mut wheel, u64::MAX / 2), vec![0, 3, 1, 2]);
    }

    #[test]
    fn deadlines_in_the_past() {
        let mut wheel = Wheel::new(10_000);
        wheel.insert(10_500, "later");
        wheel.insert(5, "long ago");
        wheel.insert(10_000, "now");
        wheel.insert(9_000, "a second ago");
        assert_eq!(wheel.next_deadline(), Some(5));
        assert_eq!(
            fired(&mut wheel, 10_000),
            vec!["long ago", "a second ago", "now"]
        );
        // Time does not go backwards.
        assert_eq!(fired(&mut wheel, 1), Vec::<&str>::new());
        assert_eq!(wheel.now(), 10_000);
        assert_eq!(fired(&mut wheel, 10_500), vec!["later"]);
    }

    #[test]
    fn same_millisecond_in_insertion_order() {
        let mut wheel = Wheel::new(0);
        // Some go in while the deadline is far (a high level), some once it
        // is near (level 0), some after it passed: all fire in insertion order.
        for i in 0..100 {
            wheel.insert(100_000, i);
        }
        assert_eq!(fired(&mut wheel, 99_990), Vec::<u32>::new());
        for i in 100..200 {
            wheel.insert(100_000, i);
        }
        let ids: Vec<TimerId> = (200..300).map(|i| wheel.insert(100_000, i)).collect();
        for id in ids.iter().step_by(2) {
            wheel.cancel(*id);
        }
        let want: Vec<u32> = (0..200).chain((201..300).step_by(2)).collect();
        assert_eq!(fired(&mut wheel, 100_000), want);
    }

    /// splitmix64
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }

        /// Spread over every scale: a random number of bits, then a value.
        fn scaled(&mut self, max_bits: u64) -> u64 {
            let bits = self.below(max_bits + 1);
            if bits == 0 {
                0
            } else {
                self.next() >> (64 - bits)
            }
        }
    }

    #[test]
    fn matches_a_sorted_map() {
        let mut rng = Rng(42);
        let mut now = 1u64 << 40;
        let mut wheel = Wheel::new(now);
        let mut model: BTreeMap<(u64, u64), TimerId> = BTreeMap::new();
        let mut live: Vec<(u64, u64)> = Vec::new();
        let mut seq = 0u64;
        let mut out = Vec::new();
        for _ in 0..1_000_000 {
            match rng.below(100) {
                0..=54 => {
                    let deadline = match rng.below(20) {
                        0 => now - rng.scaled(20),
                        // Beyond the levels, into the overflow list.
                        1 => now + rng.scaled(40),
                        _ => now + rng.scaled(24),
                    };
                    let id = wheel.insert(deadline, seq);
                    model.insert((deadline, seq), id);
                    live.push((deadline, seq));
                    seq += 1;
                }
                55..=69 if !live.is_empty() => {
                    let i = rng.below(live.len() as u64) as usize;
                    let key = live.swap_remove(i);
                    if let Some(id) = model.remove(&key) {
                        assert_eq!(wheel.cancel(id), Some(key.1));
                    } else {
                        // Already fired.
                        assert!(key.0 <= now);
                    }
                }
                _ => {
                    now += match rng.below(1000) {
                        0 => rng.scaled(38),
                        _ => rng.scaled(16),
                    };
                    out.clear();
                    wheel.advance(now, &mut out);
                    let mut want = Vec::new();
                    while let Some(entry) = model.first_entry() {
                        if entry.key().0 > now {
                            break;
                        }
                        want.push((*entry.get(), entry.key().1));
                        entry.remove();
                    }
                    assert_eq!(out, want, "at {now}");
                }
            }
            assert_eq!(wheel.len(), model.len());
            assert_eq!(wheel.next_deadline(), model.keys().next().map(|k| k.0));
        }
    }
}
