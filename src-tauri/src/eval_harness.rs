//! Manual evaluation harness.
//!
//! Runs a real transcript through the protocol generator against a live provider
//! and writes the result outside the repository. It is ignored by default because
//! it needs a running Ollama, takes minutes, and depends on material that is never
//! committed.
//!
//! ```text
//! LOCALOG_EVAL_TRANSCRIPT=... LOCALOG_EVAL_MODEL=... LOCALOG_EVAL_OUT=... \
//!   cargo test --lib -- --ignored --nocapture generates_a_protocol
//! ```

use crate::provider::*;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// The provider this harness talks to: loopback by default, or the machine named
/// by LOCALOG_PROVIDER_ENDPOINT when the provider runs on another machine. The
/// whole-pipeline harness in
/// e2e_harness.rs still runs against local Ollama, because that path is owned by
/// processing.rs and stays inside the product's loopback-only boundary.
fn harness_provider() -> OllamaProvider {
    match std::env::var("LOCALOG_PROVIDER_ENDPOINT") {
        Ok(url) if !url.trim().is_empty() => {
            let url = url.trim().to_string();
            // A hosted endpoint needs its API key from the OS credential store;
            // LOCALOG_PROVIDER_KEY_SERVICE/ACCOUNT override which item is read.
            let key = crate::credentials::load_for_harness(&url);
            let format = std::env::var("LOCALOG_PROVIDER_FORMAT")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            let provider = match format.as_deref() {
                Some("openai") => OllamaProvider::openai_at(url.clone()),
                Some("anthropic") => OllamaProvider::anthropic_at(url.clone()),
                Some(_) => OllamaProvider::at_url(url.clone()),
                // No format given: probe the endpoint, same as Settings does.
                None => match OllamaProvider::detect_format_with_token(&url, key.as_deref()) {
                    Ok("openai") => OllamaProvider::openai_at(url.clone()),
                    Ok("anthropic") => OllamaProvider::anthropic_at(url.clone()),
                    _ => OllamaProvider::at_url(url.clone()),
                },
            };
            provider.with_bearer_token(key)
        }
        _ => OllamaProvider::loopback(),
    }
}

/// Does the model follow the style it was given?
///
/// Asked because three runs of `qwen3.5:4b` produced no table of next steps, which
/// the formal style demands explicitly and twice, and one of them produced no
/// headings at all. That is a worse failure than any misattributed sentence, and it
/// has one cheap question underneath it: is the model too small, or is the prompt
/// wrong? A larger model producing the table answers "use a better model"; every
/// model failing the same way answers "the instructions do not work".
///
/// Counts structure rather than reading the prose, because the instructions being
/// tested are structural: numbered sections with headings, and a closing table with
/// two columns.
///
/// ```text
/// LOCALOG_ADHERENCE_TRANSCRIPT=<transcript json> \
/// LOCALOG_ADHERENCE_OUT=<a directory outside the repository> \
/// LOCALOG_ADHERENCE_MODELS=qwen3.5:4b,granite4.1:8b,gemma4:12b \
///   cargo test --lib -- --ignored --nocapture does_the_model_follow_the_style
/// ```
#[test]
#[ignore = "requires a real transcript and a running Ollama"]
fn does_the_model_follow_the_style() {
    let transcript_path = std::env::var("LOCALOG_ADHERENCE_TRANSCRIPT").expect("a transcript");
    let out = std::path::PathBuf::from(std::env::var("LOCALOG_ADHERENCE_OUT").expect("a folder"));
    let language = std::env::var("LOCALOG_EVAL_LANGUAGE").unwrap_or("German".into());
    let wanted: Vec<String> = std::env::var("LOCALOG_ADHERENCE_MODELS")
        .unwrap_or("qwen3.5:4b".into())
        .split(',')
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    std::fs::create_dir_all(&out).expect("an output folder");

    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&transcript_path).expect("readable"))
            .expect("json");
    let segments: Vec<crate::domain::TranscriptSegment> =
        serde_json::from_value(value["segments"].clone()).expect("segments");
    let transcript: Vec<GenerationSegment> = segments.iter().map(GenerationSegment::from).collect();
    let stated = crate::facts::quantities(&segments);

    let provider = harness_provider();
    let runtime_version = provider.version().expect("ollama must be running");
    let installed = provider.installed_models().unwrap();

    println!(
        "{:>16} {:>5} {:>8} {:>6} {:>9} {:>9} {:>9} {:>9} {:>9} {:>7} {:>8} {:>13}",
        "model",
        "seed",
        "seconds",
        "calls",
        "sent kch",
        "answ kch",
        "think kch",
        "in model",
        "headings",
        "tables",
        "bullets",
        "figures kept"
    );
    let mut summary = String::from(
        "| model | seed | seconds | characters | headings | tables | figures kept |\n\
         | --- | ---: | ---: | ---: | ---: | ---: | ---: |\n",
    );
    // Every model is run at each seed, and the table says which one each row is.
    //
    // It used to run once, at whichever seed the environment held, and overwrite
    // adherence.md — so the rule this project learned at the cost of four withdrawn
    // claims ("three seeds before any comparison is written down") could not be
    // followed with the tool provided, and the single row it produced looked as
    // authoritative as any other. Figures kept range 23 to 31 across seeds at a
    // fixed setting, which is wider than any difference ever measured between
    // settings.
    let seeds: Vec<u64> = std::env::var("LOCALOG_ADHERENCE_SEEDS")
        .map(|value| {
            value
                .split(',')
                .filter_map(|each| each.trim().parse().ok())
                .collect()
        })
        .unwrap_or_else(|_| vec![7, 8, 9]);
    let mut kept_by_model: std::collections::BTreeMap<String, Vec<usize>> =
        std::collections::BTreeMap::new();

    for (name, seed) in wanted
        .iter()
        .flat_map(|name| seeds.iter().map(move |seed| (name, *seed)))
    {
        let Some(model) = installed.iter().find(|candidate| candidate.name == *name) else {
            println!("{name:>16}  not installed, skipped");
            continue;
        };
        let request = GenerationRequest {
            document_notes: crate::provider::DocumentNotes::english_for_harnesses(),
            model: model.name.clone(),
            model_digest: model.digest.clone(),
            runtime_version: runtime_version.clone(),
            meeting_language: language.clone(),
            style: formal_minutes_style(),
            vocabulary_revision: "adherence".into(),
            vocabulary: Vec::new(),
            transcript: transcript.clone(),
            seed,
            temperature_milli: 200,
            context_tokens: std::env::var("LOCALOG_EVAL_CONTEXT")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(40_960),
            maximum_output_tokens: std::env::var("LOCALOG_EVAL_OUTPUT")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(8_192),
        };
        // What this model cost, as a difference: one provider serves every model in
        // the list, so its counters run on across the whole table.
        let before = provider.spend();
        let started = Instant::now();
        let markdown =
            match provider.generate(&request, &AtomicBool::new(false), &mut |_, _| Ok(())) {
                Ok(markdown) => markdown,
                Err(error) => {
                    println!("{name:>16}  failed: {error:?}");
                    continue;
                }
            };
        let seconds = started.elapsed().as_secs();
        let after = provider.spend();
        // Round trips, not wall-clock. Eighteen minutes across four calls and
        // eighteen across forty are different problems, and the clock cannot tell
        // them apart: retries are the part that shows up nowhere else.
        let calls = after.calls.saturating_sub(before.calls);
        let sent_kch = after.prompt_chars.saturating_sub(before.prompt_chars) / 1_000;
        let in_model = after.model_millis.saturating_sub(before.model_millis) / 1_000;
        // What the model wrote across every attempt, against what survived into the
        // protocol. Much larger means answers were produced and thrown away.
        let answered_kch = after.answer_chars.saturating_sub(before.answer_chars) / 1_000;
        // Reasoning overhead made visible: a model that thinks before it answers
        // spends its budget twice, and an answer that never began reads here as
        // think-kch with an answer of zero.
        let reasoning_kch = after.reasoning_chars.saturating_sub(before.reasoning_chars) / 1_000;

        let lines: Vec<&str> = markdown.lines().collect();
        let headings = lines
            .iter()
            .filter(|line| line.trim_start().starts_with('#'))
            .count();
        let rows: Vec<&&str> = lines
            .iter()
            .filter(|line| line.trim_start().starts_with('|'))
            .collect();
        let dividers = rows
            .iter()
            .filter(|line| {
                line.trim()
                    .chars()
                    .all(|c| matches!(c, '|' | '-' | ':' | ' '))
            })
            .count();
        let bullets = lines
            .iter()
            .filter(|line| {
                let trimmed = line.trim_start();
                trimmed.starts_with("- ") || trimmed.starts_with("* ")
            })
            .count();
        let kept = stated
            .iter()
            .filter(|fact| crate::facts::is_accounted_for(fact, &markdown))
            .count();
        let safe = name.replace([':', '/', '.'], "-");
        std::fs::write(
            out.join(format!("protocol-{safe}-seed{seed}.md")),
            &markdown,
        )
        .expect("written");
        println!(
            "{name:>16} {seed:>5} {seconds:>8} {calls:>6} {sent_kch:>9} {answered_kch:>9} \
             {reasoning_kch:>9} {in_model:>9} {headings:>9} {dividers:>7} {bullets:>8} {:>13}",
            format!("{kept}/{}", stated.len()),
        );
        summary.push_str(&format!(
            "| {name} | {seed} | {seconds} | {} | {headings} | {dividers} | {kept}/{} |\n",
            markdown.len(),
            stated.len()
        ));
        kept_by_model.entry(name.clone()).or_default().push(kept);
    }

    // The spread, beside every figure, so that a number cannot be read without the
    // sample it came from. A range wider than the difference between two models is
    // the answer "these are not distinguishable at this many runs", and it is the
    // answer this project has drawn wrongly four times.
    summary.push_str("\n| model | runs | figures kept, lowest to highest | range |\n");
    summary.push_str("| --- | ---: | --- | ---: |\n");
    println!(
        "\n{:>16} {:>6} {:>26} {:>7}",
        "model", "runs", "figures kept", "range"
    );
    for (name, mut figures) in kept_by_model {
        figures.sort_unstable();
        let low = figures.first().copied().unwrap_or(0);
        let high = figures.last().copied().unwrap_or(0);
        let listed = figures
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "{name:>16} {:>6} {listed:>26} {:>7}",
            figures.len(),
            high - low
        );
        summary.push_str(&format!(
            "| {name} | {} | {listed} | {} |\n",
            figures.len(),
            high - low
        ));
    }

    std::fs::write(out.join("adherence.md"), &summary).expect("written");
    println!("\ndrafts written to {}", out.display());
}

/// Does attributing speech to speakers make the protocol better?
///
/// The question underneath every hour spent on speaker separation, and it has never
/// been asked. If the answer is no, the whole capability is optional rather than
/// core and a great deal of work is not worth doing.
///
/// Three protocols from one meeting, one model, one style, differing only in the
/// speaker labels the generator is given:
///
/// - **none** — every segment is `Speaker 1`, which is what the product does today
///   when nobody asks for separation;
/// - **grouped** — the labels the embedding pass produces, read from the vectors
///   the sidecar wrote;
/// - **scattered** — the labels a diarisation run without a speaker count produced
///   on this same meeting: fifty-four of them. Included deliberately, because
///   "bad labels are worse than none" is a different and more useful finding than
///   "good labels help".
///
/// ```text
/// LOCALOG_ATTRIBUTION_TRANSCRIPT=<committed transcript json> \
/// LOCALOG_ATTRIBUTION_VECTORS=<vectors.bin from the embedding sidecar> \
/// LOCALOG_ATTRIBUTION_OUT=<a directory outside the repository> \
/// LOCALOG_EVAL_MODEL=qwen3.5:4b \
///   cargo test --lib -- --ignored --nocapture does_attribution_improve_the_protocol
/// ```
///
/// The drafts are written where they are asked for and never into the repository:
/// they are the contents of somebody's meeting.
#[test]
#[ignore = "requires a real transcript, its embeddings and a running Ollama"]
fn does_attribution_improve_the_protocol() {
    let transcript_path = std::env::var("LOCALOG_ATTRIBUTION_TRANSCRIPT").expect("a transcript");
    let vectors_path = std::env::var("LOCALOG_ATTRIBUTION_VECTORS").expect("embeddings");
    let out = std::path::PathBuf::from(std::env::var("LOCALOG_ATTRIBUTION_OUT").expect("a folder"));
    let model_name = std::env::var("LOCALOG_EVAL_MODEL").unwrap_or("qwen3.5:4b".into());
    let language = std::env::var("LOCALOG_EVAL_LANGUAGE").unwrap_or("German".into());
    std::fs::create_dir_all(&out).expect("an output folder");

    let document: crate::domain::TranscriptDocument =
        serde_json::from_str(&std::fs::read_to_string(&transcript_path).expect("readable"))
            .or_else(|_| {
                // A committed artifact carries the durable fields only.
                let value: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(&transcript_path).unwrap())
                        .unwrap();
                serde_json::from_value::<Vec<crate::domain::TranscriptSegment>>(
                    value["segments"].clone(),
                )
                .map(|segments| crate::domain::TranscriptDocument {
                    schema_version: 1,
                    meeting_id: String::new(),
                    revision_id: String::new(),
                    language: language.clone(),
                    speaker_resolution: crate::domain::SpeakerResolution::Unknown,
                    separate_speakers: false,
                    expected_speakers: None,
                    segments,
                    base_revision_id: String::new(),
                    is_dirty: false,
                    save_state: String::new(),
                    saved_at_ms: 0,
                })
            })
            .expect("a transcript document");
    let segments = document.segments;

    // The grouping the embedding pass gives, at whatever count it estimates.
    let (owners, vectors) =
        crate::clustering::read_vectors(std::path::Path::new(&vectors_path)).expect("embeddings");
    let merged = crate::clustering::merge(&vectors);
    let estimated = merged.voices_above(crate::clustering::SAME_VOICE_FLOOR);
    let voices = merged.voices(estimated);
    let mut grouped: Vec<String> = vec!["Speaker 1".into(); segments.len()];
    for (segment, voice) in owners.iter().zip(voices) {
        if let Some(slot) = grouped.get_mut(*segment as usize) {
            *slot = format!("Speaker {}", voice + 1);
        }
    }
    println!("the embedding pass estimates {estimated} voices");

    let build = |speakers: &dyn Fn(usize) -> String| -> Vec<GenerationSegment> {
        segments
            .iter()
            .enumerate()
            .map(|(index, segment)| GenerationSegment {
                start_ms: segment.start_ms,
                speaker: speakers(index),
                text: segment.text.clone(),
            })
            .collect()
    };
    let runs: Vec<(&str, Vec<GenerationSegment>)> = vec![
        ("none", build(&|_| "Speaker 1".to_string())),
        ("grouped", build(&|index| grouped[index].clone())),
        ("scattered", build(&|index| segments[index].speaker.clone())),
    ];

    let provider = harness_provider();
    let runtime_version = provider.version().expect("ollama must be running");
    let model = provider
        .installed_models()
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.name == model_name)
        .expect("the requested model is not installed");

    let stated = crate::facts::quantities(&segments);
    let spoken: usize = segments.iter().map(|segment| segment.text.len()).sum();
    println!(
        "{} segments, {} quantities stated\n",
        segments.len(),
        stated.len()
    );

    let mut summary = String::from(
        "| labels | distinct | seconds | characters | figures kept | invented | unowned tasks |\n\
         | --- | ---: | ---: | ---: | ---: | ---: | ---: |\n",
    );
    for (name, transcript) in runs {
        let distinct = {
            let mut seen: Vec<&str> = Vec::new();
            for segment in &transcript {
                if !seen.contains(&segment.speaker.as_str()) {
                    seen.push(&segment.speaker);
                }
            }
            seen.len()
        };
        let request = GenerationRequest {
            document_notes: crate::provider::DocumentNotes::english_for_harnesses(),
            model: model.name.clone(),
            model_digest: model.digest.clone(),
            runtime_version: runtime_version.clone(),
            meeting_language: language.clone(),
            style: formal_minutes_style(),
            vocabulary_revision: "attribution".into(),
            vocabulary: Vec::new(),
            transcript,
            // Fixed, so the only thing differing between runs is the labels.
            seed: 7,
            temperature_milli: 200,
            context_tokens: std::env::var("LOCALOG_EVAL_CONTEXT")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(40_960),
            maximum_output_tokens: std::env::var("LOCALOG_EVAL_OUTPUT")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(8_192),
        };
        let started = Instant::now();
        let markdown = provider
            .generate(&request, &AtomicBool::new(false), &mut |_, _| Ok(()))
            .unwrap_or_else(|error| panic!("generation with {name} labels failed: {error:?}"));
        let seconds = started.elapsed().as_secs();

        let kept = stated
            .iter()
            .filter(|fact| crate::facts::is_accounted_for(fact, &markdown))
            .count();
        let invented = crate::facts::invented(&segments, &markdown);
        let unowned = crate::facts::unowned_tasks(&markdown);
        std::fs::write(out.join(format!("protocol-{name}.md")), &markdown).expect("written");
        println!(
            "{name:>10}: {distinct:>3} labels, {seconds:>4}s, {:>6} chars, {kept}/{} figures, {} invented, {} unowned",
            markdown.len(),
            stated.len(),
            invented.len(),
            unowned.len(),
        );
        summary.push_str(&format!(
            "| {name} | {distinct} | {seconds} | {} | {kept}/{} | {} | {} |\n",
            markdown.len(),
            stated.len(),
            invented.len(),
            unowned.len()
        ));
    }
    println!("\n{spoken} characters spoken\n\n{summary}");
    std::fs::write(out.join("summary.md"), &summary).expect("written");
    println!("drafts written to {}", out.display());
}

/// Ignored by default: needs a running Ollama and a real transcript, and writes
/// its result outside the repository. Run with
/// `LOCALOG_EVAL_TRANSCRIPT=... LOCALOG_EVAL_MODEL=... LOCALOG_EVAL_OUT=... \
///  cargo test --lib -- --ignored --nocapture generates_a_protocol`
#[test]
#[ignore]
fn generates_a_protocol_from_a_real_transcript() {
    let transcript_path = std::env::var("LOCALOG_EVAL_TRANSCRIPT").unwrap();
    let model_name = std::env::var("LOCALOG_EVAL_MODEL").unwrap();
    let out_path = std::env::var("LOCALOG_EVAL_OUT").unwrap();
    let language = std::env::var("LOCALOG_EVAL_LANGUAGE").unwrap_or_else(|_| "German".to_string());

    let raw = std::fs::read_to_string(&transcript_path).unwrap();
    let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let rows = value
        .get("transcription")
        .and_then(serde_json::Value::as_array)
        .expect("whisper transcription array");
    let transcript: Vec<GenerationSegment> = rows
        .iter()
        .filter_map(|row| {
            let text = row.get("text")?.as_str()?.trim().to_string();
            if text.is_empty() {
                return None;
            }
            Some(GenerationSegment {
                start_ms: row
                    .get("offsets")
                    .and_then(|o| o.get("from"))
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
                speaker: "Speaker 1".to_string(),
                text,
            })
        })
        .collect();
    assert!(!transcript.is_empty(), "transcript had no usable segments");

    let provider = harness_provider();
    let runtime_version = provider.version().expect("ollama must be running");
    let model = provider
        .installed_models()
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.name == model_name)
        .expect("requested model is not installed");

    let request = GenerationRequest {
        document_notes: crate::provider::DocumentNotes::english_for_harnesses(),
        model: model.name.clone(),
        model_digest: model.digest.clone(),
        runtime_version,
        meeting_language: language,
        style: formal_minutes_style(),
        vocabulary_revision: "eval".into(),
        vocabulary: Vec::new(),
        transcript,
        seed: 7,
        temperature_milli: 200,
        context_tokens: std::env::var("LOCALOG_EVAL_CONTEXT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(8192),
        maximum_output_tokens: std::env::var("LOCALOG_EVAL_OUTPUT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(4096),
    };
    println!("segments={}", request.transcript.len());

    let started = Instant::now();
    let cancelled = AtomicBool::new(false);
    // A stage may now be built at the moment it is reported, so it is kept by value.
    let mut last_stage = String::new();
    let markdown = provider
        .generate(&request, &cancelled, &mut |percent, stage| {
            if stage != last_stage {
                println!("  {percent}% {stage} ({:?})", started.elapsed());
                last_stage = stage.to_string();
            }
            Ok(())
        })
        .expect("generation must succeed");
    println!(
        "generated {} chars in {:?}",
        markdown.len(),
        started.elapsed()
    );
    std::fs::write(&out_path, &markdown).unwrap();
}

/// Derived from a real professional protocol: topic-structured, explicit about
/// what was not decided, and ending in an owner-attributed action table.
/// The shipped formal-minutes instructions, so a sizing probe measures the real
/// overhead rather than a guess at it.
pub(crate) fn formal_minutes_instructions() -> Vec<String> {
    formal_minutes_style().instructions
}

/// The style this harness measures must be the style the application ships.
///
/// It is written out twice — once as SQL a migration runs into every workspace, once
/// by hand here — and until 29 August 2026 nothing compared them. Byte-identical is
/// not a property that survives an edit: change the shipped style and every
/// measurement in `docs/` silently becomes a measurement of a style nobody has.
///
/// Compared against a **real workspace** rather than against the migration's text, so
/// what is checked is what actually reaches the model after every migration has run,
/// including the one that took the fidelity rules out of every style.
///
/// Not `#[ignore]`d, unlike everything else in this file: it needs no recording, no
/// runtime and no model, and a guard that only runs when somebody remembers to ask
/// for it is not a guard.
#[test]
fn the_style_this_harness_measures_is_the_style_that_ships() {
    let temporary = tempfile::tempdir().unwrap();
    let repository = crate::storage::WorkspaceRepository::open(temporary.path()).unwrap();
    let shipped = repository.protocol_inputs_style("style-formal");
    let measured = formal_minutes_style();

    assert_eq!(
        measured.instructions, shipped.instructions,
        "the style this harness measures has drifted from the one every workspace gets"
    );
    assert_eq!(measured.revision, shipped.revision);
    assert_eq!(measured.density, shipped.density);
    assert_eq!(measured.expectations, shipped.expectations);

    // And the fault the drift was hiding: the fidelity rules belong to the code, and
    // `with_density` appends them to whatever the style carries. A style holding them
    // as well sends each of them to the model twice.
    for rule in crate::provider::FIDELITY_RULES {
        assert!(
            !measured.instructions.iter().any(|line| line == rule),
            "a fidelity rule is in the style as well as in the code, so it is sent twice: {rule}"
        );
    }
}

/// The shipped formal style, read from a workspace rather than written out here.
///
/// It was hand-typed until 29 August 2026, and the guard above found that the copy
/// had drifted badly: **fourteen instructions here against six that ship**. The eight
/// extra were the seven fidelity rules and the length instruction, all of which had
/// been moved out of the style and into the code — where `with_density` appends them
/// to whatever the style carries.
///
/// So the harness was sending them twice. Every measurement in `docs/` was produced
/// with about eight instructions duplicated in the prompt, against an application
/// that sends each of them once.
///
/// Reading the workspace removes both faults at once and neither can come back: the
/// style cannot drift from the shipped one because it *is* the shipped one, and the
/// fidelity rules cannot be duplicated because they are not in it.
fn formal_minutes_style() -> GenerationStyle {
    let temporary = tempfile::tempdir().expect("a workspace to read the shipped style from");
    let repository =
        crate::storage::WorkspaceRepository::open(temporary.path()).expect("a fresh workspace");
    let shipped = repository.protocol_inputs_style("style-formal");
    GenerationStyle {
        id: shipped.id,
        revision: shipped.revision,
        density: shipped.density,
        instructions: shipped.instructions,
        expectations: shipped.expectations,
    }
}

/// Run the transcript corrections over a real transcript and report what they change.
///
/// The claim this checks was first measured in a throwaway script, which is not the
/// same as measuring the code that would ship. Building it already found one thing the
/// script had hidden: German lower-cases the interior of a compound, so a stem
/// correction is two rules rather than one, and the script had listed both by hand
/// without anybody noticing.
///
///   LOCALOG_CORRECTIONS_TRANSCRIPT=… \
///   LOCALOG_CORRECTIONS="Klaster=Cluster,Hoai=HOAI" \
///     cargo test --lib -- --ignored --nocapture what_the_corrections_change
#[test]
#[ignore = "requires a real transcript"]
fn what_the_corrections_change() {
    let path = std::env::var("LOCALOG_CORRECTIONS_TRANSCRIPT").expect("a transcript");
    let pairs = std::env::var("LOCALOG_CORRECTIONS").expect("wrong=right pairs, comma separated");
    let corrections: Vec<crate::corrections::Correction> = pairs
        .split(',')
        .filter_map(|pair| pair.split_once('='))
        .map(|(wrong, right)| crate::corrections::Correction {
            wrong: wrong.trim().to_string(),
            right: right.trim().to_string(),
        })
        .collect();

    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("readable")).expect("json");
    let mut segments: Vec<crate::domain::TranscriptSegment> =
        serde_json::from_value(value["segments"].clone()).expect("segments");

    let found = crate::corrections::preview(&segments, &corrections);
    println!("{} places would change:", found.len());
    for shown in found.iter().take(8) {
        println!(
            "  {:>7} ms  {}",
            shown.start_ms,
            shown.context.replace('\n', " ")
        );
    }
    if found.len() > 8 {
        println!("  … and {} more", found.len() - 8);
    }

    let counts = crate::corrections::apply(&mut segments, &corrections);
    println!("\n{:<24}occurrences", "correction");
    for (correction, count) in corrections.iter().zip(&counts) {
        println!(
            "{:<24}{count}",
            format!("{} -> {}", correction.wrong, correction.right)
        );
    }
    println!("\ntotal: {}", counts.iter().sum::<usize>());
    assert_eq!(
        found.len(),
        counts.iter().sum::<usize>(),
        "every place offered for review must be a place that changes"
    );
}

/// What the candidate extractor offers on a real transcript.
///
///   LOCALOG_CORRECTIONS_TRANSCRIPT=… \
///     cargo test --lib -- --ignored --nocapture what_the_extractor_offers
#[test]
#[ignore = "requires a real transcript"]
fn what_the_extractor_offers() {
    let path = std::env::var("LOCALOG_CORRECTIONS_TRANSCRIPT").expect("a transcript");
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("readable")).expect("json");
    let segments: Vec<crate::domain::TranscriptSegment> =
        serde_json::from_value(value["segments"].clone()).expect("segments");

    let flagged = segments.iter().filter(|s| s.needs_review).count();
    println!(
        "{} segments, {flagged} flagged as containing something uncertain",
        segments.len()
    );

    let candidates = crate::corrections::name_candidates(&segments, "");
    println!("\n{} offered:\n", candidates.len());
    for candidate in &candidates {
        println!(
            "  {:>3}x  {:<22} {}",
            candidate.occurrences, candidate.heard, candidate.context
        );
    }
}

/// What room a context actually leaves for the protocol itself.
///
/// Answers a question the failing 8,192 runs raised: whether they were unlucky or
/// whether the window cannot hold the notes and a whole protocol at once. Needs no
/// Ollama — it is the harness's own arithmetic, reported rather than estimated.
#[test]
#[ignore = "reports arithmetic rather than asserting behaviour"]
fn what_room_each_context_leaves_for_the_protocol() {
    // A German protocol of the reference meeting runs 11,000 to 18,000 characters,
    // measured across this project's drafts. Three characters to the token.
    const CHARS_PER_TOKEN: usize = 3;
    println!(
        "{:>8} {:>10} {:>12} {:>14} {:>10}",
        "context", "sections", "notes fit", "answer room", "verdict"
    );
    for context in [8_192u32, 16_384, 24_576, 32_768, 40_960] {
        let request = crate::provider::sizing_probe(context, 8_192);
        let (sections, notes_chars, answer_tokens) = request;
        let answer_chars = answer_tokens as usize * CHARS_PER_TOKEN;
        let verdict = if answer_chars < 11_000 {
            "too small"
        } else if answer_chars < 18_000 {
            "marginal"
        } else {
            "fits"
        };
        println!(
            "{context:>8} {sections:>10} {notes_chars:>12} {:>14} {verdict:>10}",
            format!("{answer_tokens} tok / {answer_chars} ch")
        );
    }
}

/// Write a protocol topic by topic, with each section given a share of the length.
///
/// The one previous attempt at this covered 23 of 24 figures and produced roughly
/// 74,000 characters — four times a human protocol — so what failed was proportion,
/// not comprehension. This supplies the missing part: each topic is told about how
/// many characters it is worth, from its share of what was said.
///
/// Nothing here ever holds the whole protocol, which is the point. The largest thing
/// in any request is one topic's passages, so the length of the meeting stops being
/// bounded by what fits in a single answer.
///
///   LOCALOG_ADHERENCE_TRANSCRIPT=… LOCALOG_ADHERENCE_OUT=… \
///     cargo test --lib -- --ignored --nocapture does_writing_by_topic_stay_in_proportion
#[test]
#[ignore = "requires a real transcript and a running Ollama"]
fn does_writing_by_topic_stay_in_proportion() {
    let transcript_path = std::env::var("LOCALOG_ADHERENCE_TRANSCRIPT").expect("a transcript");
    let out = std::path::PathBuf::from(std::env::var("LOCALOG_ADHERENCE_OUT").expect("a folder"));
    let name = std::env::var("LOCALOG_ADHERENCE_MODELS").unwrap_or("gemma4:12b".into());
    let seed: u64 = std::env::var("LOCALOG_ADHERENCE_SEED")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(7);
    std::fs::create_dir_all(&out).expect("an output folder");

    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&transcript_path).expect("readable"))
            .expect("json");
    let segments: Vec<crate::domain::TranscriptSegment> =
        serde_json::from_value(value["segments"].clone()).expect("segments");
    let stated = crate::facts::quantities(&segments);
    let transcript: Vec<GenerationSegment> = segments.iter().map(GenerationSegment::from).collect();

    let provider = harness_provider();
    let runtime_version = provider.version().expect("ollama must be running");
    let model = provider
        .installed_models()
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.name == name)
        .expect("the model must be installed");

    let request = GenerationRequest {
        document_notes: crate::provider::DocumentNotes::english_for_harnesses(),
        model: model.name.clone(),
        model_digest: model.digest.clone(),
        runtime_version,
        meeting_language: "German".into(),
        style: formal_minutes_style(),
        vocabulary_revision: "by-topic".into(),
        vocabulary: Vec::new(),
        transcript,
        seed,
        temperature_milli: 200,
        context_tokens: std::env::var("LOCALOG_EVAL_CONTEXT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(40_960),
        maximum_output_tokens: 8_192,
    };

    let started = Instant::now();
    let markdown =
        match provider.write_by_topic(&request, &AtomicBool::new(false), &mut |_, _| Ok(())) {
            Ok(markdown) => markdown,
            Err(error) => {
                println!("failed: {error:?}");
                return;
            }
        };
    let seconds = started.elapsed().as_secs();

    let path = out.join(format!("by-topic-{}-seed{seed}.md", name.replace(':', "-")));
    std::fs::write(&path, &markdown).expect("writable");

    let kept = stated
        .iter()
        .filter(|fact| crate::facts::is_accounted_for(fact, &markdown))
        .count();
    let headings = markdown
        .lines()
        .filter(|line| line.starts_with('#'))
        .count();
    let table_rows = markdown
        .lines()
        .filter(|line| line.trim_start().starts_with('|'))
        .count();
    println!(
        "\n{seconds} s, {} characters, {headings} headings, {table_rows} table lines, {kept} of {} figures",
        markdown.len(),
        stated.len()
    );
    println!("A human wrote about 18,000 characters for this meeting.");
    println!("The previous attempt at writing by topic produced about 74,000.");
    println!("written to {}", path.display());
}

/// Who the opening of a real meeting says is in it.
///
/// The names come back wrong on a first meeting, which is the point: somebody who
/// was there recognises each one instantly, and the wrong spelling is what a
/// correction has to match to find it in the transcript.
///
///   LOCALOG_ADHERENCE_TRANSCRIPT=… \
///     cargo test --lib -- --ignored --nocapture who_introduced_themselves
#[test]
#[ignore = "requires a real transcript and a running Ollama"]
fn who_introduced_themselves() {
    let path = std::env::var("LOCALOG_ADHERENCE_TRANSCRIPT").expect("a transcript");
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("readable")).expect("json");
    let segments: Vec<crate::domain::TranscriptSegment> =
        serde_json::from_value(value["segments"].clone()).expect("segments");
    let transcript: Vec<GenerationSegment> = segments.iter().map(GenerationSegment::from).collect();

    let provider = harness_provider();
    let runtime_version = provider.version().expect("ollama must be running");
    let name = std::env::var("LOCALOG_ADHERENCE_MODELS").unwrap_or("gemma4:12b".into());
    let model = provider
        .installed_models()
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.name == name)
        .expect("the model must be installed");

    let request = GenerationRequest {
        document_notes: crate::provider::DocumentNotes::english_for_harnesses(),
        model: model.name.clone(),
        model_digest: model.digest.clone(),
        runtime_version,
        meeting_language: "German".into(),
        style: formal_minutes_style(),
        vocabulary_revision: "introductions".into(),
        vocabulary: Vec::new(),
        transcript,
        seed: 7,
        temperature_milli: 200,
        context_tokens: 40_960,
        maximum_output_tokens: 8_192,
    };

    let started = Instant::now();
    let found = provider
        .find_introductions(&request, &AtomicBool::new(false), &mut |_, _| Ok(()))
        .expect("the opening must be readable");

    println!(
        "\n{} introductions in {} s:\n",
        found.len(),
        started.elapsed().as_secs()
    );
    for person in &found {
        println!("  {:<28} {}", person.heard, person.role);
    }
    println!("\nEvery spelling above is what the transcript says, not what is correct.");
}

/// Does the hybrid — topics as the organiser, notes as the carrier, one
/// synthesis — hold proportion and structure where write-by-topic overran?
///
/// The question milestone 1 asks, in the shape that can actually ship: the
/// topic pass no longer writes sections, it only labels and budgets the notes,
/// and global structure stays in a single synthesis. Run beside
/// `does_writing_by_topic_stay_in_proportion`, at the same seeds and models,
/// comparing figures kept, structure and total length against both baselines.
///
/// ```text
/// LOCALOG_ADHERENCE_TRANSCRIPT=<transcript json> \
/// LOCALOG_ADHERENCE_OUT=<a directory outside the repository> \
/// LOCALOG_ADHERENCE_MODELS=qwen3.5:4b LOCALOG_ADHERENCE_SEEDS=7 \
///   cargo test --lib -- --ignored --nocapture does_the_outline_path_stay_in_proportion
/// ```
#[test]
#[ignore = "requires a real transcript and a running provider"]
fn does_the_outline_path_stay_in_proportion() {
    let transcript_path = std::env::var("LOCALOG_ADHERENCE_TRANSCRIPT").expect("a transcript");
    let out = std::path::PathBuf::from(std::env::var("LOCALOG_ADHERENCE_OUT").expect("a folder"));
    let name = std::env::var("LOCALOG_ADHERENCE_MODELS").unwrap_or("qwen3.5:4b".into());
    let seed: u64 = std::env::var("LOCALOG_ADHERENCE_SEED")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(7);
    std::fs::create_dir_all(&out).expect("an output folder");

    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&transcript_path).expect("readable"))
            .expect("json");
    let segments: Vec<crate::domain::TranscriptSegment> =
        serde_json::from_value(value["segments"].clone()).expect("segments");
    let stated = crate::facts::quantities(&segments);
    let transcript: Vec<GenerationSegment> = segments.iter().map(GenerationSegment::from).collect();

    let provider = harness_provider();
    let runtime_version = provider.version().expect("the provider must be running");
    let model = provider
        .installed_models()
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.name == name)
        .expect("the model must be installed");

    let request = GenerationRequest {
        document_notes: crate::provider::DocumentNotes::english_for_harnesses(),
        model: model.name.clone(),
        model_digest: model.digest.clone(),
        runtime_version,
        meeting_language: std::env::var("LOCALOG_EVAL_LANGUAGE").unwrap_or("German".into()),
        style: formal_minutes_style(),
        vocabulary_revision: "by-outline".into(),
        vocabulary: Vec::new(),
        transcript,
        seed,
        temperature_milli: 200,
        context_tokens: std::env::var("LOCALOG_EVAL_CONTEXT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(40_960),
        maximum_output_tokens: 8_192,
    };

    let started = Instant::now();
    let markdown =
        match provider.write_by_outline(&request, &AtomicBool::new(false), &mut |_, _| Ok(())) {
            Ok(markdown) => markdown,
            Err(error) => {
                println!("{name:>16} failed: {error:?}");
                return;
            }
        };
    let seconds = started.elapsed().as_secs();
    let kept = stated
        .iter()
        .filter(|fact| crate::facts::is_accounted_for(fact, &markdown))
        .count();
    let headings = markdown
        .lines()
        .filter(|l| l.trim_start().starts_with('#'))
        .count();
    let safe = name.replace([':', '/', '.'], "-");
    std::fs::write(
        out.join(format!("protocol-outline-{safe}-seed{seed}.md")),
        &markdown,
    )
    .expect("written");
    println!(
        "{name:>16} seed {seed:>3} seconds {seconds:>6} chars {} headings {headings:>3} figures kept {kept}/{}",
        markdown.len(),
        stated.len()
    );
}
