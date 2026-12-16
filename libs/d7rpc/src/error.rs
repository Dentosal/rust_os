use core::fmt;

use super::io::*;

/// Why packing failed
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackErrorKind {
    DataFull,
    AuxiliaryFull,
}

/// A failed pack, giving back the whole value that was being packed.
/// The sinks are left as they were before packing started.
pub struct PackError<T> {
    pub kind: PackErrorKind,
    pub value: T,
}

impl<T> PackError<T> {
    pub fn new(kind: PackErrorKind, value: T) -> Self {
        Self { kind, value }
    }

    /// Convert the returned value, e.g. to rebuild the containing value
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> PackError<U> {
        PackError {
            kind: self.kind,
            value: f(self.value),
        }
    }

    pub fn into_value(self) -> T {
        self.value
    }
}

/// Doesn't require `T: Debug`, so that `expect` works for any value
impl<T> fmt::Debug for PackError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PackError")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum UnpackError {
    DataEmpty,
    AuxiliaryEmpty,
    AllocationLimit,
    InvalidUtf8,
    /// Input not fully consumed an operation that's supposed to do so
    TrailingData,
    /// Enum variant index out of range
    InvalidVariant,
    /// A value that the type can't represent, e.g. a `bool` that isn't 0 or 1
    InvalidValue,
}

impl From<DataEmpty> for UnpackError {
    fn from(_: DataEmpty) -> Self {
        Self::DataEmpty
    }
}

impl From<AuxiliaryEmpty> for UnpackError {
    fn from(_: AuxiliaryEmpty) -> Self {
        Self::AuxiliaryEmpty
    }
}
