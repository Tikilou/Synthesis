// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::VecDeque;

struct Slot<T> {
    generation: u16,
    value: Option<T>,
}

pub(crate) struct GraphicsHandles<T> {
    slots: Vec<Slot<T>>,
    free: VecDeque<u16>,
    live: usize,
}

impl<T> Default for GraphicsHandles<T> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            free: VecDeque::new(),
            live: 0,
        }
    }
}

impl<T> GraphicsHandles<T> {
    pub(crate) fn insert(&mut self, value: T) -> Option<u32> {
        let index = if let Some(index) = self.free.pop_front() {
            self.slots[usize::from(index)].value = Some(value);
            index
        } else {
            // The native handle encoding has precisely 16 index bits.
            let index = u16::try_from(self.slots.len()).ok()?;
            self.slots.push(Slot {
                generation: 0,
                value: Some(value),
            });
            index
        };
        self.live += 1;
        Some((u32::from(self.slots[usize::from(index)].generation) << 16) | u32::from(index))
    }

    pub(crate) fn get(&self, handle: u32) -> Option<&T> {
        let index = (handle & 0xffff) as usize;
        let generation = (handle >> 16) as u16;
        self.slots.get(index).and_then(|slot| {
            (slot.generation == generation)
                .then_some(slot.value.as_ref())
                .flatten()
        })
    }

    pub(crate) fn remove(&mut self, handle: u32) -> Option<T> {
        let index = (handle & 0xffff) as usize;
        let generation = (handle >> 16) as u16;
        let slot = self.slots.get_mut(index)?;
        if slot.generation != generation {
            return None;
        }
        let removed = slot.value.take()?;
        slot.generation = slot.generation.wrapping_add(1);
        self.free.push_back(index as u16);
        self.live -= 1;
        Some(removed)
    }

    pub(crate) fn len(&self) -> usize {
        self.live
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_16_16_layout_and_generation_invalidation() {
        let mut store = GraphicsHandles::default();
        let first = store.insert("first").unwrap();
        assert_eq!(first, 0);
        assert_eq!(store.get(first), Some(&"first"));
        assert_eq!(store.remove(first), Some("first"));
        assert_eq!(store.get(first), None);
        let second = store.insert("second").unwrap();
        assert_eq!(second & 0xffff, first & 0xffff);
        assert_eq!(second >> 16, 1);
        assert_eq!(store.get(second), Some(&"second"));
        assert_eq!(store.remove(first), None);
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn invalid_indices_and_repeated_free_cannot_alias_live_resources() {
        let mut store = GraphicsHandles::default();
        let a = store.insert(10).unwrap();
        let b = store.insert(20).unwrap();
        assert_eq!(store.get(65535), None);
        assert_eq!(store.remove(65535), None);
        assert_eq!(store.remove(a), Some(10));
        assert_eq!(store.remove(a), None);
        let c = store.insert(30).unwrap();
        assert_eq!(c & 0xffff, a & 0xffff);
        assert_eq!(store.get(b), Some(&20));
        assert_eq!(store.get(a), None);
        assert_eq!(store.get(c), Some(&30));
    }

    #[test]
    fn native_fifo_recycles_oldest_freed_index_first() {
        // Reuse freed indices in FIFO order, not stack order.
        let mut store = GraphicsHandles::default();
        let a = store.insert("a").unwrap();
        let b = store.insert("b").unwrap();
        let c = store.insert("c").unwrap();
        assert_eq!(store.remove(b), Some("b"));
        assert_eq!(store.remove(a), Some("a"));
        assert_eq!(store.remove(c), Some("c"));
        let d = store.insert("d").unwrap();
        let e = store.insert("e").unwrap();
        let f = store.insert("f").unwrap();
        assert_eq!([d & 0xffff, e & 0xffff, f & 0xffff], [1, 0, 2]);
        assert_eq!(d >> 16, 1);
        assert_eq!(e >> 16, 1);
        assert_eq!(f >> 16, 1);
        assert_eq!(store.get(a), None);
        assert_eq!(store.get(b), None);
        assert_eq!(store.get(c), None);
    }

    #[test]
    fn native_fifo_wraps_between_multiple_queue_blocks() {
        let mut store = GraphicsHandles::default();
        let mut handles = Vec::new();
        for index in 0..4098u32 {
            let handle = store.insert(index).unwrap();
            handles.push(handle);
        }
        for &handle in &handles {
            assert_eq!(store.remove(handle), Some(handle));
        }
        for (index, old) in handles.iter().enumerate() {
            let recycled = store.insert(index as u32).unwrap();
            assert_eq!(recycled & 0xffff, old & 0xffff);
            assert_eq!(recycled >> 16, 1);
            assert_eq!(store.get(*old), None);
        }
        assert_eq!(store.len(), handles.len());
    }

    #[test]
    fn generation_wrap_is_explicit_and_does_not_consume_indices() {
        let mut store = GraphicsHandles::default();
        let mut handle = store.insert(1).unwrap();
        for expected in 1..=65536u32 {
            assert_eq!(store.remove(handle), Some(1));
            handle = store.insert(1).unwrap();
            assert_eq!(handle >> 16, expected & 0xffff);
            assert_eq!(handle & 0xffff, 0);
        }
        // A 16-bit generation cannot guarantee uniqueness after 65536 frees.
        assert_eq!(handle, 0);
        assert_eq!(store.len(), 1);
    }
}
