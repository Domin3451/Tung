use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::Converter;

/// Identifies one conversion result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CacheKey(blake3::Hash);

impl CacheKey {
    pub fn new(converter: &dyn Converter, input: &[u8]) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(converter.id().as_bytes());
        h.update(&[0]);
        h.update(&converter.version().to_le_bytes());
        h.update(input);
        CacheKey(h.finalize())
    }

    pub fn to_hex(&self) -> String {
        self.0.to_hex().to_string()
    }
}

/// Content-addressed store under the user's cache directory.
#[derive(Debug, Clone)]
pub struct Cache {
    root: PathBuf,
}

impl Cache {
    /// Opens (creating) a cache at `root`. Refuses locations inside the repo.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        larp_core::ensure_outside_repo(&root)?;
        std::fs::create_dir_all(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(Cache { root })
    }

    pub fn path_for(&self, key: &CacheKey) -> PathBuf {
        let hex = key.to_hex();
        self.root.join(&hex[..2]).join(&hex[2..])
    }

    /// Returns the cached output for `input`, converting it first if needed.
    pub fn get_or_convert(&self, converter: &dyn Converter, input: &[u8]) -> Result<PathBuf> {
        let looking = larp_tracy::zone!("cache: look up");
        let key = CacheKey::new(converter, input);
        let path = self.path_for(&key);
        let found = path.is_file();
        drop(looking);
        if found {
            tracing::trace!(converter = converter.id(), key = %key.to_hex(), "cache: hit");
            return Ok(path);
        }
        let output = converter
            .convert(input)
            .with_context(|| format!("converter {} v{}", converter.id(), converter.version()))?;
        let _zone = larp_tracy::zone!("cache: write");
        let dir = path.parent().expect("hashed path has a parent");
        std::fs::create_dir_all(dir)?;
        // Write-then-rename so readers never see partial output.
        let tmp = tempfile_in(dir);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        let written = file.write_all(&output);
        drop(file);
        let published = written.and_then(|()| std::fs::rename(&tmp, &path));
        if published.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        published?;
        Ok(path)
    }
}

fn tempfile_in(dir: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".tmp-{}-{n}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    struct TestConverter {
        id: &'static str,
        version: u32,
        calls: AtomicUsize,
        mask: u8,
    }

    impl TestConverter {
        fn new(id: &'static str, version: u32) -> Self {
            Self {
                id,
                version,
                calls: AtomicUsize::new(0),
                mask: 0x5a,
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl Converter for TestConverter {
        fn id(&self) -> &'static str {
            self.id
        }

        fn version(&self) -> u32 {
            self.version
        }

        fn convert(&self, input: &[u8]) -> anyhow::Result<Vec<u8>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(input.iter().map(|byte| byte ^ self.mask).collect())
        }
    }

    /// A unique directory under the OS temp directory, removed on drop.
    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "larp-pipeline-cache-{label}-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn converted(input: &[u8], mask: u8) -> Vec<u8> {
        input.iter().map(|byte| byte ^ mask).collect()
    }

    #[test]
    fn keys_are_stable_for_converter_id_version_and_input() {
        let first = TestConverter::new("pipeline.test", 1);
        let second = TestConverter::new("pipeline.test", 1);
        let newer = TestConverter::new("pipeline.test", 2);
        let other = TestConverter::new("pipeline.other", 1);
        let input = b"same input";

        let key = CacheKey::new(&first, input);
        assert_eq!(key, CacheKey::new(&second, input));
        assert_eq!(key.to_hex(), CacheKey::new(&second, input).to_hex());
        assert_ne!(key, CacheKey::new(&newer, input));
        assert_ne!(key, CacheKey::new(&other, input));
        assert_ne!(key, CacheKey::new(&first, b"different input"));

        // Constructing keys in either order yields the same values.
        let forward = [CacheKey::new(&first, input), CacheKey::new(&newer, input)];
        let reverse = [CacheKey::new(&newer, input), CacheKey::new(&first, input)];
        assert_eq!(forward, [reverse[1], reverse[0]]);
    }

    #[test]
    fn hit_returns_stored_bytes_without_reconverting() {
        let root = TempRoot::new("hit");
        let cache = Cache::open(root.path()).unwrap();
        let converter = TestConverter::new("pipeline.hit", 1);
        let input = b"cache me";

        let path = cache.get_or_convert(&converter, input).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), converted(input, converter.mask));
        assert_eq!(converter.calls(), 1);

        let again = cache.get_or_convert(&converter, input).unwrap();
        assert_eq!(again, path);
        assert_eq!(std::fs::read(&again).unwrap(), converted(input, converter.mask));
        assert_eq!(converter.calls(), 1, "a hit must not run the converter");
    }

    #[test]
    fn changed_input_id_or_version_misses_the_existing_entry() {
        let root = TempRoot::new("miss");
        let cache = Cache::open(root.path()).unwrap();
        let original = TestConverter::new("pipeline.miss", 1);
        let newer = TestConverter::new("pipeline.miss", 2);
        let other = TestConverter::new("pipeline.other", 1);

        let first = cache.get_or_convert(&original, b"input").unwrap();
        assert_eq!(original.calls(), 1);

        let new_version_key = CacheKey::new(&newer, b"input");
        assert_ne!(new_version_key, CacheKey::new(&original, b"input"));
        assert!(!cache.path_for(&new_version_key).exists());
        let new_version = cache.get_or_convert(&newer, b"input").unwrap();
        assert_ne!(new_version, first);

        let new_input = cache.get_or_convert(&original, b"other input").unwrap();
        let new_id = cache.get_or_convert(&other, b"input").unwrap();
        assert_ne!(new_input, first);
        assert_ne!(new_id, first);
        assert_eq!(original.calls(), 2);
        assert_eq!(newer.calls(), 1);
        assert_eq!(other.calls(), 1);
    }

    #[test]
    fn two_cache_instances_agree_on_paths_and_output() {
        let first_root = TempRoot::new("instance-a");
        let second_root = TempRoot::new("instance-b");
        let first_cache = Cache::open(first_root.path()).unwrap();
        let second_cache = Cache::open(second_root.path()).unwrap();
        let first_converter = TestConverter::new("pipeline.det", 3);
        let second_converter = TestConverter::new("pipeline.det", 3);
        let input = b"deterministic";

        let key = CacheKey::new(&first_converter, input);
        let first_path = first_cache.get_or_convert(&first_converter, input).unwrap();
        let second_path = second_cache.get_or_convert(&second_converter, input).unwrap();

        assert_eq!(
            first_path.strip_prefix(first_root.path()).unwrap(),
            second_path.strip_prefix(second_root.path()).unwrap()
        );
        assert_eq!(first_path, first_cache.path_for(&key));
        assert_eq!(second_path, second_cache.path_for(&key));
        assert_eq!(
            std::fs::read(&first_path).unwrap(),
            std::fs::read(&second_path).unwrap()
        );
        assert_eq!(first_converter.calls(), 1);
        assert_eq!(second_converter.calls(), 1);

        let first_root_path = first_root.path().to_path_buf();
        let second_root_path = second_root.path().to_path_buf();
        drop(first_cache);
        drop(second_cache);
        drop(first_root);
        drop(second_root);
        assert!(!first_root_path.exists(), "first temp cache dir not cleaned up");
        assert!(!second_root_path.exists(), "second temp cache dir not cleaned up");
    }
}
