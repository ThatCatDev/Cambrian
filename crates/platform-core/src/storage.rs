//! An origin's store: named values with a limit on their total size.

use std::collections::BTreeMap;

/// The most one origin may keep, counting keys and values, in bytes.
pub const QUOTA: usize = 5 << 20;
/// The longest key, in bytes.
pub const MAX_KEY: usize = 256;

/// What an app is told when the store takes nothing more, whether it is
/// full or the developer tools have it behave as if it were.
pub fn full() -> String {
    format!("the store is full ({} MiB)", QUOTA >> 20)
}

#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Storage {
    values: BTreeMap<String, Vec<u8>>,
}

impl Storage {
    pub fn get(&self, key: &str) -> Option<&[u8]> {
        self.values.get(key).map(Vec::as_slice)
    }

    /// Sets a value, or says why it cannot be kept.
    pub fn set(&mut self, key: String, value: Vec<u8>) -> Result<(), String> {
        if key.len() > MAX_KEY {
            return Err(format!("the key is longer than {MAX_KEY} bytes"));
        }
        let replaced = self.values.get(&key).map_or(0, |old| key.len() + old.len());
        if self.size() - replaced + key.len() + value.len() > QUOTA {
            return Err(full());
        }
        self.values.insert(key, value);
        Ok(())
    }

    /// Removes a value. Returns whether there was one.
    pub fn remove(&mut self, key: &str) -> bool {
        self.values.remove(key).is_some()
    }

    /// Removes everything.
    pub fn clear(&mut self) {
        self.values.clear();
    }

    /// Every key and its value, in the keys' order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.values
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_slice()))
    }

    /// Bytes used, counting keys and values.
    pub fn size(&self) -> usize {
        self.values
            .iter()
            .map(|(key, value)| key.len() + value.len())
            .sum()
    }

    pub fn encode(&self) -> Vec<u8> {
        // Encoding a map of bytes to memory has no way to fail.
        postcard::to_allocvec(self).unwrap_or_default()
    }

    /// Decodes a store, or `None` if the bytes are not one or it is over the
    /// limits (a store is only ever written within them).
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let storage: Self = postcard::from_bytes(bytes).ok()?;
        let within_limits =
            storage.size() <= QUOTA && storage.values.keys().all(|key| key.len() <= MAX_KEY);
        within_limits.then_some(storage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_values_within_the_quota() {
        let mut storage = Storage::default();
        storage.set("a".into(), vec![1; 10]).unwrap();
        assert_eq!(storage.get("a"), Some(&[1; 10][..]));
        assert_eq!(storage.size(), 11);

        assert!(storage.set("big".into(), vec![0; QUOTA]).is_err());
        assert!(storage.set("k".repeat(MAX_KEY + 1), Vec::new()).is_err());
        // Replacing a value counts the old one as freed.
        storage.set("fill".into(), vec![0; QUOTA - 11 - 4]).unwrap();
        storage.set("fill".into(), vec![1; QUOTA - 11 - 4]).unwrap();
        assert!(storage.set("b".into(), vec![0]).is_err());

        assert!(storage.remove("fill"));
        assert!(!storage.remove("fill"));
        storage.set("b".into(), vec![0]).unwrap();
    }

    #[test]
    fn survives_encoding_and_refuses_what_it_would_not_have_written() {
        let mut storage = Storage::default();
        storage.set("count".into(), b"3".to_vec()).unwrap();
        assert_eq!(Storage::decode(&storage.encode()), Some(storage));
        assert_eq!(Storage::decode(b"\xff\xff\xff\xff"), None);

        let oversized = Storage {
            values: BTreeMap::from([("k".repeat(MAX_KEY + 1), Vec::new())]),
        };
        assert_eq!(Storage::decode(&oversized.encode()), None);
    }
}
