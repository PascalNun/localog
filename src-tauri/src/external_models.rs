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
pub(crate) fn add(
    repository: &WorkspaceRepository,
    path: &Path,
) -> Result<ExternalModel, ExternalModelError> {
    let mut registered = list(repository)?;
    let model = inspect(path, &registered)?;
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

/// Validate a path and hash it, without writing anything.
fn inspect(path: &Path, registered: &[ExternalModel]) -> Result<ExternalModel, ExternalModelError> {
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
        sha256: sha256_of(path).map_err(|_| ExternalModelError::Unreadable)?,
        added_at_ms: crate::storage::unix_time_millis().max(0) as u64,
    })
}

/// The checksum of a file, streamed a megabyte at a time so that a
/// model-sized file never sits in memory whole.
fn sha256_of(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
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
}
