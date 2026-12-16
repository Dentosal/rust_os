use super::io::*;

/// Generic over the auxiliary item type `A`
#[derive(Debug)]
pub enum PackError<A> {
    DataFull,
    /// The auxiliary item that didn't fit, given back instead of being dropped
    /// (for capabilities, dropping deletes them).
    /// Items pushed before it remain in the auxiliary sink.
    AuxiliaryFull(A),
}

impl<A> From<DataFull> for PackError<A> {
    fn from(_: DataFull) -> Self {
        Self::DataFull
    }
}

impl<A> From<AuxiliaryFull<A>> for PackError<A> {
    fn from(full: AuxiliaryFull<A>) -> Self {
        Self::AuxiliaryFull(full.0)
    }
}

#[derive(Debug)]
pub enum UnpackError {
    DataEmpty,
    AuxiliaryEmpty,
    AllocationLimit,
    InvalidUtf8,
    /// Enum variant index out of range
    InvalidVariant,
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
