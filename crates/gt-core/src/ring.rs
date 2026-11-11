//! Fixed-capacity ring buffer used for telemetry history.

use std::num::NonZeroUsize;

/// A buffer that keeps the most recent `capacity` items.
///
/// Pushing into a full buffer overwrites the oldest item. Storage is allocated
/// once, so pushing does not allocate in the steady state.
#[derive(Debug, Clone)]
pub struct RingBuffer<T> {
    items: Vec<T>,
    /// Index of the oldest item once the buffer is full; 0 before that.
    head: usize,
    capacity: NonZeroUsize,
}

impl<T> RingBuffer<T> {
    /// Creates an empty buffer. The type makes a zero capacity impossible.
    pub fn new(capacity: NonZeroUsize) -> Self {
        Self {
            items: Vec::with_capacity(capacity.get()),
            head: 0,
            capacity,
        }
    }

    /// Creates an empty buffer, or returns `None` when `capacity` is zero.
    pub fn with_capacity(capacity: usize) -> Option<Self> {
        NonZeroUsize::new(capacity).map(Self::new)
    }

    /// Maximum number of items held.
    pub fn capacity(&self) -> usize {
        self.capacity.get()
    }

    /// Number of items currently held.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// True when nothing has been pushed (or the buffer was cleared).
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// True when the next push will overwrite the oldest item.
    pub fn is_full(&self) -> bool {
        self.items.len() == self.capacity.get()
    }

    /// Adds an item, returning the overwritten oldest item when full.
    pub fn push(&mut self, item: T) -> Option<T> {
        if self.is_full() {
            let old = std::mem::replace(&mut self.items[self.head], item);
            self.head = (self.head + 1) % self.capacity.get();
            Some(old)
        } else {
            self.items.push(item);
            None
        }
    }

    /// The most recently pushed item.
    pub fn latest(&self) -> Option<&T> {
        let len = self.items.len();
        if len == 0 {
            return None;
        }
        // When not yet full, head is 0 and this is the last element.
        self.items.get((self.head + len - 1) % len)
    }

    /// The oldest item still held.
    pub fn oldest(&self) -> Option<&T> {
        self.items.get(self.head)
    }

    /// Iterates from the oldest item to the newest.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> + ExactSizeIterator + '_ {
        let (newer, older) = self.items.split_at(self.head);
        RingIter {
            inner: older.iter().chain(newer.iter()),
            remaining: self.items.len(),
        }
    }

    /// Removes every item, keeping the allocation and capacity.
    pub fn clear(&mut self) {
        self.items.clear();
        self.head = 0;
    }
}

/// Oldest-to-newest iterator that knows its exact length.
struct RingIter<'a, T> {
    inner: std::iter::Chain<std::slice::Iter<'a, T>, std::slice::Iter<'a, T>>,
    remaining: usize,
}

impl<'a, T> Iterator for RingIter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        let item = self.inner.next()?;
        self.remaining -= 1;
        Some(item)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl<T> DoubleEndedIterator for RingIter<'_, T> {
    fn next_back(&mut self) -> Option<Self::Item> {
        let item = self.inner.next_back()?;
        self.remaining -= 1;
        Some(item)
    }
}

impl<T> ExactSizeIterator for RingIter<'_, T> {}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(r: &RingBuffer<u32>) -> Vec<u32> {
        r.iter().copied().collect()
    }

    #[test]
    fn zero_capacity_is_rejected() {
        assert!(RingBuffer::<u32>::with_capacity(0).is_none());
        assert_eq!(RingBuffer::<u32>::with_capacity(3).unwrap().capacity(), 3);
    }

    #[test]
    fn fills_then_overwrites_oldest() {
        let mut r = RingBuffer::with_capacity(3).unwrap();
        assert!(r.is_empty() && r.latest().is_none() && r.oldest().is_none());
        assert_eq!(r.push(1), None);
        assert_eq!(r.push(2), None);
        assert_eq!((r.len(), r.latest(), r.oldest()), (2, Some(&2), Some(&1)));
        assert_eq!(r.push(3), None);
        assert!(r.is_full());
        assert_eq!(r.push(4), Some(1));
        assert_eq!(r.push(5), Some(2));
        assert_eq!(collect(&r), vec![3, 4, 5]);
        assert_eq!((r.len(), r.latest(), r.oldest()), (3, Some(&5), Some(&3)));
    }

    #[test]
    fn iter_is_exact_and_reversible_across_many_wraps() {
        let mut r = RingBuffer::with_capacity(4).unwrap();
        for i in 0..23u32 {
            r.push(i);
            assert_eq!(r.latest(), Some(&i));
        }
        assert_eq!(collect(&r), vec![19, 20, 21, 22]);
        assert_eq!(r.iter().len(), 4);
        assert_eq!(r.iter().rev().copied().collect::<Vec<_>>(), vec![22, 21, 20, 19]);
    }

    #[test]
    fn capacity_one_and_clear() {
        let mut r = RingBuffer::with_capacity(1).unwrap();
        r.push(7);
        assert_eq!(r.push(8), Some(7));
        assert_eq!(collect(&r), vec![8]);
        r.clear();
        assert!(r.is_empty() && r.latest().is_none());
        r.push(9);
        assert_eq!(collect(&r), vec![9]);
    }
}
