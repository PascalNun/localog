//! Model files somebody already has on disk — from Atomic Chat, LM Studio,
//! Ollama or anywhere else — registered so the bundled runtime loads them
//! where they lie. No download and no copy: the registry remembers the path,
//! the size and the checksum of the file as it was when it was added, and
//! every later use checks the file against that record, so a file that
//! changed on disk is refused exactly like a downloaded model whose bytes no
//! longer match its catalogue entry.
//!
//! The registry lives in the workspace settings beside the saved connections,
//! because it is the same kind of thing: a list somebody curates, shown as
//! cards, that points at things this application does not own.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::storage::{Result as StorageResult, StorageError, WorkspaceRepository};

/// The settings key the registry lives under.
pub(crate) const SETTING_KEY: &str = "generation.externalModels";

/// The prefix every registered id carries. It is how model resolution tells a
/// file somebody brought apart from a catalogued one, without a second table
/// of ids to keep in sync.
pub(crate) const ID_PREFIX: &str = "external-";

/// One model file registered from disk.
///
/// The path is stored as picked rather than copied into app-managed storage:
/// the file belongs to whichever application put it there, and LocaLog only
/// ever points at it. The checksum is of the file as it was when it was
/// registered — the promise every later use is checked against.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExternalModel {
    pub id: String,
    /// The file's own name, which is what a card shows.
    pub name: String,
    pub path: String,
    pub byte_count: u64,
    /// Lowercase hex, the same form the catalogue records its checksums in.
    pub sha256: String,
    pub added_at_ms: u64,
}

/// Whether an identifier names a registered file rather than a catalogued model.
pub(crate) fn is_external_id(model_id: &str) -> bool {
    model_id.starts_with(ID_PREFIX) && model_id.len() > ID_PREFIX.len()
}

fn new_id() -> String {
    format!("{ID_PREFIX}{}", uuid::Uuid::now_v7())
}

/// Read a stored list; a corrupt value reads as empty rather than breaking
/// Settings, and the next save overwrites it.
pub(crate) fn parse(raw: &str) -> Vec<ExternalModel> {
    serde_json::from_str(raw).unwrap_or_default()
}

pub(crate) fn serialize(list: &[ExternalModel]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "[]".to_string())
}

/// The registered model files, in the order they were added.
pub(crate) fn list(repository: &WorkspaceRepository) -> StorageResult<Vec<ExternalModel>> {
    Ok(repository
        .read_setting(SETTING_KEY)?
        .map(|raw| parse(&raw))
        .unwrap_or_default())
}

/// One registered model by id.
pub(crate) fn find(
    repository: &WorkspaceRepository,
    id: &str,
) -> StorageResult<Option<ExternalModel>> {
    Ok(list(repository)?.into_iter().find(|model| model.id == id))
}

/// Why a file could not be registered. Each variant maps to a code the
/// interface has words for, as every other failure this application reports.
#[derive(Debug)]
pub(crate) enum ExternalModelError {
    /// The path is not a .gguf file, or is not a file at all.
    NotGguf,
    /// A .gguf file that could not be read: missing, unreadable, or empty.
    Unreadable,
    /// The same file is already registered.
    AlreadyRegistered,
    Storage(StorageError),
}

impl From<ExternalModelError> for StorageError {
    fn from(error: ExternalModelError) -> Self {
        match error {
            ExternalModelError::NotGguf => StorageError::InvalidData("externalModelNotGguf"),
            ExternalModelError::Unreadable => StorageError::InvalidData("externalModelUnreadable"),
            ExternalModelError::AlreadyRegistered => {
                StorageError::InvalidData("externalModelAlreadyRegistered")
            }
            ExternalModelError::Storage(error) => error,
        }
    }
}

impl From<StorageError> for ExternalModelError {
    fn from(error: StorageError) -> Self {
        Self::Storage(error)
    }
}

/// The file a registration points at, when it is still there at the size it
/// was registered with.
///
/// The same guarantee a catalogued model keeps through `installed_model_path`:
/// presence and exact size here, content through the provenance cache before
/// use. A file that grew or shrank since it was registered is not the file
/// that was registered.
pub(crate) fn registered_file(model: &ExternalModel) -> Option<PathBuf> {
    let path = PathBuf::from(&model.path);
    let matches_size = fs::metadata(&path)
        .map(|meta| meta.is_file() && meta.len() == model.byte_count)
        .unwrap_or(false);
    matches_size.then_some(path)
}

/// Register a model file that is already on disk, hashing it where it lies.
///
/// Nothing is copied and nothing is downloaded. The hash is the expensive
/// part — a 14 GB file takes half a minute — so the caller runs this on a
/// background thread; done here rather than in the command so that every
/// caller gets the same validation.
#[cfg(test)]
pub(crate) fn add(
    repository: &WorkspaceRepository,
    path: &Path,
) -> Result<ExternalModel, ExternalModelError> {
    add_with_progress(repository, path, |_| {})
}

/// The same registration, reporting hash progress as a percentage so the
/// interface can show the wait instead of looking stuck.
pub(crate) fn add_with_progress(
    repository: &WorkspaceRepository,
    path: &Path,
    progress: impl Fn(u32),
) -> Result<ExternalModel, ExternalModelError> {
    let mut registered = list(repository)?;
    let model = inspect(path, &registered, &progress)?;
    registered.push(model.clone());
    repository.write_setting(SETTING_KEY, &serialize(&registered))?;
    Ok(model)
}

/// Remove a registration, returning the list without it.
///
/// The file itself is never touched: removing a card only stops LocaLog
/// pointing at the file, and the bytes stay where their owner put them.
/// An id that is not registered is a no-op success, as it is for the saved
/// connections.
pub(crate) fn remove(
    repository: &WorkspaceRepository,
    id: &str,
) -> Result<Vec<ExternalModel>, ExternalModelError> {
    let mut registered = list(repository)?;
    registered.retain(|model| model.id != id);
    repository.write_setting(SETTING_KEY, &serialize(&registered))?;
    Ok(registered)
}

/// A model file discovery found in a well-known location, offered for
/// one-click registration.
///
/// No checksum here: hashing stays in `add`, so looking through directories
/// never reads a gigabyte. The size comes from the file's metadata, which is
/// what the interface shows until the file is actually added.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiscoveredModel {
    pub path: String,
    pub name: String,
    pub byte_count: u64,
}

/// How deep below a candidate directory the walk still looks, and the most
/// files it will ever offer. Both are hard limits rather than targets: a
/// directory tree nobody curates must not turn into a search of the whole
/// computer, and a machine holding hundreds of models must not be handed a
/// list nobody can read.
const MAX_DEPTH: usize = 4;
const MAX_FILES: usize = 200;

/// The well-known directories discovery looks in, as plain data so that
/// extending the list is trivial.
///
/// These are best-known defaults, not a search of the whole computer: the
/// places Atomic Chat, LM Studio and Ollama put models by default, per
/// operating system, and nothing else. A directory that does not exist is
/// skipped silently. Ollama needs no entry beyond `~/.ollama/models`: its
/// `blobs/` are content-addressed and carry no .gguf name, so the extension
/// filter never offers them, while the `.studio_links` another tool creates
/// there are ordinary .gguf names and are found.
fn candidate_directories() -> Vec<PathBuf> {
    let Some(home) = std::env::home_dir() else {
        return Vec::new();
    };
    #[cfg(target_os = "macos")]
    {
        vec![
            home.join("Library/Application Support/Atomic Chat/data/llamacpp/models"),
            home.join(".lmstudio/models"),
            home.join("Library/Application Support/lmstudio/models"),
            home.join(".ollama/models"),
        ]
    }
    #[cfg(target_os = "windows")]
    {
        let mut directories = vec![home.join(".lmstudio/models"), home.join(".ollama/models")];
        // %APPDATA% is not always inside the profile, so it is asked for
        // rather than derived from it.
        if let Ok(appdata) = std::env::var("APPDATA") {
            directories.push(PathBuf::from(appdata).join("Atomic Chat/data/llamacpp/models"));
        }
        directories
    }
    #[cfg(target_os = "linux")]
    {
        vec![
            home.join(".lmstudio/models"),
            home.join(".ollama/models"),
            home.join(".config/Atomic Chat/data/llamacpp/models"),
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = home;
        Vec::new()
    }
}

/// The candidate .gguf files in the well-known directories, minus the ones
/// already registered. Only directories are read — no file is opened, let
/// alone hashed — so this is cheap enough to run whenever Settings refreshes.
pub(crate) fn discover(repository: &WorkspaceRepository) -> Vec<DiscoveredModel> {
    let registered: std::collections::HashSet<PathBuf> = list(repository)
        .unwrap_or_default()
        .iter()
        .filter_map(|model| fs::canonicalize(&model.path).ok())
        .collect();
    discover_in(&candidate_directories(), &registered)
}

/// The walk over a given set of directories, split from `discover` so the
/// tests can point it at a tempdir rather than at somebody's home.
fn discover_in(
    directories: &[PathBuf],
    registered: &std::collections::HashSet<PathBuf>,
) -> Vec<DiscoveredModel> {
    let mut found = Vec::new();
    for directory in directories {
        walk(directory, 0, registered, &mut found);
    }
    found
}

fn walk(
    directory: &Path,
    depth: usize,
    registered: &std::collections::HashSet<PathBuf>,
    found: &mut Vec<DiscoveredModel>,
) {
    if depth > MAX_DEPTH || found.len() >= MAX_FILES {
        return;
    }
    // A directory that does not exist, or cannot be read, is skipped
    // silently: most of the well-known places are absent on most machines.
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        if found.len() >= MAX_FILES {
            return;
        }
        let path = entry.path();
        // `file_type` does not follow symlinks, so a symlinked directory is
        // never recursed into — no cycles through a link back to an ancestor.
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            walk(&path, depth + 1, registered, found);
            continue;
        }
        let is_gguf = path
            .extension()
            .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("gguf"));
        // `is_file` does follow symlinks, and must: the .gguf files Ollama
        // exposes through .studio_links are symlinks into its blob store.
        if !is_gguf || !path.is_file() {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.len() == 0 {
            continue;
        }
        // A file already registered is not offered again, compared on
        // canonical paths exactly as `add` compares them, so the same file
        // reachable by two paths is still one registration.
        if fs::canonicalize(&path).is_ok_and(|canonical| registered.contains(&canonical)) {
            continue;
        }
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        found.push(DiscoveredModel {
            path: path.to_string_lossy().into_owned(),
            name,
            byte_count: meta.len(),
        });
    }
}

/// Validate a path and hash it, without writing anything.
fn inspect(
    path: &Path,
    registered: &[ExternalModel],
    progress: &dyn Fn(u32),
) -> Result<ExternalModel, ExternalModelError> {
    let is_gguf = path
        .extension()
        .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("gguf"));
    let meta = fs::metadata(path).map_err(|_| ExternalModelError::Unreadable)?;
    if !is_gguf || !meta.is_file() {
        return Err(ExternalModelError::NotGguf);
    }
    if meta.len() == 0 {
        return Err(ExternalModelError::Unreadable);
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .ok_or(ExternalModelError::NotGguf)?;

    // The same file reachable by two paths is one registration, not two, so
    // the comparison happens on canonical paths. A registered path that no
    // longer resolves cannot collide with anything.
    let canonical = fs::canonicalize(path).map_err(|_| ExternalModelError::Unreadable)?;
    let already = registered.iter().any(|model| {
        fs::canonicalize(&model.path)
            .map(|theirs| theirs == canonical)
            .unwrap_or(false)
    });
    if already {
        return Err(ExternalModelError::AlreadyRegistered);
    }

    Ok(ExternalModel {
        id: new_id(),
        name,
        path: path.to_string_lossy().into_owned(),
        byte_count: meta.len(),
        sha256: sha256_of(path, progress).map_err(|_| ExternalModelError::Unreadable)?,
        added_at_ms: crate::storage::unix_time_millis().max(0) as u64,
    })
}

/// The checksum of a file, streamed a megabyte at a time so that a
/// model-sized file never sits in memory whole. Progress is reported as a
/// whole percentage, only when it changes — a hundred events at most for any
/// file, however large.
fn sha256_of(path: &Path, progress: &dyn Fn(u32)) -> std::io::Result<String> {
    let total = fs::metadata(path)?.len();
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut done = 0u64;
    let mut reported = 0u32;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        done += read as u64;
        if total > 0 {
            let percent = ((u128::from(done) * 100) / u128::from(total)) as u32;
            if percent > reported {
                reported = percent;
                progress(percent);
            }
        }
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// A conservative guess at the installed-RAM class a file needs, from its
/// size alone.
///
/// This is an estimate, not a measurement: every catalogued model was placed
/// in its class by hand after being run here, and a file LocaLog did not
/// download has had no such judgement made about it. Weights are taken as
/// their size on disk plus half again for context and runtime, and the result
/// is rounded up to the next class, because being wrong downwards costs a
/// swapping machine and being wrong upwards only costs a smaller model than
/// necessary. Files above the largest class report the largest class; the
/// context sizing at queue time still works from the real byte count.
pub(crate) fn estimated_minimum_memory_gb(byte_count: u64) -> u32 {
    const CLASSES: [u32; 6] = [8, 16, 24, 32, 48, 64];
    // ceil(byte_count * 1.5 / 1e9) in integer arithmetic, with the gigabyte
    // as 1e9 bytes — the unit every size in this application is shown in.
    let needed = u32::try_from((u128::from(byte_count) * 3 + 2_000_000_000 - 1) / 2_000_000_000)
        .unwrap_or(u32::MAX);
    CLASSES
        .iter()
        .copied()
        .find(|class| *class >= needed)
        .unwrap_or(64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn repository(root: &Path) -> WorkspaceRepository {
        WorkspaceRepository::open(root).expect("a fresh workspace opens")
    }

    /// A small synthetic stand-in for a model file. Never a real model:
    /// the tests must pass on a machine with no models on it.
    fn write_gguf(directory: &Path, name: &str, contents: &[u8]) -> PathBuf {
        let path = directory.join(name);
        fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn the_memory_class_rounds_up_from_the_file_size() {
        // The sanity values are the brief's: a 2.7 GB file belongs in the
        // 8 GB class, and each step up moves exactly one class.
        assert_eq!(estimated_minimum_memory_gb(2_700_000_000), 8);
        assert_eq!(estimated_minimum_memory_gb(5_700_000_000), 16);
        assert_eq!(estimated_minimum_memory_gb(7_000_000_000), 16);
        assert_eq!(estimated_minimum_memory_gb(14_400_000_000), 24);
        assert_eq!(estimated_minimum_memory_gb(16_700_000_000), 32);
    }

    #[test]
    fn the_memory_class_boundaries_are_exact() {
        // 5.33… GB needs exactly 8 GB with the half-again margin, and one
        // byte more tips into the next class.
        assert_eq!(estimated_minimum_memory_gb(5_333_333_333), 8);
        assert_eq!(estimated_minimum_memory_gb(5_333_333_334), 16);
        // An empty file is refused at registration, but the estimate still
        // answers the smallest class rather than nothing.
        assert_eq!(estimated_minimum_memory_gb(0), 8);
        // Above the largest class the largest class is reported.
        assert_eq!(estimated_minimum_memory_gb(100_000_000_000), 64);
    }

    #[test]
    fn only_the_prefixed_ids_are_external() {
        assert!(is_external_id("external-0199-4f3a"));
        assert!(!is_external_id("gemma4-12b"));
        assert!(!is_external_id("external"));
        assert!(!is_external_id("external-"));
        assert!(!is_external_id(""));
        assert!(new_id().starts_with(ID_PREFIX));
    }

    #[test]
    fn a_file_roundtrips_through_the_registry() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        let repository = repository(root);
        let path = write_gguf(root, "my-model.gguf", b"synthetic weights");

        let added = add(&repository, &path).expect("a .gguf file registers");
        assert!(added.id.starts_with(ID_PREFIX));
        assert_eq!(added.name, "my-model.gguf");
        assert_eq!(added.byte_count, 17);
        // The checksum is of the file as it lies, not of anything LocaLog
        // copied: the same bytes hash the same everywhere.
        let mut hasher = Sha256::new();
        hasher.update(b"synthetic weights");
        assert_eq!(added.sha256, format!("{:x}", hasher.finalize()));

        let listed = list(&repository).unwrap();
        assert_eq!(listed, vec![added.clone()]);
        assert_eq!(registered_file(&added), Some(path.clone()));

        // Removing takes the registration and never the file.
        let remaining = remove(&repository, &added.id).expect("removal succeeds");
        assert!(remaining.is_empty());
        assert!(list(&repository).unwrap().is_empty());
        assert!(path.exists(), "the file itself is never deleted");
        // Removing an id that is not registered is a no-op success.
        assert!(remove(&repository, &added.id).unwrap().is_empty());
    }

    #[test]
    fn the_same_file_registers_only_once() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        let repository = repository(root);
        let path = write_gguf(root, "model.gguf", b"weights");
        add(&repository, &path).unwrap();
        // The same file by a second path — here the same path again — is
        // refused rather than listed twice.
        assert!(matches!(
            add(&repository, &path),
            Err(ExternalModelError::AlreadyRegistered)
        ));
        assert_eq!(list(&repository).unwrap().len(), 1);
    }

    #[test]
    fn a_file_that_changed_size_is_no_longer_the_registered_file() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        let repository = repository(root);
        let path = write_gguf(root, "model.gguf", b"weights");
        let added = add(&repository, &path).unwrap();
        fs::write(&path, b"different weights").unwrap();
        assert_eq!(registered_file(&added), None);
    }

    #[test]
    fn what_is_not_a_usable_gguf_is_refused() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        let repository = repository(root);

        let wrong_extension = write_gguf(root, "model.bin", b"weights");
        assert!(matches!(
            add(&repository, &wrong_extension),
            Err(ExternalModelError::NotGguf)
        ));
        // The extension check is case-insensitive.
        let upper = write_gguf(root, "model.GGUF", b"weights");
        assert!(add(&repository, &upper).is_ok());

        let empty = write_gguf(root, "empty.gguf", b"");
        assert!(matches!(
            add(&repository, &empty),
            Err(ExternalModelError::Unreadable)
        ));
        assert!(matches!(
            add(&repository, &root.join("missing.gguf")),
            Err(ExternalModelError::Unreadable)
        ));
        assert!(matches!(
            add(&repository, root),
            Err(ExternalModelError::NotGguf)
        ));
        // Nothing was registered by any of the refusals.
        assert_eq!(list(&repository).unwrap().len(), 1);
    }

    #[test]
    fn a_corrupt_registry_reads_as_empty() {
        assert!(parse("not json").is_empty());
        assert!(parse("").is_empty());
        let list = vec![ExternalModel {
            id: new_id(),
            name: "model.gguf".to_string(),
            path: "/tmp/model.gguf".to_string(),
            byte_count: 1,
            sha256: "abc".to_string(),
            added_at_ms: 1,
        }];
        assert_eq!(parse(&serialize(&list)), list);
    }

    /// Discovery pointed at given directories, with the given paths already
    /// registered. Never at a real home: the tests run anywhere.
    fn discovered(directories: &[PathBuf], registered: &[PathBuf]) -> Vec<DiscoveredModel> {
        let registered: std::collections::HashSet<PathBuf> = registered
            .iter()
            .filter_map(|path| fs::canonicalize(path).ok())
            .collect();
        discover_in(directories, &registered)
    }

    #[test]
    fn nested_gguf_files_are_found_with_name_and_size() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        let nested = root.join("publisher/model");
        fs::create_dir_all(&nested).unwrap();
        write_gguf(&nested, "model.gguf", b"weights");
        // The extension check is case-insensitive, as it is at registration.
        write_gguf(root, "top.GGUF", b"top");

        let found = discovered(&[root.to_path_buf()], &[]);
        assert_eq!(found.len(), 2);
        let model = found
            .iter()
            .find(|model| model.name == "model.gguf")
            .expect("the nested file is found");
        assert_eq!(model.byte_count, 7);
        // Component-wise, so the assertion holds with either platform's
        // separator; a string suffix would only hold on Unix.
        let expected = Path::new("publisher").join("model").join("model.gguf");
        assert!(
            Path::new(&model.path).ends_with(&expected),
            "{}",
            model.path
        );
    }

    #[test]
    fn the_depth_limit_is_respected() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        let mut directory = root.to_path_buf();
        for level in 0..6 {
            write_gguf(&directory, &format!("level{level}.gguf"), b"x");
            directory = directory.join(format!("l{level}"));
            fs::create_dir_all(&directory).unwrap();
        }

        let found = discovered(&[root.to_path_buf()], &[]);
        let names: Vec<&str> = found.iter().map(|model| model.name.as_str()).collect();
        // The root and the first four directories below it are read; the
        // fifth level down is beyond the limit.
        assert_eq!(found.len(), 5, "{names:?}");
        assert!(!names.contains(&"level5.gguf"), "{names:?}");
    }

    #[test]
    fn what_is_not_a_nonempty_gguf_is_ignored() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        // Atomic Chat's download descriptor is named like a model but is not
        // one; an empty .gguf is not a model either.
        write_gguf(
            root,
            "model.gguf.url",
            b"https://example.invalid/model.gguf",
        );
        write_gguf(root, "notes.txt", b"x");
        write_gguf(root, "empty.gguf", b"");
        write_gguf(root, "real.gguf", b"x");

        let found = discovered(&[root.to_path_buf()], &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "real.gguf");
    }

    #[test]
    fn the_cap_is_a_hard_limit() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        for index in 0..(MAX_FILES + 10) {
            write_gguf(root, &format!("model{index}.gguf"), b"x");
        }

        let found = discovered(&[root.to_path_buf()], &[]);
        assert_eq!(found.len(), MAX_FILES);
    }

    #[test]
    fn a_nonexistent_directory_yields_nothing() {
        let temporary = tempdir().unwrap();
        let found = discovered(&[temporary.path().join("not-here")], &[]);
        assert!(found.is_empty());
    }

    #[test]
    fn an_already_registered_file_is_not_offered() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        let registered = write_gguf(root, "registered.gguf", b"x");
        write_gguf(root, "new.gguf", b"y");

        let found = discovered(&[root.to_path_buf()], &[registered]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "new.gguf");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_gguf_is_offered_but_a_symlinked_directory_is_not_walked() {
        // Ollama's .studio_links are symlinks into its blob store, so a
        // symlinked file must be offered; a symlinked directory must not be
        // recursed into, or a link back to an ancestor would loop the walk.
        use std::os::unix::fs::symlink;
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        let real = write_gguf(root, "real.gguf", b"weights");
        let links = root.join(".studio_links");
        fs::create_dir_all(&links).unwrap();
        symlink(&real, links.join("linked.gguf")).unwrap();
        symlink(root, links.join("cycle")).unwrap();

        let found = discovered(&[root.to_path_buf()], &[]);
        let names: Vec<&str> = found.iter().map(|model| model.name.as_str()).collect();
        assert_eq!(found.len(), 2, "{names:?}");
        assert!(names.contains(&"real.gguf"), "{names:?}");
        assert!(names.contains(&"linked.gguf"), "{names:?}");
    }

    #[test]
    fn the_well_known_directories_are_absolute() {
        // Plain data, but never relative: a relative entry would walk
        // whatever directory the process happens to start in.
        for directory in candidate_directories() {
            assert!(directory.is_absolute(), "{directory:?}");
        }
    }
}
