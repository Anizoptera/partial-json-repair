//! A parser's memory of the schemas it has read, so a caller projecting every streamed chunk
//! against one schema reads it once, not once per chunk.
//!
//! Keyed by content, never by address: Rust has no safe identity key, and a freed schema's address
//! can be reused by another, which would return the wrong reading. A lookup compares the caller's
//! value with each kept schema (`AzaJson` equality is exact, order-sensitive and iterative); a miss
//! reads the schema and keeps it, dropping the least recently used reading past `CAPACITY`.

use super::AzaJsonSchema;
use crate::value::{AzaJson, AzaJsonDocument};
use alloc::sync::Arc;
use alloc::vec::Vec;
use std::sync::{Mutex, PoisonError};

/// Readings kept per parser. A parser usually serves one schema per call site, and an agent a
/// handful of tool schemas; a lookup scans every kept reading, so a small list is cheaper than any
/// index and a schema used again soon is still there. A schema evicted is read again, never lost.
const CAPACITY: usize = 8;

/// The schemas this parser has read, kept so the next call with an equal schema skips reading it.
///
/// Leave it at its default: it holds no setting, and a cloned parser starts with an empty one.
/// Calls through free functions keep no memory and read the schema on every call.
// The lock stands in the options themselves, so a static parser is no constant to the compiler and a
// plain `parse` keeps the code of every setting: 14 KB in a program with this feature. Behind a pointer
// each parser made would allocate, and one cache for the process would be state no caller holds.
#[derive(Default)]
pub struct AzaJsonSchemaCache {
    /// Most recently used first.
    kept: Mutex<Vec<(AzaJsonDocument<'static>, Arc<AzaJsonSchema>)>>,
}

impl AzaJsonSchemaCache {
    /// An empty cache; `const` so the shipped default parser can hold one.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            kept: Mutex::new(Vec::new()),
        }
    }

    /// The reading of `schema`, from memory when an equal schema was read before.
    pub(crate) fn read(&self, schema: &AzaJson<'_>) -> Arc<AzaJsonSchema> {
        {
            // A panic elsewhere while the lock was held leaves a list that is still valid (every
            // entry is a complete reading), so a poisoned lock is used as is, never a panic here.
            let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(at) = kept.iter().position(|(known, _)| known == schema) {
                let entry = kept.remove(at);
                let reading = Arc::clone(&entry.1);
                kept.insert(0, entry);
                return reading;
            }
        }
        // Read outside the lock, so other threads using this parser are not held up meanwhile.
        let reading = Arc::new(AzaJsonSchema::compile(schema));
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let known = AzaJsonDocument::from(schema.clone()).into_owned();
        kept.insert(0, (known, Arc::clone(&reading)));
        kept.truncate(CAPACITY);
        reading
    }
}

/// A clone starts empty: readings are memory, not configuration, and sharing them would couple two
/// parsers a caller configured separately.
impl Clone for AzaJsonSchemaCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl core::fmt::Debug for AzaJsonSchemaCache {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let kept = self.kept.lock().map_or(0, |kept| kept.len());
        f.debug_struct("AzaJsonSchemaCache")
            .field("kept", &kept)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{AzaJsonSchemaCache, CAPACITY};

    use alloc::format;
    use alloc::sync::Arc;

    fn schema(n: usize) -> crate::AzaJsonDocument<'static> {
        crate::parse(format!(r#"{{"maxLength":{n}}}"#).as_str())
            .expect("schema")
            .value
            .into_owned()
    }

    #[test]
    fn an_equal_schema_reuses_its_reading_and_the_oldest_is_evicted() {
        let cache = AzaJsonSchemaCache::default();
        let first = cache.read(&schema(0).root());
        // Equal content from another allocation is the same schema.
        assert!(Arc::ptr_eq(&first, &cache.read(&schema(0).root())));
        let one = cache.read(&schema(1).root());
        for n in 2..CAPACITY {
            assert!(!Arc::ptr_eq(&first, &cache.read(&schema(n).root())));
        }
        // Using `schema(0)` again makes `schema(1)` the oldest, so it is the one a new schema evicts.
        assert!(Arc::ptr_eq(&first, &cache.read(&schema(0).root())));
        cache.read(&schema(CAPACITY).root());
        assert!(Arc::ptr_eq(&first, &cache.read(&schema(0).root())));
        assert!(
            !Arc::ptr_eq(&one, &cache.read(&schema(1).root())),
            "evicted, so read again"
        );
        assert!(
            cache.clone().kept.lock().expect("lock").is_empty(),
            "a clone starts empty"
        );
    }
}
