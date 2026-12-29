//! One wire identity and operation vocabulary for both native directions.

pub(crate) const HEADER: &str = "partial-json-repair/2";
pub(crate) const REPLACE: usize = 0;
pub(crate) const TEXT: usize = 1;
pub(crate) const REMOVE: usize = 2;
pub(crate) const LENGTH: usize = 3;
pub(crate) const COPY: usize = 4;
#[cfg(feature = "transfer-decode")]
pub(crate) const LINK: usize = 5;
