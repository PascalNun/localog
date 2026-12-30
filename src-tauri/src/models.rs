//! Managed transcription models: quality presets plus consent-gated, verified,
//! on-demand download into app-managed storage. The user chooses a quality; the
//! exact model stays an Advanced detail. Every download is checksum-verified and
//! installed atomically, so an interrupted download never appears as a ready model.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fmt::{Display, Formatter};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::external_models::{self, ExternalModel};

/// One downloadable whisper.cpp ggml model. Checksums and sizes were verified
/// locally against the published files before being recorded here.
#[derive(Clone, Copy)]
struct ModelSpec {
    id: &'static str,
    file_name: &'static str,
    url: &'static str,
    sha256: &'static str,
    byte_count: u64,
    /// What the model is for. Both kinds live in one table because they are the
    /// same problem — a large file fetched once, checksummed, and kept on the
    /// device — and giving generation its own downloader would mean two of
    /// everything: staging, resuming, the disk check, the progress reporting.
    kind: ModelKind,
    /// Which licence this is offered under, as an identifier the interface has
    /// words for. Not a sentence: the licence a model carries is shown before it
    /// is downloaded and listed afterwards, and both of those are the interface's
    /// to word.
    licence: &'static str,
    /// Where the licence itself can be read. Shown rather than summarised —
    /// paraphrasing somebody's licence terms is not this application's place.
    licence_url: &'static str,
    /// Whether somebody has to agree before this can be downloaded.
    ///
    /// False for MIT, which grants its permissions without anybody agreeing to
    /// anything. True for terms that are an agreement — and then the download is
    /// refused until it has been accepted, because a licence step somebody can
    /// walk past is decoration rather than a licence step.
    acceptance_required: bool,
}

/// What a downloaded model does.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ModelKind {
    /// Turns audio into a transcript.
    Transcription,
    /// Separates the voices in a recording.
    Speakers,
    /// Writes the protocol.
    Generation,
}

/// Quality presets, most to least common. Exact model is hidden behind Advanced.
pub(crate) const PRESETS: &[(&str, &str)] = &[
    ("fast", "tiny"),
    ("balanced", "base"),
    ("accurate", "medium"),
];

pub(crate) const DEFAULT_PRESET: &str = "balanced";

/// Models the diariser needs. Both are small next to a transcription model, and
/// both are required together: segmentation finds where voices change, embedding
/// describes each voice so they can be grouped.
pub(crate) const DIARISATION_MODELS: &[&str] = &["speaker-segmentation", "speaker-embedding"];

const MODELS: &[ModelSpec] = &[
    ModelSpec {
        id: "speaker-segmentation",
        file_name: "speaker-segmentation.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-pyannote-segmentation-3-0/resolve/main/model.onnx",
        sha256: "220ad67ca923bef2fa91f2390c786097bf305bceb5e261d4af67b38e938e1079",
        byte_count: 5_992_913,
        kind: ModelKind::Speakers,
        licence: "mit",
        licence_url: "https://github.com/k2-fsa/sherpa-onnx/blob/master/LICENSE",
        acceptance_required: false,
    },
    // The voice embeddings, in the same eres2net family as before but trained on
    // VoxCeleb rather than a Chinese corpus. The first audience speaks German,
    // and the training language mattered more than the architecture: measured on
    // the two synthetic fixtures (December 2026, whisper base, identical input),
    // the Chinese model left one of four voices essentially ungrouped on the
    // natural-voiced fixture even with known boundaries; this one raises that
    // voice from 4.3% to 95.1% window agreement, and the automatic count on the
    // clearer fixture from two voices to three of four. Smaller, too: 26.5 MB
    // against 39.6. The remaining unresolved voice on each fixture is the
    // synthetic-voice-consistency question the Ming study flagged for listening,
    // not an embedding result. The full table is in MODEL_EVALUATION.md.
    ModelSpec {
        id: "speaker-embedding",
        file_name: "speaker-embedding.onnx",
        url: "https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/main/3dspeaker_speech_eres2net_sv_en_voxceleb_16k.onnx",
        sha256: "c4947caf150b8502fdd75bbe4089b971ab1ec42e90ee3ba547faca2cde44d9ee",
        byte_count: 26_485_264,
        kind: ModelKind::Speakers,
        licence: "mit",
        licence_url: "https://github.com/k2-fsa/sherpa-onnx/blob/master/LICENSE",
        acceptance_required: false,
    },
    ModelSpec {
        id: "tiny",
        file_name: "ggml-tiny.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin",
        sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
        byte_count: 77_691_713,
        kind: ModelKind::Transcription,
        licence: "mit",
        licence_url: "https://github.com/ggml-org/whisper.cpp/blob/master/LICENSE",
        acceptance_required: false,
    },
    ModelSpec {
        id: "base",
        file_name: "ggml-base.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin",
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
        byte_count: 147_951_465,
        kind: ModelKind::Transcription,
        licence: "mit",
        licence_url: "https://github.com/ggml-org/whisper.cpp/blob/master/LICENSE",
        acceptance_required: false,
    },
    ModelSpec {
        id: "medium",
        file_name: "ggml-medium.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium.bin",
        sha256: "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208",
        byte_count: 1_533_763_059,
        kind: ModelKind::Transcription,
        licence: "mit",
        licence_url: "https://github.com/ggml-org/whisper.cpp/blob/master/LICENSE",
        acceptance_required: false,
    },
    // The model that writes the protocol, and the one recommended first: it kept
    // 27 to 31 of a reference meeting's 35 stated figures across three runs, where
    // the next best kept as few as 6.
    //
    // Google's own quantisation-aware build rather than a community quantisation.
    // QAT is trained to be quantised, so it holds up at four bits far better than
    // the same weights squeezed afterwards — and holding up means keeping numbers,
    // which is the measure this model was chosen on.
    //
    // Metadata checked against Google's model card and published LFS metadata.
    // Gemma 4 is Apache 2.0; earlier Gemma licence assumptions do not apply.
    ModelSpec {
        id: "gemma4-12b",
        file_name: "gemma-4-12b-it-qat-q4_0.gguf",
        url: "https://huggingface.co/google/gemma-4-12B-it-qat-q4_0-gguf/resolve/29d097773436b69ff9feafd636ab4cf873786537/gemma-4-12b-it-qat-q4_0.gguf",
        sha256: "93567e57a8fe10b23569b9d9ec38cd005deedf71e29477c421a4b83f418a538b",
        byte_count: 6_975_879_296,
        kind: ModelKind::Generation,
        licence: "apache2",
        licence_url: "https://www.apache.org/licenses/LICENSE-2.0",
        acceptance_required: false,
    },
    // The rest of the Gemma 4 family, from Google's own QAT GGUF releases.
    // Apache 2.0, like the 12B. These are options for larger machines and have
    // not been measured on this project's reference meeting, so the picker shows
    // them without a recommendation.
    ModelSpec {
        id: "gemma4-26b",
        file_name: "gemma-4-26B_q4_0-it.gguf",
        url: "https://huggingface.co/google/gemma-4-26B-A4B-it-qat-q4_0-gguf/resolve/d1c082be9cf3c8a514acf63b8761f4b41935842e/gemma-4-26B_q4_0-it.gguf",
        sha256: "3eca3b8f6d7baf218a7dd6bba5fb59a56ee25fe2d567b6f5f589b4f697eca51d",
        byte_count: 14_439_363_584,
        kind: ModelKind::Generation,
        licence: "apache2",
        licence_url: "https://www.apache.org/licenses/LICENSE-2.0",
        acceptance_required: false,
    },
    ModelSpec {
        id: "gemma4-31b",
        file_name: "gemma-4-31B_q4_0-it.gguf",
        url: "https://huggingface.co/google/gemma-4-31B-it-qat-q4_0-gguf/resolve/59dde24573e7e61570dba08b18a2e1fe246955ed/gemma-4-31B_q4_0-it.gguf",
        sha256: "179cfb99212709597eae5929112cfca677e1bbf566178b479ae1da0c4772874b",
        byte_count: 17_651_001_568,
        kind: ModelKind::Generation,
        licence: "apache2",
        licence_url: "https://www.apache.org/licenses/LICENSE-2.0",
        acceptance_required: false,
    },
    // The Qwen 3.5 family above the measured 4B. Same Apache 2.0 licence. The 9B,
    // 27B and 35B-A3B are options for 16 and 32 GB machines and have not been
    // measured here yet. The 35B is a mixture of experts with 3B active, so it
    // keeps the memory of a 35B file and the speed of a small one.
    //
    // The 2B is not offered: the 4B is the smallest size this project has
    // measured producing a protocol, and a smaller model has to clear that bar
    // before it can take a place in the picker.
    ModelSpec {
        id: "qwen3.5-35b-a3b",
        file_name: "Qwen3.5-35B-A3B-Q4_K_M.gguf",
        url: "https://huggingface.co/unsloth/Qwen3.5-35B-A3B-GGUF/resolve/bc014a17be43adabd7066b7a86075ff935c6a4e2/Qwen3.5-35B-A3B-Q4_K_M.gguf",
        sha256: "3b46d1066bc91cc2d613e3bc22ce691dd77e6f0d33c9060690d24ce6de494375",
        byte_count: 22_016_023_168,
        kind: ModelKind::Generation,
        licence: "apache2",
        licence_url: "https://www.apache.org/licenses/LICENSE-2.0",
        acceptance_required: false,
    },
    ModelSpec {
        id: "qwen3.5-27b",
        file_name: "Qwen3.5-27B-Q4_K_M.gguf",
        url: "https://huggingface.co/unsloth/Qwen3.5-27B-GGUF/resolve/3221f178a6b842d04f1fb42f1c413534adcc0a6a/Qwen3.5-27B-Q4_K_M.gguf",
        sha256: "84b5f7f112156d63836a01a69dc3f11a6ba63b10a23b8ca7a7efaf52d5a2d806",
        byte_count: 16_740_812_704,
        kind: ModelKind::Generation,
        licence: "apache2",
        licence_url: "https://www.apache.org/licenses/LICENSE-2.0",
        acceptance_required: false,
    },
    // The newest Qwen generation. Offered at unsloth's dynamic IQ4_XS rather
    // than the family's usual Q4_K_M: the Q4_K_M file is 16.6 GB, which falls
    // into the 32 GB class by this project's conservative mapping (the
    // qwen3.5-27b precedent), while the 24 GB class is defined by files around
    // 14.4 GB. Apache 2.0, like the rest of the family. Not measured on the
    // reference meeting, so the picker shows it without a recommendation.
    ModelSpec {
        id: "qwen3.8-27b",
        file_name: "Qwen3.8-27B-UD-IQ4_XS.gguf",
        url: "https://huggingface.co/unsloth/Qwen3.8-27B-GGUF/resolve/4af51b3542f775b0a8e4b310bfb3f17e01c306c9/Qwen3.8-27B-UD-IQ4_XS.gguf",
        sha256: "4b194b34ecec99fdfb74caef84445ccd01c987de87d96ae8ca50dc434b4b0a38",
        byte_count: 14_352_911_264,
        kind: ModelKind::Generation,
        licence: "apache2",
        licence_url: "https://www.apache.org/licenses/LICENSE-2.0",
        acceptance_required: false,
    },
    ModelSpec {
        id: "qwen3.5-9b",
        file_name: "Qwen3.5-9B-Q4_K_M.gguf",
        url: "https://huggingface.co/unsloth/Qwen3.5-9B-GGUF/resolve/3885219b6810b007914f3a7950a8d1b469d598a5/Qwen3.5-9B-Q4_K_M.gguf",
        sha256: "03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8",
        byte_count: 5_680_522_464,
        kind: ModelKind::Generation,
        licence: "apache2",
        licence_url: "https://www.apache.org/licenses/LICENSE-2.0",
        acceptance_required: false,
    },
    ModelSpec {
        id: "qwen3.5-4b",
        file_name: "Qwen3.5-4B-Q4_K_M.gguf",
        url: "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/e87f176479d0855a907a41277aca2f8ee7a09523/Qwen3.5-4B-Q4_K_M.gguf",
        sha256: "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4",
        byte_count: 2740937888,
        kind: ModelKind::Generation,
        licence: "apache2",
        licence_url: "https://www.apache.org/licenses/LICENSE-2.0",
        acceptance_required: false,
    },
    // The European option. The 3B was removed from the picker: it is smaller than
    // the measured 4B and unmeasured, so it did not clear the product's minimum.
    // The 14B is the smallest European size offered, on 16 GB machines.
    ModelSpec {
        id: "ministral-3-14b",
        file_name: "Ministral-3-14B-Instruct-2512-Q4_K_M.gguf",
        url: "https://huggingface.co/unsloth/Ministral-3-14B-Instruct-2512-GGUF/resolve/9b948841b705cc11285ff274b84ba6c885908b19/Ministral-3-14B-Instruct-2512-Q4_K_M.gguf",
        sha256: "76ce697c065f2e40f1e8e958118b02cab38e2c10a6015f7d7908036a292dc8c8",
        byte_count: 8_239_067_840,
        kind: ModelKind::Generation,
        licence: "apache2",
        licence_url: "https://www.apache.org/licenses/LICENSE-2.0",
        acceptance_required: false,
    },
    ModelSpec {
        id: "ministral-3b",
        file_name: "Ministral-3-3B-Instruct-2512-Q4_K_M.gguf",
        url: "https://huggingface.co/unsloth/Ministral-3-3B-Instruct-2512-GGUF/resolve/7564922f37fa5bbb62b87f09a55c12f1f91d7a6a/Ministral-3-3B-Instruct-2512-Q4_K_M.gguf",
        sha256: "fd46fc371ff0509bfa8657ac956b7de8534d7d9baaa4947975c0648c3aa397f4",
        byte_count: 2146497824,
        kind: ModelKind::Generation,
        licence: "apache2",
        licence_url: "https://www.apache.org/licenses/LICENSE-2.0",
        acceptance_required: false,
    },
    ModelSpec {
        id: "qwen3.5-0.8b",
        file_name: "Qwen3.5-0.8B-Q8_0.gguf",
        url: "https://huggingface.co/ggml-org/Qwen3.5-0.8B-GGUF/resolve/807dfd9a6fadbf703207aac3bfb0b2b3040d077c/Qwen3.5-0.8B-Q8_0.gguf",
        sha256: "37ae482d336108d23516fa35e8e0c4126688d81018b87178a18d752a1357814f",
        byte_count: 833592096,
        kind: ModelKind::Generation,
        licence: "apache2",
        licence_url: "https://www.apache.org/licenses/LICENSE-2.0",
        acceptance_required: false,
    },
    // The European option, and the reason the choice exists at all. Somebody
    // running meetings through this may be doing it under a policy about whose
    // weights their organisation will run, which is a question no benchmark
    // answers. Apache-2.0, so unlike Gemma there is nothing to agree to first —
    // and it is already the candidate the Ollama catalogue names, tested in
    // German. First-party GGUF from Mistral; size and checksum are what the
    // repository reports.
    ModelSpec {
        id: "ministral-8b",
        file_name: "Ministral-3-8B-Instruct-2512-Q4_K_M.gguf",
        url: "https://huggingface.co/mistralai/Ministral-3-8B-Instruct-2512-GGUF/resolve/main/Ministral-3-8B-Instruct-2512-Q4_K_M.gguf",
        sha256: "33e7a72cf5e6e2cfc2f2847075acc013d68bba023e35310cef86b5cf8fdca761",
        byte_count: 5_198_911_904,
        kind: ModelKind::Generation,
        licence: "apache2",
        licence_url: "https://www.apache.org/licenses/LICENSE-2.0",
        acceptance_required: false,
    },
];

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ModelError {
    /// The model's terms are an agreement and nobody has agreed to them.
    LicenceNotAccepted,
    UnknownModel,
    NotEnoughMemory,
    Cancelled,
    NotEnoughSpace {
        needed: u64,
        available: u64,
    },
    Network(String),
    VerifyFailed,
    Io(String),
}

impl Display for ModelError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotEnoughMemory => write!(formatter, "generationModelNeedsMoreMemory"),
            Self::UnknownModel => write!(formatter, "modelUnknown"),
            Self::LicenceNotAccepted => write!(formatter, "licenceNotAccepted"),
            Self::Cancelled => write!(formatter, "downloadCancelled"),
            Self::NotEnoughSpace { needed, available } => write!(
                formatter,
                "notEnoughSpace:needs {}, {} free",
                human_bytes(*needed),
                human_bytes(*available)
            ),
            Self::Network(message) => {
                write!(formatter, "modelNotDownloaded:{message}")
            }
            Self::VerifyFailed => write!(formatter, "downloadCorrupt"),
            Self::Io(message) => write!(formatter, "modelNotSaved:{message}"),
        }
    }
}

impl From<std::io::Error> for ModelError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

/// One preset row for the Transcription settings UI.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PresetStatus {
    pub preset: String,
    pub model_id: String,
    pub byte_count: u64,
    pub installed: bool,
}

/// The whole transcription capability the UI needs: which quality is selected and
/// which presets are ready or need a download.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TranscriptionCapability {
    pub selected_preset: String,
    pub presets: Vec<PresetStatus>,
}

fn spec(model_id: &str) -> Option<&'static ModelSpec> {
    MODELS.iter().find(|model| model.id == model_id)
}

/// Every model file registered from disk on this workspace.
///
/// Reading the registry means opening the workspace database, so this is
/// asked once per listing rather than once per model. The per-id lookups
/// below gate on the external prefix first, which keeps a catalogued id from
/// ever paying for a database open; a workspace that cannot be opened reads
/// as no registered files, which is the honest answer for a status query.
fn external_registry(root: &Path) -> Vec<ExternalModel> {
    let Ok(repository) = crate::storage::WorkspaceRepository::open(root) else {
        return Vec::new();
    };
    external_models::list(&repository).unwrap_or_default()
}

/// The registered file an id names, or nothing for a catalogued id.
fn registered_external(root: &Path, model_id: &str) -> Option<ExternalModel> {
    if !external_models::is_external_id(model_id) {
        return None;
    }
    let repository = crate::storage::WorkspaceRepository::open(root).ok()?;
    external_models::find(&repository, model_id).ok()?
}

/// The terms of a model file somebody brought on disk.
///
/// LocaLog did not choose this file and cannot name its licence, so those
/// fields say so rather than borrowing a catalogue entry's words; there is
/// nothing to accept, because no terms were offered. What can be stated is
/// what was measured when the file was registered — the size, the checksum,
/// whether the file is still there at that size — and a memory class
/// estimated from the size rather than measured, which is the honest
/// difference between this card and a catalogued one.
fn external_terms(external: &ExternalModel) -> ModelTerms {
    ModelTerms {
        model_id: external.id.clone(),
        kind: ModelKind::Generation,
        byte_count: external.byte_count,
        licence: "unknown".to_string(),
        licence_url: String::new(),
        installed: external_models::registered_file(external).is_some(),
        acceptance_required: false,
        minimum_memory_gb: Some(external_models::estimated_minimum_memory_gb(
            external.byte_count,
        )),
        accepted_at_ms: None,
    }
}

/// What a model is, for the screen that has to say so before it is downloaded.
///
/// Serialised for the interface rather than read there: the URL, the checksum and
/// the licence are facts about the file, and the interface's job is to show them,
/// not to hold a second copy that can disagree.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelTerms {
    pub model_id: String,
    pub kind: ModelKind,
    pub byte_count: u64,
    /// An identifier the interface has words for — "mit", "gemma" — never a
    /// sentence. The words are the interface's.
    pub licence: String,
    /// Where the terms themselves can be read.
    pub licence_url: String,
    pub installed: bool,
    pub acceptance_required: bool,
    pub minimum_memory_gb: Option<u32>,
    /// When these terms were accepted, in milliseconds since the epoch, or
    /// nothing if they were not. Recorded so somebody can answer what is on their
    /// machine and what they agreed to — which, in a firm, is a question they may
    /// actually be asked. Milliseconds rather than a date, because every other
    /// time this application stores is milliseconds and the interface already
    /// knows how to say one in eight languages.
    pub accepted_at_ms: Option<i64>,
}

/// Where accepted licences are written down.
///
/// A plain file beside the models rather than a row in the database, because it
/// belongs with the thing it describes and because somebody should be able to
/// read it without this application. One line per model: the identifier, a
/// space, the date.
fn acceptance_file(root: &Path) -> PathBuf {
    models_dir(root).join("accepted-licences.txt")
}

/// Every model whose terms have been accepted, and when.
pub(crate) fn accepted_licences(root: &Path) -> Vec<(String, i64)> {
    let Ok(text) = fs::read_to_string(acceptance_file(root)) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let (model, when) = line.trim().split_once(' ')?;
            let when: i64 = when.trim().parse().ok()?;
            (!model.is_empty()).then(|| (model.to_string(), when))
        })
        .collect()
}

/// Record that somebody accepted a model's terms, with the day they did.
///
/// Accepting twice is not an error and does not write a second line: what
/// matters is that it was accepted, and the first time is the honest date.
pub(crate) fn accept_licence(root: &Path, model_id: &str, at_ms: i64) -> Result<(), ModelError> {
    if spec(model_id).is_none() {
        return Err(ModelError::UnknownModel);
    }
    let mut accepted = accepted_licences(root);
    if accepted.iter().any(|(model, _)| model == model_id) {
        return Ok(());
    }
    accepted.push((model_id.to_string(), at_ms));
    let directory = models_dir(root);
    fs::create_dir_all(&directory)?;
    let written: String = accepted
        .iter()
        .map(|(model, when)| {
            format!(
                "{model} {when}
"
            )
        })
        .collect();
    fs::write(acceptance_file(root), written)?;
    Ok(())
}

/// Everything known about one model's terms, or nothing if it is neither
/// catalogued nor registered from disk.
pub(crate) fn terms(root: &Path, model_id: &str) -> Option<ModelTerms> {
    if let Some(external) = registered_external(root, model_id) {
        return Some(external_terms(&external));
    }
    let model = spec(model_id)?;
    Some(ModelTerms {
        model_id: model.id.to_string(),
        kind: model.kind,
        byte_count: model.byte_count,
        licence: model.licence.to_string(),
        licence_url: model.licence_url.to_string(),
        installed: installed_model_path(root, model_id).is_some(),
        acceptance_required: model.acceptance_required,
        minimum_memory_gb: generation_minimum_memory_gb(root, model_id),
        accepted_at_ms: accepted_licences(root)
            .into_iter()
            .find(|(id, _)| id == model_id)
            .map(|(_, when)| when),
    })
}

/// Conservative installed-RAM classes, not a promise about speed or current free RAM.
///
/// A registered file has no measured class, so it is placed by the estimate
/// from its size; a catalogued id keeps the class it was measured into.
pub(crate) fn generation_minimum_memory_gb(root: &Path, model_id: &str) -> Option<u32> {
    if let Some(external) = registered_external(root, model_id) {
        return Some(external_models::estimated_minimum_memory_gb(
            external.byte_count,
        ));
    }
    match model_id {
        "gemma4-31b" | "gemma4:31b" | "qwen3.5-27b" | "qwen3.5:27b" | "qwen3.5-35b-a3b"
        | "qwen3.5:35b-a3b" => Some(32),
        "gemma4-26b" | "gemma4:26b" | "qwen3.8-27b" | "qwen3.8:27b" => Some(24),
        "gemma4-12b"
        | "gemma4:12b"
        | "qwen3.5-9b"
        | "qwen3.5:9b"
        | "ministral-3-14b"
        | "ministral-3:14b"
        | "ministral-3:14b-instruct-2512-q4_K_M"
        | "ministral-8b"
        | "ministral-3:8b"
        | "ministral-3:8b-instruct-2512-q4_K_M"
        | "granite4.1:8b" => Some(16),
        "qwen3.5-4b"
        | "qwen3.5:4b"
        | "ministral-3b"
        | "ministral-3:3b"
        | "ministral-3:3b-instruct-2512-q4_K_M" => Some(8),
        "qwen3.5-0.8b" | "qwen3.5:0.8b" => Some(4),
        _ => None,
    }
}

pub(crate) fn generation_fits(root: &Path, model_id: &str, memory_gb: Option<u32>) -> bool {
    match (generation_minimum_memory_gb(root, model_id), memory_gb) {
        (Some(needed), Some(available)) => available >= needed,
        _ => true,
    }
}

/// Respect an explicit choice; never silently substitute another installed model.
pub(crate) fn selected_generation_model(
    root: &Path,
    preferred: Option<&str>,
    memory_gb: Option<u32>,
) -> Option<ModelTerms> {
    let models = generation_models(root);
    if let Some(wanted) = preferred {
        return models
            .into_iter()
            .find(|model| model.model_id == wanted && model.installed);
    }
    models
        .into_iter()
        .find(|model| model.installed && generation_fits(root, &model.model_id, memory_gb))
}

pub(crate) fn generation_digest(root: &Path, model_id: &str) -> Option<String> {
    if let Some(external) = registered_external(root, model_id) {
        return Some(external.sha256);
    }
    spec(model_id)
        .filter(|model| model.kind == ModelKind::Generation)
        .map(|model| model.sha256.to_string())
}

/// The terms of everything known, catalogued or registered from disk, for the
/// page that lists them.
pub(crate) fn every_model_terms(root: &Path) -> Vec<ModelTerms> {
    let mut terms: Vec<ModelTerms> = MODELS
        .iter()
        .filter_map(|model| terms(root, model.id))
        .collect();
    terms.extend(external_registry(root).iter().map(external_terms));
    terms
}

/// The models that write protocols, most recommended first.
///
/// Order is the catalogue's, and the catalogue's order is what was measured. The
/// first entry is what a new installation is offered without being asked to
/// choose — the same way transcription offers Balanced. Registered files come
/// after the catalogued models, in the order they were added: they were not
/// measured here, so a catalogued model that is installed and fits is always
/// chosen before one.
pub(crate) fn generation_models(root: &Path) -> Vec<ModelTerms> {
    let mut models: Vec<ModelTerms> = MODELS
        .iter()
        .filter(|model| model.kind == ModelKind::Generation)
        .filter_map(|model| terms(root, model.id))
        .collect();
    models.extend(external_registry(root).iter().map(external_terms));
    models
}

/// The generation model to use: the one asked for if it is here, or the first
/// catalogued one only when nothing has been chosen yet.
///
/// Returns nothing when none is installed, which is a normal first run rather
/// than a fault — the start screen says so before anybody reaches generation.
/// A registered file answers only while it is still at its registered path at
/// its registered size; the content check happens through the provenance
/// cache before inference, as it does for a downloaded model.
pub(crate) fn generation_model_path(root: &Path, preferred: Option<&str>) -> Option<PathBuf> {
    if let Some(wanted) = preferred {
        if let Some(external) = registered_external(root, wanted) {
            return external_models::registered_file(&external);
        }
        return spec(wanted)
            .filter(|model| model.kind == ModelKind::Generation)
            .and_then(|_| installed_model_path(root, wanted));
    }
    MODELS
        .iter()
        .filter(|model| model.kind == ModelKind::Generation)
        .find_map(|model| installed_model_path(root, model.id))
        .or_else(|| {
            external_registry(root)
                .iter()
                .find_map(external_models::registered_file)
        })
}

/// The catalogue digest recorded with generated documents.
///
/// `installed_model_path` deliberately answers only whether a file is present
/// with the expected size. The caller verifies this digest through the durable
/// provenance cache before a model can write a protocol. For a registered
/// file the digest is the checksum taken when the file was added, which is
/// the same promise a catalogue entry keeps.
pub(crate) fn expected_model_digest(root: &Path, model_id: &str) -> Option<String> {
    if let Some(external) = registered_external(root, model_id) {
        return Some(format!("sha256:{}", external.sha256));
    }
    spec(model_id)
        .filter(|_| is_generation_model(root, model_id))
        .map(|model| format!("sha256:{}", model.sha256))
}

/// Whether an identifier names a model that can write protocols.
pub(crate) fn is_generation_model(root: &Path, model_id: &str) -> bool {
    if external_models::is_external_id(model_id) {
        return registered_external(root, model_id).is_some();
    }
    spec(model_id).is_some_and(|model| model.kind == ModelKind::Generation)
}

pub(crate) fn preset_model_id(preset: &str) -> Option<&'static str> {
    PRESETS
        .iter()
        .find(|(name, _)| *name == preset)
        .map(|(_, model)| *model)
}

pub(crate) fn is_known_preset(preset: &str) -> bool {
    preset_model_id(preset).is_some()
}

fn models_dir(root: &Path) -> PathBuf {
    root.join("models")
}

/// Path to an installed model, verified by presence and exact size here.
///
/// Content is checksum-verified while downloading. Processing verifies the
/// selected file through its provenance cache before inference; keeping that
/// expensive work there prevents every settings refresh from reading gigabytes.
/// A registered file is verified the same way against the size recorded when
/// it was added, at the path it was registered with.
pub(crate) fn installed_model_path(root: &Path, model_id: &str) -> Option<PathBuf> {
    if let Some(external) = registered_external(root, model_id) {
        return external_models::registered_file(&external);
    }
    let model = spec(model_id)?;
    let path = models_dir(root).join(model.file_name);
    let matches_size = fs::metadata(&path)
        .map(|meta| meta.len() == model.byte_count)
        .unwrap_or(false);
    matches_size.then_some(path)
}

/// The model file backing a chosen preset, if it is installed.
pub(crate) fn model_path_for_preset(root: &Path, preset: &str) -> Option<PathBuf> {
    installed_model_path(root, preset_model_id(preset)?)
}

/// Where the diariser's models are, once both have been downloaded. Returns
/// `None` unless every one of them is present, because the diariser needs them
/// together and a partial set would fail at the point of use.
pub(crate) fn diarisation_model_paths(root: &Path) -> Option<(PathBuf, PathBuf)> {
    let segmentation = installed_model_path(root, "speaker-segmentation")?;
    let embedding = installed_model_path(root, "speaker-embedding")?;
    Some((segmentation, embedding))
}

/// The embedding model alone, for the embedding sidecar.
///
/// Unlike the sherpa diariser, that pass does not segment: it embeds transcript
/// segments the transcription already placed, so it has no use for the
/// segmentation model and should not be refused when that one file is absent.
pub(crate) fn embedding_model_path(root: &Path) -> Option<PathBuf> {
    installed_model_path(root, "speaker-embedding")
}

/// Total download size of whatever the diariser is still missing, so the user can
/// be told the cost before agreeing to it.
pub(crate) fn diarisation_download_bytes(root: &Path) -> u64 {
    DIARISATION_MODELS
        .iter()
        .filter(|id| installed_model_path(root, id).is_none())
        .filter_map(|id| spec(id))
        .map(|model| model.byte_count)
        .sum()
}

pub(crate) fn capability(root: &Path, selected_preset: &str) -> TranscriptionCapability {
    let presets = PRESETS
        .iter()
        .filter_map(|(preset, model_id)| {
            spec(model_id).map(|model| PresetStatus {
                preset: (*preset).to_string(),
                model_id: (*model_id).to_string(),
                byte_count: model.byte_count,
                installed: installed_model_path(root, model_id).is_some(),
            })
        })
        .collect();
    TranscriptionCapability {
        selected_preset: selected_preset.to_string(),
        presets,
    }
}

/// Remove an installed model to reclaim space, including any staged remnant.
/// Missing is a no-op success.
pub(crate) fn remove_model(root: &Path, model_id: &str) -> Result<(), ModelError> {
    let model = spec(model_id).ok_or(ModelError::UnknownModel)?;
    let directory = models_dir(root);
    let _ = fs::remove_file(directory.join(format!("{}.part", model.file_name)));
    match fs::remove_file(directory.join(model.file_name)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ModelError::Io(error.to_string())),
    }
}

fn require_licence_acceptance(root: &Path, model: &ModelSpec) -> Result<(), ModelError> {
    if model.acceptance_required && !accepted_licences(root).iter().any(|(id, _)| id == model.id) {
        return Err(ModelError::LicenceNotAccepted);
    }
    Ok(())
}

/// Download a model into app-managed storage: stream to a staged file, hash while
/// writing, verify size + digest, then atomically install. Reports 0..=100 percent
/// and observes cancellation between chunks. An interrupted download leaves no
/// visible model — its partial bytes stay in the staged file so the next attempt
/// resumes them, and the final path is never written until the bytes are verified.
pub(crate) fn download_model(
    root: &Path,
    model_id: &str,
    cancellation: &AtomicBool,
    mut progress: impl FnMut(u8),
) -> Result<(), ModelError> {
    let model = spec(model_id).ok_or(ModelError::UnknownModel)?;
    // Before the request, not after it. A licence step that runs alongside the
    // download, or that a second code path can miss, is decoration — so it lives
    // here, where every download passes, rather than in the screen that usually
    // starts one.
    require_licence_acceptance(root, model)?;
    if model.kind == ModelKind::Generation
        && !generation_fits(root, model_id, crate::machine::memory_gb())
    {
        return Err(ModelError::NotEnoughMemory);
    }
    let directory = models_dir(root);
    fs::create_dir_all(&directory)?;

    if installed_model_path(root, model_id).is_some() {
        progress(100);
        return Ok(());
    }

    let staged = directory.join(format!("{}.part", model.file_name));
    let already = fs::metadata(&staged).map(|meta| meta.len()).unwrap_or(0);
    if let Some(available) = available_bytes(&directory)
        && available < model.byte_count.saturating_sub(already)
    {
        return Err(ModelError::NotEnoughSpace {
            needed: model.byte_count.saturating_sub(already),
            available,
        });
    }

    let result = stream_to_staged(model, &staged, cancellation, &mut progress);
    if let Err(error) = result {
        // The partial file is kept so the next attempt resumes it; only bytes
        // that failed verification are corrupt and must not poison a retry.
        if matches!(error, ModelError::VerifyFailed) {
            let _ = fs::remove_file(&staged);
        }
        return Err(error);
    }

    // The staged file is already verified and flushed to disk by the writer, which
    // is where the sync belongs: a reopened read-only handle cannot flush on
    // Windows. Install it at its final path.
    let final_path = directory.join(model.file_name);
    if let Err(error) = fs::rename(&staged, &final_path) {
        let _ = fs::remove_file(&staged);
        return Err(ModelError::Io(error.to_string()));
    }
    progress(100);
    Ok(())
}

fn stream_to_staged(
    model: &ModelSpec,
    staged: &Path,
    cancellation: &AtomicBool,
    progress: &mut impl FnMut(u8),
) -> Result<(), ModelError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        // No global deadline: a 1.5 GB model legitimately takes minutes. Per-operation
        // deadlines still ensure a stalled transfer fails instead of hanging forever.
        .timeout_global(None)
        .timeout_connect(Some(Duration::from_secs(30)))
        // HuggingFace hands large files to a CDN bridge that can take minutes to
        // prepare one before sending the first byte; 60s was measured too short
        // and failed a 7 GB download with "timeout: receive response".
        .timeout_recv_response(Some(Duration::from_secs(600)))
        .build()
        .into();

    // Bytes an earlier attempt already fetched are kept: the request asks only
    // for what is missing, so a dropped connection costs seconds rather than
    // the whole download. A part holding more bytes than the model has cannot
    // be a prefix of it and is discarded.
    let mut existing = fs::metadata(staged).map(|meta| meta.len()).unwrap_or(0);
    if model.byte_count > 0 && existing > model.byte_count {
        let _ = fs::remove_file(staged);
        existing = 0;
    }

    // The checksum must cover the whole file, so the kept bytes are hashed
    // before the new tail is appended to them.
    let mut hasher = Sha256::new();
    if existing > 0 {
        hash_file_into(staged, &mut hasher)?;
        if model.byte_count > 0 && existing == model.byte_count {
            // An earlier attempt fetched every byte but never installed them.
            if format!("{:x}", hasher.clone().finalize()) == model.sha256 {
                return Ok(());
            }
            let _ = fs::remove_file(staged);
            existing = 0;
            hasher = Sha256::new();
        }
    }

    let mut request = agent.get(model.url);
    if existing > 0 {
        request = request.header("Range", format!("bytes={existing}-"));
    }
    let response = request
        .call()
        .map_err(|error| ModelError::Network(truncate(&error.to_string(), 200)))?;

    // A server that ignores the Range header answers 200 with the whole file;
    // appending that to the kept bytes would corrupt the file, so start over.
    let resuming = existing > 0 && response.status().as_u16() == 206;
    if existing > 0 && !resuming {
        let _ = fs::remove_file(staged);
        existing = 0;
        hasher = Sha256::new();
    }
    let expected_body = response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());

    let mut reader = response.into_parts().1.into_reader();
    let mut file = if resuming {
        OpenOptions::new().append(true).open(staged)?
    } else {
        File::create(staged)?
    };
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut written = existing;
    let session_start = written;
    let mut last_percent = percent_of(model.byte_count, written);
    progress(last_percent.min(99));
    loop {
        if cancellation.load(Ordering::Acquire) {
            return Err(ModelError::Cancelled);
        }
        let read = reader
            .read(&mut buffer)
            .map_err(|error| ModelError::Network(truncate(&error.to_string(), 200)))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read])?;
        written += read as u64;
        let percent = percent_of(model.byte_count, written);
        if percent != last_percent {
            last_percent = percent;
            progress(percent.min(99));
        }
    }
    file.flush()?;

    // A connection that dies mid-body looks like a clean end of stream. When
    // the server promised a length, falling short of it is a dropped transfer
    // — not corrupt bytes — so the partial file is kept for the next attempt.
    if let Some(expected) = expected_body
        && written - session_start < expected
    {
        return Err(ModelError::Network(
            "connection closed before the response completed".into(),
        ));
    }

    let digest = format!("{:x}", hasher.finalize());
    if written != model.byte_count || digest != model.sha256 {
        return Err(ModelError::VerifyFailed);
    }

    // On the handle that did the writing, and deliberately: FlushFileBuffers needs
    // write access on Windows, so syncing through a reopened read-only handle
    // fails with "Access is denied" — after the whole model has been fetched and
    // verified. fsync on a read-only descriptor is legal on macOS and Linux, which
    // is why this only ever failed on one of the three.
    file.sync_all()?;
    Ok(())
}

/// The running percentage of a download, from bytes already on disk included.
fn percent_of(byte_count: u64, written: u64) -> u8 {
    if byte_count == 0 {
        return 0;
    }
    // f64 ratio keeps this a plain proportion; byte_count is non-zero here.
    ((written.min(byte_count) as f64 / byte_count as f64) * 100.0) as u8
}

/// Stream a file through a hasher without holding it in memory whole.
fn hash_file_into(path: &Path, hasher: &mut Sha256) -> Result<(), ModelError> {
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(())
}

fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        text.to_string()
    } else {
        text.chars().take(max).collect()
    }
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        // One decimal, so a near-miss never reads as "needs 1 GB, 1 GB free".
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(unix)]
pub(crate) fn available_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } == 0 {
        Some(stat.f_bavail as u64 * stat.f_frsize as u64)
    } else {
        None
    }
}

/// Free space on Windows, asked of a command rather than through FFI.
///
/// This returned nothing at all, which meant Windows alone lost the check that
/// stops a 6.5 GB download filling a disk and failing near the end. The unix
/// branch above uses `statvfs` through `libc`; the Windows equivalent is
/// `GetDiskFreeSpaceEx`, and rather than write unsafe FFI this project cannot
/// run, it asks PowerShell — which fails safely, because a command that cannot
/// run or cannot be parsed answers nothing, and nothing is exactly what this did
/// before.
///
/// Asked about the drive the path is on, not the current one: a workspace on D:
/// is not answered by how much room C: has.
#[cfg(not(unix))]
pub(crate) fn available_bytes(path: &Path) -> Option<u64> {
    let drive = path.components().next().map(|component| {
        component
            .as_os_str()
            .to_string_lossy()
            .trim_end_matches('\\')
            .to_string()
    })?;
    let script = format!(
        "(Get-PSDrive -Name '{}' -ErrorAction Stop).Free",
        drive.trim_end_matches(':')
    );
    let output = crate::process::command("powershell")
        .args(["-NoProfile", "-Command", &script])
        .output()
        .ok()?;
    parse_free_bytes(&String::from_utf8_lossy(&output.stdout))
}

/// The number PowerShell prints for free space.
///
/// Its own function, tested on any machine, for the reason every other parser
/// here is: the command cannot be run where this is developed, but what it
/// prints can be read anywhere.
#[cfg_attr(unix, allow(dead_code))]
fn parse_free_bytes(text: &str) -> Option<u64> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && line.chars().all(|glyph| glyph.is_ascii_digit()))
        .and_then(|line| line.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn diarisation_needs_every_model_before_it_can_run() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        fs::create_dir_all(models_dir(root)).unwrap();
        // The sizes come from the registry, not from literals here: a model
        // change moves them once, in the spec, rather than once per test that
        // happens to know them.
        let seg_bytes = spec("speaker-segmentation").unwrap().byte_count;
        let emb_bytes = spec("speaker-embedding").unwrap().byte_count;
        assert!(diarisation_model_paths(root).is_none());
        assert_eq!(diarisation_download_bytes(root), seg_bytes + emb_bytes);

        // One of two present is still not usable, and the remaining cost reflects it.
        let seg = models_dir(root).join("speaker-segmentation.onnx");
        fs::File::create(&seg).unwrap().set_len(seg_bytes).unwrap();
        assert!(diarisation_model_paths(root).is_none());
        assert_eq!(diarisation_download_bytes(root), emb_bytes);

        let emb = models_dir(root).join("speaker-embedding.onnx");
        fs::File::create(&emb).unwrap().set_len(emb_bytes).unwrap();
        assert_eq!(diarisation_model_paths(root), Some((seg, emb)));
        assert_eq!(diarisation_download_bytes(root), 0);
    }

    #[test]
    fn the_embedding_pass_needs_only_its_own_model() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        fs::create_dir_all(models_dir(root)).unwrap();
        // The segmentation model is not needed by the embedding sidecar.
        assert!(embedding_model_path(root).is_none());
        let emb = models_dir(root).join("speaker-embedding.onnx");
        fs::File::create(&emb)
            .unwrap()
            .set_len(spec("speaker-embedding").unwrap().byte_count)
            .unwrap();
        assert_eq!(embedding_model_path(root), Some(emb));
    }

    #[test]
    fn diarisation_models_are_not_offered_as_transcription_qualities() {
        let temporary = tempdir().unwrap();
        let capability = capability(temporary.path(), "balanced");
        for preset in &capability.presets {
            assert!(
                !DIARISATION_MODELS.contains(&preset.model_id.as_str()),
                "{} is not a transcription quality",
                preset.model_id
            );
        }
    }

    #[test]
    fn every_model_id_is_listed_once() {
        // `spec` answers with the first match, so a second entry for an id is
        // dead weight a reader cannot see a reason for — and this table once
        // carried seven whole copies of itself, added mechanically one model at
        // a time, without a single test noticing. A duplicate id here is always
        // an accident, and this is the place it should be caught.
        let mut seen = std::collections::HashSet::new();
        for model in MODELS {
            assert!(seen.insert(model.id), "the id {} appears twice", model.id);
        }
    }

    #[test]
    fn presets_map_to_known_models() {
        assert_eq!(preset_model_id("fast"), Some("tiny"));
        assert_eq!(preset_model_id("balanced"), Some("base"));
        assert_eq!(preset_model_id("accurate"), Some("medium"));
        assert_eq!(preset_model_id("nonsense"), None);
        assert!(is_known_preset(DEFAULT_PRESET));
        // Every preset must reference a real registry entry.
        for (_, model_id) in PRESETS {
            assert!(spec(model_id).is_some(), "missing spec for {model_id}");
        }
    }

    #[test]
    fn installed_detection_requires_exact_size() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        fs::create_dir_all(models_dir(root)).unwrap();
        let path = models_dir(root).join("ggml-base.bin");
        // Wrong size must not count as installed.
        fs::write(&path, b"not a real model").unwrap();
        assert!(installed_model_path(root, "base").is_none());
        assert!(model_path_for_preset(root, "balanced").is_none());
    }

    #[test]
    fn capability_reports_presets_and_selection() {
        let temporary = tempdir().unwrap();
        let capability = capability(temporary.path(), "accurate");
        assert_eq!(capability.selected_preset, "accurate");
        assert_eq!(capability.presets.len(), PRESETS.len());
        assert!(capability.presets.iter().all(|preset| !preset.installed));
        let fast = capability
            .presets
            .iter()
            .find(|preset| preset.preset == "fast")
            .unwrap();
        assert_eq!(fast.model_id, "tiny");
        assert_eq!(fast.byte_count, 77_691_713);
    }

    #[test]
    fn removing_a_missing_model_is_a_no_op() {
        let temporary = tempdir().unwrap();
        assert_eq!(remove_model(temporary.path(), "base"), Ok(()));
        assert_eq!(
            remove_model(temporary.path(), "unknown"),
            Err(ModelError::UnknownModel)
        );
    }

    #[test]
    fn removal_takes_a_staged_remnant() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        let directory = models_dir(root);
        fs::create_dir_all(&directory).unwrap();

        // remove_model also clears a remnant left beside a real file.
        fs::write(directory.join("ggml-base.bin.part"), b"abandoned").unwrap();
        remove_model(root, "base").unwrap();
        assert!(!directory.join("ggml-base.bin.part").exists());
    }

    #[test]
    fn space_message_distinguishes_near_miss_sizes() {
        let error = ModelError::NotEnoughSpace {
            needed: 1_533_763_059,
            available: 1_400_000_000,
        };
        let message = error.to_string();
        // Whole-unit rounding used to render this as "needs 1 GB, 1 GB free".
        assert!(message.contains("1.4 GB"), "{message}");
        assert!(message.contains("1.3 GB"), "{message}");
    }

    #[test]
    fn download_rejects_an_unknown_model() {
        let temporary = tempdir().unwrap();
        let result = download_model(
            temporary.path(),
            "gigantic",
            &AtomicBool::new(false),
            |_| {},
        );
        assert_eq!(result, Err(ModelError::UnknownModel));
    }

    #[test]
    fn recorded_digests_are_lowercase_hex_of_the_right_length() {
        for model in MODELS {
            assert_eq!(model.sha256.len(), 64, "{} digest length", model.id);
            assert!(
                model
                    .sha256
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                "{} digest format",
                model.id
            );
        }
    }
}

#[cfg(test)]
mod network_tests {
    use super::*;
    use tempfile::tempdir;

    /// Ignored by default: performs a real HTTPS request. Run explicitly with
    /// `cargo test -- --ignored downloads_tiny` to verify the TLS + verify path.
    /// Ignored by default: performs real HTTPS requests. Run with
    /// `cargo test --lib -- --ignored downloads_the_speaker_models`
    #[test]
    #[ignore]
    fn downloads_the_speaker_models() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        for model_id in DIARISATION_MODELS {
            download_model(root, model_id, &AtomicBool::new(false), |_| {})
                .unwrap_or_else(|error| panic!("{model_id} must download: {error}"));
        }
        let (segmentation, embedding) =
            diarisation_model_paths(root).expect("both models must be installed");
        assert_eq!(fs::metadata(&segmentation).unwrap().len(), 5_992_913);
        assert_eq!(fs::metadata(&embedding).unwrap().len(), 39_593_761);
        assert_eq!(diarisation_download_bytes(root), 0);
    }

    #[test]
    #[ignore]
    fn downloads_and_verifies_the_tiny_model() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        let mut last = 0u8;
        download_model(root, "tiny", &AtomicBool::new(false), |percent| {
            last = percent;
        })
        .expect("tiny model must download and verify");
        assert_eq!(last, 100);
        let path = installed_model_path(root, "tiny").expect("model must be installed");
        assert_eq!(fs::metadata(&path).unwrap().len(), 77_691_713);
        // No staged remnant may survive a successful install.
        assert!(!root.join("models/ggml-tiny.bin.part").exists());
    }
}

#[cfg(test)]
mod resume_tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;
    use tempfile::tempdir;

    /// Answer exactly one request, recording the Range header it carried.
    /// `body` is what the server sends; `promised` is the Content-Length it
    /// claims, which may be larger than the body to simulate a dropped
    /// connection.
    fn serve_once(
        status: u16,
        body: Vec<u8>,
        promised: u64,
        offset: u64,
        total: u64,
    ) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model.gguf", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                if stream.read(&mut byte).unwrap() == 0 {
                    break;
                }
                request.push(byte[0]);
            }
            let request = String::from_utf8_lossy(&request).to_string();
            let range = request
                .lines()
                .find(|line| line.to_ascii_lowercase().starts_with("range:"))
                .map(|line| line.trim().to_string())
                .unwrap_or_default();
            let head = if status == 206 {
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {promised}\r\nContent-Range: bytes {offset}-{}/{total}\r\nConnection: close\r\n\r\n",
                    offset + body.len() as u64 - 1
                )
            } else {
                format!(
                    "HTTP/1.1 {status} OK\r\nContent-Length: {promised}\r\nConnection: close\r\n\r\n"
                )
            };
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
            range
        });
        (url, handle)
    }

    fn synthetic_model(url: &str, content: &[u8]) -> ModelSpec {
        // The catalog holds only 'static strings; a test model lives as long
        // as the test process, which is what Box::leak gives it.
        ModelSpec {
            id: Box::leak("synthetic".to_string().into_boxed_str()),
            file_name: Box::leak("synthetic.gguf".to_string().into_boxed_str()),
            url: Box::leak(url.to_string().into_boxed_str()),
            sha256: Box::leak(format!("{:x}", Sha256::digest(content)).into_boxed_str()),
            byte_count: content.len() as u64,
            kind: ModelKind::Generation,
            licence: "apache2",
            licence_url: "",
            acceptance_required: false,
        }
    }

    #[test]
    fn resumes_from_the_kept_bytes() {
        let temporary = tempdir().unwrap();
        let staged = temporary.path().join("model.gguf.part");
        let content = b"the quick brown fox jumps over the lazy dog, again and again";
        let split = 20usize;
        fs::write(&staged, &content[..split]).unwrap();

        let (url, server) = serve_once(
            206,
            content[split..].to_vec(),
            (content.len() - split) as u64,
            split as u64,
            content.len() as u64,
        );
        let model = synthetic_model(&url, content);
        stream_to_staged(&model, &staged, &AtomicBool::new(false), &mut |_| {}).unwrap();

        assert_eq!(
            server.join().unwrap().to_ascii_lowercase(),
            format!("range: bytes={split}-")
        );
        assert_eq!(fs::read(&staged).unwrap(), content);
    }

    #[test]
    fn restarts_when_the_server_ignores_the_range() {
        let temporary = tempdir().unwrap();
        let staged = temporary.path().join("model.gguf.part");
        let content = b"the quick brown fox jumps over the lazy dog, again and again";
        fs::write(&staged, &content[..20]).unwrap();

        // 200 with the whole body: appending it would double the file.
        let (url, server) = serve_once(
            200,
            content.to_vec(),
            content.len() as u64,
            0,
            content.len() as u64,
        );
        let model = synthetic_model(&url, content);
        stream_to_staged(&model, &staged, &AtomicBool::new(false), &mut |_| {}).unwrap();

        server.join().unwrap();
        assert_eq!(fs::read(&staged).unwrap(), content);
    }

    #[test]
    fn a_dropped_connection_keeps_the_part_and_the_next_attempt_finishes() {
        let temporary = tempdir().unwrap();
        let staged = temporary.path().join("model.gguf.part");
        let content = b"the quick brown fox jumps over the lazy dog, again and again";
        let split = 20usize;

        // First attempt: the server promises the whole file but sends only part.
        let (url, server) = serve_once(
            200,
            content[..split].to_vec(),
            content.len() as u64,
            0,
            content.len() as u64,
        );
        let model = synthetic_model(&url, content);
        let result = stream_to_staged(&model, &staged, &AtomicBool::new(false), &mut |_| {});
        assert!(matches!(result, Err(ModelError::Network(_))), "{result:?}");
        server.join().unwrap();
        assert_eq!(fs::read(&staged).unwrap(), content[..split]);

        // Second attempt: the kept bytes are resumed and the file completes.
        let (url, server) = serve_once(
            206,
            content[split..].to_vec(),
            (content.len() - split) as u64,
            split as u64,
            content.len() as u64,
        );
        let model = synthetic_model(&url, content);
        stream_to_staged(&model, &staged, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(
            server.join().unwrap().to_ascii_lowercase(),
            format!("range: bytes={split}-")
        );
        assert_eq!(fs::read(&staged).unwrap(), content);
    }

    #[test]
    fn a_complete_part_is_verified_without_fetching() {
        let temporary = tempdir().unwrap();
        let staged = temporary.path().join("model.gguf.part");
        let content = b"the quick brown fox jumps over the lazy dog, again and again";
        fs::write(&staged, content).unwrap();

        // Port 1 refuses connections: any fetch attempt would fail the test.
        let model = synthetic_model("http://127.0.0.1:1/model.gguf", content);
        stream_to_staged(&model, &staged, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(fs::read(&staged).unwrap(), content);
    }
}

#[cfg(test)]
mod the_catalogue_terms {
    use super::*;
    use tempfile::tempdir;

    /// Every model states a licence and where to read it.
    ///
    /// A downloaded file whose terms nobody can name is exactly what this
    /// application should not do to somebody who chose it for being local.
    #[test]
    fn every_model_names_its_licence_and_where_to_read_it() {
        for model in MODELS {
            assert!(!model.licence.is_empty(), "{} has no licence", model.id);
            assert!(
                model.licence_url.starts_with("https://"),
                "{} has no licence to read: {:?}",
                model.id,
                model.licence_url
            );
        }
    }

    /// The checksum is the whole reason a download can be trusted, so it must be
    /// a real one rather than a placeholder somebody meant to fill in.
    #[test]
    fn every_checksum_is_a_sha256() {
        for model in MODELS {
            assert_eq!(model.sha256.len(), 64, "{} has no sha256", model.id);
            assert!(
                model.sha256.chars().all(|glyph| glyph.is_ascii_hexdigit()),
                "{} has a checksum that is not hexadecimal",
                model.id
            );
            assert!(model.byte_count > 0, "{} has no size", model.id);
        }
    }

    /// There is a model that writes protocols, and the first one is the one the
    /// measurements chose. A catalogue that lost it would leave a fresh
    /// installation with nothing to offer.
    #[test]
    fn a_generation_model_is_catalogued_and_recommended_first() {
        let generation: Vec<&ModelSpec> = MODELS
            .iter()
            .filter(|model| model.kind == ModelKind::Generation)
            .collect();
        assert!(!generation.is_empty(), "nothing writes protocols");
        assert_eq!(generation[0].id, "gemma4-12b");
    }

    #[test]
    fn generation_model_digests_are_catalogue_checksums() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        for model in MODELS
            .iter()
            .filter(|model| model.kind == ModelKind::Generation)
        {
            assert_eq!(
                expected_model_digest(root, model.id).as_deref(),
                Some(format!("sha256:{}", model.sha256).as_str()),
                "{} must record the file checksum, not its licence or display name",
                model.id
            );
            assert!(is_generation_model(root, model.id));
        }
        assert!(!is_generation_model(root, "base"));
    }

    fn install_stub(root: &Path, model_id: &str) {
        let model = spec(model_id).unwrap();
        fs::create_dir_all(models_dir(root)).unwrap();
        File::create(models_dir(root).join(model.file_name))
            .unwrap()
            .set_len(model.byte_count)
            .unwrap();
    }

    #[test]
    fn selection_respects_memory_and_never_substitutes_a_missing_explicit_model() {
        let root = std::env::temp_dir().join(format!("localog-selection-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        install_stub(&root, "gemma4-12b");
        install_stub(&root, "qwen3.5-4b");
        assert_eq!(
            selected_generation_model(&root, None, Some(8))
                .unwrap()
                .model_id,
            "qwen3.5-4b"
        );
        assert_eq!(
            selected_generation_model(&root, None, Some(16))
                .unwrap()
                .model_id,
            "gemma4-12b"
        );
        assert!(selected_generation_model(&root, Some("ministral-3b"), Some(16)).is_none());
        assert!(generation_model_path(&root, Some("ministral-3b")).is_none());
        assert!(generation_model_path(&root, Some("base")).is_none());
        assert!(selected_generation_model(&root, None, Some(4)).is_none());
        assert!(!generation_fits(&root, "gemma4-12b", Some(8)));
        assert!(!generation_fits(&root, "ministral-8b", Some(8)));
        assert!(generation_fits(&root, "ministral-8b", Some(16)));
        assert!(generation_fits(&root, "gemma4-12b", Some(16)));
        assert!(generation_fits(&root, "qwen3.5-0.8b", Some(4)));
        assert_eq!(
            generation_digest(&root, "qwen3.5-4b"),
            Some(spec("qwen3.5-4b").unwrap().sha256.to_string())
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// Nothing is installed on a fresh workspace, and asking must answer that
    /// rather than failing.
    #[test]
    fn a_fresh_workspace_has_no_generation_model() {
        let root = std::env::temp_dir().join(format!("localog-terms-{}", std::process::id()));
        let _ = fs::create_dir_all(&root);
        assert!(generation_model_path(&root, None).is_none());
        assert!(generation_model_path(&root, Some("gemma4-12b")).is_none());
        let listed = generation_models(&root);
        assert!(!listed.is_empty(), "the catalogue is still listed");
        assert!(listed.iter().all(|model| !model.installed));
        let _ = fs::remove_dir_all(&root);
    }

    /// A transcription model is never handed to the generation runtime, however
    /// it is asked for. They are different files for different programs.
    #[test]
    fn a_transcription_model_is_not_offered_for_generation() {
        let root = std::env::temp_dir().join(format!("localog-kinds-{}", std::process::id()));
        let _ = fs::create_dir_all(&root);
        assert!(generation_model_path(&root, Some("base")).is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_explicit_generation_choice_never_falls_back_to_another_model() {
        let root = std::env::temp_dir().join(format!("localog-choice-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(models_dir(&root)).unwrap();

        for model_id in ["gemma4-12b", "ministral-3b"] {
            let model = spec(model_id).unwrap();
            let file = File::create(models_dir(&root).join(model.file_name)).unwrap();
            file.set_len(model.byte_count).unwrap();
        }

        let chosen = generation_model_path(&root, Some("ministral-3b")).unwrap();
        assert_eq!(
            chosen.file_name().unwrap(),
            spec("ministral-3b").unwrap().file_name
        );

        fs::remove_file(chosen).unwrap();
        assert!(generation_model_path(&root, Some("ministral-3b")).is_none());
        assert!(generation_model_path(&root, None).is_some());
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod accepting_terms {
    use super::*;

    fn workspace(label: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("localog-licence-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let _ = fs::create_dir_all(&root);
        root
    }

    /// The check this exists for. A model offered under terms somebody has to
    /// agree to is not downloaded until they have — and the refusal happens
    /// before the request, so nothing is fetched and then regretted.
    #[test]
    fn a_model_with_terms_is_not_downloaded_before_they_are_accepted() {
        let root = workspace("refused");
        let model = ModelSpec {
            acceptance_required: true,
            ..*spec("gemma4-12b").unwrap()
        };
        let outcome = require_licence_acceptance(&root, &model);
        assert_eq!(outcome, Err(ModelError::LicenceNotAccepted));
        assert_eq!(outcome.unwrap_err().to_string(), "licenceNotAccepted");
        let _ = fs::remove_dir_all(&root);
    }

    /// MIT grants its permissions without anybody agreeing to anything, so a
    /// transcription model is never held up by a question nobody needs to answer.
    #[test]
    fn permissive_models_need_no_agreement() {
        let root = workspace("mit");
        let terms = terms(&root, "base").expect("base is catalogued");
        assert!(!terms.acceptance_required);
        assert_eq!(terms.licence, "mit");
        let gemma = super::terms(&root, "gemma4-12b").unwrap();
        assert_eq!(gemma.licence, "apache2");
        assert!(!gemma.acceptance_required);
        let _ = fs::remove_dir_all(&root);
    }

    /// What was accepted and when, which is the question somebody in a firm may
    /// actually be asked about their own machine.
    #[test]
    fn accepting_is_recorded_with_its_date() {
        let root = workspace("recorded");
        assert!(terms(&root, "gemma4-12b").unwrap().accepted_at_ms.is_none());
        accept_licence(&root, "gemma4-12b", 1_788_000_000_000).expect("accepted");
        let after = terms(&root, "gemma4-12b").expect("still catalogued");
        assert_eq!(after.accepted_at_ms, Some(1_788_000_000_000));
        let _ = fs::remove_dir_all(&root);
    }

    /// Accepting twice keeps the first date. The honest answer to "when did you
    /// agree to this" is the first time, not the most recent.
    #[test]
    fn accepting_twice_keeps_the_first_date() {
        let root = workspace("twice");
        accept_licence(&root, "gemma4-12b", 1_788_000_000_000).expect("accepted");
        accept_licence(&root, "gemma4-12b", 1_789_000_000_000).expect("accepted again");
        let after = terms(&root, "gemma4-12b").expect("catalogued");
        assert_eq!(after.accepted_at_ms, Some(1_788_000_000_000));
        assert_eq!(accepted_licences(&root).len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    /// Accepting terms for something that is not in the catalogue is a mistake,
    /// not a way to write an arbitrary line into the record.
    #[test]
    fn only_a_catalogued_model_can_be_accepted() {
        let root = workspace("unknown");
        assert_eq!(
            accept_licence(&root, "not-a-model", 1_788_000_000_000),
            Err(ModelError::UnknownModel)
        );
        assert!(accepted_licences(&root).is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod reading_free_space {
    use super::*;

    /// What PowerShell prints, and what a failure prints instead.
    #[test]
    fn a_number_is_read_and_a_message_is_not() {
        assert_eq!(parse_free_bytes("123456789\r\n"), Some(123_456_789));
        assert_eq!(parse_free_bytes("  987654321  \r\n\r\n"), Some(987_654_321));
        assert_eq!(parse_free_bytes(""), None);
        assert_eq!(
            parse_free_bytes(
                "Get-PSDrive : Cannot find drive. A drive with the name 'Q' does not exist."
            ),
            None
        );
    }

    /// Zero free bytes is a real answer — a full disk — and must not be confused
    /// with not knowing. The caller refuses the download either way, but for
    /// different reasons, and only one of them is worth telling somebody about.
    #[test]
    fn a_full_disk_is_not_the_same_as_no_answer() {
        assert_eq!(parse_free_bytes("0\r\n"), Some(0));
    }
}

#[cfg(test)]
mod ladder_memory_classes {
    use super::{MODELS, ModelKind, generation_fits, generation_minimum_memory_gb};
    use tempfile::tempdir;

    /// Every generation model must state the memory class it needs, or the ladder
    /// cannot place it and the picker will offer it to a machine that cannot run it.
    #[test]
    fn every_generation_model_has_a_memory_class() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        for model in MODELS
            .iter()
            .filter(|model| model.kind == ModelKind::Generation)
        {
            assert!(
                generation_minimum_memory_gb(root, model.id).is_some(),
                "{} has no memory class",
                model.id
            );
        }
    }

    #[test]
    fn the_larger_families_need_the_memory_they_claim() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        assert_eq!(generation_minimum_memory_gb(root, "qwen3.5-9b"), Some(16));
        assert_eq!(
            generation_minimum_memory_gb(root, "ministral-3-14b"),
            Some(16)
        );
        assert_eq!(generation_minimum_memory_gb(root, "gemma4-26b"), Some(24));
        assert_eq!(generation_minimum_memory_gb(root, "qwen3.8-27b"), Some(24));
        assert_eq!(generation_minimum_memory_gb(root, "gemma4-31b"), Some(32));
        assert_eq!(generation_minimum_memory_gb(root, "qwen3.5-27b"), Some(32));
        assert_eq!(
            generation_minimum_memory_gb(root, "qwen3.5-35b-a3b"),
            Some(32)
        );
        assert!(!generation_fits(root, "gemma4-26b", Some(16)));
        assert!(generation_fits(root, "gemma4-26b", Some(24)));
        // A 22 GB file plus context does not belong in the 24 GB class.
        assert!(!generation_fits(root, "qwen3.5-35b-a3b", Some(24)));
    }
}

#[cfg(test)]
mod registered_from_disk {
    use super::*;
    use tempfile::tempdir;

    /// A workspace with one small synthetic .gguf registered from disk. Never
    /// a real model: these tests must pass on a machine with no models on it.
    fn workspace(contents: &[u8]) -> (tempfile::TempDir, ExternalModel) {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        let path = root.join("brought.gguf");
        fs::write(&path, contents).unwrap();
        let repository = crate::storage::WorkspaceRepository::open(root).unwrap();
        let added = crate::external_models::add(&repository, &path).unwrap();
        (temporary, added)
    }

    /// A registered id resolves through the same functions a catalogued id
    /// does, which is what lets the processing pipeline treat them alike.
    #[test]
    fn a_registered_file_resolves_like_a_catalogued_one() {
        let (temporary, added) = workspace(b"synthetic weights");
        let root = temporary.path();
        let path = root.join("brought.gguf");

        assert!(is_generation_model(root, &added.id));
        assert_eq!(
            generation_model_path(root, Some(&added.id)),
            Some(path.clone())
        );
        assert_eq!(installed_model_path(root, &added.id), Some(path));
        assert_eq!(
            expected_model_digest(root, &added.id).as_deref(),
            Some(format!("sha256:{}", added.sha256).as_str())
        );
        assert_eq!(
            generation_minimum_memory_gb(root, &added.id),
            Some(crate::external_models::estimated_minimum_memory_gb(
                added.byte_count
            ))
        );
        assert_eq!(
            generation_digest(root, &added.id),
            Some(added.sha256.clone())
        );

        let terms = terms(root, &added.id).expect("a registered model has terms");
        assert_eq!(terms.kind, ModelKind::Generation);
        assert!(terms.installed);
        assert_eq!(terms.byte_count, added.byte_count);
        assert!(!terms.acceptance_required);
        assert_eq!(terms.accepted_at_ms, None);
    }

    /// The registered digest outlives the file's current bytes: that is what
    /// the provenance check compares against, so a changed file is refused
    /// rather than silently trusted.
    #[test]
    fn a_file_that_changed_is_no_longer_resolved() {
        let (temporary, added) = workspace(b"synthetic weights");
        let root = temporary.path();
        fs::write(root.join("brought.gguf"), b"changed weights").unwrap();

        assert_eq!(generation_model_path(root, Some(&added.id)), None);
        assert!(!terms(root, &added.id).unwrap().installed);
        assert_eq!(
            expected_model_digest(root, &added.id).as_deref(),
            Some(format!("sha256:{}", added.sha256).as_str())
        );
    }

    #[test]
    fn an_id_nobody_registered_resolves_nothing() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        let id = "external-nobody";

        assert!(!is_generation_model(root, id));
        assert_eq!(generation_model_path(root, Some(id)), None);
        assert_eq!(expected_model_digest(root, id), None);
        assert_eq!(generation_minimum_memory_gb(root, id), None);
        assert!(terms(root, id).is_none());
    }

    /// Registered files are listed after the catalogued models, whose order
    /// is what was measured; they never displace a catalogued recommendation.
    #[test]
    fn registered_files_are_listed_after_the_catalogue() {
        let (temporary, added) = workspace(b"synthetic weights");
        let root = temporary.path();

        let models = generation_models(root);
        let position = models
            .iter()
            .position(|model| model.model_id == added.id)
            .expect("the registered file is listed");
        assert!(
            models[..position]
                .iter()
                .all(|model| !external_models::is_external_id(&model.model_id)),
            "no registered file may sit ahead of a catalogued model"
        );
        assert!(
            every_model_terms(root)
                .iter()
                .any(|model| model.model_id == added.id)
        );
    }
}
