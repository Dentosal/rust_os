//! Sinks and sources for packing and unpacking.
//!
//! Provided containers:
//! * Data: `Vec<u8>` (growing), [`SliceWriter`] (fixed buffer), `&[u8]` (reading)
//! * Auxiliary items: `Vec<A>`, any `Iterator<Item = A>` (reading)
//! * [`Bounded`] wraps a sink to enforce a size limit (libd7 has presets for the IPC message limits)
//! * [`NoAuxiliary`] for data-only messages

use alloc::vec::Vec;

#[derive(Debug)]
pub struct DataFull;

pub trait PushData {
    fn extend(&mut self, data: &[u8]) -> Result<(), DataFull>;
}

/// Gives back the auxiliary item that didn't fit, so that it's not dropped
#[derive(Debug)]
pub struct AuxiliaryFull<A>(pub A);

/// Sink for auxiliary items of type `A`
pub trait PushAuxiliary<A> {
    /// On error the item is returned in [`AuxiliaryFull`]
    fn push(&mut self, item: A) -> Result<(), AuxiliaryFull<A>>;
}

#[derive(Debug)]
pub struct DataEmpty;

pub trait PullData {
    fn pull(&mut self, data: &mut [u8]) -> Result<(), DataEmpty>;

    fn pull_fixed<const N: usize>(&mut self) -> Result<[u8; N], DataEmpty> {
        let mut buffer = [0; N];
        self.pull(&mut buffer)?;
        Ok(buffer)
    }
}

#[derive(Debug)]
pub struct AuxiliaryEmpty;

/// Source of auxiliary items of type `A`
pub trait PullAuxiliary<A> {
    fn pull(&mut self) -> Result<A, AuxiliaryEmpty>;
}

// ---- Vec: growing, unbounded ----

/// Unbounded; wrap in [`Bounded`] to enforce a limit
impl PushData for Vec<u8> {
    fn extend(&mut self, data: &[u8]) -> Result<(), DataFull> {
        self.extend_from_slice(data);
        Ok(())
    }
}

/// Unbounded; wrap in [`Bounded`] to enforce a limit
impl<A> PushAuxiliary<A> for Vec<A> {
    fn push(&mut self, item: A) -> Result<(), AuxiliaryFull<A>> {
        Vec::push(self, item);
        Ok(())
    }
}

// ---- Slices and iterators: reading a received message ----

/// Reads from the start of a slice, advancing past the read bytes
impl PullData for &[u8] {
    fn pull(&mut self, data: &mut [u8]) -> Result<(), DataEmpty> {
        let Some((head, tail)) = self.split_at_checked(data.len()) else {
            return Err(DataEmpty);
        };
        data.copy_from_slice(head);
        *self = tail;
        Ok(())
    }
}

/// Takes items in order, e.g. from `Vec<A>::into_iter()`
impl<A, I: Iterator<Item = A>> PullAuxiliary<A> for I {
    fn pull(&mut self) -> Result<A, AuxiliaryEmpty> {
        self.next().ok_or(AuxiliaryEmpty)
    }
}

// ---- SliceWriter: fixed buffer, no allocation ----

/// Writes into a caller-provided buffer, e.g. a stack array
pub struct SliceWriter<'a> {
    buffer: &'a mut [u8],
    len: usize,
}
impl<'a> SliceWriter<'a> {
    pub fn new(buffer: &'a mut [u8]) -> Self {
        Self { buffer, len: 0 }
    }

    /// Bytes written so far
    pub fn written(&self) -> &[u8] {
        &self.buffer[..self.len]
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}
impl PushData for SliceWriter<'_> {
    fn extend(&mut self, data: &[u8]) -> Result<(), DataFull> {
        let end = self.len.checked_add(data.len()).ok_or(DataFull)?;
        let target = self.buffer.get_mut(self.len..end).ok_or(DataFull)?;
        target.copy_from_slice(data);
        self.len = end;
        Ok(())
    }
}

// ---- Bounded: limit wrapper ----

/// Limits the number of bytes or auxiliary items pushed into `inner`
pub struct Bounded<T> {
    inner: T,
    count: usize,
    limit: usize,
}
impl<T> Bounded<T> {
    pub fn new(inner: T, limit: usize) -> Self {
        Self {
            inner,
            count: 0,
            limit,
        }
    }

    pub fn into_inner(self) -> T {
        self.inner
    }

    pub fn inner(&self) -> &T {
        &self.inner
    }

    /// Bytes or auxiliary items pushed so far
    pub fn count(&self) -> usize {
        self.count
    }

    /// Reserve `amount` more units, failing if over the limit
    fn reserve(&mut self, amount: usize) -> Option<()> {
        let new_count = self.count.checked_add(amount)?;
        if new_count > self.limit {
            return None;
        }
        self.count = new_count;
        Some(())
    }
}
impl<T: PushData> PushData for Bounded<T> {
    fn extend(&mut self, data: &[u8]) -> Result<(), DataFull> {
        self.reserve(data.len()).ok_or(DataFull)?;
        self.inner.extend(data)
    }
}
impl<A, T: PushAuxiliary<A>> PushAuxiliary<A> for Bounded<T> {
    fn push(&mut self, item: A) -> Result<(), AuxiliaryFull<A>> {
        if self.reserve(1).is_none() {
            return Err(AuxiliaryFull(item));
        }
        self.inner.push(item)
    }
}

// ---- NoAuxiliary: data-only messages ----

/// Accepts no auxiliary items: pushing fails, pulling finds none.
/// Use for data-only messages.
pub struct NoAuxiliary;
impl<A> PushAuxiliary<A> for NoAuxiliary {
    fn push(&mut self, item: A) -> Result<(), AuxiliaryFull<A>> {
        Err(AuxiliaryFull(item))
    }
}
impl<A> PullAuxiliary<A> for NoAuxiliary {
    fn pull(&mut self) -> Result<A, AuxiliaryEmpty> {
        Err(AuxiliaryEmpty)
    }
}
