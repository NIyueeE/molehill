//! The recovery table's ordered storage: a sorted slab with tombstones.
//!
//! The table is a few thousand records at a wide bandwidth-delay product, and
//! every sent packet used to insert a `BTreeMap` node while every acknowledged
//! packet removed another. Records are almost always appended in packet-number
//! order and the acknowledged ones are mostly the oldest prefix, so a sorted
//! `Vec` with a moving head avoids per-packet tree allocation while keeping the
//! operations the recovery rules need: lookup by number, ordered range scans,
//! and first/last keys. A removed record becomes a tombstone; when tombstones
//! outnumber the live records the vector is compacted in place. The cost is a
//! pointer-free scan over tombstones, bounded by twice the live table plus a
//! small allowance.

use super::recovery::Sent;

#[derive(Debug)]
struct Slot {
    number: u32,
    sent: Option<Sent>,
}

/// Ordered packet records, addressable by packet number.
#[derive(Debug, Default)]
pub(crate) struct FlightTable {
    entries: Vec<Slot>,
    /// Index of the first slot that may still hold a record.
    ///
    /// The cumulative acknowledgement retires from the front; without this
    /// cursor every one of those operations would rescan the tombstones it just
    /// created.
    head: usize,
    /// Records still present (lost ones included).
    len: usize,
}

impl FlightTable {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn clear(&mut self) {
        // A connection that drained its table can release the high-water
        // vector instead of holding it for the life of an idle lane.
        self.entries = Vec::new();
        self.head = 0;
        self.len = 0;
    }

    fn index_of(&self, number: u32) -> Option<usize> {
        let index = self.entries.partition_point(|slot| slot.number < number);
        (self.entries.get(index)?.number == number).then_some(index)
    }

    pub(crate) fn get(&self, number: u32) -> Option<&Sent> {
        self.entries[self.index_of(number)?].sent.as_ref()
    }

    pub(crate) fn get_mut(&mut self, number: u32) -> Option<&mut Sent> {
        let index = self.index_of(number)?;
        self.entries[index].sent.as_mut()
    }

    /// Insert one record, replacing any record that already has this number.
    pub(crate) fn insert(&mut self, number: u32, sent: Sent) -> Option<Sent> {
        let was_empty = self.len == 0;
        if self.entries.last().is_none_or(|slot| slot.number < number) {
            self.entries.push(Slot {
                number,
                sent: Some(sent),
            });
            self.len += 1;
            if was_empty {
                self.head = self.entries.len() - 1;
            }
            return None;
        }
        let index = self.entries.partition_point(|slot| slot.number < number);
        if let Some(slot) = self.entries.get_mut(index)
            && slot.number == number
        {
            let old = slot.sent.replace(sent);
            if old.is_none() {
                self.len += 1;
                self.head = self.head.min(index);
            }
            return old;
        }
        self.entries.insert(
            index,
            Slot {
                number,
                sent: Some(sent),
            },
        );
        self.len += 1;
        if was_empty || index < self.head {
            self.head = index;
        }
        None
    }

    pub(crate) fn remove(&mut self, number: u32) -> Option<Sent> {
        let index = self.index_of(number)?;
        let sent = self.entries[index].sent.take()?;
        self.len -= 1;
        if self.len == 0 {
            self.entries = Vec::new();
            self.head = 0;
            return Some(sent);
        }
        if index == self.head {
            while self
                .entries
                .get(self.head)
                .is_some_and(|slot| slot.sent.is_none())
            {
                self.head += 1;
            }
        }
        if self.entries.len() > self.len.saturating_mul(2).saturating_add(256) {
            self.entries.retain(|slot| slot.sent.is_some());
            self.head = 0;
        }
        Some(sent)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&u32, &Sent)> + '_ {
        self.entries
            .get(self.head.min(self.entries.len())..)
            .unwrap_or(&[])
            .iter()
            .filter_map(|slot| slot.sent.as_ref().map(|sent| (&slot.number, sent)))
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &Sent> + '_ {
        self.iter().map(|(_, sent)| sent)
    }

    pub(crate) fn first_key_value(&self) -> Option<(&u32, &Sent)> {
        self.iter().next()
    }

    pub(crate) fn last_key_value(&self) -> Option<(&u32, &Sent)> {
        self.entries
            .get(self.head.min(self.entries.len())..)
            .unwrap_or(&[])
            .iter()
            .rev()
            .find_map(|slot| slot.sent.as_ref().map(|sent| (&slot.number, sent)))
    }

    /// The records whose numbers lie in `low..=high`, in number order.
    pub(crate) fn range(&self, low: u32, high: u32) -> impl Iterator<Item = (&u32, &Sent)> + '_ {
        let empty = &self.entries[..0];
        let slice = if low <= high {
            let start = self
                .entries
                .partition_point(|slot| slot.number < low)
                .max(self.head.min(self.entries.len()));
            let end = self.entries.partition_point(|slot| slot.number <= high);
            if start <= end {
                &self.entries[start..end]
            } else {
                empty
            }
        } else {
            empty
        };
        slice
            .iter()
            .filter_map(|slot| slot.sent.as_ref().map(|sent| (&slot.number, sent)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(number: u32) -> Sent {
        Sent::test(number, u64::from(number) * 100)
    }

    #[test]
    fn a_sorted_insert_keeps_lookup_range_and_order() {
        let mut table = FlightTable::new();
        for number in 0..128u32 {
            assert!(table.insert(number, sent(number)).is_none());
        }
        assert_eq!(table.len(), 128);
        for number in 0..128u32 {
            assert_eq!(table.get(number).map(|sent| sent.number), Some(number));
        }
        let range: Vec<u32> = table.range(90, 100).map(|(number, _)| *number).collect();
        assert_eq!(range, (90..=100).collect::<Vec<_>>());
        assert_eq!(table.first_key_value().map(|(number, _)| *number), Some(0));
        assert_eq!(table.last_key_value().map(|(number, _)| *number), Some(127));
    }

    #[test]
    fn removals_advance_the_head_and_compact_tombstones() {
        let mut table = FlightTable::new();
        for number in 0..1024u32 {
            assert!(table.insert(number, sent(number)).is_none());
        }
        for number in 0..1000u32 {
            assert_eq!(table.remove(number).map(|sent| sent.number), Some(number));
            assert_eq!(
                table.first_key_value().map(|(number, _)| *number),
                Some(number + 1)
            );
        }
        assert_eq!(table.len(), 24);
        assert!(
            table.entries.len() <= table.len().saturating_mul(2) + 256,
            "stale slots are compacted"
        );
        assert_eq!(
            table.values().map(|sent| sent.number).collect::<Vec<_>>(),
            (1000..1024).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_wrapped_number_inserts_in_order() {
        let mut table = FlightTable::new();
        for number in [u32::MAX - 2, u32::MAX - 1, u32::MAX] {
            table.insert(number, sent(number));
        }
        assert_eq!(
            table.first_key_value().map(|(number, _)| *number),
            Some(u32::MAX - 2)
        );
        assert_eq!(
            table.last_key_value().map(|(number, _)| *number),
            Some(u32::MAX)
        );
        table.insert(0, sent(0));
        assert_eq!(table.first_key_value().map(|(number, _)| *number), Some(0));
        assert_eq!(table.get(u32::MAX).map(|sent| sent.number), Some(u32::MAX));
    }
}
