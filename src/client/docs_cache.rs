//! Parsed rustdoc JSON and its path index, stored as postcard next to the
//! JSON. Reading it is about three times faster than parsing the JSON, and
//! skips building the path index; the CLI loads every crate again per call.
//!
//! Postcard stores values without field names, so a file is only readable
//! with the exact layout it was written with. The file name carries a
//! fingerprint of that layout, traced from the types' serde implementations,
//! so any change to them (a `rustdoc-types` bump, a new field in the path
//! index) writes a new file instead of misreading an old one.

use crate::client::paths::ImportablePaths;
use rustdoc_types as rt;
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use serde_reflection::{Samples, Tracer, TracerConfig};
use std::{
    collections::HashMap,
    fs::{self, File, FileTimes},
    hash::{DefaultHasher, Hash as _, Hasher as _},
    io::{BufWriter, Write as _},
    marker::PhantomData,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{Duration, SystemTime},
};
use tracing::{debug, warn};

const EXTENSION: &str = "postcard.zst";
/// A cache of another layout unused this long is removed. Until then another
/// binary may still use it: an installed binary next to a dev build with a
/// changed path index. Removing it too early only costs that binary one more
/// parse of the JSON.
const UNUSED_LAYOUT: Duration = Duration::from_secs(3600);

/// Hash of every struct, field and enum variant that ends up in the file, in
/// order. `None` when the layout can't be traced: then nothing is cached.
static FINGERPRINT: LazyLock<Option<String>> = LazyLock::new(|| match layout() {
    Ok(layout) => {
        // Only needs to be stable for one binary: a different hash after a
        // Rust update only means reading the JSON once more.
        let mut hasher = DefaultHasher::new();
        layout.hash(&mut hasher);
        Some(format!("{:016x}", hasher.finish()))
    }
    Err(err) => {
        warn!(%err, "can't trace the rustdoc cache layout, not caching");
        None
    }
});

/// The traced layout of what's stored, as text.
fn layout() -> serde_reflection::Result<String> {
    let mut tracer = Tracer::new(TracerConfig::default());
    // Each enum has to be traced on its own to see all its variants. A new
    // enum in rustdoc-types makes `registry()` fail, and
    // `tests::layout_is_traceable` with it.
    macro_rules! enums {
        ($($ty:ty),* $(,)?) => { $( tracer.trace_simple_type::<$ty>()?; )* };
    }
    enums!(
        rt::Abi,
        rt::AssocItemConstraintKind,
        rt::Attribute,
        rt::GenericArg,
        rt::GenericArgs,
        rt::GenericBound,
        rt::GenericParamDefKind,
        rt::ItemKind,
        rt::MacroKind,
        rt::PreciseCapturingArg,
        rt::ReprKind,
        rt::StabilityLevel,
        rt::StructKind,
        rt::Term,
        rt::TraitBoundModifier,
        rt::Type,
        rt::VariantKind,
        rt::Visibility,
        rt::WherePredicate,
        rt::ItemEnum,
    );
    tracer.trace_type::<(rt::Crate, ImportablePaths)>(&Samples::new())?;
    Ok(format!("{:?}", tracer.registry()?))
}

/// `x86_64-unknown-linux-gnu.json.zst` -> `x86_64-unknown-linux-gnu.<fingerprint>.postcard.zst`.
fn cache_path(json: &Path) -> Option<PathBuf> {
    let fingerprint = FINGERPRINT.as_deref()?;
    let stem = json_stem(json)?;
    Some(json.with_file_name(format!("{stem}.{fingerprint}.{EXTENSION}")))
}

/// The cached docs for `json`, if there are any written after it. A file that
/// doesn't decode is deleted.
pub(crate) fn load(json: &Path) -> Option<(rt::Crate, ImportablePaths)> {
    let path = cache_path(json)?;
    let modified = |path: &Path| fs::metadata(path).and_then(|meta| meta.modified()).ok();
    // A re-downloaded JSON is newer than the cache made from the old one.
    if modified(&path)? < modified(json)? {
        return None;
    }
    let decoded = zstd::decode_all(File::open(&path).ok()?)
        .map_err(|err| err.to_string())
        .and_then(|bytes| {
            postcard::from_bytes::<(PresizedCrate, ImportablePaths)>(&bytes)
                .map_err(|err| err.to_string())
        });
    match decoded {
        Ok((docs, importable)) => {
            debug!(path = %path.display(), "loaded cached rustdoc");
            mark_used(&path);
            Some((docs.into(), importable))
        }
        Err(err) => {
            warn!(path = %path.display(), %err, "can't read cached rustdoc, removing it");
            let _ = fs::remove_file(&path);
            None
        }
    }
}

/// `rustdoc_types::Crate` with its fields in the same order, so it reads the
/// same bytes; only its two large maps are created at their final size.
/// serde's own `HashMap` caps what it reserves up front, so the index of a
/// crate like aws-sdk-ec2 grew about ten times, moving every item each time:
/// a third of loading it. A new field in `Crate` makes `tests::round_trips`
/// fail: copy it here.
#[derive(Deserialize)]
struct PresizedCrate {
    root: rt::Id,
    crate_version: Option<String>,
    includes_private: bool,
    #[serde(deserialize_with = "presized")]
    index: HashMap<rt::Id, rt::Item>,
    #[serde(deserialize_with = "presized")]
    paths: HashMap<rt::Id, rt::ItemSummary>,
    external_crates: HashMap<u32, rt::ExternalCrate>,
    target: rt::Target,
    format_version: u32,
}

impl From<PresizedCrate> for rt::Crate {
    fn from(c: PresizedCrate) -> Self {
        Self {
            root: c.root,
            crate_version: c.crate_version,
            includes_private: c.includes_private,
            index: c.index,
            paths: c.paths,
            external_crates: c.external_crates,
            target: c.target,
            format_version: c.format_version,
        }
    }
}

/// A map reserved for the entry count postcard stores in front of it.
fn presized<'de, D, K, V>(deserializer: D) -> Result<HashMap<K, V>, D::Error>
where
    D: Deserializer<'de>,
    K: Deserialize<'de> + Eq + std::hash::Hash,
    V: Deserialize<'de>,
{
    struct Presized<K, V>(PhantomData<(K, V)>);
    impl<'de, K, V> Visitor<'de> for Presized<K, V>
    where
        K: Deserialize<'de> + Eq + std::hash::Hash,
        V: Deserialize<'de>,
    {
        type Value = HashMap<K, V>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a map")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut map = HashMap::with_capacity(access.size_hint().unwrap_or(0));
            while let Some((key, value)) = access.next_entry()? {
                map.insert(key, value);
            }
            Ok(map)
        }
    }
    deserializer.deserialize_map(Presized(PhantomData))
}

/// Set the access time to now: it marks the last use, for
/// `remove_other_layouts`. Set here because many systems don't update it on
/// reads (`noatime`, Windows). The modification time stays when the file was
/// written from the JSON.
fn mark_used(path: &Path) {
    let _ = File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_times(FileTimes::new().set_accessed(SystemTime::now())));
}

/// Write the cache for `json`, through `tmp_dir`, and remove caches of other
/// layouts next to it. Best effort: failures are logged.
pub(crate) fn store(json: &Path, tmp_dir: &Path, docs: &rt::Crate, importable: &ImportablePaths) {
    let Some(path) = cache_path(json) else {
        return;
    };
    let write = || -> anyhow::Result<()> {
        let tmp = tempfile::NamedTempFile::new_in(tmp_dir)?;
        let mut encoder = zstd::Encoder::new(BufWriter::new(tmp.reopen()?), 1)?;
        postcard::to_io(&(docs, importable), &mut encoder)?;
        encoder.finish()?.flush()?;
        tmp.persist(&path)?;
        Ok(())
    };
    if let Err(err) = write() {
        warn!(path = %path.display(), %err, "can't cache parsed rustdoc");
        return;
    }
    remove_other_layouts(&path);
}

/// Remove the caches made from `json`, whatever their layout: it was
/// downloaded again.
pub(crate) fn remove(json: &Path) {
    if let Some(stem) = json_stem(json) {
        remove_caches(json, stem, None, None);
    }
}

/// Caches of the same docs written with another layout and unused for
/// `UNUSED_LAYOUT`.
fn remove_other_layouts(current: &Path) {
    let name = current.file_name().and_then(|n| n.to_str());
    // `<stem>.<fingerprint>.postcard.zst`
    if let Some(stem) = name.and_then(|name| name.split('.').next()) {
        remove_caches(current, stem, name, Some(UNUSED_LAYOUT));
    }
}

/// `x86_64-unknown-linux-gnu` for `x86_64-unknown-linux-gnu.json.zst`.
fn json_stem(json: &Path) -> Option<&str> {
    json.file_name()?.to_str()?.strip_suffix(".json.zst")
}

/// Delete `<stem>.*.postcard.zst` next to `sibling`, except `keep` and files
/// used more recently than `unused_for`.
fn remove_caches(sibling: &Path, stem: &str, keep: Option<&str>, unused_for: Option<Duration>) {
    let Some(entries) = sibling.parent().and_then(|dir| fs::read_dir(dir).ok()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if Some(name) != keep
            && name.ends_with(EXTENSION)
            && name
                .strip_prefix(stem)
                .is_some_and(|rest| rest.starts_with('.'))
            && unused_for.is_none_or(|unused_for| {
                entry
                    .metadata()
                    .and_then(|meta| meta.accessed())
                    .ok()
                    .and_then(|accessed| accessed.elapsed().ok())
                    .is_some_and(|age| age > unused_for)
            })
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::fixture;
    use anyhow::Result;

    #[test]
    fn layout_is_traceable() {
        // Fails when rustdoc-types gets a new enum: add it to `layout()`.
        layout().unwrap();
        assert!(FINGERPRINT.is_some());
    }

    /// A copy of the axum fixture in a temp dir, as the download would leave it.
    fn cached_json(dir: &Path) -> Result<PathBuf> {
        let json = dir.join("x86_64-unknown-linux-gnu.json.zst");
        fs::copy(fixture("axum_0.8.9.json.zst")?, &json)?;
        Ok(json)
    }

    async fn parse(json: &Path) -> Result<(rt::Crate, ImportablePaths)> {
        let docs = crate::client::get_docs::parse_rustdoc_json(json).await?;
        let importable = ImportablePaths::new(&docs);
        Ok((docs, importable))
    }

    #[tokio::test]
    async fn round_trips_and_goes_stale() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let json = cached_json(dir.path())?;
        assert!(load(&json).is_none(), "nothing cached yet");

        let (docs, importable) = parse(&json).await?;
        store(&json, dir.path(), &docs, &importable);
        let path = cache_path(&json).unwrap();
        let written = fs::metadata(&path)?.modified()?;
        let (loaded, loaded_paths) = load(&json).expect("cached");
        let meta = fs::metadata(&path)?;
        assert!(
            meta.accessed()?.elapsed()? < Duration::from_secs(60),
            "loading marks the use"
        );
        assert_eq!(meta.modified()?, written, "the write time stays");
        assert_eq!(loaded, docs, "the whole crate survives");
        assert_eq!(
            loaded_paths.of(&docs.root),
            importable.of(&docs.root),
            "path index survives"
        );
        assert_eq!(
            loaded_paths.ids("axum::Router"),
            importable.ids("axum::Router")
        );

        // A re-downloaded JSON makes the cache stale.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        File::options()
            .write(true)
            .open(&json)?
            .set_modified(later)?;
        assert!(load(&json).is_none());
        Ok(())
    }

    #[test]
    fn marking_use_sets_only_the_access_time() -> Result<()> {
        // Not through `load`: reading the file lets some systems (`relatime`)
        // update the access time themselves, which would hide a missing call.
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("cache");
        fs::write(&path, b"")?;
        let long_ago = SystemTime::now() - UNUSED_LAYOUT;
        File::options().write(true).open(&path)?.set_times(
            FileTimes::new()
                .set_modified(long_ago)
                .set_accessed(long_ago),
        )?;

        mark_used(&path);

        let meta = fs::metadata(&path)?;
        assert!(meta.accessed()?.elapsed()? < Duration::from_secs(60));
        assert_eq!(meta.modified()?, long_ago);
        Ok(())
    }

    #[tokio::test]
    async fn broken_and_outdated_caches_are_removed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let json = cached_json(dir.path())?;
        let path = cache_path(&json).unwrap();

        fs::write(&path, b"not zstd")?;
        assert!(load(&json).is_none());
        assert!(!path.exists(), "a broken cache is deleted");

        let old_layout = dir.path().join(format!(
            "x86_64-unknown-linux-gnu.0000000000000000.{EXTENSION}"
        ));
        let other_target = dir
            .path()
            .join(format!("aarch64-apple-darwin.0000000000000000.{EXTENSION}"));
        fs::write(&old_layout, b"")?;
        fs::write(&other_target, b"")?;
        let (docs, importable) = parse(&json).await?;
        store(&json, dir.path(), &docs, &importable);
        assert!(path.exists());
        assert!(old_layout.exists(), "another binary may still use it");

        let unused = SystemTime::now() - UNUSED_LAYOUT - UNUSED_LAYOUT;
        for file in [&old_layout, &other_target] {
            File::options()
                .write(true)
                .open(file)?
                .set_times(FileTimes::new().set_accessed(unused))?;
        }
        store(&json, dir.path(), &docs, &importable);
        assert!(!old_layout.exists(), "an unused old layout is removed");
        assert!(other_target.exists(), "other targets stay");

        // A new download removes every cache made from the old JSON.
        fs::write(&old_layout, b"")?;
        remove(&json);
        assert!(!path.exists() && !old_layout.exists());
        assert!(other_target.exists(), "other targets stay");
        Ok(())
    }
}
