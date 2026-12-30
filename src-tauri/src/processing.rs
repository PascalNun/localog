//! Durable fake transcription and protocol generation through production-shaped boundaries.

use crate::diarisation;
use crate::domain::{SpeakerResolution, TranscriptSegment, WorkspaceSnapshot};
use crate::media;
use crate::models;
use crate::provider;
use crate::runtime;
use crate::storage;
use crate::storage::{
    ProcessingJobRecord, Result as StorageResult, StorageError, TranscriptArtifact,
    WorkspaceRepository, checksum_bytes, managed_relative_path, new_id, unix_time_millis,
    validate_transcript_artifact,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

mod assistance;
mod durability;
mod editing;
pub(crate) use assistance::{
    AppliedCorrectionResult, RefinedPassage, apply_correction, find_introductions, name_candidates,
    preview_correction, propose_corrections, refine_passage,
};
use durability::{
    backup_path, cleanup_working_backup, finalize_staged, meeting_root, quarantine_final,
    read_verified, remove_staged, replace_working_file, staged_path, streamed_checksum,
    verify_streamed_checksum, write_durable_new,
};
use editing::commit_transcript_working_if_dirty;
pub(crate) use editing::{
    autosave_protocol, autosave_transcript_segment, create_protocol_revision,
    delete_transcript_segment, mark_protocol_reviewed, rename_speaker, restore_protocol_revision,
};

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// How much room to allow the model for the protocol itself.
///
/// This is a separate limit from the context window and truncates independently
/// of it: the provider reports a run as incomplete when generation stops because
/// the answer hit its ceiling rather than because the model finished.
///
/// The reference protocol written by a person for the evaluation meeting is about
/// 18,000 characters. German runs near four characters to the token here, so a
/// full-length protocol needs somewhere over 4,500 — and the earlier value of
/// 2,048 could not have produced one at any quality, on any model. The value is
/// generous rather than tight because it is a ceiling, not an allocation: what is
/// actually requested is this or whatever the window still has room for,
/// What every generation is asked for, so that two runs of the same meeting differ
/// only where the model does.
///
/// Named because they were written twice — once into the record of a run and once
/// into the run itself — and the pair could disagree without anything noticing.
const GENERATION_SEED: u64 = 42;
const GENERATION_TEMPERATURE_MILLI: u16 = 200;

/// whichever is smaller, so a wide answer budget never costs a narrow one.
const PROTOCOL_OUTPUT_TOKENS: u32 = 8_192;

/// Room for the protocol, sized to what the style asked for.
///
/// A ceiling is not an allocation — what is requested is this or whatever the
/// window has left, whichever is smaller — but it is still a signal. A style that
/// wants only decisions and next steps, handed room for eight thousand tokens,
/// has been invited to fill them.
fn output_tokens_for(density: crate::domain::ProtocolDensity) -> u32 {
    use crate::domain::ProtocolDensity::*;
    match density {
        Comprehensive => PROTOCOL_OUTPUT_TOKENS,
        Concise => PROTOCOL_OUTPUT_TOKENS * 3 / 4,
        Terse => PROTOCOL_OUTPUT_TOKENS / 4,
    }
}

/// The context window to ask a model for.
///
/// Two failure modes sit either side of this number. Too small truncates: the
/// answer budget is what remains of the window after the prompt, so an
/// eighty-one minute meeting against an 8,192-token window left no room to reply
/// and generation failed with "the local model stopped before returning a
/// complete protocol".
///
/// Too large is not free either. Measured on the development machine, the same
/// model spans 3.6 GB resident at 4,096 tokens and 7.3 GB at 131,072 — roughly
/// 30 KB of key-value cache per token — so a model advertising 262,144 would cost
/// gigabytes of context before any weight is loaded, and the baseline machine has
/// eight gigabytes in total.
///
/// So: ask the model what it supports, and cap it at a width that has actually
/// been run. 40,960 is that width — it holds a whole meeting in one pass and
/// measured 4.70 GB resident. Sizing the cap to the machine's own memory rather
/// than to this one is the next step, and is tracked in the plan.
/// How much context this machine can actually give this model.
///
/// A context length is a memory decision before it is a quality one, and this used
/// to ignore that: it asked for 40,960 tokens of everything, a figure measured
/// against one model. Qwen needs about 4.7 GB there. `mistral-nemo` needs 14 GB at
/// the same setting — three times as much for the same number — so on a 16 GB
/// machine Ollama put 18 % of it on the CPU and the request had not returned after
/// thirty minutes, at which point the person waiting was told `timeout: receive
/// response`.
///
/// That is the failure this exists to make impossible. A model that will not fit
/// should be given a context that does, before anybody waits for it.
///
/// The arithmetic is deliberately pessimistic, because being wrong downwards costs
/// a shorter context and being wrong upwards costs half an hour and a meaningless
/// error. Weights are taken as their size on disk, a fixed amount is left for the
/// operating system and the application, and what remains is divided by a per-token
/// cost taken from the most expensive model measured rather than the cheapest.
fn affordable_context(
    provider: &provider::OllamaProvider,
    model: &str,
    model_bytes: u64,
    machine_bytes: u64,
) -> u32 {
    /// Measured on the reference meeting and not exceeded since.
    const MEASURED_AFFORDABLE: u32 = 40_960;
    /// When the provider will not say how wide its context is. Was 8,192, which was
    /// measured on 16 August 2026 to fail three times out of three: at that width the
    /// window cannot hold the folded notes and a whole protocol at once, so a run
    /// ends with the answer cut off. A guess has to be a width that works.
    const WHEN_UNREPORTED: u32 = 16_384;
    let supported = provider
        .model_context_length(model)
        .unwrap_or(WHEN_UNREPORTED)
        .min(MEASURED_AFFORDABLE);
    context_within(supported, model_bytes, machine_bytes)
}

/// How much of a width the machine can actually hold, with no provider involved.
///
/// Separated from the probe above because the probe made the arithmetic untestable
/// without a running Ollama — and worse, untestably *wrong*: with nothing to ask,
/// `supported` falls to 16,384, which is also the floor, so the result is 16,384
/// whatever the memory. The test that claimed to check this passed only on a
/// machine that happened to have Ollama running, and a clean Linux runner said so.
fn context_within(supported: u32, model_bytes: u64, machine_bytes: u64) -> u32 {
    /// `mistral-nemo` spends about 170 KB of key-value cache per token where Qwen
    /// spends about 32. The larger is used for every model, because a context that
    /// turns out to fit easily is a smaller disappointment than one that does not
    /// fit at all.
    const BYTES_PER_TOKEN: u64 = 176 * 1024;
    /// For everything that is not this model: the application, the interface, the
    /// transcription runtime that may still be resident, and the operating system.
    const RESERVED: u64 = 3 * 1024 * 1024 * 1024;
    /// The narrowest width measured to produce a protocol at all. 8,192 fails at
    /// every seed and 4,096 — what this used to be — is narrower still, so a machine
    /// too small for this is better served by being slow than by being handed a
    /// window that cannot finish. Quality does not vary with the window; only time
    /// does, which makes slow the right way to be wrong.
    const LEAST_USEFUL: u32 = 16_384;

    if machine_bytes == 0 || model_bytes == 0 {
        return supported;
    }
    let spare = machine_bytes
        .saturating_sub(RESERVED)
        .saturating_sub(model_bytes);
    let affordable = u32::try_from(spare / BYTES_PER_TOKEN).unwrap_or(u32::MAX);
    supported.min(affordable).max(LEAST_USEFUL)
}

/// Whether an endpoint address names this machine, so the model behind it
/// spends this machine's memory. Only the plain loopback names are recognised;
/// a LAN address is another machine's memory and is treated as remote.
fn host_is_loopback(endpoint: &str) -> bool {
    let host = endpoint
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .split(['/', ':'])
        .next()
        .unwrap_or(endpoint);
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// The context a remote server is asked for.
///
/// A remote model runs on the server's memory, not this machine's, so the local
/// RAM arithmetic does not apply. A server that reports a context length is
/// believed, up to a hard cap; the measured gateway reports none, and an
/// unreported server gets a cloud-class assumption rather than the local
/// fallback. Measured on 29 December 2026: a hosted reasoning model spent
/// ~16k tokens of reasoning inside the 16,384-token fallback and never began
/// its answer — prompt, reasoning and answer have to fit in one window, and
/// hosted models hold far more than any protocol needs. The cost of asking a
/// small server for too much is an honest error from that server, not a local
/// memory spill.
fn remote_context_tokens(provider: &provider::OllamaProvider, model: &str) -> u32 {
    remote_context(provider.model_context_length(model))
}

/// The pure half of remote_context_tokens, separated so the arithmetic is
/// testable without a server.
fn remote_context(reported: Option<u32>) -> u32 {
    /// Hard cap for a width a server reports.
    const REPORTED_CAP: u32 = 131_072;
    /// Assumed width for a server that reports none.
    const CLOUD_CLASS: u32 = 65_536;
    match reported {
        Some(width) => width.min(REPORTED_CAP),
        None => CLOUD_CLASS,
    }
}

fn bundled_model_for_generation(
    root: &Path,
    preferred: Option<&str>,
    backend: Option<&str>,
    server_available: bool,
    memory_gb: Option<u32>,
) -> storage::Result<Option<models::ModelTerms>> {
    if backend == Some("ollama") {
        return Ok(None);
    }
    let selected = models::selected_generation_model(root, preferred, memory_gb);
    let explicit = backend == Some("bundled") || preferred.is_some();
    if explicit && selected.is_none() {
        return Err(StorageError::InvalidData("generationModelNotDownloaded"));
    }
    if let Some(model) = &selected {
        if !models::generation_fits(root, &model.model_id, memory_gb) {
            return Err(StorageError::InvalidData("generationModelNeedsMoreMemory"));
        }
        if !server_available && explicit {
            return Err(StorageError::InvalidData("generationRuntimeMissing"));
        }
    }
    Ok(selected.filter(|_| server_available))
}

/// How much memory this machine has, or zero where that cannot be established —
/// in which case nothing is inferred from it.
fn machine_memory_bytes() -> u64 {
    // Zero rather than an Option, because this caller's whole use of the number
    // is a comparison that a zero already loses.
    crate::machine::memory_bytes().unwrap_or(0)
}

/// Whether this build should use the deterministic adapters instead of the real
/// runtimes.
///
/// The test suite has to pass on a machine with no whisper.cpp, no diariser and no
/// Ollama, and must not depend on what a model happens to say, so a test build
/// substitutes deterministic adapters everywhere.
///
/// That has one consequence worth stating: no test in this crate can exercise the
/// real pipeline, which is why the whole-pipeline harness exists and why it has to
/// ask for the real runtimes by name. Outside a test build this is always false, so
/// the variable cannot change anything for someone running the application.
fn use_synthetic_adapters() -> bool {
    cfg!(test) && std::env::var_os("LOCALOG_REAL_RUNTIMES").is_none()
}

const FAKE_PROVIDER: &str = "localog-deterministic-fake";
const FAKE_RUNTIME_VERSION: &str = "1";
const FAKE_MODEL_DIGEST: &str = "sha256:localog-synthetic-model-v1";
const STYLE_REVISION: &str = "style-formal@1";
const VOCABULARY_REVISION: &str = "synthetic-empty@1";

struct TranscriptionRequest<'a> {
    job: &'a ProcessingJobRecord,
    language: &'a str,
    verified_source_checksum: &'a str,
}

struct GenerationRequest<'a> {
    meeting_title: &'a str,
    transcript: &'a TranscriptArtifact,
}

/// Which runtime a queued job was resolved against.
///
/// Recorded with the job rather than decided when it runs, because a job queued
/// while a model was installed should not quietly change engine because somebody
/// removed it in the meantime — the record of how a protocol was produced is part
/// of what makes it a record.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
enum GenerationRuntime {
    /// A daemon somebody installed. The default, because a job queued by a build
    /// that had no other option must still read as the thing it was.
    #[default]
    Ollama,
    /// The runtime this application ships and starts for itself.
    Bundled,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
struct QueuedGenerationConfig {
    /// The words for the notes a protocol may have to carry about itself, supplied
    /// by the interface when the job was queued.
    ///
    /// Deliberately not defaulted. A job queued by an earlier build has no notes,
    /// and defaulting them to empty would print a bare `##` with nothing under it
    /// into somebody's document. Failing to read the config instead says so and
    /// leaves the transcript untouched, and starting the job again supplies them.
    document_notes: provider::DocumentNotes,
    /// Defaulted, unlike the notes above: an older job genuinely was an Ollama
    /// job, so reading one as such is correct rather than a guess.
    #[serde(default)]
    runtime: GenerationRuntime,
    /// The validated endpoint the job was queued against; empty means this
    /// device's loopback. Snapshotted like everything else so a later settings
    /// change cannot rewrite what an existing artifact was produced with.
    #[serde(default)]
    endpoint: String,
    /// The detected API format of that endpoint ("ollama", "openai", "anthropic");
    /// empty on jobs queued before the field existed, which were Ollama jobs.
    #[serde(default)]
    endpoint_format: String,
    model: String,
    model_digest: String,
    runtime_version: String,
    meeting_language: String,
    style: provider::GenerationStyle,
    vocabulary_revision: String,
    vocabulary: Vec<String>,
    seed: u64,
    temperature_milli: u16,
    context_tokens: u32,
    maximum_output_tokens: u32,
}

struct NormalizedCacheRecord {
    source_checksum: String,
    normalized_path: String,
    normalized_checksum: String,
    byte_count: i64,
    runtime_version: String,
    settings_json: String,
}

/// A real runtime will implement this same narrow, stage-specific port.
trait TranscriptionAdapter {
    fn transcribe(
        &self,
        request: TranscriptionRequest<'_>,
        cancellation: &AtomicBool,
        progress: &mut dyn FnMut(u64, &'static str) -> Result<(), ProcessingError>,
    ) -> Result<TranscriptArtifact, ProcessingError>;
}

/// Protocol generation remains a separate capability instead of a generic model plugin.
trait ProtocolGenerationAdapter {
    fn generate(
        &self,
        request: GenerationRequest<'_>,
        cancellation: &AtomicBool,
        progress: &mut dyn FnMut(u64, &'static str) -> Result<(), ProcessingError>,
    ) -> Result<String, ProcessingError>;
}

struct DeterministicFakeAdapter {
    fail_requested: bool,
}

impl TranscriptionAdapter for DeterministicFakeAdapter {
    fn transcribe(
        &self,
        request: TranscriptionRequest<'_>,
        cancellation: &AtomicBool,
        progress: &mut dyn FnMut(u64, &'static str) -> Result<(), ProcessingError>,
    ) -> Result<TranscriptArtifact, ProcessingError> {
        progress(20, "preparing_fake_transcriber")?;
        fake_step(request.job, cancellation)?;
        progress(48, "transcribing_synthetic_segments")?;
        fake_step(request.job, cancellation)?;
        if self.fail_requested {
            return Err(ProcessingError::InjectedFailure);
        }
        Ok(deterministic_transcript(
            request.job,
            request.language,
            request.verified_source_checksum,
        ))
    }
}

impl ProtocolGenerationAdapter for DeterministicFakeAdapter {
    fn generate(
        &self,
        request: GenerationRequest<'_>,
        cancellation: &AtomicBool,
        progress: &mut dyn FnMut(u64, &'static str) -> Result<(), ProcessingError>,
    ) -> Result<String, ProcessingError> {
        progress(24, "resolving_protocol_inputs")?;
        // The fake uses resolved snapshots only for provenance; no arbitrary prompt surface exists.
        fake_step_placeholder(cancellation)?;
        progress(56, "generating_protocol")?;
        fake_step_placeholder(cancellation)?;
        if self.fail_requested {
            return Err(ProcessingError::InjectedFailure);
        }
        Ok(deterministic_protocol(
            request.meeting_title,
            request.transcript,
        ))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProcessingOutcome {
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug)]
enum ProcessingError {
    Cancelled,
    InjectedFailure,
    Storage(StorageError),
    Io(std::io::Error),
    InvalidOutput,
    Runtime { code: &'static str, message: String },
}

impl std::fmt::Display for ProcessingError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(formatter, "processing was cancelled"),
            Self::InjectedFailure => write!(formatter, "the synthetic adapter failed"),
            Self::Storage(error) => write!(formatter, "{error}"),
            Self::Io(error) => write!(formatter, "{error}"),
            Self::InvalidOutput => write!(formatter, "the adapter output was invalid"),
            Self::Runtime { message, .. } => write!(formatter, "{message}"),
        }
    }
}

impl From<StorageError> for ProcessingError {
    fn from(error: StorageError) -> Self {
        Self::Storage(error)
    }
}

impl From<std::io::Error> for ProcessingError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<rusqlite::Error> for ProcessingError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(StorageError::Sql(error))
    }
}

/// Say why generation failed, when the job row can only keep the class of failure.
///
/// The interface turns `provider_invalid_output` into a useful sentence, but that
/// sentence says nothing about whether the model returned JSON, a stub, or nothing
/// at all. The provider's own reason is the diagnosis. Only the reason is written —
/// never the model's answer, the transcript, or any part of the meeting — and a
/// failure to write the log must never change the outcome of the job.
fn record_generation_failure(
    root: &Path,
    job: &ProcessingJobRecord,
    error: &provider::ProviderError,
) {
    let model = job
        .runtime_config_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
        .and_then(|value| {
            value
                .get("model")
                .and_then(|model| model.as_str())
                .map(str::to_owned)
        })
        .or_else(|| job.model_digest.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let line = format!(
        "{} job={} stage={} model={model} error={error}\n",
        unix_time_millis(),
        job.id,
        job.state
    );
    let directory = root.join("logs");
    if fs::create_dir_all(&directory).is_err() {
        return;
    }
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join("generation.log"))
    {
        let _ = file.write_all(line.as_bytes());
    }
}

fn provider_processing_error(error: provider::ProviderError) -> ProcessingError {
    match error {
        provider::ProviderError::Cancelled => ProcessingError::Cancelled,
        provider::ProviderError::ModelMissing(_) => ProcessingError::Runtime {
            code: "provider_model_missing",
            message: "ollamaModelGone".into(),
        },
        provider::ProviderError::ModelChanged => ProcessingError::Runtime {
            code: "provider_model_changed",
            message: "ollamaModelChanged".into(),
        },
        provider::ProviderError::RuntimeChanged => ProcessingError::Runtime {
            code: "provider_runtime_changed",
            message: "ollamaRuntimeChanged".into(),
        },
        provider::ProviderError::Unavailable(message) => ProcessingError::Runtime {
            code: "provider_unavailable",
            message: format!("ollamaRequestFailed:{message}"),
        },
        // The deadline is a property of this machine and this model, and the words
        // for it say so. The stored detail is deliberately empty so the class's own
        // sentence is used rather than ureq's timeout name.
        provider::ProviderError::TimedOut => ProcessingError::Runtime {
            code: "provider_timeout",
            message: String::new(),
        },
        // The sentence is deliberately dropped rather than passed on. Every other arm
        // here carries a key the interface renders; this one carried whatever prose
        // raised it, and most of that prose is correction text addressed to the model
        // — "End it with a markdown table of two columns" is an instruction the reader
        // cannot act on, in English, in a German window. It stays in `Display`, which
        // is the log, and the person is told what actually concerns them: the answer
        // could not be used, and nothing was committed.
        provider::ProviderError::InvalidResponse(_) => ProcessingError::Runtime {
            code: "provider_invalid_output",
            message: "responseUnusable".into(),
        },
        // Not a failure: the meeting was measured against the answer ceiling before
        // anything was asked. The two numbers travel with it because they are what
        // makes it actionable — a person who is told only "too long" cannot tell
        // whether to trim a minute or half the meeting.
        provider::ProviderError::BeyondOneAnswer { expected, ceiling } => {
            ProcessingError::Runtime {
                code: "provider_beyond_one_answer",
                message: format!("protocolWouldNotFit:{expected}/{ceiling}"),
            }
        }
        provider::ProviderError::ResponseTooLarge => ProcessingError::Runtime {
            code: "provider_response_too_large",
            message: "responseTooLarge".into(),
        },
        provider::ProviderError::SpentOnReasoning { .. } => ProcessingError::Runtime {
            code: "generation_reasoning_overhead",
            message: "modelSpentOnReasoning".into(),
        },
        provider::ProviderError::IncompleteResponse => ProcessingError::Runtime {
            code: "provider_incomplete_output",
            message: "responseIncomplete".into(),
        },
        // Said in terms of what happened and what to do, because the alternative is
        // a person watching a progress bar that will never move again.
        provider::ProviderError::Stalled => ProcessingError::Runtime {
            code: "provider_stalled",
            // The interface supplies the localized explanation for this code.
            // Silence alone does not establish memory exhaustion.
            message: String::new(),
        },
    }
}

/// What somebody asked for about speakers when they started a transcription.
///
/// Three answers rather than a number that might be missing. Leaving them together
/// is a choice somebody made, not an absence of one, and the pass must not run
/// because the models happen to be installed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Speakers {
    /// Leave the transcript with one label.
    Together,
    /// Separate them, and work out how many there were.
    Separate,
    /// Separate them; this many people spoke.
    SeparateInto(u32),
}

impl Speakers {
    fn count(self) -> Option<u32> {
        match self {
            Self::SeparateInto(count) => Some(count),
            _ => None,
        }
    }

    fn wanted(self) -> bool {
        !matches!(self, Self::Together)
    }
}

/// Queue transcription without naming a speaker count.
///
/// Used by the tests, which are about the pipeline rather than about speakers.
/// Marked for test builds because the application always has a count to pass,
/// even when that count is nothing.
#[cfg(test)]
pub(crate) fn queue_transcription(
    root: &Path,
    meeting_id: &str,
    fail_requested: bool,
) -> StorageResult<(ProcessingJobRecord, WorkspaceSnapshot)> {
    queue_transcription_with_expected(root, meeting_id, fail_requested, Speakers::Together)
}

pub(crate) fn queue_transcription_with_expected(
    root: &Path,
    meeting_id: &str,
    fail_requested: bool,
    speakers: Speakers,
) -> StorageResult<(ProcessingJobRecord, WorkspaceSnapshot)> {
    if let Some(count) = speakers.count()
        && !(2..=64).contains(&count)
    {
        return Err(StorageError::InvalidData("speakerCountOutOfRange"));
    }
    let mut repository = WorkspaceRepository::open(root)?;
    ensure_no_active_processing(&repository.connection)?;
    let (project_id, recording_id, lifecycle, language): (String, String, String, String) =
        repository
            .connection
            .query_row(
                "SELECT m.project_id, r.id, m.lifecycle, m.language
             FROM meetings m JOIN recordings r ON r.meeting_id = m.id
             WHERE m.id = ?1 AND r.state = 'committed'
             ORDER BY r.created_at_ms LIMIT 1",
                [meeting_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .ok_or(StorageError::MissingMeeting)?;
    if !matches!(
        lifecycle.as_str(),
        "source_ready" | "transcript_ready" | "protocol_draft" | "reviewed"
    ) {
        return Err(StorageError::InvalidData("sourceNotCommitted"));
    }

    let job_id = new_id("job");
    let revision_id = new_id("transcript");
    let final_relative_path = meeting_root(&project_id, meeting_id)
        .join("transcripts/revisions")
        .join(format!("{revision_id}.json"));
    let (provider, runtime_version, model_digest, settings_json, runtime_config_json) =
        transcription_metadata(&repository, &language, use_synthetic_adapters())?;
    let settings_json = transcription_settings_with_speakers(&settings_json, speakers);
    let now = unix_time_millis();
    let transaction = repository
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure_no_active_processing(&transaction)?;
    transaction.execute(
        "INSERT INTO jobs (
            id, meeting_id, recording_id, kind, state, stage, progress_bytes,
            total_bytes, attempt, duplicate_allowed, result_revision_id,
            provider, runtime_version, model_digest, settings_json,
            runtime_config_json, style_revision, vocabulary_revision, final_relative_path,
            fail_requested, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, 'transcription', 'queued', 'transcription_queued',
                   0, 100, 1, 0, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
        params![
            job_id,
            meeting_id,
            recording_id,
            revision_id,
            provider,
            runtime_version,
            model_digest,
            settings_json,
            runtime_config_json,
            STYLE_REVISION,
            VOCABULARY_REVISION,
            managed_relative_path(&final_relative_path)?,
            i64::from(fail_requested),
            now,
        ],
    )?;
    transaction.commit()?;
    let job = processing_job(&repository, &job_id)?;
    Ok((job, repository.workspace_snapshot()?))
}

fn transcription_settings_with_speakers(settings_json: &str, speakers: Speakers) -> String {
    let mut settings = serde_json::from_str::<serde_json::Value>(settings_json)
        .unwrap_or_else(|_| serde_json::json!({}));
    if let Some(object) = settings.as_object_mut() {
        // Both are written. Whether separation was wanted and how many people
        // there were are different questions, and a job recorded before the
        // second could be answered without the first is a job nobody can read
        // back correctly.
        object.insert(
            "separateSpeakers".to_string(),
            serde_json::json!(speakers.wanted()),
        );
        object.insert(
            "expectedSpeakers".to_string(),
            match speakers.count() {
                Some(count) => serde_json::json!(count),
                None => serde_json::Value::Null,
            },
        );
    }
    serde_json::to_string(&settings).unwrap_or_else(|_| settings_json.to_string())
}

/// Name only what is actually missing, so the message points at one next action.
fn missing_runtime_message(repository: &WorkspaceRepository) -> String {
    let preset = repository
        .read_setting("transcription.preset")
        .ok()
        .flatten()
        .filter(|value| models::is_known_preset(value))
        .unwrap_or_else(|| models::DEFAULT_PRESET.to_string());
    let model_ready = models::model_path_for_preset(&repository.root, &preset).is_some();
    let executable_ready = repository
        .read_setting("transcription.whisperExecutable")
        .ok()
        .flatten()
        .map(PathBuf::from)
        .is_some_and(|path| path.is_file())
        || runtime::discover_executable(runtime::WHISPER_NAMES).is_some();
    match (model_ready, executable_ready) {
        (false, _) => format!(
            "Download the {preset} transcription quality in Settings → Transcription, then try again."
        ),
        (true, false) => {
            "Choose a whisper.cpp executable in Settings → Transcription → advanced details.".into()
        }
        (true, true) => {
            "The transcription runtime could not be prepared. Try again from Settings → Transcription.".into()
        }
    }
}

fn transcription_metadata(
    repository: &WorkspaceRepository,
    language: &str,
    use_fake: bool,
) -> StorageResult<(&'static str, String, String, String, Option<String>)> {
    // Queueing captures the exact runtime inputs that execution must validate later.
    let language_code = transcription_language_code(language);
    if use_fake {
        return Ok((
            FAKE_PROVIDER,
            FAKE_RUNTIME_VERSION.to_string(),
            FAKE_MODEL_DIGEST.to_string(),
            r#"{"language":"meeting","timestamps":"segments"}"#.to_string(),
            None,
        ));
    }

    let executable = repository
        .read_setting("transcription.whisperExecutable")?
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .or_else(|| runtime::discover_executable(runtime::WHISPER_NAMES));
    // The user chooses a quality preset; the model is resolved from what is
    // installed for it, never from a user-entered path.
    let preset = repository
        .read_setting("transcription.preset")?
        .filter(|value| models::is_known_preset(value))
        .unwrap_or_else(|| models::DEFAULT_PRESET.to_string());
    let model = models::model_path_for_preset(&repository.root, &preset);
    let resolved = executable.zip(model).and_then(|(executable, model)| {
        let runtime_config = runtime::validate_config(&executable, &model).ok()?;
        let runtime_version = runtime::executable_version(&runtime_config.executable)?;
        let provenance = cached_model_provenance(repository, &runtime_config.model).ok()?;
        Some(runtime::ResolvedTranscriptionConfig {
            executable_path: runtime_config.executable,
            model_path: runtime_config.model,
            runtime_version,
            model_digest: provenance.digest,
            model_byte_count: provenance.byte_count,
            language_code: language_code.clone(),
            sample_rate: 16_000,
            channels: 1,
            codec: "pcm_s16le".to_string(),
            container: "wav".to_string(),
        })
    });
    let settings_json = serde_json::json!({
        "language": language,
        "languageCode": language_code,
        "timestamps": "segments",
        "normalization": { "sampleRate": 16_000, "channels": 1, "codec": "pcm_s16le", "container": "wav" }
    })
    .to_string();
    let runtime_version = resolved
        .as_ref()
        .map(|value| value.runtime_version.clone())
        .unwrap_or_else(|| "unconfigured".to_string());
    let model_digest = resolved
        .as_ref()
        .map(|value| value.model_digest.clone())
        .unwrap_or_else(|| "unconfigured".to_string());
    let runtime_config_json = resolved
        .map(|value| serde_json::to_string(&value))
        .transpose()
        .map_err(|_| StorageError::InvalidData("runtimeConfigNotSaved"))?;
    Ok((
        "whisper.cpp",
        runtime_version,
        model_digest,
        settings_json,
        runtime_config_json,
    ))
}

pub(crate) fn cached_model_provenance(
    repository: &WorkspaceRepository,
    path: &Path,
) -> StorageResult<runtime::ModelProvenance> {
    // Provenance is authoritative; the SQLite entry is only an acceleration cache.
    let identity_before = runtime::model_file_identity(path).ok();
    let path_key = path.to_string_lossy().into_owned();
    if let Some(identity) = identity_before.as_ref()
        && let Ok(Some((digest, byte_count))) = repository.read_model_provenance_cache(
            &path_key,
            identity.byte_count,
            &identity.modified_at_ns,
        )
    {
        return Ok(runtime::ModelProvenance { digest, byte_count });
    }

    let provenance = runtime::model_provenance(path)?;
    if let Some(identity_before) = identity_before
        && let Ok(identity_after) = runtime::model_file_identity(path)
        && identity_before == identity_after
        && provenance.byte_count == identity_after.byte_count
    {
        let _ = repository.write_model_provenance_cache(
            &path_key,
            provenance.byte_count,
            &identity_after.modified_at_ns,
            &provenance.digest,
        );
    }
    Ok(provenance)
}

/// Resolve a meeting language to a code the transcription runtime understands.
///
/// No language is special-cased. A two-letter ISO 639-1 code passes straight
/// through, common names are recognised as a convenience, and anything else
/// falls back to automatic detection rather than being rejected or assumed.
fn transcription_language_code(language: &str) -> String {
    let value = language.trim().to_ascii_lowercase();
    if value.is_empty() || value == "auto" {
        return "auto".to_string();
    }
    // Any ISO 639-1 code is already valid for the runtime.
    if value.len() == 2 && value.chars().all(|c| c.is_ascii_alphabetic()) {
        return value;
    }
    let named = [
        ("english", "en"),
        ("german", "de"),
        ("deutsch", "de"),
        ("french", "fr"),
        ("français", "fr"),
        ("spanish", "es"),
        ("español", "es"),
        ("italian", "it"),
        ("italiano", "it"),
        ("dutch", "nl"),
        ("nederlands", "nl"),
        ("portuguese", "pt"),
        ("português", "pt"),
        ("polish", "pl"),
        ("polski", "pl"),
        ("czech", "cs"),
        ("danish", "da"),
        ("swedish", "sv"),
        ("norwegian", "no"),
        ("finnish", "fi"),
        ("turkish", "tr"),
        ("japanese", "ja"),
        ("chinese", "zh"),
    ];
    named
        .iter()
        .find(|(name, _)| *name == value)
        .map(|(_, code)| (*code).to_string())
        .unwrap_or_else(|| "auto".to_string())
}

/// The endpoint protocol generation talks to: the advanced custom endpoint when
/// one is configured (and still valid), loopback otherwise, in the API format
/// detected when the endpoint was saved. Snapshotted into every job so a later
/// settings change never rewrites where an existing artifact came from.
pub(crate) struct GenerationEndpoint {
    pub endpoint: String,
    pub format: String,
}

pub(crate) fn generation_endpoint(
    repository: &WorkspaceRepository,
) -> StorageResult<GenerationEndpoint> {
    let raw = repository
        .read_setting("generation.endpoint")?
        .unwrap_or_default();
    let endpoint = provider::normalize_endpoint(&raw).map_err(StorageError::InvalidData)?;
    let format = repository
        .read_setting("generation.endpointFormat")?
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "ollama".to_string());
    Ok(GenerationEndpoint { endpoint, format })
}

/// The saved custom-server connections, seeding the list from the active
/// endpoint on first read: a server configured before saved connections
/// existed shows up as a card in Settings instead of disappearing.
pub(crate) fn load_connections(
    repository: &WorkspaceRepository,
) -> StorageResult<Vec<crate::connections::SavedConnection>> {
    if let Some(raw) = repository.read_setting(crate::connections::SETTING_KEY)? {
        return Ok(crate::connections::parse(&raw));
    }
    let gen_endpoint = generation_endpoint(repository)?;
    if gen_endpoint.endpoint.is_empty() {
        return Ok(Vec::new());
    }
    let model = repository
        .read_setting("generation.ollamaModel")?
        .unwrap_or_default();
    let list = vec![crate::connections::SavedConnection {
        id: crate::connections::new_id(),
        address: gen_endpoint.endpoint,
        format: gen_endpoint.format,
        model,
        // It is in active use, so the acknowledgment was given already.
        acknowledged: true,
        created_at_ms: storage::unix_time_millis().max(0) as u64,
    }];
    repository.write_setting(
        crate::connections::SETTING_KEY,
        &crate::connections::serialize(&list),
    )?;
    Ok(list)
}

/// The provider for a normalised endpoint in a detected format. Empty endpoint
/// means this device's loopback Ollama.
pub(crate) fn provider_for(
    endpoint: &str,
    format: &str,
) -> StorageResult<provider::OllamaProvider> {
    let provider = if endpoint.is_empty() {
        provider::OllamaProvider::loopback()
    } else {
        match format {
            "openai" => provider::OllamaProvider::openai_at(endpoint.to_string()),
            "anthropic" => provider::OllamaProvider::anthropic_at(endpoint.to_string()),
            _ => provider::OllamaProvider::at_url(endpoint.to_string()),
        }
    };
    if endpoint.is_empty() {
        return Ok(provider);
    }
    // A custom endpoint authenticates with the key from the OS credential
    // store. A store failure fails the operation rather than silently sending
    // meeting content unauthenticated.
    let key = crate::credentials::load(endpoint)
        .map_err(|_| StorageError::InvalidData("keychainFailed"))?;
    Ok(provider.with_bearer_token(key))
}

pub(crate) fn queue_generation(
    root: &Path,
    meeting_id: &str,
    fail_requested: bool,
    notes: &provider::DocumentNotes,
) -> StorageResult<(ProcessingJobRecord, WorkspaceSnapshot)> {
    let mut repository = WorkspaceRepository::open(root)?;
    ensure_no_active_processing(&repository.connection)?;
    let transcript_revision_id = commit_transcript_working_if_dirty(&mut repository, meeting_id)?;
    let (project_id, recording_id): (String, String) = repository
        .connection
        .query_row(
            "SELECT m.project_id, t.recording_id
             FROM meetings m JOIN transcript_revisions t ON t.id = ?2
             WHERE m.id = ?1",
            params![meeting_id, transcript_revision_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(StorageError::MissingMeeting)?;
    let protocol_inputs = repository.protocol_inputs(meeting_id)?;
    let (provider_name, runtime_version, model_digest, settings_json, runtime_config_json) =
        generation_metadata(
            root,
            &repository,
            &protocol_inputs,
            notes,
            use_synthetic_adapters(),
        )?;
    let job_id = new_id("job");
    let revision_id = new_id("protocol");
    let final_relative_path = meeting_root(&project_id, meeting_id)
        .join("protocols/revisions")
        .join(format!("{revision_id}.md"));
    let now = unix_time_millis();
    let transaction = repository
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure_no_active_processing(&transaction)?;
    transaction.execute(
        "INSERT INTO jobs (
            id, meeting_id, recording_id, kind, state, stage, progress_bytes,
            total_bytes, attempt, duplicate_allowed, input_revision_id,
            result_revision_id, provider, runtime_version, model_digest,
            settings_json, runtime_config_json, style_revision, vocabulary_revision,
            final_relative_path, fail_requested, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, 'generation', 'queued', 'generation_queued',
                   0, 100, 1, 0, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15)",
        params![
            job_id,
            meeting_id,
            recording_id,
            transcript_revision_id,
            revision_id,
            provider_name,
            runtime_version,
            model_digest,
            settings_json,
            runtime_config_json,
            protocol_inputs.style.revision,
            protocol_inputs.vocabulary_revision,
            managed_relative_path(&final_relative_path)?,
            i64::from(fail_requested),
            now,
        ],
    )?;
    transaction.commit()?;
    let job = processing_job(&repository, &job_id)?;
    Ok((job, repository.workspace_snapshot()?))
}

fn generation_metadata(
    root: &Path,
    repository: &WorkspaceRepository,
    inputs: &storage::ResolvedProtocolInputs,
    notes: &provider::DocumentNotes,
    use_fake: bool,
) -> StorageResult<(&'static str, String, String, String, Option<String>)> {
    /// What the run was actually asked for, as the record of it.
    ///
    /// These were four literals, and two of them were wrong for every protocol
    /// ever generated: the record said 8,192 context tokens and 2,048 output
    /// tokens while the run resolved affordable_context (floor 16,384) and
    /// output_tokens_for(density). 8,192 is specifically the width this project
    /// measured as failing at every seed, so every stored protocol claimed to have
    /// been written at a setting known not to work.
    ///
    /// Built from the values the run uses now, in each branch, rather than typed
    /// out beside them.
    fn settings(context_tokens: u32, output_tokens: u32, language: &str) -> String {
        serde_json::json!({
            "seed": GENERATION_SEED,
            "temperature": f64::from(GENERATION_TEMPERATURE_MILLI) / 1000.0,
            "contextTokens": context_tokens,
            "maximumOutputTokens": output_tokens,
            "meetingLanguage": language,
        })
        .to_string()
    }

    let output_tokens = output_tokens_for(inputs.style.density);
    if use_fake {
        // The deterministic adapter answers without a window at all, so the record
        // says so rather than quoting a number nothing consulted.
        let settings_json = settings(0, output_tokens, &inputs.meeting_language);
        return Ok((
            FAKE_PROVIDER,
            FAKE_RUNTIME_VERSION.to_string(),
            FAKE_MODEL_DIGEST.to_string(),
            settings_json,
            None,
        ));
    }
    // What LocaLog brought, if it is here. Preferred without being forced: it is
    // the answer for almost everybody, and nothing has to be started or installed
    // for it to work. Ollama remains for a machine that has one and no model of
    // ours, and for somebody who chose it.
    let preferred = repository
        .read_setting("generation.model")?
        .filter(|value| !value.is_empty());
    let backend = repository.read_setting("generation.backend")?;
    let bundled = bundled_model_for_generation(
        root,
        preferred.as_deref(),
        backend.as_deref(),
        crate::llama::server_path().is_some(),
        crate::machine::memory_gb(),
    )?;

    // The provider generation talks to, hoisted so context sizing below queries
    // the same server the status above did. Loopback unless a custom endpoint
    // is set, in the format detected when the endpoint was saved.
    let gen_endpoint = generation_endpoint(repository)?;
    let ollama_provider = provider_for(&gen_endpoint.endpoint, &gen_endpoint.format)?;
    let (runtime, model, model_digest, runtime_version, model_bytes, endpoint, endpoint_format) =
        match bundled {
            Some(model) => {
                let status = provider::bundled_status(root, Some(model.model_id.clone()));
                // The provenance the download wrote, checked against the
                // catalogue's checksum: selection means this machine actually
                // holds the model, and the digest the job records is the
                // installed file's own rather than the catalogue's claim.
                let path = models::generation_model_path(root, Some(&model.model_id))
                    .ok_or(StorageError::InvalidData("generationModelNotDownloaded"))?;
                let provenance = cached_model_provenance(repository, &path)?;
                let expected_digest = models::expected_model_digest(root, &model.model_id)
                    .ok_or(StorageError::InvalidData("generationModelNotDownloaded"))?;
                if provenance.digest != expected_digest {
                    return Err(StorageError::InvalidData("generationModelChanged"));
                }
                (
                    GenerationRuntime::Bundled,
                    model.model_id.clone(),
                    provenance.digest,
                    status
                        .runtime_version
                        .unwrap_or_else(|| "bundled".to_string()),
                    model.byte_count,
                    // The bundled runtime runs on this device; there is no endpoint.
                    String::new(),
                    String::new(),
                )
            }
            None => {
                let selected_model = repository
                    .read_setting("generation.ollamaModel")?
                    .filter(|value| !value.is_empty());
                let status = ollama_provider.status(selected_model);
                let endpoint = gen_endpoint.endpoint.clone();
                let endpoint_format = gen_endpoint.format.clone();
                if !status.server_reachable {
                    return Err(StorageError::InvalidData("providerNeededForGeneration"));
                }
                let model = status
                    .selected_model
                    .ok_or(StorageError::InvalidData("providerModelRequired"))?;
                if !models::generation_fits(root, &model, crate::machine::memory_gb()) {
                    return Err(StorageError::InvalidData("generationModelNeedsMoreMemory"));
                }
                let model_digest = status
                    .selected_model_digest
                    .ok_or(StorageError::InvalidData("ollamaModelGone"))?;
                let runtime_version = status
                    .runtime_version
                    .unwrap_or_else(|| "unknown".to_string());
                // The model's own size, which with the machine's memory decides how
                // much context it can be given without spilling onto the CPU.
                let model_bytes = status
                    .models
                    .iter()
                    .find(|candidate| candidate.name == model)
                    .map(|candidate| candidate.size)
                    .unwrap_or_default();
                (
                    GenerationRuntime::Ollama,
                    model,
                    model_digest,
                    runtime_version,
                    model_bytes,
                    endpoint,
                    endpoint_format,
                )
            }
        };
    // Bound before the config literal moves `endpoint` into it.
    let endpoint_is_loopback = host_is_loopback(&endpoint);
    let config = QueuedGenerationConfig {
        document_notes: notes.clone(),
        runtime,
        endpoint,
        endpoint_format,
        model: model.clone(),
        model_digest: model_digest.clone(),
        runtime_version: runtime_version.clone(),
        meeting_language: inputs.meeting_language.clone(),
        style: provider::GenerationStyle {
            id: inputs.style.id.clone(),
            revision: inputs.style.revision.clone(),
            density: inputs.style.density,
            instructions: inputs.style.instructions.clone(),
            expectations: inputs.style.expectations.clone(),
        },
        vocabulary_revision: inputs.vocabulary_revision.clone(),
        vocabulary: inputs
            .vocabulary
            .iter()
            .map(|entry| entry.preferred_spelling.clone())
            .collect(),
        seed: GENERATION_SEED,
        temperature_milli: GENERATION_TEMPERATURE_MILLI,
        // Decided here, before anything is started. With the bundled runtime this
        // is not advice: it becomes the --ctx-size the server is launched with,
        // so the configured context is consistent with the queued request.
        // The protocol's minimum context can still exceed the free-memory budget;
        // Settings warns about this on small machines.
        // Where the model runs decides whose memory the context costs.
        // The bundled runtime and a loopback endpoint (a local Ollama or LM
        // Studio) spend this machine's RAM, so they keep the machine-calculated
        // width. A remote host spends the server's memory and gets a
        // cloud-class window instead — see remote_context_tokens.
        context_tokens: match runtime {
            GenerationRuntime::Bundled => affordable_context(
                &ollama_provider,
                &model,
                model_bytes,
                machine_memory_bytes(),
            ),
            GenerationRuntime::Ollama if endpoint_is_loopback => affordable_context(
                &ollama_provider,
                &model,
                model_bytes,
                machine_memory_bytes(),
            ),
            GenerationRuntime::Ollama => remote_context_tokens(&ollama_provider, &model),
        },
        maximum_output_tokens: output_tokens,
    };
    let settings_json = settings(
        config.context_tokens,
        config.maximum_output_tokens,
        &inputs.meeting_language,
    );
    let runtime_config_json = serde_json::to_string(&config)
        .map_err(|_| StorageError::InvalidData("providerConfigNotSaved"))?;
    Ok((
        match runtime {
            GenerationRuntime::Bundled => "llama.cpp",
            GenerationRuntime::Ollama => "ollama",
        },
        runtime_version,
        model_digest,
        settings_json,
        Some(runtime_config_json),
    ))
}

pub(crate) fn run_job(
    root: &Path,
    job_id: &str,
    cancellation: Arc<AtomicBool>,
    notify: impl Fn(WorkspaceSnapshot),
) -> StorageResult<ProcessingOutcome> {
    let result = execute_job(root, job_id, &cancellation, &notify);
    match result {
        Ok(()) => Ok(ProcessingOutcome::Completed),
        Err(ProcessingError::Cancelled) => {
            finish_non_success(root, job_id, "cancelled", "cancelled", None, None, &notify)?;
            Ok(ProcessingOutcome::Cancelled)
        }
        Err(error) => {
            let code = match &error {
                ProcessingError::InjectedFailure => "synthetic_failure",
                ProcessingError::InvalidOutput => "invalid_adapter_output",
                ProcessingError::Io(io_error) if io_error.raw_os_error() == Some(28) => {
                    "insufficient_space"
                }
                ProcessingError::Storage(storage_error) => {
                    let _ = storage_error;
                    "processing_failed"
                }
                ProcessingError::Io(_) => "processing_failed",
                ProcessingError::Cancelled => "cancelled",
                ProcessingError::Runtime { code, .. } => code,
            };
            let message = match &error {
                ProcessingError::Runtime { message, .. } => Some(message.as_str()),
                _ => None,
            };
            finish_non_success(
                root,
                job_id,
                "failed",
                "failed",
                Some(code),
                message,
                &notify,
            )?;
            Ok(ProcessingOutcome::Failed)
        }
    }
}

fn execute_job(
    root: &Path,
    job_id: &str,
    cancellation: &AtomicBool,
    notify: &impl Fn(WorkspaceSnapshot),
) -> Result<(), ProcessingError> {
    let repository = WorkspaceRepository::open(root)?;
    let job = processing_job(&repository, job_id)?;
    repository.connection.execute(
        "UPDATE jobs SET state = 'running', stage = ?1, progress_bytes = 4,
                started_at_ms = COALESCE(started_at_ms, ?2), updated_at_ms = ?2,
                error_code = NULL, error_message = NULL, finished_at_ms = NULL
         WHERE id = ?3 AND state IN ('queued', 'failed', 'cancelled', 'interrupted')",
        params![
            if job.kind == "transcription" {
                "checking_source"
            } else {
                "checking_transcript"
            },
            unix_time_millis(),
            job.id
        ],
    )?;
    notify(repository.workspace_snapshot()?);

    if job.kind == "transcription" {
        execute_transcription(root, &repository, &job, cancellation, notify)
    } else if job.kind == "generation" {
        execute_generation(root, &repository, &job, cancellation, notify)
    } else {
        Err(ProcessingError::InvalidOutput)
    }
}

fn execute_transcription(
    root: &Path,
    repository: &WorkspaceRepository,
    job: &ProcessingJobRecord,
    cancellation: &AtomicBool,
    notify: &impl Fn(WorkspaceSnapshot),
) -> Result<(), ProcessingError> {
    let (source_path, expected_checksum, language): (String, String, String) =
        repository.connection.query_row(
            "SELECT r.managed_path, r.checksum, m.language
             FROM recordings r JOIN meetings m ON m.id = r.meeting_id
             WHERE r.id = ?1 AND r.state = 'committed'",
            [&job.recording_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
    verify_streamed_checksum(root, &source_path, &expected_checksum, cancellation)?;
    let mut report = |value: u64, stage: &str| progress(repository, job, value, stage, notify);
    let artifact = if use_synthetic_adapters() {
        DeterministicFakeAdapter {
            fail_requested: job.fail_requested,
        }
        .transcribe(
            TranscriptionRequest {
                job,
                language: &language,
                verified_source_checksum: &expected_checksum,
            },
            cancellation,
            &mut report,
        )?
    } else {
        execute_real_transcription(
            root,
            repository,
            job,
            &source_path,
            &expected_checksum,
            &language,
            cancellation,
            &mut report,
        )?
    };
    validate_transcript_artifact(&artifact, &job.meeting_id)?;
    let bytes = serde_json::to_vec_pretty(&artifact).map_err(|_| ProcessingError::InvalidOutput)?;
    // Speaker separation is the final expensive phase. Keep validation after it
    // near completion so the progress bar never jumps backwards from 90%.
    progress(repository, job, 96, "validating_transcript", notify)?;
    commit_transcript_output(root, repository, job, &artifact, &bytes)?;
    notify(WorkspaceRepository::open(root)?.workspace_snapshot()?);
    Ok(())
}

fn execute_generation(
    root: &Path,
    repository: &WorkspaceRepository,
    job: &ProcessingJobRecord,
    cancellation: &AtomicBool,
    notify: &impl Fn(WorkspaceSnapshot),
) -> Result<(), ProcessingError> {
    let transcript_id = job
        .input_revision_id
        .as_deref()
        .ok_or(ProcessingError::InvalidOutput)?;
    let (path, checksum, meeting_title, style_id): (String, String, String, String) =
        repository.connection.query_row(
            "SELECT t.artifact_path, t.checksum, m.title, m.style_id
             FROM transcript_revisions t JOIN meetings m ON m.id = t.meeting_id
             WHERE t.id = ?1 AND t.meeting_id = ?2",
            params![transcript_id, job.meeting_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
    let bytes = read_verified(root, &path, &checksum)?;
    let transcript: TranscriptArtifact =
        serde_json::from_slice(&bytes).map_err(|_| ProcessingError::InvalidOutput)?;
    validate_transcript_artifact(&transcript, &job.meeting_id)?;
    let mut report = |value: u64, stage: &str| progress(repository, job, value, stage, notify);
    let markdown = if use_synthetic_adapters() {
        DeterministicFakeAdapter {
            fail_requested: job.fail_requested,
        }
        .generate(
            GenerationRequest {
                meeting_title: &meeting_title,
                transcript: &transcript,
            },
            cancellation,
            &mut report,
        )?
    } else {
        let config: QueuedGenerationConfig = job
            .runtime_config_json
            .as_deref()
            .ok_or_else(|| ProcessingError::Runtime {
                code: "provider_missing",
                message: "providerModelRequired".into(),
            })
            .and_then(|value| {
                serde_json::from_str(value).map_err(|_| ProcessingError::Runtime {
                    code: "provider_invalid",
                    message: "generationConfigUnreadable".into(),
                })
            })?;
        let request = provider::GenerationRequest {
            model: config.model,
            model_digest: config.model_digest,
            runtime_version: config.runtime_version,
            meeting_language: config.meeting_language,
            style: config.style,
            vocabulary_revision: config.vocabulary_revision,
            vocabulary: config.vocabulary,
            transcript: transcript
                .segments
                .iter()
                .map(provider::GenerationSegment::from)
                .collect(),
            seed: config.seed,
            temperature_milli: config.temperature_milli,
            context_tokens: config.context_tokens,
            maximum_output_tokens: config.maximum_output_tokens,
            document_notes: config.document_notes,
        };
        // Annotated so the closure is general over the borrow: a stage may now be a
        // string built at the moment it is reported, not only a literal.
        let mut provider_progress = |value: u64, stage: &str| -> provider::Result<()> {
            report(value, stage).map_err(|error| match error {
                ProcessingError::Cancelled => provider::ProviderError::Cancelled,
                other => provider::ProviderError::Unavailable(other.to_string()),
            })
        };
        match config.runtime {
            GenerationRuntime::Ollama => {
                // The endpoint and format the job was queued with, snapshotted
                // above: a custom server stays the server even if Settings changed.
                let provider = provider_for(&config.endpoint, &config.endpoint_format)?;
                provider
                    .generate(&request, cancellation, &mut provider_progress)
                    .map_err(|error| {
                        record_generation_failure(root, job, &error);
                        provider_processing_error(error)
                    })?
            }
            GenerationRuntime::Bundled => {
                let model = models::generation_model_path(root, Some(&request.model)).ok_or(
                    ProcessingError::Runtime {
                        code: "provider_model_missing",
                        message: "generationModelNotDownloaded".into(),
                    },
                )?;
                // The queued digest is a promise about this exact model file.
                // Reuse the identity-keyed cache when it is unchanged, but do
                // not start a replacement file merely because it has the same
                // name and size.
                let provenance = cached_model_provenance(repository, &model)?;
                let expected_digest = models::expected_model_digest(root, &request.model).ok_or(
                    ProcessingError::Runtime {
                        code: "provider_model_missing",
                        message: "generationModelNotDownloaded".into(),
                    },
                )?;
                if provenance.digest != expected_digest || provenance.digest != request.model_digest
                {
                    return Err(ProcessingError::Runtime {
                        code: "provider_model_changed",
                        message: "generationModelChanged".into(),
                    });
                }
                // Started here and stopped when this scope ends, which is what
                // makes the memory question answerable: nothing is resident
                // before a protocol is asked for, and nothing stays resident
                // afterwards for a transcription to compete with.
                //
                // The width was decided when the job was queued, from this
                // machine's memory and this model's size. It is a launch flag
                // rather than a request option, so a server that starts at all
                // is a server that fits.
                let server = crate::llama::start(
                    &crate::llama::ServerRequest {
                        model,
                        context_tokens: request.context_tokens,
                        gpu_layers: None,
                    },
                    cancellation,
                )
                .map_err(|failure| match failure {
                    crate::llama::StartFailure::Cancelled => ProcessingError::Cancelled,
                    other => ProcessingError::Runtime {
                        code: "provider_unavailable",
                        message: other.code(),
                    },
                })?;
                provider::OllamaProvider::llama_at(server.base_url().to_string())
                    .generate(&request, cancellation, &mut provider_progress)
                    .map_err(|error| {
                        record_generation_failure(root, job, &error);
                        provider_processing_error(error)
                    })?
            }
        }
    };
    if markdown.trim().is_empty() || markdown.len() > 5_000_000 {
        return Err(ProcessingError::InvalidOutput);
    }
    progress(repository, job, 82, "validating_protocol", notify)?;
    record_quantity_coverage(repository, job, &transcript, &markdown);
    commit_protocol_output(
        root,
        repository,
        job,
        transcript_id,
        &checksum,
        &style_id,
        markdown.as_bytes(),
    )?;
    notify(WorkspaceRepository::open(root)?.workspace_snapshot()?);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn execute_real_transcription(
    root: &Path,
    repository: &WorkspaceRepository,
    job: &ProcessingJobRecord,
    source_relative: &str,
    source_checksum: &str,
    language: &str,
    cancellation: &AtomicBool,
    report: &mut dyn FnMut(u64, &'static str) -> Result<(), ProcessingError>,
) -> Result<TranscriptArtifact, ProcessingError> {
    let resolved: runtime::ResolvedTranscriptionConfig = job
        .runtime_config_json
        .as_deref()
        .ok_or_else(|| ProcessingError::Runtime {
            code: "runtime_missing",
            message: missing_runtime_message(repository),
        })
        .and_then(|value| {
            serde_json::from_str(value).map_err(|_| ProcessingError::Runtime {
                code: "runtime_missing",
                message: "The saved transcription runtime configuration is invalid.".into(),
            })
        })?;
    let config = runtime::validate_config(&resolved.executable_path, &resolved.model_path)
        .map_err(|message| ProcessingError::Runtime {
            code: "runtime_changed",
            message,
        })?;
    let current_runtime_version =
        runtime::executable_version(&config.executable).ok_or_else(|| {
            ProcessingError::Runtime {
                code: "runtime_changed",
                message:
                    "The configured whisper.cpp executable no longer reports a usable version."
                        .into(),
            }
        })?;
    if current_runtime_version != resolved.runtime_version {
        return Err(ProcessingError::Runtime {
            code: "runtime_changed",
            message: "The configured whisper.cpp executable changed after this job was queued."
                .into(),
        });
    }
    // Rehash at execution so a changed model cannot be hidden by the acceleration cache.
    let current_model =
        runtime::model_provenance(&config.model).map_err(|error| ProcessingError::Runtime {
            code: "model_changed",
            message: error.to_string(),
        })?;
    if current_model.digest != resolved.model_digest
        || current_model.byte_count != resolved.model_byte_count
    {
        return Err(ProcessingError::Runtime {
            code: "model_changed",
            message: "The configured whisper.cpp model changed after this job was queued.".into(),
        });
    }
    let ffprobe = find_tool("ffprobe").ok_or_else(|| ProcessingError::Runtime {
        code: "media_probe_failed",
        message: "Install FFprobe to inspect imported media.".into(),
    })?;
    let ffmpeg = find_tool("ffmpeg").ok_or_else(|| ProcessingError::Runtime {
        code: "normalization_failed",
        message: "Install FFmpeg to prepare local transcription audio.".into(),
    })?;
    let source = root.join(source_relative);
    report(10, "probing_media")?;
    let probe = media::probe(&ffprobe, &source, cancellation).map_err(|message| {
        ProcessingError::Runtime {
            code: "media_probe_failed",
            message,
        }
    })?;
    let settings = serde_json::json!({
        "sampleRate": resolved.sample_rate,
        "channels": resolved.channels,
        "codec": resolved.codec,
        "container": resolved.container,
    })
    .to_string();
    let settings_hash = &checksum_bytes(settings.as_bytes())[..16];
    let normalized_relative = meeting_root(&job.project_id, &job.meeting_id)
        .join("working/normalized")
        .join(format!("{}-{settings_hash}.wav", job.recording_id));
    let normalized = root.join(&normalized_relative);
    let normalized_relative_text = managed_relative_path(&normalized_relative)?;
    let normalizer_version =
        runtime::ffmpeg_version(&ffmpeg).unwrap_or_else(|| "unknown".to_string());
    let audio_stream = probe
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("audio"));
    let source_sample_rate = audio_stream
        .and_then(|stream| stream.sample_rate.as_deref())
        .and_then(|value| value.parse::<u32>().ok());
    let source_channels = audio_stream.and_then(|stream| stream.channels);
    let cached: Option<NormalizedCacheRecord> = repository
        .connection
        .query_row(
            "SELECT source_checksum, normalized_path, normalized_checksum, byte_count,
                    runtime_version, settings_json
             FROM normalized_media WHERE recording_id = ?1",
            [&job.recording_id],
            |row| {
                Ok(NormalizedCacheRecord {
                    source_checksum: row.get(0)?,
                    normalized_path: row.get(1)?,
                    normalized_checksum: row.get(2)?,
                    byte_count: row.get(3)?,
                    runtime_version: row.get(4)?,
                    settings_json: row.get(5)?,
                })
            },
        )
        .optional()?;
    let cache_is_valid = cached.as_ref().map_or(Ok(false), |record| {
        normalized_cache_matches(
            root,
            record,
            source_checksum,
            &normalized_relative_text,
            &normalizer_version,
            &settings,
            cancellation,
        )
    })?;
    if !cache_is_valid {
        report(25, "normalizing_audio")?;
        media::normalize(&ffmpeg, &source, &normalized, cancellation, |value| {
            let _ = report(25 + value / 3, "normalizing_audio");
        })
        .map_err(|message| ProcessingError::Runtime {
            code: "normalization_failed",
            message,
        })?;
        let (normalized_checksum, normalized_byte_count) =
            streamed_checksum(root, &normalized_relative_text, cancellation)?;
        repository.connection.execute(
            "INSERT INTO normalized_media (recording_id, source_checksum, normalized_path, normalized_checksum, byte_count, duration_ms, audio_codec, sample_rate, channels, runtime_version, settings_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(recording_id) DO UPDATE SET source_checksum=excluded.source_checksum, normalized_path=excluded.normalized_path, normalized_checksum=excluded.normalized_checksum, byte_count=excluded.byte_count, duration_ms=excluded.duration_ms, audio_codec=excluded.audio_codec, sample_rate=excluded.sample_rate, channels=excluded.channels, runtime_version=excluded.runtime_version, settings_json=excluded.settings_json, created_at_ms=excluded.created_at_ms",
            params![job.recording_id, source_checksum, normalized_relative_text, normalized_checksum, normalized_byte_count as i64, probe.format.as_ref().and_then(|format| format.duration.as_deref()).and_then(|value| value.parse::<f64>().ok()).map(|value| (value * 1000.0) as i64), audio_stream.and_then(|stream| stream.codec_name.clone()).or_else(|| probe.format.as_ref().and_then(|format| format.format_name.clone())), source_sample_rate, source_channels, normalizer_version, settings, unix_time_millis()],
        )?;
    }
    report(65, "loading_transcription_model")?;
    let output_base = root
        .join(meeting_root(&job.project_id, &job.meeting_id))
        .join("working/jobs")
        .join(format!("{}-transcript", job.id));
    fs::create_dir_all(output_base.parent().ok_or(ProcessingError::InvalidOutput)?)?;
    // A project's own names are what transcription cannot guess; supplying them
    // measurably corrects company and participant names throughout.
    let vocabulary_terms = repository.transcription_vocabulary(&job.meeting_id)?;
    let vocabulary_prompt = media::vocabulary_prompt(&vocabulary_terms, &resolved.language_code);
    repository.record_transcription_vocabulary(&job.id, vocabulary_prompt.as_deref())?;
    report(70, "transcribing_audio")?;
    let output = runtime::run_process_with_progress(
        media::whisper_command(
            &config,
            &normalized,
            &output_base,
            &resolved.language_code,
            vocabulary_prompt.as_deref(),
        ),
        cancellation,
        runtime::ProcessLimits::with_max_output(2 * 1024 * 1024),
        media::parse_whisper_progress,
        |percent| {
            // Map whisper's 0..=100 onto this stage's 70..=87 band.
            let scaled = 70 + u64::from(percent) * 17 / 100;
            let _ = report(scaled, "transcribing_audio");
        },
    )
    .map_err(|failure| match failure {
        runtime::ProcessFailure::Cancelled => ProcessingError::Cancelled,
        runtime::ProcessFailure::TimedOut => ProcessingError::Runtime {
            code: "transcription_timeout",
            message: failure.to_string(),
        },
        failure => ProcessingError::Runtime {
            code: "transcription_failed",
            message: failure.to_string(),
        },
    })?;
    let json_path = media::json_output_path(&output_base).ok_or_else(|| {
        let diagnostic = output
            .stderr
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" ");
        let message = if diagnostic.is_empty() {
            "whisper.cpp completed without producing its JSON transcript. Check that the selected executable is whisper-cli and supports JSON output.".to_string()
        } else {
            format!(
                "whisper.cpp completed without producing its JSON transcript. Runtime message: {}",
                diagnostic.chars().take(900).collect::<String>()
            )
        };
        ProcessingError::Runtime {
            code: "invalid_transcript_output",
            message,
        }
    })?;
    let json_bytes = fs::read(&json_path).map_err(|error| ProcessingError::Runtime {
        code: "invalid_transcript_output",
        message: format!(
            "The whisper.cpp JSON transcript could not be read: {}",
            error
        ),
    })?;
    // Some whisper.cpp builds have emitted an invalid byte in an otherwise
    // usable JSON string. Lossy decoding replaces only those bytes and lets the
    // structural JSON parser reject genuinely broken output below.
    let json = String::from_utf8_lossy(&json_bytes);
    let mut artifact = parse_whisper_json(
        &json,
        &job.meeting_id,
        &job.result_revision_id,
        language,
        source_checksum,
    )?;
    let _ = fs::remove_file(json_path);

    // Speakers are a separate capability. When it is unavailable the transcript is
    // still committed with the neutral label rather than the job failing.
    let settings = job
        .settings_json
        .as_deref()
        .and_then(|settings| serde_json::from_str::<serde_json::Value>(settings).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    let expected_speakers = settings
        .get("expectedSpeakers")
        .and_then(serde_json::Value::as_u64)
        .and_then(|count| u32::try_from(count).ok());
    // Three answers, not two. A count means separate and this is how many; asking
    // for separation without one means separate and work it out; neither means
    // leave it alone, which is a choice somebody made and not an absence.
    let separate = settings
        .get("separateSpeakers")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(expected_speakers.is_some());
    let timings: Vec<(u64, u64)> = artifact
        .segments
        .iter()
        .map(|segment| (segment.start_ms, segment.end_ms))
        .collect();
    match diarise(
        repository,
        &normalized,
        &timings,
        separate.then_some(expected_speakers),
        cancellation,
        report,
    )? {
        DiarisationOutcome::Resolved(names) => {
            for (segment, name) in artifact.segments.iter_mut().zip(names) {
                segment.speaker = name;
            }
            artifact.speaker_resolution = SpeakerResolution::Resolved;
        }
        DiarisationOutcome::Failed => artifact.speaker_resolution = SpeakerResolution::Failed,
        DiarisationOutcome::Unavailable => {}
    }
    let _ = output.stderr;
    Ok(artifact)
}

/// The optional diariser must never make a usable transcript disappear. Its
/// outcome is retained on the transcript so the review UI can distinguish a
/// real speaker pass from the neutral `Speaker 1` fallback.
enum DiarisationOutcome {
    Unavailable,
    Failed,
    /// One name per transcript segment, in the transcript's own order.
    Resolved(Vec<String>),
}

/// One transcript segment as the embedding sidecar expects it.
///
/// A struct rather than `serde_json::json!` because the sidecar's reader is
/// order-sensitive: it wants `startMs` before `endMs`. With `serde_json` built
/// without `preserve_order`, a `json!` object sorts its keys alphabetically
/// (`endMs` first), and the sidecar refuses the file with "A startMs has no
/// endMs after it." — which made every speaker pass fail. A struct serialises its
/// fields in declaration order.
#[derive(serde::Serialize)]
struct EmbeddedSegment {
    #[serde(rename = "startMs")]
    start_ms: u64,
    #[serde(rename = "endMs")]
    end_ms: u64,
}

#[cfg(test)]
mod embedding_segments {
    use super::*;

    #[test]
    fn start_comes_before_end() {
        let segment = EmbeddedSegment {
            start_ms: 0,
            end_ms: 1_500,
        };
        assert_eq!(
            serde_json::to_string(&[segment]).unwrap(),
            r#"[{"startMs":0,"endMs":1500}]"#
        );
    }
}

/// Separate speakers by embedding each segment and grouping the vectors.
///
/// `Ok(None)` means the runtime or its model is not installed and the older
/// diariser should be tried; every other outcome is this pass's answer.
///
/// The count is used when somebody offered one and estimated otherwise. Estimating
/// is possible here and was not before: the diariser answered by re-reading the
/// audio, so a different number cost another eight minutes and had to be settled
/// in advance by somebody who often does not know it. Here the merging happens once
/// and any number is read off it.
fn embed_and_group(
    repository: &WorkspaceRepository,
    normalized: &Path,
    timings: &[(u64, u64)],
    expected_speakers: Option<u32>,
    cancellation: &AtomicBool,
    report: &mut dyn FnMut(u64, &'static str) -> Result<(), ProcessingError>,
) -> Result<Option<DiarisationOutcome>, ProcessingError> {
    let Some(executable) = runtime::discover_executable(runtime::EMBEDDING_NAMES) else {
        return Ok(None);
    };
    // The embedding model is the one the diarisation pass already manages; this
    // pass simply does not need the segmentation model beside it.
    let Some(embedding_model) = models::embedding_model_path(&repository.root) else {
        return Ok(None);
    };
    if timings.is_empty() {
        return Ok(Some(DiarisationOutcome::Unavailable));
    }
    report(90, "separating_speakers")?;

    let working = normalized.parent().unwrap_or(&repository.root);
    let segments_path = working.join("speaker-segments.json");
    let vectors_path = working.join("speaker-vectors.bin");
    let segments_json = serde_json::to_string(
        &timings
            .iter()
            .map(|(start, end)| EmbeddedSegment {
                start_ms: *start,
                end_ms: *end,
            })
            .collect::<Vec<_>>(),
    )
    .map_err(|error| ProcessingError::Runtime {
        code: "speaker_segments_unwritable",
        message: error.to_string(),
    })?;
    if std::fs::write(&segments_path, segments_json).is_err() {
        return Ok(None);
    }

    let mut command = std::process::Command::new(&executable);
    command
        .arg("--model")
        .arg(&embedding_model)
        .arg("--audio")
        .arg(normalized)
        .arg("--segments")
        .arg(&segments_path)
        .arg("--out")
        .arg(&vectors_path)
        .arg("--threads")
        .arg(media::worker_threads().to_string());
    let outcome = runtime::run_process(
        command,
        cancellation,
        runtime::ProcessLimits::with_max_output(64 * 1024),
    );
    let _ = std::fs::remove_file(&segments_path);

    let result = match outcome {
        Ok(_) => match crate::clustering::read_vectors(&vectors_path) {
            Ok((segments, vectors)) if !vectors.is_empty() => {
                let merged = crate::clustering::merge(&vectors);
                let voices = match expected_speakers.filter(|count| *count >= 2) {
                    Some(count) => merged.voices(count as usize),
                    // Nobody said, so the merging is asked where it stopped
                    // joining a person to themselves. An estimate, offered as one.
                    None => merged.voices(merged.voices_above(crate::clustering::SAME_VOICE_FLOOR)),
                };
                // A segment too short to embed has no vector and keeps the neutral
                // label rather than being given somebody else's.
                let mut named: Vec<Option<usize>> = vec![None; timings.len()];
                for (segment, voice) in segments.iter().zip(voices) {
                    if let Some(slot) = named.get_mut(*segment as usize) {
                        *slot = Some(voice);
                    }
                }
                Some(DiarisationOutcome::Resolved(
                    named
                        .into_iter()
                        .map(|voice| format!("Speaker {}", voice.unwrap_or(0) + 1))
                        .collect(),
                ))
            }
            // The runtime ran and produced nothing usable, which is a failure of
            // this pass rather than a reason to spend half an hour on the other.
            _ => Some(DiarisationOutcome::Failed),
        },
        Err(runtime::ProcessFailure::Cancelled) => return Err(ProcessingError::Cancelled),
        Err(_) => Some(DiarisationOutcome::Failed),
    };
    let _ = std::fs::remove_file(&vectors_path);
    Ok(result)
}

/// `asked` is `None` when nobody wanted speakers separated, and `Some(count)` when
/// they did — where the count inside is `None` if they asked LocaLog to work out
/// how many people spoke.
fn diarise(
    repository: &WorkspaceRepository,
    normalized: &Path,
    timings: &[(u64, u64)],
    asked: Option<Option<u32>>,
    cancellation: &AtomicBool,
    report: &mut dyn FnMut(u64, &'static str) -> Result<(), ProcessingError>,
) -> Result<DiarisationOutcome, ProcessingError> {
    // Nobody asked. The models stay installed after the first use, so without this
    // the pass would run on every later transcription unbidden.
    let Some(expected_speakers) = asked else {
        return Ok(DiarisationOutcome::Unavailable);
    };
    // Speaker separation runs when somebody says how many people were speaking,
    // and not otherwise.
    //
    // Without a count the clustering has only similarity to go on, and a voice
    // drifts across a long recording — different microphones, connection quality,
    // compression — so one person becomes many. Measured on the reference meeting:
    // eight speakers when the count was supplied, eighty-six when it was not, and
    // twelve from a ten-minute excerpt of the same audio.
    //
    // The models stay installed after the first run, so this pass would otherwise
    // keep running on later transcriptions whether or not anybody asked for it,
    // producing a result already known to be unusable. Declining is not a
    // limitation: it is refusing to spend half an hour on an answer that would be
    // wrong.
    // The embedding runtime replaces all of the below where it is available: one
    // vector per segment, grouped by arithmetic, so the number of speakers is an
    // answer rather than a question and costs nothing to change. Measured on the
    // reference meeting at 29 seconds against the diariser's 498.
    if let Some(outcome) = embed_and_group(
        repository,
        normalized,
        timings,
        expected_speakers,
        cancellation,
        report,
    )? {
        return Ok(outcome);
    }

    let Some(expected_speakers) = expected_speakers.filter(|count| *count >= 2) else {
        return Ok(DiarisationOutcome::Unavailable);
    };
    let Some(executable) = repository
        .read_setting("diarisation.executable")?
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .or_else(|| runtime::discover_executable(runtime::DIARISER_NAMES))
    else {
        return Ok(DiarisationOutcome::Unavailable);
    };
    // Both models come from managed storage, like the transcription models. If
    // either is missing the diariser cannot run, and the transcript proceeds
    // without speaker labels rather than failing.
    let Some((segmentation, embedding)) = models::diarisation_model_paths(&repository.root) else {
        return Ok(DiarisationOutcome::Unavailable);
    };
    report(90, "separating_speakers")?;

    // The diariser listens to a couple of seconds of each segment rather than to
    // the whole recording. Transcription has already run, so where the speech is
    // is known, and identifying a voice does not need a whole utterance. On the
    // reference meeting's 675 segments that is 25.6 minutes of audio in place of
    // 81.8.
    //
    // If the condensation cannot be built the pass runs on the full recording
    // instead: slower, and the answer the product had before.
    let samples = diarisation::plan_samples(
        timings,
        diarisation::SAMPLE_MS,
        diarisation::GAP_MS,
        diarisation::SHORTEST_MS,
    );
    let condensed = normalized
        .parent()
        .unwrap_or(&repository.root)
        .join("diarisation-condensed.wav");
    let sampled = !samples.is_empty()
        && media::condense_for_diarisation(normalized, &samples, &condensed).is_ok();

    let listen_to = if sampled { &condensed } else { normalized };
    let output = runtime::run_process(
        media::diarisation_command(&media::DiarisationRequest {
            executable: &executable,
            segmentation_model: &segmentation,
            embedding_model: &embedding,
            normalized: listen_to,
            expected_speakers: Some(expected_speakers),
        }),
        cancellation,
        runtime::ProcessLimits::with_max_output(2 * 1024 * 1024),
    );
    if sampled {
        let _ = fs::remove_file(&condensed);
    }
    match output {
        Ok(output) => {
            let turns = diarisation::parse_turns(&output.stdout);
            if turns.is_empty() {
                return Ok(DiarisationOutcome::Failed);
            }
            let names = if sampled {
                // Each turn is read back through the sample it fell in. The mapping
                // is exact because the condensation is ours.
                let mut found =
                    diarisation::speakers_from_condensed(timings.len(), &samples, &turns);
                diarisation::fill_gaps(&mut found);
                diarisation::name_in_order(found)
            } else {
                diarisation::assign_speakers(timings, &turns)
            };
            Ok(DiarisationOutcome::Resolved(names))
        }
        Err(runtime::ProcessFailure::Cancelled) => Err(ProcessingError::Cancelled),
        // Any other diariser problem leaves the transcript intact and unlabelled.
        Err(_) => Ok(DiarisationOutcome::Failed),
    }
}

fn parse_whisper_json(
    json: &str,
    meeting_id: &str,
    revision_id: &str,
    language: &str,
    source_checksum: &str,
) -> Result<TranscriptArtifact, ProcessingError> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|_| ProcessingError::Runtime {
            code: "invalid_transcript_output",
            message: "The whisper.cpp JSON transcript is invalid.".into(),
        })?;
    let rows = value
        .get("transcription")
        .or_else(|| value.get("segments"))
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| ProcessingError::Runtime {
            code: "invalid_transcript_output",
            message: "The whisper.cpp JSON transcript has no segments.".into(),
        })?;
    let mut segments = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let text = row
            .get("text")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if text.is_empty() {
            continue;
        }
        let uncertain = uncertain_words(row);
        let start = row
            .get("offsets")
            .and_then(|v| v.get("from"))
            .and_then(serde_json::Value::as_u64)
            .or_else(|| row.get("start").and_then(serde_json::Value::as_u64))
            .unwrap_or(0);
        let end = row
            .get("offsets")
            .and_then(|v| v.get("to"))
            .and_then(serde_json::Value::as_u64)
            .or_else(|| row.get("end").and_then(serde_json::Value::as_u64))
            .unwrap_or(start + 1);
        segments.push(TranscriptSegment {
            id: format!(
                "segment-{}-{:04}",
                &source_checksum[..source_checksum.len().min(8)],
                index + 1
            ),
            start_ms: start,
            end_ms: end.max(start + 1),
            speaker: "Speaker 1".into(),
            text,
            needs_review: !uncertain.is_empty(),
            uncertain_words: uncertain,
        });
    }
    Ok(TranscriptArtifact {
        schema_version: 1,
        meeting_id: meeting_id.into(),
        revision_id: revision_id.into(),
        language: language.into(),
        speaker_resolution: SpeakerResolution::Unavailable,
        segments,
    })
}

/// How unsure the model must be before the reader is asked about a word.
///
/// Measured against four minutes of the real German meeting: at this value the
/// pass flagged two words in thirty-five segments, one of which was the client's
/// company name misheard. Raising it to 0.5 began flagging ordinary German
/// compounds — the vocabulary of any building text — that were entirely correct.
const UNCERTAIN_BELOW: f64 = 0.40;

/// Word pieces a word must be built from before its doubt is worth reporting.
///
/// A common word is one token, and low confidence there means the model was
/// choosing between two ordinary words: "oder", "hier", "acht" all scored badly
/// and none of them would change a protocol. A rare word — a company, a surname,
/// a technical term — has to be assembled from pieces, and that is where a wrong
/// guess does real damage. Punctuation is not counted, since a doubtful comma is
/// not a question worth putting to anyone.
const UNCERTAIN_MINIMUM_PIECES: usize = 2;

/// One word as whisper spelled it, with the confidence of its least certain piece.
struct TokenizedWord {
    text: String,
    lowest_probability: f64,
    pieces: usize,
}

/// The words in a segment the model was unsure of, in the order they were said.
///
/// whisper reports a probability per token, but a token is a piece of a word: a
/// surname the model guessed at arrives in several fragments. Naming the whole
/// word is what lets the reader be asked a question they can answer, so the
/// fragments are rejoined first — a token that does not begin with a space
/// continues the word before it.
///
/// Special markers such as `[_BEG_]` carry probabilities of their own and are not
/// words, so they are skipped.
fn uncertain_words(row: &serde_json::Value) -> Vec<String> {
    let Some(tokens) = row.get("tokens").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    let mut words: Vec<TokenizedWord> = Vec::new();
    for token in tokens {
        let raw = token
            .get("text")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with("[_") {
            continue;
        }
        let is_punctuation = !trimmed.chars().any(char::is_alphanumeric);
        let probability = token
            .get("p")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(1.0);
        match words.last_mut() {
            Some(word) if !raw.starts_with(char::is_whitespace) => {
                word.text.push_str(raw);
                if !is_punctuation {
                    word.lowest_probability = word.lowest_probability.min(probability);
                    word.pieces += 1;
                }
            }
            _ => words.push(TokenizedWord {
                text: trimmed.to_string(),
                lowest_probability: if is_punctuation { 1.0 } else { probability },
                pieces: usize::from(!is_punctuation),
            }),
        }
    }
    words
        .into_iter()
        .filter(|word| {
            word.pieces >= UNCERTAIN_MINIMUM_PIECES && word.lowest_probability < UNCERTAIN_BELOW
        })
        .map(|word| trim_word_punctuation(&word.text))
        .filter(|word| !word.is_empty())
        .collect()
}

/// Strip the punctuation a word was written with, keeping what belongs to it.
/// Hyphens and apostrophes are part of names and compounds rather than around them.
fn trim_word_punctuation(word: &str) -> String {
    word.trim()
        .trim_matches(|character: char| {
            !character.is_alphanumeric() && character != '-' && character != '\''
        })
        .to_string()
}

/// Locate one of the media tools, preferring what the application ships.
///
/// This used to search PATH alone, which meant a bundled FFmpeg would have been
/// built, signed and never used, while the transcription and speaker runtimes
/// beside it were found correctly. That is the same fault runtime.rs already
/// carries a comment about, made a second time in a different function - which is
/// why both now go through the one resolver.
fn find_tool(name: &str) -> Option<PathBuf> {
    let names = match name {
        "ffmpeg" => runtime::FFMPEG_NAMES,
        "ffprobe" => runtime::FFPROBE_NAMES,
        _ => return None,
    };
    runtime::discover_executable(names)
}

fn fake_step(job: &ProcessingJobRecord, cancellation: &AtomicBool) -> Result<(), ProcessingError> {
    for _ in 0..4 {
        if cancellation.load(Ordering::Acquire) {
            return Err(ProcessingError::Cancelled);
        }
        std::thread::sleep(Duration::from_millis(if cfg!(test) { 1 } else { 90 }));
    }
    if job.state == "cancelling" || cancellation.load(Ordering::Acquire) {
        return Err(ProcessingError::Cancelled);
    }
    Ok(())
}

fn fake_step_placeholder(cancellation: &AtomicBool) -> Result<(), ProcessingError> {
    for _ in 0..4 {
        if cancellation.load(Ordering::Acquire) {
            return Err(ProcessingError::Cancelled);
        }
        std::thread::sleep(Duration::from_millis(if cfg!(test) { 1 } else { 90 }));
    }
    Ok(())
}

fn progress(
    repository: &WorkspaceRepository,
    job: &ProcessingJobRecord,
    value: u64,
    stage: &str,
    notify: &impl Fn(WorkspaceSnapshot),
) -> Result<(), ProcessingError> {
    // MAX keeps the bar monotonic: a pipeline that retries a stage re-emits
    // that stage's earlier percentages, and a bar that moves backwards reads as
    // broken. The stage label still names the current activity honestly; user-
    // initiated retries reset through their own statement, not this one.
    repository.connection.execute(
        "UPDATE jobs SET progress_bytes = MAX(progress_bytes, ?1), stage = ?2, updated_at_ms = ?3
         WHERE id = ?4 AND state IN ('running', 'cancelling')",
        params![value as i64, stage, unix_time_millis(), job.id],
    )?;
    notify(repository.workspace_snapshot()?);
    Ok(())
}

fn deterministic_transcript(
    job: &ProcessingJobRecord,
    language: &str,
    source_checksum: &str,
) -> TranscriptArtifact {
    let marker = &source_checksum[..source_checksum.len().min(8)];
    let rows = [
        (
            0,
            11_400,
            "Speaker 1",
            "We will use today’s review to agree the next practical steps.",
            false,
        ),
        (
            12_000,
            25_800,
            "Speaker 2",
            "The current proposal is workable, but the open cost range should be confirmed.",
            false,
        ),
        (
            26_500,
            40_200,
            "Speaker 1",
            "Please record that the technical note is due before the next review.",
            false,
        ),
        (
            41_000,
            54_700,
            "Speaker 3",
            "I will prepare the note and circulate it to the project team.",
            false,
        ),
        (
            55_400,
            69_100,
            "Speaker 2",
            "The final decision remains open until that information is available.",
            true,
        ),
        (
            70_000,
            82_600,
            "Speaker 1",
            "We will reconvene next week and close the remaining decision.",
            false,
        ),
    ];
    TranscriptArtifact {
        schema_version: 1,
        meeting_id: job.meeting_id.clone(),
        revision_id: job.result_revision_id.clone(),
        language: language.to_string(),
        speaker_resolution: SpeakerResolution::Resolved,
        segments: rows
            .into_iter()
            .enumerate()
            .map(
                |(index, (start_ms, end_ms, speaker, text, needs_review))| TranscriptSegment {
                    id: format!("segment-{marker}-{:02}", index + 1),
                    start_ms,
                    end_ms,
                    speaker: speaker.to_string(),
                    text: text.to_string(),
                    needs_review,
                    uncertain_words: Vec::new(),
                },
            )
            .collect(),
    }
}

fn deterministic_protocol(title: &str, transcript: &TranscriptArtifact) -> String {
    let open_point = transcript
        .segments
        .iter()
        .find(|segment| segment.needs_review)
        .map(|segment| segment.text.as_str())
        .unwrap_or("The remaining technical information must be confirmed.");
    format!(
        "# {title}\n\n## Purpose\n\nAgree the next practical steps and record the information still required for a final decision.\n\n## Discussion\n\n- The current proposal is workable.\n- The open cost range and technical note must be confirmed.\n- The project team will review the outstanding information next week.\n\n## Decisions\n\nNo final decision was made. The decision remains open until the requested information is available.\n\n## Actions\n\n- **Speaker 3** will prepare and circulate the technical note before the next review.\n- **Project team** will confirm the cost range.\n- **Meeting chair** will reconvene the review next week.\n\n## Point to verify\n\n{open_point}\n"
    )
}

fn commit_transcript_output(
    root: &Path,
    repository: &WorkspaceRepository,
    job: &ProcessingJobRecord,
    artifact: &TranscriptArtifact,
    bytes: &[u8],
) -> Result<(), ProcessingError> {
    let checksum = checksum_bytes(bytes);
    let staged = staged_path(root, job, "json");
    write_durable_new(&staged, bytes)?;
    record_staged(repository, job, &checksum, bytes.len())?;
    let final_path = root.join(&job.final_relative_path);
    finalize_staged(&staged, &final_path)?;
    let working_relative =
        meeting_root(&job.project_id, &job.meeting_id).join("transcripts/working.json");
    replace_working_file(root, &working_relative, bytes, None)?;
    let source_checksum: String = repository.connection.query_row(
        "SELECT checksum FROM recordings WHERE id = ?1",
        [&job.recording_id],
        |row| row.get(0),
    )?;
    let language = artifact.language.clone();
    let transaction = repository.connection.unchecked_transaction()?;
    let ordinal: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(ordinal), 0) + 1 FROM transcript_revisions WHERE meeting_id = ?1",
        [&job.meeting_id],
        |row| row.get(0),
    )?;
    transaction.execute(
        "INSERT INTO transcript_revisions (
            id, meeting_id, recording_id, ordinal, artifact_path, checksum,
            byte_count, language, provider, runtime_version, model_digest,
            settings_json, source_checksum, app_version, created_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            job.result_revision_id,
            job.meeting_id,
            job.recording_id,
            ordinal,
            managed_relative_path(&job.final_relative_path)?,
            checksum,
            bytes.len() as i64,
            language,
            job.provider.as_deref().unwrap_or(FAKE_PROVIDER),
            job.runtime_version
                .as_deref()
                .unwrap_or(FAKE_RUNTIME_VERSION),
            job.model_digest.as_deref().unwrap_or(FAKE_MODEL_DIGEST),
            job.settings_json
                .as_deref()
                .unwrap_or(r#"{"language":"meeting","timestamps":"segments"}"#),
            source_checksum,
            APP_VERSION,
            unix_time_millis(),
        ],
    )?;
    transaction.execute(
        "INSERT INTO transcript_working (
            meeting_id, base_revision_id, artifact_path, checksum, byte_count, updated_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(meeting_id) DO UPDATE SET
            base_revision_id = excluded.base_revision_id,
            artifact_path = excluded.artifact_path, checksum = excluded.checksum,
            byte_count = excluded.byte_count, updated_at_ms = excluded.updated_at_ms",
        params![
            job.meeting_id,
            job.result_revision_id,
            managed_relative_path(&working_relative)?,
            checksum,
            bytes.len() as i64,
            unix_time_millis(),
        ],
    )?;
    complete_job_transaction(&transaction, job, "transcript_ready")?;
    transaction.commit()?;
    cleanup_working_backup(root, &working_relative);
    Ok(())
}

/// Record how much of what the meeting actually stated survived into the protocol.
///
/// A quantity was either said or it was not, so this needs no model and no reader:
/// the transcript is scanned, and each number is either present in the protocol or
/// missing from it. On the reference meeting the first measurement was one of
/// nineteen, which is the kind of thing a length check cannot see at all.
///
/// It is written to the job rather than enforced. A draft that loses a number is
/// still a draft worth having, and the number belongs next to the text where a
/// reader can act on it — which is what the generation redesign is for.
fn record_quantity_coverage(
    repository: &WorkspaceRepository,
    job: &ProcessingJobRecord,
    transcript: &TranscriptArtifact,
    markdown: &str,
) {
    let stated = crate::facts::quantities(&transcript.segments);
    if stated.is_empty() {
        return;
    }
    let accounted = stated
        .iter()
        .filter(|fact| crate::facts::is_accounted_for(fact, markdown))
        .count();
    // How much a protocol keeps depends on the style: a formal record keeps
    // nearly everything and a set of brief notes deliberately keeps little, so
    // coverage is a target a style sets rather than a virtue in itself. Stating a
    // figure the meeting never stated is wrong under every style, which is why
    // both are recorded and only one of them is ever a defect on its own.
    let invented = crate::facts::invented(&transcript.segments, markdown);
    // Length against the transcript, because coverage alone cannot see the failure
    // that matters most. A protocol written subject by subject once scored 23 of 24
    // quantities while being longer than the recording it described: the meeting
    // retyped under headings, which every figure-based measure calls excellent.
    let spoken: usize = transcript
        .segments
        .iter()
        .map(|segment| segment.text.len())
        .sum();
    // Something agreed with nobody against it costs nothing to fix now and an
    // argument at the next meeting otherwise. Read from the shape of the table
    // rather than from its words, so it holds in whatever language the meeting
    // was held in.
    let unowned = crate::facts::unowned_tasks(markdown);
    let coverage = serde_json::json!({
        "quantitiesStated": stated.len(),
        "quantitiesAccounted": accounted,
        "quantitiesInvented": invented,
        "tasksUnowned": unowned,
        "charactersSpoken": spoken,
        "charactersWritten": markdown.len(),
    });
    // Provenance, not a gate: failing to record it must never fail the protocol.
    let _ = repository.connection.execute(
        "UPDATE jobs SET outcome_json = ?2 WHERE id = ?1",
        params![job.id, coverage.to_string()],
    );
}

fn commit_protocol_output(
    root: &Path,
    repository: &WorkspaceRepository,
    job: &ProcessingJobRecord,
    transcript_revision_id: &str,
    transcript_checksum: &str,
    style_id: &str,
    bytes: &[u8],
) -> Result<(), ProcessingError> {
    let checksum = checksum_bytes(bytes);
    let provider_name = job.provider.as_deref().unwrap_or(FAKE_PROVIDER);
    let runtime_version = job
        .runtime_version
        .as_deref()
        .unwrap_or(FAKE_RUNTIME_VERSION);
    let model_digest = job.model_digest.as_deref().unwrap_or(FAKE_MODEL_DIGEST);
    let settings_json = job
        .settings_json
        .as_deref()
        .unwrap_or(r#"{"temperature":0}"#);
    let style_revision = job.style_revision.as_deref().unwrap_or("style@1");
    let vocabulary_revision = job
        .vocabulary_revision
        .as_deref()
        .unwrap_or(VOCABULARY_REVISION);
    let staged = staged_path(root, job, "md");
    write_durable_new(&staged, bytes)?;
    record_staged(repository, job, &checksum, bytes.len())?;
    let final_path = root.join(&job.final_relative_path);
    finalize_staged(&staged, &final_path)?;
    let working_relative =
        meeting_root(&job.project_id, &job.meeting_id).join("protocols/working.md");
    replace_working_file(root, &working_relative, bytes, None)?;
    let transaction = repository.connection.unchecked_transaction()?;
    let ordinal: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(ordinal), 0) + 1 FROM protocol_revisions WHERE meeting_id = ?1",
        [&job.meeting_id],
        |row| row.get(0),
    )?;
    transaction.execute(
        "INSERT INTO protocol_revisions (
            id, meeting_id, transcript_revision_id, ordinal, artifact_path,
            checksum, byte_count, status, provider, runtime_version, model_digest,
            settings_json, style_id, style_revision, vocabulary_revision,
            transcript_checksum, app_version, restored_from_revision_id, created_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'draft', ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            job.result_revision_id,
            job.meeting_id,
            transcript_revision_id,
            ordinal,
            managed_relative_path(&job.final_relative_path)?,
            checksum,
            bytes.len() as i64,
            provider_name,
            runtime_version,
            model_digest,
            settings_json,
            style_id,
            style_revision,
            vocabulary_revision,
            transcript_checksum,
            APP_VERSION,
            Option::<String>::None,
            unix_time_millis(),
        ],
    )?;
    transaction.execute(
        "INSERT INTO protocol_working (
            meeting_id, base_revision_id, reviewed_revision_id, artifact_path,
            checksum, byte_count, updated_at_ms
         ) VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6)
         ON CONFLICT(meeting_id) DO UPDATE SET
            base_revision_id = excluded.base_revision_id,
            artifact_path = excluded.artifact_path, checksum = excluded.checksum,
            byte_count = excluded.byte_count, updated_at_ms = excluded.updated_at_ms",
        params![
            job.meeting_id,
            job.result_revision_id,
            managed_relative_path(&working_relative)?,
            checksum,
            bytes.len() as i64,
            unix_time_millis(),
        ],
    )?;
    complete_job_transaction(&transaction, job, "protocol_draft")?;
    transaction.commit()?;
    cleanup_working_backup(root, &working_relative);
    Ok(())
}

fn complete_job_transaction(
    transaction: &rusqlite::Transaction<'_>,
    job: &ProcessingJobRecord,
    lifecycle: &str,
) -> StorageResult<()> {
    let now = unix_time_millis();
    transaction.execute(
        "UPDATE meetings SET lifecycle = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![lifecycle, now, job.meeting_id],
    )?;
    transaction.execute(
        "UPDATE jobs SET state = 'completed', stage = 'completed', progress_bytes = 100,
                total_bytes = 100, error_code = NULL, error_message = NULL,
                updated_at_ms = ?1, finished_at_ms = ?1
         WHERE id = ?2",
        params![now, job.id],
    )?;
    Ok(())
}

pub(crate) fn request_cancellation(root: &Path, meeting_id: &str) -> StorageResult<String> {
    let repository = WorkspaceRepository::open(root)?;
    let job_id: String = repository
        .connection
        .query_row(
            "SELECT id FROM jobs WHERE meeting_id = ?1 AND kind IN ('transcription', 'generation')
             AND state IN ('queued', 'running', 'interrupted')
             ORDER BY created_at_ms DESC LIMIT 1",
            [meeting_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StorageError::MissingJob)?;
    repository.connection.execute(
        "UPDATE jobs SET state = 'cancelling', updated_at_ms = ?1 WHERE id = ?2",
        params![unix_time_millis(), job_id],
    )?;
    Ok(job_id)
}

pub(crate) fn retry_job(
    root: &Path,
    meeting_id: &str,
) -> StorageResult<(ProcessingJobRecord, WorkspaceSnapshot)> {
    let mut repository = WorkspaceRepository::open(root)?;
    let (job_id, kind, prior_settings): (String, String, Option<String>) = repository
        .connection
        .query_row(
            "SELECT id, kind, settings_json FROM jobs WHERE meeting_id = ?1 AND kind IN ('transcription', 'generation')
             AND state IN ('queued', 'failed', 'cancelled', 'interrupted')
             ORDER BY created_at_ms DESC LIMIT 1",
            [meeting_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
        .ok_or(StorageError::MissingJob)?;
    ensure_no_other_active_processing(&repository.connection, &job_id)?;
    let transcription_snapshot = if kind == "transcription" {
        let language: String = repository.connection.query_row(
            "SELECT language FROM meetings WHERE id = ?1",
            [meeting_id],
            |row| row.get(0),
        )?;
        Some({
            let metadata =
                transcription_metadata(&repository, &language, use_synthetic_adapters())?;
            let stored = prior_settings
                .as_deref()
                .and_then(|settings| serde_json::from_str::<serde_json::Value>(settings).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            // A retry repeats what was asked for the first time, including the
            // choice to leave the speakers alone.
            let count = stored
                .get("expectedSpeakers")
                .and_then(serde_json::Value::as_u64)
                .and_then(|count| u32::try_from(count).ok());
            let speakers = match (
                stored
                    .get("separateSpeakers")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(count.is_some()),
                count,
            ) {
                (false, _) => Speakers::Together,
                (true, Some(count)) => Speakers::SeparateInto(count),
                (true, None) => Speakers::Separate,
            };
            (
                metadata.0,
                metadata.1,
                metadata.2,
                transcription_settings_with_speakers(&metadata.3, speakers),
                metadata.4,
            )
        })
    } else {
        None
    };
    let generation_snapshot = if kind == "generation" {
        let inputs = repository.protocol_inputs(meeting_id)?;
        Some((
            generation_metadata(
                root,
                &repository,
                &inputs,
                &Default::default(),
                use_synthetic_adapters(),
            )?,
            inputs.style.revision,
            inputs.vocabulary_revision,
        ))
    } else {
        None
    };
    let transaction = repository
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure_no_other_active_processing(&transaction, &job_id)?;
    transaction.execute(
        "UPDATE jobs SET state = 'queued', stage = CASE kind
                WHEN 'transcription' THEN 'transcription_queued' ELSE 'generation_queued' END,
                progress_bytes = 0,
                attempt = attempt + CASE WHEN state = 'queued' THEN 0 ELSE 1 END,
                error_code = NULL,
                error_message = NULL, fail_requested = 0, updated_at_ms = ?1,
                started_at_ms = NULL, finished_at_ms = NULL WHERE id = ?2",
        params![unix_time_millis(), job_id],
    )?;
    if let Some((provider, runtime_version, model_digest, settings_json, runtime_config_json)) =
        transcription_snapshot
    {
        transaction.execute(
            "UPDATE jobs SET provider = ?1, runtime_version = ?2, model_digest = ?3,
                    settings_json = ?4, runtime_config_json = ?5, updated_at_ms = ?6
             WHERE id = ?7",
            params![
                provider,
                runtime_version,
                model_digest,
                settings_json,
                runtime_config_json,
                unix_time_millis(),
                job_id,
            ],
        )?;
    }
    if let Some((
        (provider, runtime_version, model_digest, settings_json, runtime_config_json),
        style_revision,
        vocabulary_revision,
    )) = generation_snapshot
    {
        transaction.execute(
            "UPDATE jobs SET provider = ?1, runtime_version = ?2, model_digest = ?3,
                    settings_json = ?4, runtime_config_json = ?5,
                    style_revision = ?6, vocabulary_revision = ?7, updated_at_ms = ?8
             WHERE id = ?9",
            params![
                provider,
                runtime_version,
                model_digest,
                settings_json,
                runtime_config_json,
                style_revision,
                vocabulary_revision,
                unix_time_millis(),
                job_id,
            ],
        )?;
    }
    transaction.commit()?;
    let job = processing_job(&repository, &job_id)?;
    Ok((job, repository.workspace_snapshot()?))
}

pub(crate) fn cancel_unstarted(root: &Path, job_id: &str) -> StorageResult<WorkspaceSnapshot> {
    let repository = WorkspaceRepository::open(root)?;
    repository.connection.execute(
        "UPDATE jobs SET state = 'cancelled', stage = 'cancelled', progress_bytes = 0,
                updated_at_ms = ?1, finished_at_ms = ?1
         WHERE id = ?2 AND state IN ('queued', 'cancelling', 'interrupted')",
        params![unix_time_millis(), job_id],
    )?;
    remove_staged(root, &processing_job(&repository, job_id)?);
    repository.workspace_snapshot()
}

pub(crate) fn reconcile(root: &Path) -> StorageResult<WorkspaceSnapshot> {
    let repository = WorkspaceRepository::open(root)?;
    repository.connection.execute(
        "UPDATE jobs SET state = 'interrupted', stage = 'interrupted',
                error_code = 'interrupted', updated_at_ms = ?1, finished_at_ms = ?1
         WHERE kind IN ('transcription', 'generation') AND state IN ('running', 'cancelling')",
        [unix_time_millis()],
    )?;
    reconcile_working_files(&repository, "transcript_working")?;
    reconcile_working_files(&repository, "protocol_working")?;
    let mut statement = repository.connection.prepare(
        "SELECT id FROM jobs WHERE kind IN ('transcription', 'generation') AND state != 'completed'",
    )?;
    let ids = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for id in ids {
        let job = processing_job(&repository, &id)?;
        remove_staged(root, &job);
        // A final file is never exposed without its revision transaction in this milestone.
        if root.join(&job.final_relative_path).exists() {
            quarantine_final(root, &job);
        }
    }
    repository.workspace_snapshot()
}

/// Export only the verified working protocol. Exporting never changes the meeting
/// lifecycle or creates an application revision.
pub(crate) fn export_protocol(
    root: &Path,
    meeting_id: &str,
    format: &str,
    destination: &str,
) -> StorageResult<()> {
    if !matches!(format, "markdown" | "text") {
        return Err(StorageError::InvalidData("exportFormatInvalid"));
    }
    let repository = WorkspaceRepository::open(root)?;
    let markdown = String::from_utf8(repository.protocol_working_markdown(meeting_id)?)
        .map_err(|_| StorageError::InvalidData("protocolNotUtf8"))?;
    let content = if format == "text" {
        markdown_to_plain_text(&markdown)
    } else {
        markdown
    };
    write_export(destination, content.as_bytes())
}

/// Validate a destination before rendering or writing an export.
pub(crate) fn export_destination(destination: &str) -> StorageResult<PathBuf> {
    let destination = PathBuf::from(destination);
    if !destination.is_absolute()
        || destination.to_string_lossy().contains('\0')
        || destination.file_name().is_none()
    {
        return Err(StorageError::InvalidData("exportDestinationInvalid"));
    }
    if destination.exists() {
        return Err(StorageError::InvalidData("exportFileExists"));
    }
    if !destination.parent().is_some_and(Path::is_dir) {
        return Err(StorageError::InvalidData("exportFolderMissing"));
    }
    Ok(destination)
}

/// Write an exported file, or refuse for a reason that can be said out loud.
///
/// Shared by the formats built here and the ones built in the interface, so that a
/// Word document is written with the same care as a text file: never over an
/// existing file, and never half-written — the bytes go to a neighbouring temporary
/// and are published without replacing any file created in the meantime.
pub(crate) fn write_export(destination: &str, contents: &[u8]) -> StorageResult<()> {
    let destination = export_destination(destination)?;
    let mut temporary = tempfile::NamedTempFile::new_in(destination.parent().unwrap())?;
    temporary.write_all(contents)?;
    temporary.as_file().sync_all()?;
    // Publishing must also refuse a file created after the initial check. A
    // normal rename would replace it on Unix. Drop cleans up every error path.
    temporary.persist_noclobber(&destination).map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            StorageError::InvalidData("exportFileExists")
        } else {
            StorageError::Io(error.error)
        }
    })?;
    Ok(())
}

pub(crate) fn markdown_to_plain_text(markdown: &str) -> String {
    markdown
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            let without_heading = trimmed.trim_start_matches('#').trim_start();
            let without_bullet = without_heading
                .strip_prefix("- ")
                .or_else(|| without_heading.strip_prefix("* "))
                .or_else(|| without_heading.strip_prefix("+ "))
                .unwrap_or(without_heading);
            without_bullet
                .replace("**", "")
                .replace("__", "")
                .replace('`', "")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn reconcile_working_files(repository: &WorkspaceRepository, table: &str) -> StorageResult<()> {
    let sql = format!("SELECT artifact_path, checksum FROM {table}");
    let mut statement = repository.connection.prepare(&sql)?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for (path, expected) in rows {
        let relative = Path::new(&path);
        let current = repository.root.join(relative);
        let previous = backup_path(&current);
        let current_matches = fs::read(&current)
            .map(|bytes| checksum_bytes(&bytes) == expected)
            .unwrap_or(false);
        if current_matches {
            let _ = fs::remove_file(previous);
            continue;
        }
        let previous_matches = fs::read(&previous)
            .map(|bytes| checksum_bytes(&bytes) == expected)
            .unwrap_or(false);
        if previous_matches {
            if current.exists() {
                let _ = fs::remove_file(&current);
            }
            fs::rename(previous, current)?;
        }
    }
    Ok(())
}

fn processing_job(
    repository: &WorkspaceRepository,
    job_id: &str,
) -> StorageResult<ProcessingJobRecord> {
    repository
        .connection
        .query_row(
            "SELECT j.id, j.meeting_id, m.project_id, j.recording_id, j.kind,
                    j.state, j.stage, j.attempt, j.input_revision_id,
                    j.result_revision_id, j.final_relative_path, j.fail_requested,
                    j.provider, j.runtime_version, j.model_digest, j.settings_json,
                    j.runtime_config_json, j.style_revision, j.vocabulary_revision
             FROM jobs j JOIN meetings m ON m.id = j.meeting_id
             WHERE j.id = ?1 AND j.kind IN ('transcription', 'generation')",
            [job_id],
            |row| {
                Ok(ProcessingJobRecord {
                    id: row.get(0)?,
                    meeting_id: row.get(1)?,
                    project_id: row.get(2)?,
                    recording_id: row.get(3)?,
                    kind: row.get(4)?,
                    state: row.get(5)?,
                    input_revision_id: row.get(8)?,
                    result_revision_id: row.get(9)?,
                    final_relative_path: PathBuf::from(row.get::<_, String>(10)?),
                    fail_requested: row.get::<_, i64>(11)? != 0,
                    provider: row.get(12)?,
                    runtime_version: row.get(13)?,
                    model_digest: row.get(14)?,
                    settings_json: row.get(15)?,
                    runtime_config_json: row.get(16)?,
                    style_revision: row.get(17)?,
                    vocabulary_revision: row.get(18)?,
                })
            },
        )
        .optional()?
        .ok_or(StorageError::MissingJob)
}

fn ensure_no_active_processing(connection: &rusqlite::Connection) -> StorageResult<()> {
    let active = connection
        .query_row(
            "SELECT 1 FROM jobs WHERE kind IN ('transcription', 'generation')
             AND state IN ('queued', 'running', 'cancelling') LIMIT 1",
            [],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if active {
        return Err(StorageError::InvalidData("processingBusy"));
    }
    Ok(())
}

fn ensure_no_other_active_processing(
    connection: &rusqlite::Connection,
    job_id: &str,
) -> StorageResult<()> {
    let active = connection
        .query_row(
            "SELECT 1 FROM jobs WHERE id != ?1 AND kind IN ('transcription', 'generation')
             AND state IN ('queued', 'running', 'cancelling') LIMIT 1",
            [job_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if active {
        return Err(StorageError::InvalidData("processingBusy"));
    }
    Ok(())
}

fn finish_non_success(
    root: &Path,
    job_id: &str,
    state: &str,
    stage: &str,
    error_code: Option<&str>,
    error_message: Option<&str>,
    notify: &impl Fn(WorkspaceSnapshot),
) -> StorageResult<()> {
    let repository = WorkspaceRepository::open(root)?;
    let job = processing_job(&repository, job_id)?;
    remove_staged(root, &job);
    repository.connection.execute(
        "UPDATE jobs SET state = ?1, stage = ?2, error_code = ?3, error_message = ?4,
                updated_at_ms = ?5, finished_at_ms = ?5 WHERE id = ?6 AND state != 'completed'",
        params![
            state,
            stage,
            error_code,
            error_message,
            unix_time_millis(),
            job_id
        ],
    )?;
    notify(repository.workspace_snapshot()?);
    Ok(())
}

fn record_staged(
    repository: &WorkspaceRepository,
    job: &ProcessingJobRecord,
    checksum: &str,
    byte_count: usize,
) -> StorageResult<()> {
    repository.connection.execute(
        "UPDATE jobs SET stage = 'output_staged', result_checksum = ?1,
                result_byte_count = ?2, result_media_type = ?3, updated_at_ms = ?4
         WHERE id = ?5 AND state = 'running'",
        params![
            checksum,
            byte_count as i64,
            if job.kind == "transcription" {
                "application/json"
            } else {
                "text/markdown"
            },
            unix_time_millis(),
            job.id,
        ],
    )?;
    Ok(())
}

fn normalized_cache_matches(
    root: &Path,
    record: &NormalizedCacheRecord,
    source_checksum: &str,
    expected_path: &str,
    runtime_version: &str,
    settings_json: &str,
    cancellation: &AtomicBool,
) -> Result<bool, ProcessingError> {
    // A cache row is only a hint; the file itself remains the authority for its bytes.
    if managed_relative_path(Path::new(&record.normalized_path)).is_err() {
        return Ok(false);
    }
    if record.source_checksum != source_checksum
        || record.normalized_path != expected_path
        || record.runtime_version != runtime_version
        || record.settings_json != settings_json
        || record.byte_count <= 0
        || !root.join(&record.normalized_path).is_file()
    {
        return Ok(false);
    }
    let (checksum, byte_count) = streamed_checksum(root, &record.normalized_path, cancellation)?;
    Ok(checksum == record.normalized_checksum && byte_count == record.byte_count as u64)
}

fn processing_to_storage(error: ProcessingError) -> StorageError {
    match error {
        ProcessingError::Storage(error) => error,
        ProcessingError::Io(error) => StorageError::Io(error),
        ProcessingError::Cancelled
        | ProcessingError::InjectedFailure
        | ProcessingError::InvalidOutput
        | ProcessingError::Runtime { .. } => StorageError::InvalidData("documentOperationFailed"),
    }
}

/// Where a meeting's own recording is written while it happens.
///
/// Beside an imported original rather than somewhere separate: a recording made here
/// and a file somebody sent are the same thing to everything downstream, and the one
/// difference — that this one did not exist five minutes ago — stops mattering the
/// moment it is finished.
pub(crate) fn recording_paths(
    root: &Path,
    project_id: &str,
    meeting_id: &str,
    recording_id: &str,
) -> (PathBuf, PathBuf) {
    let directory = root
        .join(meeting_root(project_id, meeting_id))
        .join("recordings");
    (
        directory.join(format!("{recording_id}-system.wav")),
        directory.join(format!("{recording_id}-microphone.wav")),
    )
}

/// The row a recording in progress is written as.
///
/// Named rather than inline so that a test can put it to a real database. It once
/// used a kind and a state the table forbade, which SQLite reported as a constraint
/// failure, which the person starting a meeting was shown as the workspace being
/// unreachable.
pub(crate) const START_RECORDING_ROW: &str =
    "INSERT INTO recordings (id, meeting_id, kind, original_name, state, created_at_ms)
     VALUES (?1, ?2, 'recorded', ?3, 'recording', ?4)";

/// Start recording a meeting, and record that it is being recorded.
///
/// The row is written first. A recorder running with nothing in the database saying
/// so is the state that leaves a tap open and a machine without sound, and the cost
/// of the reverse — a row with no recorder — is a meeting somebody has to start
/// again.
pub(crate) fn begin_recording(
    root: &Path,
    meeting_id: &str,
) -> StorageResult<(crate::recording::Recording, String)> {
    let repository = WorkspaceRepository::open(root)?;
    let project_id: String = repository.connection.query_row(
        "SELECT project_id FROM meetings WHERE id = ?1",
        [meeting_id],
        |row| row.get(0),
    )?;
    let recording_id = new_id("recording");
    let (system_path, microphone_path) =
        recording_paths(root, &project_id, meeting_id, &recording_id);
    if let Some(directory) = system_path.parent() {
        std::fs::create_dir_all(directory).map_err(StorageError::Io)?;
    }

    repository.connection.execute(
        START_RECORDING_ROW,
        rusqlite::params![
            recording_id,
            meeting_id,
            format!("{recording_id}-system.wav"),
            unix_time_millis()
        ],
    )?;

    let recording = crate::recording::Recording::start(root, system_path, microphone_path)
        .map_err(|_| StorageError::InvalidData("recorderNotStarted"))?;
    Ok((recording, recording_id))
}

/// Finish a recording: mix its two tracks into a stored Opus original, check the
/// result, and hand the meeting to the rest of the pipeline.
///
/// The state written here is `committed` rather than `ready`, and a checksum is
/// recorded, because that is what transcription looks for — a recording finished any
/// other way is a file nothing will ever read. Getting that wrong is how the first
/// version of this shipped: it recorded perfectly and produced a meeting that could
/// not be transcribed.
pub(crate) fn finish_recording(
    root: &Path,
    recording_id: &str,
    system_path: &Path,
    microphone_path: &Path,
) -> StorageResult<WorkspaceSnapshot> {
    let repository = WorkspaceRepository::open(root)?;
    let ffmpeg =
        find_tool("ffmpeg").ok_or(StorageError::InvalidData("ffmpegMissingForRecording"))?;

    let cancellation = std::sync::atomic::AtomicBool::new(false);

    // Mix the two tracks into one transient PCM file, then store the mix and each
    // track as Opus. The recorder's own WAVs are the crash-safe originals and stay
    // until all three files are on disk and the row is committed, so a failure at
    // any step still leaves a playable recording behind.
    let combined = system_path.with_file_name(format!("{recording_id}.wav"));
    crate::media::combine_tracks(
        &ffmpeg,
        system_path,
        microphone_path,
        &combined,
        &cancellation,
    )
    .map_err(|_| StorageError::InvalidData("tracksNotCombined"))?;

    // The mixed Opus is what transcription reads; the two beside it keep the room
    // apart from the call for a future that wants to know which words came from
    // where. Each recorder WAV may be 48 kHz stereo, so the encoder downmixes it
    // to mono before it is stored.
    let stored = system_path.with_file_name(format!("{recording_id}.opus"));
    let system_opus = system_path.with_extension("opus");
    let microphone_opus = microphone_path.with_extension("opus");
    let encode = |source: &Path, destination: &Path| {
        crate::media::encode_to_opus(
            &ffmpeg,
            source,
            destination,
            crate::media::OPUS_KBPS,
            &cancellation,
        )
    };
    if encode(&combined, &stored)
        .and_then(|_| encode(system_path, &system_opus))
        .and_then(|_| encode(microphone_path, &microphone_opus))
        .is_err()
    {
        let _ = std::fs::remove_file(&combined);
        let _ = std::fs::remove_file(&stored);
        let _ = std::fs::remove_file(&system_opus);
        let _ = std::fs::remove_file(&microphone_opus);
        return Err(StorageError::InvalidData("tracksNotCombined"));
    }
    // The mixed PCM was a stepping stone, not a keeper: the Opus is the recording now.
    let _ = std::fs::remove_file(&combined);

    let relative = stored
        .strip_prefix(root)
        .unwrap_or(&stored)
        .to_string_lossy()
        .to_string();
    let system_relative = system_opus
        .strip_prefix(root)
        .unwrap_or(&system_opus)
        .to_string_lossy()
        .to_string();
    let microphone_relative = microphone_opus
        .strip_prefix(root)
        .unwrap_or(&microphone_opus)
        .to_string_lossy()
        .to_string();
    // Read in chunks rather than whole. The kept recording is now Opus rather than
    // the uncompressed mix, so a long meeting is tens of megabytes instead of most
    // of a gigabyte — but a file on disk is still never trusted to fit in memory,
    // and the habit costs nothing.
    let (checksum, byte_count) =
        streamed_checksum(root, &relative, &cancellation).map_err(processing_to_storage)?;

    repository.connection.execute(
        "UPDATE recordings
            SET state = 'committed', managed_path = ?2, checksum = ?3, byte_count = ?4,
                media_type = 'audio/opus', original_name = ?5, system_path = ?6,
                microphone_path = ?7
          WHERE id = ?1",
        // The two tracks are mixed into one Opus file, so that is what this recording
        // is — and its name is the file that exists, not the system track it was
        // built from.
        rusqlite::params![
            recording_id,
            relative,
            checksum,
            byte_count as i64,
            stored
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("recording.opus"),
            system_relative,
            microphone_relative
        ],
    )?;
    // The meeting has a source now, which is what every screen keys off.
    repository.connection.execute(
        "UPDATE meetings SET lifecycle = 'source_ready'
          WHERE id = (SELECT meeting_id FROM recordings WHERE id = ?1)",
        [recording_id],
    )?;
    // Only now, with the Opus committed and checksummed, are the recorder's raw WAVs
    // no longer the only thing standing between the meeting and silence.
    let _ = std::fs::remove_file(system_path);
    let _ = std::fs::remove_file(microphone_path);
    repository.workspace_snapshot()
}

#[cfg(test)]
mod recording_contract {
    use super::*;

    /// A one-second 16 kHz mono PCM tone, written as a WAV by hand.
    fn write_tone(path: &std::path::Path, hertz: f32, amplitude: f32) {
        const RATE: u32 = 16_000;
        let frames: Vec<i16> = (0..RATE)
            .map(|frame| {
                let phase = frame as f32 / RATE as f32 * hertz * std::f32::consts::TAU;
                (phase.sin() * amplitude * i16::MAX as f32) as i16
            })
            .collect();
        let data: Vec<u8> = frames.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&RATE.to_le_bytes());
        wav.extend_from_slice(&(RATE * 2).to_le_bytes()); // byte rate
        wav.extend_from_slice(&2u16.to_le_bytes()); // block align
        wav.extend_from_slice(&16u16.to_le_bytes()); // bits
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
        wav.extend_from_slice(&data);
        std::fs::write(path, wav).unwrap();
    }

    /// A recording carried the whole way: two tracks in, one committed recording out.
    ///
    /// The two pinned strings below are the reason this exists, and they were not
    /// enough. They check that the source says the right words; they cannot check that
    /// the database accepts the row, that FFmpeg accepts the two tracks, or that what
    /// is written can be found again. Every one of those has been broken at least
    /// once. Needs FFmpeg, so it is asked for rather than assumed.
    #[test]
    #[ignore = "requires ffmpeg on this machine"]
    fn two_tracks_become_one_committed_recording() {
        find_tool("ffmpeg").expect("the FFmpeg sidecar must be built to run this");
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();

        let mut repository = crate::storage::WorkspaceRepository::open(root).unwrap();
        let project = repository
            .create_project(crate::domain::NewProjectInput {
                names: Vec::new(),
                name: "Recorded here".to_string(),
                description: String::new(),
                default_language: "German".to_string(),
            })
            .unwrap();
        let placeholder = root.join("placeholder.wav");
        std::fs::write(&placeholder, b"placeholder").unwrap();
        let meeting = repository
            .create_meeting(crate::domain::NewMeetingInput {
                project_id: project.id.clone(),
                title: "Aufnahme".to_string(),
                occurred_at: "2026-08-18".to_string(),
                language: "German".to_string(),
                source_name: "placeholder.wav".to_string(),
                source_path: Some(placeholder.to_string_lossy().into_owned()),
                style_id: "style-formal".to_string(),
            })
            .unwrap();

        // Two real tracks of the kind the recorder writes, written here rather than
        // generated: the shipped FFmpeg has no synthetic sources, on purpose, and a
        // test that reaches for one is testing a build nobody gets.
        let recording_id = "recording-carried";
        let (system_path, microphone_path) =
            recording_paths(root, &project.id, &meeting.id, recording_id);
        std::fs::create_dir_all(system_path.parent().unwrap()).unwrap();
        write_tone(&system_path, 440.0, 0.30);
        write_tone(&microphone_path, 660.0, 0.20);

        repository
            .connection
            .execute(
                START_RECORDING_ROW,
                rusqlite::params![
                    recording_id,
                    meeting.id,
                    format!("{recording_id}-system.wav"),
                    1
                ],
            )
            .expect("the row a recording in progress is written as");
        drop(repository);

        finish_recording(root, recording_id, &system_path, &microphone_path)
            .expect("a recording must finish");

        let repository = crate::storage::WorkspaceRepository::open(root).unwrap();
        let (state, checksum, relative, media_type): (
            String,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = repository
            .connection
            .query_row(
                "SELECT state, checksum, managed_path, media_type FROM recordings WHERE id = ?1",
                [recording_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();

        assert_eq!(
            state, "committed",
            "transcription only reads committed rows"
        );
        assert_eq!(
            media_type.as_deref(),
            Some("audio/opus"),
            "the stored original is Opus"
        );
        let checksum = checksum.expect("transcription verifies a checksum");
        assert_eq!(checksum.len(), 64, "a sha-256 digest, as everywhere else");
        let stored = root.join(relative.expect("a committed recording has a path"));
        assert!(stored.is_file(), "the file the row points at must exist");
        assert!(
            stored.metadata().unwrap().len() > 1024,
            "a second of Opus is not a stub"
        );
        assert!(
            stored.to_string_lossy().ends_with(".opus"),
            "the original is stored as Opus"
        );

        // The two tracks survive as Opus beside the mix, so the room can still be
        // told apart from the call later.
        let (system_relative, microphone_relative): (Option<String>, Option<String>) = repository
            .connection
            .query_row(
                "SELECT system_path, microphone_path FROM recordings WHERE id = ?1",
                [recording_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let kept_system = root.join(system_relative.expect("the system track is kept"));
        let kept_microphone = root.join(microphone_relative.expect("the microphone track is kept"));
        assert!(kept_system.is_file(), "the system track Opus must exist");
        assert!(
            kept_microphone.is_file(),
            "the microphone track Opus must exist"
        );

        // The transient mix and the recorder's own WAVs are gone once the Opus is
        // committed: keeping them would be the gigabyte this format exists to avoid.
        assert!(
            !system_path.exists(),
            "the recorder's system WAV must be removed"
        );
        assert!(
            !microphone_path.exists(),
            "the recorder's microphone WAV must be removed"
        );
        let mixed = system_path.with_file_name(format!("{recording_id}.wav"));
        assert!(!mixed.exists(), "the transient mixed WAV must be removed");
    }

    /// What transcription reads before it will touch a recording.
    ///
    /// Pinned as text because the two ends are three hundred lines apart and were
    /// written weeks apart: the first version of the recorder wrote `ready` with no
    /// checksum, and produced meetings that recorded perfectly and could never be
    /// transcribed. Nothing in the type system connects a string in one SQL statement
    /// to a string in another.
    #[test]
    fn a_finished_recording_is_in_the_state_transcription_looks_for() {
        let source = include_str!("processing.rs");

        let wanted = source.contains("WHERE r.id = ?1 AND r.state = 'committed'");
        assert!(
            wanted,
            "transcription's own query has changed; update this test"
        );

        let written = source.contains("SET state = 'committed', managed_path = ?2, checksum = ?3");
        assert!(
            written,
            "a finished recording must be left in the state transcription requires, \
             with the checksum it verifies"
        );
    }
}

#[cfg(test)]
mod tests {

    /// What a protocol says it was generated with must be what it was generated
    /// with.
    ///
    /// The record carried four literals, and two were wrong for every protocol ever
    /// written: 8,192 context tokens and 2,048 output tokens, beside a run that
    /// resolved affordable_context — floored at 16,384 — and output_tokens_for. The
    /// project measured 8,192 as failing at every seed, so the stored provenance
    /// claimed a setting known not to work, for every document.
    ///
    /// Read as text because the honest check needs a live Ollama and a repository:
    /// what can be checked without one is that the number is not typed in beside
    /// the code that resolves it.
    #[test]
    fn explicit_runtime_and_model_choices_survive_other_installed_models() {
        let root =
            std::env::temp_dir().join(format!("localog-backend-choice-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("models")).unwrap();
        let terms = models::terms(&root, "qwen3.5-4b").unwrap();
        fs::File::create(root.join("models/Qwen3.5-4B-Q4_K_M.gguf"))
            .unwrap()
            .set_len(terms.byte_count)
            .unwrap();
        // Choosing Ollama wins even though a managed model is installed.
        assert!(
            bundled_model_for_generation(&root, Some("qwen3.5-4b"), Some("ollama"), true, Some(8))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            bundled_model_for_generation(&root, Some("qwen3.5-4b"), Some("bundled"), true, Some(8))
                .unwrap()
                .unwrap()
                .model_id,
            "qwen3.5-4b"
        );
        // A missing choice or runtime is an actionable failure, never substitution.
        assert!(
            bundled_model_for_generation(
                &root,
                Some("ministral-3b"),
                Some("bundled"),
                true,
                Some(8)
            )
            .is_err()
        );
        assert!(
            bundled_model_for_generation(
                &root,
                Some("qwen3.5-4b"),
                Some("bundled"),
                false,
                Some(8)
            )
            .is_err()
        );
        assert!(
            bundled_model_for_generation(&root, Some("qwen3.5-4b"), Some("bundled"), true, Some(4))
                .is_err()
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_recorded_settings_are_not_typed_in_beside_the_run() {
        let source = include_str!("processing.rs");
        let at = source
            .find("fn generation_metadata")
            .expect("the metadata is built in this file");
        let body = &source[at..at + source[at..].find("\nfn ").expect("the function ends")];

        for field in ["contextTokens", "maximumOutputTokens"] {
            let Some(found) = body.find(&format!("\"{field}\":")) else {
                panic!("{field} is no longer recorded at all");
            };
            let value = body[found + field.len() + 3..]
                .trim_start()
                .chars()
                .next()
                .unwrap_or(' ');
            assert!(
                !value.is_ascii_digit(),
                "{field} is recorded as a literal again; record what the run resolves"
            );
        }
    }

    /// Reading a file in chunks and reading it whole must agree.
    ///
    /// finish_recording used to load the entire combined recording to take its
    /// checksum. That file is uncompressed PCM at whatever rate was captured —
    /// roughly 345 MB an hour at 48 kHz mono — so a long meeting asked for most of
    /// a gigabyte the moment somebody pressed stop. It streams now, and the digest
    /// it produces is verified against the same file later by read_verified: if the
    /// two ever disagreed, every recorded meeting would fail its integrity check
    /// and nothing would say why.
    ///
    /// Larger than the 256 KB buffer on purpose, so the loop runs more than once.
    #[test]
    fn a_streamed_checksum_is_the_checksum_of_the_whole_file() {
        let root = tempfile::tempdir().unwrap();
        let bytes: Vec<u8> = (0..700_000).map(|at| (at % 251) as u8).collect();
        std::fs::write(root.path().join("recording.wav"), &bytes).unwrap();

        let (streamed, counted) = streamed_checksum(
            root.path(),
            "recording.wav",
            &std::sync::atomic::AtomicBool::new(false),
        )
        .expect("the file is read");

        assert_eq!(streamed, crate::storage::checksum_bytes(&bytes));
        assert_eq!(counted, bytes.len() as u64);
    }

    /// The failure this arithmetic exists to prevent, as numbers.
    ///
    /// `mistral-nemo` is 7.1 GB on disk and needs 14 GB at 40,960 tokens. Asked for
    /// that on a 16 GB machine it ran 18 % on the CPU, never returned, and wedged
    /// Ollama in `Stopping...` while still holding the memory. Nothing saw it
    /// coming, because the context was a constant measured against a smaller model.
    #[test]
    fn a_model_is_not_given_more_context_than_the_machine_can_hold() {
        let sixteen_gb = 16 * 1024 * 1024 * 1024u64;
        let eight_gb = 8 * 1024 * 1024 * 1024u64;
        let nemo = 7_100_000_000u64;
        let qwen = 3_400_000_000u64;
        // The arithmetic on its own, with no provider to ask. This used to call
        // through the probe and claim in a comment that none was needed; it was
        // wrong, and passed only where Ollama happened to be running. With nothing
        // to ask, the supported width falls to the floor and every model gets the
        // same answer whatever the machine has.
        let widest = 40_960;

        let for_nemo = context_within(widest, nemo, sixteen_gb);
        let for_qwen = context_within(widest, qwen, sixteen_gb);
        assert!(
            for_nemo < for_qwen,
            "the larger model must be given less: {for_nemo} vs {for_qwen}"
        );

        let cramped = context_within(widest, nemo, eight_gb);
        assert!(
            cramped <= for_nemo,
            "less memory must never buy more context"
        );
        // 8,192 was measured to fail at every seed and 4,096 is narrower still, so
        // the floor is the narrowest width that has been seen to produce a protocol.
        assert!(
            cramped >= 16_384,
            "and never fall below a width measured to work: {cramped}"
        );

        // What cannot be established is not guessed at: an unknown machine and an
        // unknown model size both fall back to the supported width, unchanged.
        assert_eq!(context_within(widest, qwen, 0), widest);
        assert_eq!(context_within(widest, 0, sixteen_gb), widest);
    }

    /// Token shapes taken from real whisper `--output-json-full` output, with the
    /// strings replaced: a rare all-capitals firm name arrives in pieces, and the
    /// model scores the first piece badly. Probabilities are the measured ones.
    /// Runs the real parser over a real whisper `--output-json-full` file and
    /// reports what it would ask the reader about. Ignored by default because it
    /// needs meeting audio, which never lives in this repository.
    ///
    /// `LOCALOG_EVAL_WHISPER_JSON=/path/to/out.json cargo test --lib \
    ///     uncertain_words_against_real_output -- --ignored --nocapture`
    #[test]
    #[ignore = "requires a local whisper JSON transcript"]
    fn uncertain_words_against_real_output() {
        let path = std::env::var("LOCALOG_EVAL_WHISPER_JSON")
            .expect("set LOCALOG_EVAL_WHISPER_JSON to a whisper --output-json-full file");
        let json = std::fs::read_to_string(&path).expect("the transcript could be read");
        let artifact =
            parse_whisper_json(&json, "meeting", "revision", "German", "checksum").unwrap();
        let flagged: Vec<&TranscriptSegment> = artifact
            .segments
            .iter()
            .filter(|segment| segment.needs_review)
            .collect();
        println!(
            "{} of {} segments flagged",
            flagged.len(),
            artifact.segments.len()
        );
        for segment in &flagged {
            println!(
                "  {:>7.1}s  {:?}",
                segment.start_ms as f64 / 1000.0,
                segment.uncertain_words
            );
        }
        assert!(
            !artifact.segments.is_empty(),
            "the transcript should hold segments"
        );
        for segment in &flagged {
            assert!(
                !segment.uncertain_words.is_empty(),
                "a flagged segment must name what to check"
            );
        }
    }

    #[test]
    fn a_misheard_name_is_offered_for_correction() {
        let row = serde_json::json!({
            "text": " Das hat Norwegen bestätigt.",
            "tokens": [
                { "text": "[_BEG_]", "p": 0.31 },
                { "text": " Das", "p": 0.98 },
                { "text": " hat", "p": 0.95 },
                { "text": " Nor", "p": 0.138 },
                { "text": "wegen", "p": 0.91 },
                { "text": " bestätigt", "p": 0.96 },
                { "text": ".", "p": 0.99 }
            ]
        });
        // The whole word, not the "Nor" fragment that scored badly, and the
        // begin marker is ignored despite sitting below the threshold.
        assert_eq!(uncertain_words(&row), vec!["Norwegen".to_string()]);
    }

    /// Every one of these scored below the threshold in the real recording. None
    /// of them is a question worth putting to a reader, and a review pass that
    /// asks about them teaches people to ignore it.
    #[test]
    fn doubt_about_ordinary_words_is_not_reported() {
        let row = serde_json::json!({
            "text": " oder Hier acht wäre. Nee, da.",
            "tokens": [
                { "text": " oder", "p": 0.197 },
                { "text": " Hier", "p": 0.217 },
                { "text": " acht", "p": 0.376 },
                { "text": " wäre", "p": 0.399 },
                { "text": ".", "p": 0.62 },
                { "text": " Nee", "p": 0.224 },
                { "text": ",", "p": 0.55 },
                { "text": " da", "p": 0.357 },
                { "text": ".", "p": 0.30 }
            ]
        });
        // A word plus its punctuation is one piece, so trailing marks cannot
        // promote a common word into a reported one.
        assert!(uncertain_words(&row).is_empty());
    }

    /// German compounds are assembled from many pieces and scored between 0.46
    /// and 0.54 while being transcribed perfectly.
    #[test]
    fn correctly_heard_compounds_are_left_alone() {
        let row = serde_json::json!({
            "text": " Die Zufahrtsstraße liegt im Süden.",
            "tokens": [
                { "text": " Die", "p": 0.99 },
                { "text": " Zufahrts", "p": 0.473 },
                { "text": "stra", "p": 0.88 },
                { "text": "ße", "p": 0.94 },
                { "text": " liegt", "p": 0.97 },
                { "text": " im", "p": 0.98 },
                { "text": " Süden", "p": 0.90 }
            ]
        });
        assert!(uncertain_words(&row).is_empty());
    }

    #[test]
    fn a_transcript_without_tokens_is_not_doubtful() {
        let row = serde_json::json!({ "text": " Something said." });
        assert!(uncertain_words(&row).is_empty());
    }
    use super::*;
    use crate::domain::{JobState, MeetingLifecycle, NewMeetingInput, NewProjectInput};
    use crate::imports;
    use std::sync::{Arc, Barrier};
    use std::thread;
    use tempfile::{TempDir, tempdir};

    struct Fixture {
        _temporary: TempDir,
        root: PathBuf,
        meeting_id: String,
    }

    impl Fixture {
        fn source_ready() -> Self {
            let temporary = tempdir().unwrap();
            let root = temporary.path().join("managed");
            let source = temporary.path().join("synthetic-workflow.mp3");
            fs::write(&source, b"synthetic audio boundary".repeat(40_000)).unwrap();
            let mut repository = WorkspaceRepository::open(&root).unwrap();
            let project = repository
                .create_project(NewProjectInput {
                    names: Vec::new(),
                    name: "Synthetic workflow".to_string(),
                    description: "No real meeting data".to_string(),
                    default_language: "English".to_string(),
                })
                .unwrap();
            let meeting = repository
                .create_meeting(NewMeetingInput {
                    project_id: project.id,
                    title: "Synthetic design review".to_string(),
                    occurred_at: "2026-08-02".to_string(),
                    language: "English".to_string(),
                    source_name: "synthetic-workflow.mp3".to_string(),
                    source_path: Some(source.to_string_lossy().into_owned()),
                    style_id: "style-formal".to_string(),
                })
                .unwrap();
            drop(repository);
            imports::run_import(&root, &meeting.id, Arc::new(AtomicBool::new(false)), |_| {})
                .unwrap();
            Self {
                _temporary: temporary,
                root,
                meeting_id: meeting.id,
            }
        }

        fn transcribe(&self) {
            let (job, _) = queue_transcription(&self.root, &self.meeting_id, false).unwrap();
            assert_eq!(
                run_job(
                    &self.root,
                    &job.id,
                    Arc::new(AtomicBool::new(false)),
                    |_| {}
                )
                .unwrap(),
                ProcessingOutcome::Completed
            );
        }
    }

    /// Locks the whisper.cpp JSON contract against a real capture from whisper.cpp v1.9.2
    /// (`--output-json` on the public-domain jfk.wav sample). If a future build changes the
    /// transcript shape, this fails instead of silently producing an empty transcript.
    #[test]
    fn parses_real_whisper_cpp_v1_9_2_output_json() {
        // Verbatim `--output-json` output; only the systeminfo string is shortened.
        let json = r#"{
            "systeminfo": "MTL : EMBED_LIBRARY = 1",
            "model": { "type": "base", "multilingual": true },
            "params": { "model": "models/ggml-base.bin", "language": "en", "translate": false },
            "result": { "language": "en" },
            "transcription": [
                {
                    "timestamps": { "from": "00:00:00,000", "to": "00:00:10,500" },
                    "offsets": { "from": 0, "to": 10500 },
                    "text": " And so my fellow Americans ask not what your country can do for you, ask what you can do for your country."
                }
            ]
        }"#;
        let checksum = "abcdef0123456789".repeat(4); // 64-char synthetic checksum
        let artifact = parse_whisper_json(json, "meeting-1", "transcript-1", "English", &checksum)
            .expect("real whisper.cpp v1.9.2 output must parse");
        assert_eq!(artifact.language, "English");
        assert_eq!(artifact.segments.len(), 1);
        let segment = &artifact.segments[0];
        assert_eq!(segment.start_ms, 0);
        assert_eq!(segment.end_ms, 10_500);
        assert_eq!(segment.speaker, "Speaker 1");
        assert!(segment.text.starts_with("And so my fellow Americans"));
        assert!(
            !segment.text.starts_with(' '),
            "leading whitespace must be trimmed"
        );
        assert_eq!(segment.id, "segment-abcdef01-0001");
    }

    /// A queued generation job stores its provenance in named columns, and the
    /// values have to land in the columns they are named after.
    ///
    /// They did not: three parameters were rotated by one, so the provider
    /// configuration was written into `style_revision`'s neighbour and the job
    /// failed at the point of use with "the saved protocol provider configuration
    /// is invalid". Nothing caught it, because a test build substitutes
    /// deterministic adapters and those never read the column. Generation had
    /// therefore never once succeeded through the application's own pipeline.
    #[test]
    fn a_queued_generation_job_stores_each_value_in_its_own_column() {
        let fixture = Fixture::source_ready();
        fixture.transcribe();
        let (generation, _) = queue_generation(
            &fixture.root,
            &fixture.meeting_id,
            false,
            &provider::DocumentNotes::english_for_harnesses(),
        )
        .unwrap();

        let repository = WorkspaceRepository::open(&fixture.root).unwrap();
        let (style_revision, vocabulary_revision): (Option<String>, Option<String>) = repository
            .connection
            .query_row(
                "SELECT style_revision, vocabulary_revision FROM jobs WHERE id = ?1",
                [&generation.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();

        let inputs = repository.protocol_inputs(&fixture.meeting_id).unwrap();
        assert_eq!(
            style_revision.as_deref(),
            Some(inputs.style.revision.as_str()),
            "style_revision must hold the style's revision"
        );
        assert_eq!(
            vocabulary_revision.as_deref(),
            Some(inputs.vocabulary_revision.as_str()),
            "vocabulary_revision must hold the vocabulary's revision"
        );
    }

    /// Deleting takes the segment out rather than emptying it, so nothing
    /// downstream has to decide what an empty segment means.
    #[test]
    fn a_deleted_segment_leaves_the_transcript() {
        let fixture = Fixture::source_ready();
        fixture.transcribe();
        let before = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap();
        let transcript = &before.transcripts[&fixture.meeting_id];
        let gone = transcript.segments[2].id.clone();
        let count = transcript.segments.len();

        let after = delete_transcript_segment(&fixture.root, &fixture.meeting_id, &gone).unwrap();
        let segments = &after.transcripts[&fixture.meeting_id].segments;
        assert_eq!(segments.len(), count - 1);
        assert!(!segments.iter().any(|segment| segment.id == gone));
        // The rest keep their order and their words.
        assert_eq!(segments[0].id, transcript.segments[0].id);
        assert_eq!(segments[2].id, transcript.segments[3].id);
        // And the working copy is now different from what was committed, which is
        // what puts the transcript back in review.
        assert!(after.transcripts[&fixture.meeting_id].is_dirty);
    }

    /// A transcript of nothing is not a document somebody meant to make, and every
    /// screen after this one would have to learn to read one.
    #[test]
    fn the_last_segment_cannot_be_deleted() {
        let fixture = Fixture::source_ready();
        fixture.transcribe();
        let snapshot = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap();
        let ids: Vec<String> = snapshot.transcripts[&fixture.meeting_id]
            .segments
            .iter()
            .map(|segment| segment.id.clone())
            .collect();
        for id in &ids[..ids.len() - 1] {
            delete_transcript_segment(&fixture.root, &fixture.meeting_id, id).unwrap();
        }
        let refused =
            delete_transcript_segment(&fixture.root, &fixture.meeting_id, &ids[ids.len() - 1]);
        assert!(refused.is_err(), "the last segment must survive");
    }

    /// A segment somebody else already removed, or an id from nowhere.
    #[test]
    fn deleting_a_segment_that_is_not_there_is_refused() {
        let fixture = Fixture::source_ready();
        fixture.transcribe();
        assert!(
            delete_transcript_segment(&fixture.root, &fixture.meeting_id, "no-such-id").is_err()
        );
    }

    #[test]
    fn complete_fake_workflow_persists_revisions_autosave_and_review_semantics() {
        let fixture = Fixture::source_ready();
        fixture.transcribe();
        let first = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap();
        assert_eq!(
            first.meetings[0].lifecycle,
            MeetingLifecycle::TranscriptReady
        );
        let transcript = &first.transcripts[&fixture.meeting_id];
        assert_eq!(transcript.segments.len(), 6);
        let first_segment = transcript.segments[0].id.clone();

        autosave_transcript_segment(
            &fixture.root,
            &fixture.meeting_id,
            &first_segment,
            "A deliberately corrected synthetic opening statement.",
        )
        .unwrap();
        let edited = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap();
        assert!(edited.transcripts[&fixture.meeting_id].is_dirty);

        let (generation, _) = queue_generation(
            &fixture.root,
            &fixture.meeting_id,
            false,
            &provider::DocumentNotes::english_for_harnesses(),
        )
        .unwrap();
        let committed_input = generation.input_revision_id.clone().unwrap();
        assert_ne!(committed_input, transcript.base_revision_id);
        run_job(
            &fixture.root,
            &generation.id,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap();
        let generated = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap();
        assert_eq!(
            generated.meetings[0].lifecycle,
            MeetingLifecycle::ProtocolDraft
        );
        assert_eq!(
            generated.protocols[&fixture.meeting_id].transcript_revision_id,
            committed_input
        );

        let revised_markdown = format!(
            "{}\n## Additional note\n\nSynthetic working edit.\n",
            generated.protocols[&fixture.meeting_id].markdown
        );
        autosave_protocol(&fixture.root, &fixture.meeting_id, &revised_markdown).unwrap();
        let reviewed = mark_protocol_reviewed(&fixture.root, &fixture.meeting_id).unwrap();
        assert_eq!(reviewed.meetings[0].lifecycle, MeetingLifecycle::Reviewed);
        assert_eq!(
            reviewed.protocols[&fixture.meeting_id].review_state,
            "reviewed"
        );
        let reviewed_revision = reviewed.protocols[&fixture.meeting_id].revision_id.clone();

        autosave_protocol(
            &fixture.root,
            &fixture.meeting_id,
            &(revised_markdown + "\nChanged after review.\n"),
        )
        .unwrap();
        let reopened = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap();
        assert_eq!(reopened.meetings[0].lifecycle, MeetingLifecycle::Reviewed);
        assert_eq!(
            reopened.protocols[&fixture.meeting_id].review_state,
            "changed_since_review"
        );
        assert_eq!(
            reopened.protocols[&fixture.meeting_id].revision_id,
            reviewed_revision
        );
    }

    #[test]
    fn export_reads_verified_working_protocol_without_mutating_lifecycle() {
        let fixture = Fixture::source_ready();
        fixture.transcribe();
        let (generation, _) = queue_generation(
            &fixture.root,
            &fixture.meeting_id,
            false,
            &provider::DocumentNotes::english_for_harnesses(),
        )
        .unwrap();
        run_job(
            &fixture.root,
            &generation.id,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap();
        let before = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap();
        let destination = fixture._temporary.path().join("protocol.md");
        export_protocol(
            &fixture.root,
            &fixture.meeting_id,
            "markdown",
            destination.to_str().unwrap(),
        )
        .unwrap();
        assert!(
            fs::read_to_string(&destination)
                .unwrap()
                .contains("# Synthetic design review")
        );
        let text_destination = fixture._temporary.path().join("protocol.txt");
        export_protocol(
            &fixture.root,
            &fixture.meeting_id,
            "text",
            text_destination.to_str().unwrap(),
        )
        .unwrap();
        assert!(!fs::read_to_string(text_destination).unwrap().contains("# "));
        let after = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap();
        assert_eq!(before.meetings[0].lifecycle, after.meetings[0].lifecycle);
        assert_eq!(before.protocols, after.protocols);
    }
    #[test]
    fn exports_preserve_existing_files_and_clean_up_after_writing() {
        let folder = tempfile::tempdir().unwrap();
        let destination = folder.path().join("synthetic.docx");
        let path = destination.to_str().unwrap();
        write_export(path, b"synthetic document bytes").unwrap();
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"synthetic document bytes"
        );
        assert!(matches!(
            write_export(path, b"replacement"),
            Err(StorageError::InvalidData("exportFileExists"))
        ));
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"synthetic document bytes"
        );
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        assert!(matches!(
            write_export("relative.md", b"text"),
            Err(StorageError::InvalidData("exportDestinationInvalid"))
        ));
        let missing = folder.path().join("missing/protocol.md");
        assert!(matches!(
            write_export(missing.to_str().unwrap(), b"text"),
            Err(StorageError::InvalidData("exportFolderMissing"))
        ));
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn concurrent_transcription_starts_admit_only_one_active_job() {
        let fixture = Fixture::source_ready();
        let root = Arc::new(fixture.root.clone());
        let barrier = Arc::new(Barrier::new(2));
        let handles = (0..2)
            .map(|_| {
                let root = Arc::clone(&root);
                let barrier = Arc::clone(&barrier);
                let meeting_id = fixture.meeting_id.clone();
                thread::spawn(move || {
                    barrier.wait();
                    queue_transcription(root.as_path(), &meeting_id, false).map(|_| ())
                })
            })
            .collect::<Vec<_>>();
        let results = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>();

        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert!(results.iter().any(|result| {
            matches!(result, Err(StorageError::InvalidData(code)) if *code == "processingBusy")
        }));
        let snapshot = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap();
        assert_eq!(
            snapshot
                .jobs
                .iter()
                .filter(|job| matches!(job.state, JobState::Queued | JobState::Running))
                .count(),
            1
        );
    }

    #[test]
    fn cancellation_failure_retry_and_interruption_never_advance_lifecycle() {
        let fixture = Fixture::source_ready();
        let (cancelled_job, _) =
            queue_transcription(&fixture.root, &fixture.meeting_id, false).unwrap();
        let cancellation = Arc::new(AtomicBool::new(true));
        assert_eq!(
            run_job(&fixture.root, &cancelled_job.id, cancellation, |_| {}).unwrap(),
            ProcessingOutcome::Cancelled
        );
        let cancelled = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap();
        assert_eq!(
            cancelled.meetings[0].lifecycle,
            MeetingLifecycle::SourceReady
        );

        let (retry, _) = retry_job(&fixture.root, &fixture.meeting_id).unwrap();
        run_job(
            &fixture.root,
            &retry.id,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap();
        assert_eq!(
            WorkspaceRepository::open(&fixture.root)
                .unwrap()
                .workspace_snapshot()
                .unwrap()
                .meetings[0]
                .lifecycle,
            MeetingLifecycle::TranscriptReady
        );

        let (generation, _) = queue_generation(
            &fixture.root,
            &fixture.meeting_id,
            true,
            &provider::DocumentNotes::english_for_harnesses(),
        )
        .unwrap();
        assert_eq!(
            run_job(
                &fixture.root,
                &generation.id,
                Arc::new(AtomicBool::new(false)),
                |_| {}
            )
            .unwrap(),
            ProcessingOutcome::Failed
        );
        let failed = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap();
        assert_eq!(
            failed.meetings[0].lifecycle,
            MeetingLifecycle::TranscriptReady
        );
        assert_eq!(failed.jobs[0].state, JobState::Failed);

        let (interrupted, _) = retry_job(&fixture.root, &fixture.meeting_id).unwrap();
        let repository = WorkspaceRepository::open(&fixture.root).unwrap();
        repository
            .connection
            .execute(
                "UPDATE jobs SET state = 'running' WHERE id = ?1",
                [&interrupted.id],
            )
            .unwrap();
        drop(repository);
        let recovered = reconcile(&fixture.root).unwrap();
        assert_eq!(recovered.jobs[0].state, JobState::Interrupted);
        assert_eq!(
            recovered.meetings[0].lifecycle,
            MeetingLifecycle::TranscriptReady
        );
        assert!(recovered.protocols.is_empty());
    }

    #[test]
    fn restoring_an_older_protocol_creates_a_new_draft_revision() {
        let fixture = Fixture::source_ready();
        fixture.transcribe();
        let (job, _) = queue_generation(
            &fixture.root,
            &fixture.meeting_id,
            false,
            &provider::DocumentNotes::english_for_harnesses(),
        )
        .unwrap();
        run_job(
            &fixture.root,
            &job.id,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap();
        let original = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap()
            .protocols[&fixture.meeting_id]
            .revision_id
            .clone();
        autosave_protocol(
            &fixture.root,
            &fixture.meeting_id,
            "# Second synthetic version\n",
        )
        .unwrap();
        create_protocol_revision(&fixture.root, &fixture.meeting_id).unwrap();
        let restored =
            restore_protocol_revision(&fixture.root, &fixture.meeting_id, &original).unwrap();
        let protocol = &restored.protocols[&fixture.meeting_id];
        assert_ne!(protocol.revision_id, original);
        assert_eq!(protocol.review_state, "draft");
        assert_eq!(protocol.revisions.len(), 3);
        assert!(protocol.markdown.contains("## Purpose"));
    }

    #[test]
    fn staged_or_renamed_output_is_never_presented_as_a_revision_after_restart() {
        for after_rename in [false, true] {
            let fixture = Fixture::source_ready();
            let (job, _) = queue_transcription(&fixture.root, &fixture.meeting_id, false).unwrap();
            let repository = WorkspaceRepository::open(&fixture.root).unwrap();
            repository
                .connection
                .execute(
                    "UPDATE jobs SET state = 'running', stage = 'output_staged',
                            result_checksum = 'synthetic', result_byte_count = 9 WHERE id = ?1",
                    [&job.id],
                )
                .unwrap();
            drop(repository);
            let staged = staged_path(&fixture.root, &job, "json");
            fs::create_dir_all(staged.parent().unwrap()).unwrap();
            fs::write(&staged, b"unfinished").unwrap();
            if after_rename {
                let final_path = fixture.root.join(&job.final_relative_path);
                fs::create_dir_all(final_path.parent().unwrap()).unwrap();
                fs::rename(&staged, &final_path).unwrap();
            }

            let recovered = reconcile(&fixture.root).unwrap();
            assert_eq!(
                recovered.meetings[0].lifecycle,
                MeetingLifecycle::SourceReady
            );
            assert!(recovered.transcripts.is_empty());
            assert_eq!(recovered.jobs[0].state, JobState::Interrupted);
            assert!(!staged.exists());
            assert!(!fixture.root.join(&job.final_relative_path).exists());
        }
    }

    #[test]
    fn interrupted_autosave_restores_the_database_acknowledged_working_file() {
        let fixture = Fixture::source_ready();
        fixture.transcribe();
        let repository = WorkspaceRepository::open(&fixture.root).unwrap();
        let (path, checksum): (String, String) = repository
            .connection
            .query_row(
                "SELECT artifact_path, checksum FROM transcript_working WHERE meeting_id = ?1",
                [&fixture.meeting_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let working = fixture.root.join(&path);
        let acknowledged = fs::read(&working).unwrap();
        assert_eq!(checksum_bytes(&acknowledged), checksum);
        fs::rename(&working, backup_path(&working)).unwrap();
        fs::write(&working, b"new bytes not acknowledged by SQLite").unwrap();
        drop(repository);

        let recovered = reconcile(&fixture.root).unwrap();
        assert_eq!(recovered.transcripts[&fixture.meeting_id].segments.len(), 6);
        assert_eq!(fs::read(working).unwrap(), acknowledged);
    }

    #[test]
    fn workspace_location_reopens_the_same_meeting_and_stage() {
        let fixture = Fixture::source_ready();
        fixture.transcribe();
        let repository = WorkspaceRepository::open(&fixture.root).unwrap();
        repository
            .save_workspace_location(&fixture.meeting_id, "transcript")
            .unwrap();
        drop(repository);
        let reopened = WorkspaceRepository::open(&fixture.root)
            .unwrap()
            .workspace_snapshot()
            .unwrap();
        assert_eq!(
            reopened.active_meeting_id.as_deref(),
            Some(&*fixture.meeting_id)
        );
        assert_eq!(reopened.active_route.as_deref(), Some("transcript"));
    }

    #[test]
    fn fake_adapters_are_deterministic_and_obey_failure_and_cancellation_contracts() {
        let fixture = Fixture::source_ready();
        let (job, _) = queue_transcription(&fixture.root, &fixture.meeting_id, false).unwrap();
        let adapter = DeterministicFakeAdapter {
            fail_requested: false,
        };
        let request = || TranscriptionRequest {
            job: &job,
            language: "English",
            verified_source_checksum: "12345678abcdef",
        };
        let mut stages = Vec::new();
        let first = adapter
            .transcribe(request(), &AtomicBool::new(false), &mut |value, stage| {
                stages.push((value, stage));
                Ok(())
            })
            .unwrap();
        let second = adapter
            .transcribe(request(), &AtomicBool::new(false), &mut |_, _| Ok(()))
            .unwrap();
        assert_eq!(first.segments, second.segments);
        assert_eq!(stages.len(), 2);

        let cancelled = AtomicBool::new(true);
        assert!(matches!(
            adapter.transcribe(request(), &cancelled, &mut |_, _| Ok(())),
            Err(ProcessingError::Cancelled)
        ));
        let failing = DeterministicFakeAdapter {
            fail_requested: true,
        };
        assert!(matches!(
            failing.transcribe(request(), &AtomicBool::new(false), &mut |_, _| Ok(())),
            Err(ProcessingError::InjectedFailure)
        ));
    }

    #[test]
    fn whisper_json_maps_segments_without_diarisation() {
        let artifact = parse_whisper_json(
            r#"{"transcription":[{"offsets":{"from":0,"to":1200},"text":" First point "},{"offsets":{"from":1300,"to":2200},"text":"Second point"}]}"#,
            "meeting-1", "revision-1", "English", "abcdef0123456789",
        ).unwrap();
        assert_eq!(artifact.segments.len(), 2);
        assert_eq!(artifact.segments[0].start_ms, 0);
        assert_eq!(artifact.segments[0].speaker, "Speaker 1");
        assert_eq!(artifact.segments[1].text, "Second point");
    }

    #[test]
    fn lossy_utf8_decoding_keeps_structurally_valid_transcript_json_usable() {
        let bytes = b"{\"transcription\":[{\"offsets\":{\"from\":0,\"to\":1200},\"text\":\"Guten \xFFTag\"}]}";
        let json = String::from_utf8_lossy(bytes);
        let artifact = parse_whisper_json(
            &json,
            "meeting-1",
            "revision-1",
            "German",
            "abcdef0123456789",
        )
        .unwrap();
        assert_eq!(artifact.segments[0].text, "Guten �Tag");
    }

    #[test]
    fn transcription_language_mapping_handles_names_and_codes() {
        assert_eq!(transcription_language_code("English"), "en");
        assert_eq!(transcription_language_code("de"), "de");
        // Previously fell back to detection; named languages are no longer a narrow set.
        assert_eq!(transcription_language_code(" Français "), "fr");
        assert_eq!(transcription_language_code("unknown language"), "auto");
    }

    #[test]
    fn language_resolution_special_cases_nothing() {
        // Named languages are a convenience, not the supported set.
        assert_eq!(transcription_language_code("German"), "de");
        assert_eq!(transcription_language_code("Nederlands"), "nl");
        // Any ISO 639-1 code passes through, including ones with no alias.
        assert_eq!(transcription_language_code("sv"), "sv");
        assert_eq!(transcription_language_code("KO"), "ko");
        // Unknown input detects rather than guessing or failing.
        assert_eq!(transcription_language_code("Schwyzerdütsch"), "auto");
        assert_eq!(transcription_language_code(""), "auto");
    }

    #[test]
    fn real_transcription_metadata_snapshots_runtime_and_model_provenance() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        // The model is resolved from the selected preset, not a user path. Place a
        // size-matching model for "fast" (tiny) in managed storage. set_len makes it
        // sparse, so the registry-sized file exists without writing 77 MB.
        let model_dir = root.join("models");
        fs::create_dir_all(&model_dir).unwrap();
        let model = model_dir.join("ggml-tiny.bin");
        let file = fs::File::create(&model).unwrap();
        file.set_len(77_691_713).unwrap();
        drop(file);
        // Cargo's own binary, which is the one program guaranteed to be on any
        // machine running this test — cargo is what started it, and it sets its
        // own absolute path in the environment.
        //
        // Three things are needed and each ruled out an earlier attempt. The path
        // must be absolute and exist, which is all `validate_config` asks. It must
        // *run*, because the metadata reads a version by executing it, so a file
        // the test creates is not enough. And it must exit zero, because a version
        // that exits non-zero is discarded — which is what `where.exe --version`
        // does, and why the second attempt failed on Windows as well.
        //
        // `/bin/echo` worked here for the same reasons and only ever by luck of
        // the platform this was written on.
        let executable = std::path::PathBuf::from(
            std::env::var("CARGO").expect("cargo sets its own path for a test it runs"),
        );
        let repository = WorkspaceRepository::open(root).unwrap();
        repository
            .write_setting(
                "transcription.whisperExecutable",
                &executable.to_string_lossy(),
            )
            .unwrap();
        repository
            .write_setting("transcription.preset", "fast")
            .unwrap();

        let (_, runtime_version, model_digest, settings_json, runtime_config_json) =
            transcription_metadata(&repository, "English", false).unwrap();
        let config: runtime::ResolvedTranscriptionConfig =
            serde_json::from_str(&runtime_config_json.unwrap()).unwrap();
        let provenance = runtime::model_provenance(&model).unwrap();

        assert_eq!(config.model_path, model);
        assert_eq!(runtime_version, config.runtime_version);
        assert_eq!(model_digest, provenance.digest);
        assert_eq!(config.model_byte_count, provenance.byte_count);
        assert_eq!(config.language_code, "en");
        assert!(settings_json.contains("\"languageCode\":\"en\""));
    }

    #[test]
    fn model_provenance_cache_reuses_and_invalidates_by_file_identity() {
        let temporary = tempdir().unwrap();
        let model = temporary.path().join("model.ggml");
        fs::write(&model, b"synthetic model bytes").unwrap();
        let repository = WorkspaceRepository::open(temporary.path()).unwrap();

        let first = cached_model_provenance(&repository, &model).unwrap();
        let second = cached_model_provenance(&repository, &model).unwrap();
        assert_eq!(first.digest, second.digest);
        assert_eq!(first.byte_count, second.byte_count);
        let cache_rows: i64 = repository
            .connection
            .query_row("SELECT COUNT(*) FROM model_provenance_cache", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(cache_rows, 1);

        thread::sleep(Duration::from_millis(2));
        fs::write(&model, b"changed model bytes with a new size").unwrap();
        let changed = cached_model_provenance(&repository, &model).unwrap();
        assert_ne!(first.digest, changed.digest);
        assert_ne!(first.byte_count, changed.byte_count);
    }

    #[test]
    fn normalized_cache_requires_matching_bytes_and_metadata() {
        let temporary = tempdir().unwrap();
        let relative = "working/normalized/synthetic.wav";
        let path = temporary.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bytes = b"synthetic normalized audio";
        fs::write(&path, bytes).unwrap();
        let checksum = checksum_bytes(bytes);
        let record = NormalizedCacheRecord {
            source_checksum: "source-sha".to_string(),
            normalized_path: relative.to_string(),
            normalized_checksum: checksum,
            byte_count: bytes.len() as i64,
            runtime_version: "ffmpeg 8".to_string(),
            settings_json: "{\"sampleRate\":16000}".to_string(),
        };
        let cancellation = AtomicBool::new(false);

        assert!(
            normalized_cache_matches(
                temporary.path(),
                &record,
                "source-sha",
                relative,
                "ffmpeg 8",
                "{\"sampleRate\":16000}",
                &cancellation,
            )
            .unwrap()
        );

        fs::write(&path, b"changed normalized audio").unwrap();
        assert!(
            !normalized_cache_matches(
                temporary.path(),
                &record,
                "source-sha",
                relative,
                "ffmpeg 8",
                "{\"sampleRate\":16000}",
                &cancellation,
            )
            .unwrap()
        );
    }
}

#[cfg(test)]
mod choosing_a_generation_runtime {
    use super::*;

    /// A job queued before LocaLog brought its own runtime is an Ollama job, and
    /// must still read as one. Defaulting is right here and wrong for the document
    /// notes above it: an absent runtime genuinely was Ollama, where absent notes
    /// were never empty ones.
    #[test]
    fn a_config_without_a_runtime_reads_as_ollama() {
        let older = serde_json::json!({
            "document_notes": provider::DocumentNotes::default(),
            "model": "qwen3.5:4b",
            "model_digest": "sha256:x",
            "runtime_version": "0.30.10",
            "meeting_language": "German",
            "style": {
                "id": "style-formal",
                "revision": "1",
                "density": "comprehensive",
                "instructions": [],
                "expectations": [],
            },
            "vocabulary_revision": "1",
            "vocabulary": [],
            "seed": 42,
            "temperature_milli": 100,
            "context_tokens": 16384,
            "maximum_output_tokens": 2048,
        });
        let config: QueuedGenerationConfig =
            serde_json::from_value(older).expect("an older config still reads");
        assert_eq!(config.runtime, GenerationRuntime::Ollama);
    }

    /// The runtime travels with the job. A protocol's record of how it was made is
    /// part of what makes it a record, so removing a model after queueing must not
    /// quietly change the engine a queued job runs on.
    #[test]
    fn the_runtime_survives_the_round_trip() {
        for runtime in [GenerationRuntime::Ollama, GenerationRuntime::Bundled] {
            let written = serde_json::to_string(&runtime).expect("serialises");
            let read: GenerationRuntime = serde_json::from_str(&written).expect("reads back");
            assert_eq!(read, runtime);
        }
        assert_eq!(
            serde_json::to_string(&GenerationRuntime::Bundled).unwrap(),
            "\"bundled\""
        );
    }
}

#[cfg(test)]
mod remote_context_sizing {
    use super::{host_is_loopback, remote_context};

    #[test]
    fn a_server_that_reports_nothing_gets_the_cloud_class_window() {
        assert_eq!(remote_context(None), 65_536);
    }

    #[test]
    fn a_reported_width_is_believed_up_to_the_cap() {
        assert_eq!(remote_context(Some(32_768)), 32_768);
        assert_eq!(remote_context(Some(131_072)), 131_072);
        assert_eq!(remote_context(Some(1_000_000)), 131_072);
    }

    #[test]
    fn only_plain_loopback_names_count_as_this_machine() {
        assert!(host_is_loopback("http://localhost:11434"));
        assert!(host_is_loopback("http://127.0.0.1:11434"));
        assert!(host_is_loopback("https://localhost/api/beta/openai"));
        assert!(!host_is_loopback(
            "https://tenant.example.com/api/beta/openai"
        ));
        assert!(!host_is_loopback("http://192.168.1.20:11434"));
        assert!(!host_is_loopback(""));
    }
}
