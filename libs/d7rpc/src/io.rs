//! Sinks and sources for packing and unpacking.
//!
//! Provided containers:
//! * Data: `Vec<u8>` (growing), [`SliceWriter`] (fixed buffer), `&[u8]` (reading)
//! * Auxiliary items: `Vec<A>`, any `Iterator<Item = A>` (reading)
//! * [`Bounded`] wraps a sink to enforce a size limit (libd7 has presets for the IPC message limits)
//! * [`NoAuxiliary`] for data-only messages
//!
//! Sinks can take back what was pushed into them (`truncate`, `split_off`),
//! which is used to undo a failed pack, see [`crate::restore`].

use alloc::vec::Vec;

#[derive(Debug)]
pub struct DataFull;

/// Sink for data
pub trait PushData {
    /// Append all of `data`, or nothing on error
    fn extend(&mut self, data: &[u8]) -> Result<(), DataFull>;

    /// Bytes written so far
    fn as_slice(&self) -> &[u8];

    /// Remove bytes written after the first `len`
    fn truncate(&mut self, len: usize);

    fn len(&self) -> usize {
        self.as_slice().len()
    }
}

/// Gives back the auxiliary item that didn't fit, so that it's not dropped
#[derive(Debug)]
pub struct AuxiliaryFull<A>(pub A);

/// Sink for auxiliary items of type `A`
pub trait PushAuxiliary<A> {
    /// On error the item is returned in [`AuxiliaryFull`]
    fn push(&mut self, item: A) -> Result<(), AuxiliaryFull<A>>;

    /// Items pushed so far
    fn len(&self) -> usize;

    /// Take back the items pushed after the first `at`, in push order
    fn split_off(&mut self, at: usize) -> Vec<A>;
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

    fn as_slice(&self) -> &[u8] {
        self
    }

    fn truncate(&mut self, len: usize) {
        Vec::truncate(self, len)
    }
}

/// Unbounded; wrap in [`Bounded`] to enforce a limit
impl<A> PushAuxiliary<A> for Vec<A> {
    fn push(&mut self, item: A) -> Result<(), AuxiliaryFull<A>> {
        Vec::push(self, item);
        Ok(())
    }

    fn len(&self) -> usize {
        Vec::len(self)
    }

    fn split_off(&mut self, at: usize) -> Vec<A> {
        Vec::split_off(self, at)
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

    fn as_slice(&self) -> &[u8] {
        self.written()
    }

    fn truncate(&mut self, len: usize) {
        self.len = self.len.min(len);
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

    /// Whether `amount` more units fit
    fn fits(&self, amount: usize) -> bool {
        self.count
            .checked_add(amount)
            .is_some_and(|c| c <= self.limit)
    }

    /// Account for `removed` units taken back from `inner`
    fn release(&mut self, removed: usize) {
        self.count = self.count.saturating_sub(removed);
    }
}
impl<T: PushData> PushData for Bounded<T> {
    fn extend(&mut self, data: &[u8]) -> Result<(), DataFull> {
        if !self.fits(data.len()) {
            return Err(DataFull);
        }
        self.inner.extend(data)?;
        self.count += data.len();
        Ok(())
    }

    fn as_slice(&self) -> &[u8] {
        self.inner.as_slice()
    }

    fn truncate(&mut self, len: usize) {
        let before = self.inner.len();
        self.inner.truncate(len);
        self.release(before.saturating_sub(self.inner.len()));
    }
}
impl<A, T: PushAuxiliary<A>> PushAuxiliary<A> for Bounded<T> {
    fn push(&mut self, item: A) -> Result<(), AuxiliaryFull<A>> {
        if !self.fits(1) {
            return Err(AuxiliaryFull(item));
        }
        self.inner.push(item)?;
        self.count += 1;
        Ok(())
    }

    fn len(&self) -> usize {
        self.inner.len()
    }

    fn split_off(&mut self, at: usize) -> Vec<A> {
        let items = self.inner.split_off(at);
        self.release(items.len());
        items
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

    fn len(&self) -> usize {
        0
    }

    fn split_off(&mut self, _at: usize) -> Vec<A> {
        Vec::new()
    }
}
impl<A> PullAuxiliary<A> for NoAuxiliary {
    fn pull(&mut self) -> Result<A, AuxiliaryEmpty> {
        Err(AuxiliaryEmpty)
    }
}
