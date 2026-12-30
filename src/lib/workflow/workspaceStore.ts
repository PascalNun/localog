import { convertFileSrc, invoke } from '@tauri-apps/api/core';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { openDialog, saveDialog } from '../platform/fileDialog';
import { strings } from '../i18n';
import type {
  ActiveJob,
  MeetingSummary,
  NewMeetingInput,
  NewProjectInput,
  ProjectDetailsInput,
  ProjectSummary,
  ProtocolDraft,
  ProtocolProviderStatus,
  ModelTerms,
  ProtocolStyle,
  SourceSelection,
  SpeakerRequest,
  TranscriptDocument,
  MeetingAudio,
  RecordingEdits,
  RecordingReview,
  TranscriptionCapability,
  TranscriptionPreset,
  TranscriptionRuntimeStatus,
  SpeakerSeparationStatus,
  ModelDownloadError,
  ModelDownloadProgress,
  ExternalModelHashProgress,
  VocabularyDraft,
  VocabularyEntry,
  FileDropEvent,
  NameCandidate,
  ProposedCorrection,
  Introduction,
  DocumentAppearance,
  PageFurniture,
  RefinedPassage,
  AppearancePreset,
  NameReplacement,
  SetAsideSection,
  StyleEdit,
  ProtocolStyleDetail,
  ArchivedWork,
  BackupManifest,
  RecordingPermissions,
  RestoreOutcome,
  WorkspaceUsage,
  PreparedAudioCleanup,
  RecordingStatus,
  CorrectionMatch,
  AppliedCorrection,
} from './types';

export interface WorkspaceData {
  projects: ProjectSummary[];
  meetings: MeetingSummary[];
  jobs: ActiveJob[];
  transcripts: Record<string, TranscriptDocument>;
  protocols: Record<string, ProtocolDraft>;
  styles: ProtocolStyle[];
  vocabulary: VocabularyEntry[];
  activeMeetingId: string | null;
  activeRoute: 'meeting' | 'transcript' | 'protocol' | null;
}

/**
 * Narrow persistence port for the durable workflow. Heavy file and model work
 * remains behind Rust commands while the browser fallback stays deterministic.
 */
export interface WorkspaceStore {
  loadWorkspace(): Promise<WorkspaceData>;
  createProject(input: NewProjectInput): Promise<ProjectSummary>;
  createMeeting(input: NewMeetingInput): Promise<MeetingSummary>;
  updateMeetingTitle(meetingId: string, title: string): Promise<void>;
  updateProjectName(projectId: string, name: string): Promise<WorkspaceData>;
  updateProjectDetails(projectId: string, input: ProjectDetailsInput): Promise<WorkspaceData>;
  updateMeetingLanguage: (meetingId: string, language: string) => Promise<void>;
  updateMeetingStyle: (meetingId: string, styleId: string) => Promise<void>;
  selectMediaSource(): Promise<SourceSelection | null>;
  startImport(meetingId: string): Promise<void>;
  cancelImport(meetingId: string): Promise<void>;
  retryImport(meetingId: string, allowDuplicate: boolean): Promise<void>;
  replaceImportSource(meetingId: string, source: SourceSelection): Promise<void>;
  startTranscription(
    meetingId: string,
    failRequested: boolean,
    speakers?: SpeakerRequest,
  ): Promise<void>;
  startGeneration(meetingId: string, failRequested: boolean): Promise<void>;
  cancelProcessing(meetingId: string): Promise<void>;
  retryProcessing(meetingId: string): Promise<void>;
  updateTranscriptSegment(
    meetingId: string,
    segmentId: string,
    text: string,
  ): Promise<WorkspaceData>;
  deleteTranscriptSegment(meetingId: string, segmentId: string): Promise<WorkspaceData>;
  protocolStyleDetail(styleId: string): Promise<ProtocolStyleDetail>;
  duplicateProtocolStyle: (styleId: string, name: string) => Promise<WorkspaceData>;
  updateProtocolStyle: (styleId: string, edit: StyleEdit) => Promise<WorkspaceData>;
  deleteProtocolStyle: (styleId: string) => Promise<WorkspaceData>;
  deleteMeeting: (meetingId: string) => Promise<WorkspaceData>;
  setProjectAppearance: (
    projectId: string,
    appearance: DocumentAppearance,
  ) => Promise<WorkspaceData>;
  setProjectFurniture: (projectId: string, furniture: PageFurniture) => Promise<WorkspaceData>;
  previewNameReplacement: (text: string, wrong: string, right: string) => Promise<NameReplacement>;
  appearancePresets: () => Promise<AppearancePreset[]>;
  saveAppearancePreset: (
    name: string,
    description: string,
    appearance: DocumentAppearance,
    furniture: PageFurniture,
  ) => Promise<AppearancePreset[]>;
  deleteAppearancePreset: (presetId: string) => Promise<AppearancePreset[]>;
  applyAppearancePreset: (projectId: string, presetId: string) => Promise<WorkspaceData>;
  protocolSetAside: (meetingId: string) => Promise<SetAsideSection[]>;
  setProtocolSections: (
    meetingId: string,
    markdown: string,
    setAside: SetAsideSection[],
  ) => Promise<WorkspaceData>;
  refinePassage: (
    meetingId: string,
    passage: string,
    instruction: string,
  ) => Promise<RefinedPassage>;
  recordingStatus(): Promise<RecordingStatus>;
  workspaceLocation(): Promise<string>;
  revealWorkspace(): Promise<void>;
  setProjectArchived(projectId: string, archived: boolean): Promise<WorkspaceData>;
  setMeetingArchived(meetingId: string, archived: boolean): Promise<WorkspaceData>;
  archivedWork(): Promise<ArchivedWork>;
  createBackup(parent: string, folderName: string): Promise<BackupManifest>;
  inspectBackup(folder: string): Promise<BackupManifest>;
  restoreBackup(folder: string): Promise<RestoreOutcome>;
  workspaceUsage(): Promise<WorkspaceUsage>;
  freePreparedAudio(): Promise<PreparedAudioCleanup>;
  recordingPermissions(): Promise<RecordingPermissions>;
  openPrivacySettings(pane: 'screen' | 'microphone'): Promise<void>;
  startRecording(meetingId: string): Promise<void>;
  stopRecording(): Promise<WorkspaceData>;
  findIntroductions(meetingId: string): Promise<Introduction[]>;
  findNameCandidates(meetingId: string): Promise<NameCandidate[]>;
  proposeCorrections(meetingId: string): Promise<ProposedCorrection[]>;
  previewCorrection(meetingId: string, wrong: string, right: string): Promise<CorrectionMatch[]>;
  applyCorrection(
    meetingId: string,
    correction: AppliedCorrection,
  ): Promise<{ workspace: WorkspaceData; changed: number }>;
  renameTranscriptSpeaker(
    meetingId: string,
    speaker: string,
    replacement: string,
  ): Promise<WorkspaceData>;
  subscribeFileDrops(handler: (event: FileDropEvent) => void): () => void;
  saveVocabularyEntry(entry: VocabularyDraft): Promise<WorkspaceData>;
  deleteVocabularyEntry(entryId: string): Promise<WorkspaceData>;
  autosaveProtocol(meetingId: string, markdown: string): Promise<WorkspaceData>;
  createProtocolRevision(meetingId: string): Promise<WorkspaceData>;
  markProtocolReviewed(meetingId: string): Promise<WorkspaceData>;
  restoreProtocolRevision(meetingId: string, revisionId: string): Promise<WorkspaceData>;
  saveWorkspaceLocation(
    meetingId: string,
    route: 'meeting' | 'transcript' | 'protocol',
  ): Promise<void>;
  subscribe(listener: (workspace: WorkspaceData) => void): Promise<UnlistenFn>;
  getTranscriptionRuntimeStatus: () => Promise<TranscriptionRuntimeStatus>;
  configureTranscriptionRuntime: (executablePath: string) => Promise<TranscriptionRuntimeStatus>;
  getSpeakerSeparationStatus: () => Promise<SpeakerSeparationStatus>;
  configureSpeakerRuntime: (executablePath: string) => Promise<SpeakerSeparationStatus>;
  downloadSpeakerModels: () => Promise<void>;
  subscribeSpeakerEvents: (handler: (status: SpeakerSeparationStatus) => void) => () => void;
  getMeetingAudio: (meetingId: string) => Promise<MeetingAudio | null>;
  getRecordingReview: (meetingId: string) => Promise<RecordingReview | null>;
  setRecordingEdits: (meetingId: string, edits: RecordingEdits) => Promise<void>;
  getTranscriptionCapability: () => Promise<TranscriptionCapability>;
  setTranscriptionPreset: (preset: TranscriptionPreset) => Promise<TranscriptionCapability>;
  downloadTranscriptionModel: (modelId: string) => Promise<void>;
  cancelTranscriptionDownload: (modelId: string) => Promise<void>;
  removeTranscriptionModel: (modelId: string) => Promise<TranscriptionCapability>;
  removeGenerationModel: (modelId: string) => Promise<void>;
  subscribeModelEvents: (handlers: {
    onProgress: (progress: ModelDownloadProgress) => void;
    onChanged: (capability: TranscriptionCapability) => void;
    onError: (error: ModelDownloadError) => void;
  }) => () => void;
  subscribeExternalModelProgress: (
    onProgress: (progress: ExternalModelHashProgress) => void,
  ) => () => void;
  exportProtocol: (
    meetingId: string,
    format: 'markdown' | 'text',
    title: string,
  ) => Promise<boolean>;
  /** Ask the platform for its own print panel; the webview's own does nothing here. */
  printWindow: () => Promise<void>;
  exportPdf: (title: string, sideMarginMm: number) => Promise<boolean>;
  /** Save a document the interface built, choosing where through the file dialog. */
  exportProtocolBytes: (
    contents: Uint8Array,
    title: string,
    extension: string,
    formatName: string,
  ) => Promise<boolean>;
  getProtocolProviderStatus: () => Promise<ProtocolProviderStatus>;
  getGenerationRuntimeStatus: () => Promise<ProtocolProviderStatus>;
  configureGenerationModel: (model: string) => Promise<ProtocolProviderStatus>;
  getModelTerms: () => Promise<ModelTerms[]>;
  acceptModelLicence: (modelId: string) => Promise<ModelTerms[]>;
  configureProtocolProvider: (model: string | null) => Promise<ProtocolProviderStatus>;
  configureProtocolEndpoint: (
    endpoint: string | null,
    acknowledged: boolean,
    apiKey?: string | null,
  ) => Promise<ProtocolProviderStatus>;
  clearProtocolEndpointKey: () => Promise<ProtocolProviderStatus>;
  listProtocolConnections: () => Promise<import('./types').SavedConnection[]>;
  saveProtocolConnection: (
    address: string,
    format: string,
    model: string,
    acknowledged: boolean,
  ) => Promise<import('./types').SavedConnection[]>;
  deleteProtocolConnection: (id: string) => Promise<import('./types').SavedConnection[]>;
  listExternalModels: () => Promise<import('./types').ExternalModel[]>;
  addExternalModel: (path: string) => Promise<import('./types').ExternalModel[]>;
  removeExternalModel: (id: string) => Promise<import('./types').ExternalModel[]>;
  discoverExternalModels: () => Promise<import('./types').DiscoveredModel[]>;
}

/** A title as a filename: legible, and without anything a filesystem argues with. */
function safeFileName(title: string): string {
  return (
    title
      .trim()
      .replace(/[^a-z0-9]+/gi, '-')
      .replace(/^-|-$/g, '') || 'protocol'
  );
}

class TauriWorkspaceStore implements WorkspaceStore {
  loadWorkspace(): Promise<WorkspaceData> {
    return invoke<WorkspaceData>('load_workspace');
  }

  createProject(input: NewProjectInput): Promise<ProjectSummary> {
    return invoke<ProjectSummary>('create_project', { input });
  }

  createMeeting(input: NewMeetingInput): Promise<MeetingSummary> {
    return invoke<MeetingSummary>('create_meeting', { input });
  }

  updateMeetingTitle(meetingId: string, title: string): Promise<void> {
    return invoke('update_meeting_title', { meetingId, title });
  }

  updateProjectName(projectId: string, name: string): Promise<WorkspaceData> {
    return invoke('rename_project', { projectId, name });
  }

  updateProjectDetails(projectId: string, input: ProjectDetailsInput): Promise<WorkspaceData> {
    return invoke('update_project_details', { projectId, input });
  }

  updateMeetingLanguage(meetingId: string, language: string): Promise<void> {
    return invoke('update_meeting_language', { meetingId, language });
  }

  updateMeetingStyle(meetingId: string, styleId: string): Promise<void> {
    return invoke('update_meeting_style', { meetingId, styleId });
  }

  async selectMediaSource(): Promise<SourceSelection | null> {
    const path = await openDialog({
      multiple: false,
      directory: false,
      title: strings().dialog.chooseRecording,
      filters: [
        {
          name: strings().dialog.audioAndVideo,
          extensions: [
            'wav',
            'mp3',
            'm4a',
            'aac',
            'flac',
            'ogg',
            'opus',
            'mp4',
            'mov',
            'mkv',
            'webm',
          ],
        },
      ],
    });
    if (!path || typeof path !== 'string') return null;
    const name = path.split(/[\\/]/).pop();
    return name ? { name, path } : null;
  }

  startImport(meetingId: string): Promise<void> {
    return invoke('start_import', { meetingId });
  }

  cancelImport(meetingId: string): Promise<void> {
    return invoke('cancel_import', { meetingId });
  }

  retryImport(meetingId: string, allowDuplicate: boolean): Promise<void> {
    return invoke('retry_import', { meetingId, allowDuplicate });
  }

  replaceImportSource(meetingId: string, source: SourceSelection): Promise<void> {
    return invoke('replace_import_source', {
      meetingId,
      sourceName: source.name,
      sourcePath: source.path,
    });
  }

  startTranscription(
    meetingId: string,
    failRequested: boolean,
    speakers: SpeakerRequest = 'together',
  ): Promise<void> {
    return invoke('start_transcription', {
      meetingId,
      failRequested,
      separateSpeakers: speakers !== 'together',
      expectedSpeakers: typeof speakers === 'number' ? speakers : null,
    });
  }

  /**
   * The notes travel with the request rather than living in the backend.
   *
   * They are the only words the generator writes that end up in the finished
   * document, and Rust does not know which language the application is in — so it
   * decides *that* a note is needed and the dictionary says it. Read here rather
   * than subscribed to, because what matters is the language at the moment the job
   * was queued: the protocol is written once and committed.
   */
  startGeneration(meetingId: string, failRequested: boolean): Promise<void> {
    const words = strings().protocol;
    return invoke('start_generation', {
      meetingId,
      failRequested,
      documentNotes: {
        missingTableHeading: words.noteMissingTableHeading,
        missingTableBody: words.noteMissingTableBody,
        gapsHeading: words.noteGapsHeading,
        oneGap: words.noteOneGap,
        severalGaps: words.noteSeveralGaps,
      },
    });
  }

  cancelProcessing(meetingId: string): Promise<void> {
    return invoke('cancel_processing', { meetingId });
  }

  retryProcessing(meetingId: string): Promise<void> {
    return invoke('retry_processing', { meetingId });
  }

  updateTranscriptSegment(
    meetingId: string,
    segmentId: string,
    text: string,
  ): Promise<WorkspaceData> {
    return invoke('update_transcript_segment', { meetingId, segmentId, text });
  }

  protocolStyleDetail(styleId: string): Promise<ProtocolStyleDetail> {
    return invoke('protocol_style_detail', { styleId });
  }

  duplicateProtocolStyle(styleId: string, name: string): Promise<WorkspaceData> {
    return invoke('duplicate_protocol_style', { styleId, name });
  }

  updateProtocolStyle(styleId: string, edit: StyleEdit): Promise<WorkspaceData> {
    return invoke('update_protocol_style', { styleId, ...edit });
  }

  deleteProtocolStyle(styleId: string): Promise<WorkspaceData> {
    return invoke('delete_protocol_style', { styleId });
  }

  deleteMeeting(meetingId: string): Promise<WorkspaceData> {
    return invoke('delete_meeting', { meetingId });
  }

  setProjectAppearance(projectId: string, appearance: DocumentAppearance): Promise<WorkspaceData> {
    return invoke('set_project_appearance', { projectId, appearance });
  }

  /**
   * Nine calls the desktop application could not make.
   *
   * Each of these has a Tauri command, registered and backed by real storage, and
   * an interface that asks for it — but the method was declared optional on
   * `WorkspaceStore` and never written here. `FakeWorkflowBridge` asks
   * `if (this.workspaceStore?.appearancePresets)`, found nothing, and answered from
   * its own seeded data instead. So in the built application appearance presets,
   * set-aside sections, page furniture and the section order lived in memory and
   * were gone at the next start, and refining a passage ran the deterministic fake
   * rather than the model.
   *
   * Nothing failed, which is why it lasted: a method that is missing from this
   * class is indistinguishable from a feature nobody built.
   */
  setProjectFurniture(projectId: string, furniture: PageFurniture): Promise<WorkspaceData> {
    return invoke('set_project_furniture', { projectId, furniture });
  }

  previewNameReplacement(text: string, wrong: string, right: string): Promise<NameReplacement> {
    return invoke('preview_name_replacement', { text, wrong, right });
  }

  appearancePresets(): Promise<AppearancePreset[]> {
    return invoke('appearance_presets');
  }

  saveAppearancePreset(
    name: string,
    description: string,
    appearance: DocumentAppearance,
    furniture: PageFurniture,
  ): Promise<AppearancePreset[]> {
    return invoke('save_appearance_preset', { name, description, appearance, furniture });
  }

  deleteAppearancePreset(presetId: string): Promise<AppearancePreset[]> {
    return invoke('delete_appearance_preset', { presetId });
  }

  applyAppearancePreset(projectId: string, presetId: string): Promise<WorkspaceData> {
    return invoke('apply_appearance_preset', { projectId, presetId });
  }

  protocolSetAside(meetingId: string): Promise<SetAsideSection[]> {
    return invoke('protocol_set_aside', { meetingId });
  }

  setProtocolSections(
    meetingId: string,
    markdown: string,
    setAside: SetAsideSection[],
  ): Promise<WorkspaceData> {
    return invoke('set_protocol_sections', { meetingId, markdown, setAside });
  }

  refinePassage(meetingId: string, passage: string, instruction: string): Promise<RefinedPassage> {
    return invoke('refine_passage', { meetingId, passage, instruction });
  }

  recordingStatus(): Promise<RecordingStatus> {
    return invoke('recording_status');
  }

  workspaceLocation(): Promise<string> {
    return invoke('workspace_location');
  }

  revealWorkspace(): Promise<void> {
    return invoke('reveal_workspace');
  }

  setProjectArchived(projectId: string, archived: boolean): Promise<WorkspaceData> {
    return invoke('set_project_archived', { projectId, archived });
  }

  setMeetingArchived(meetingId: string, archived: boolean): Promise<WorkspaceData> {
    return invoke('set_meeting_archived', { meetingId, archived });
  }

  archivedWork(): Promise<ArchivedWork> {
    return invoke('archived_work');
  }

  createBackup(parent: string, folderName: string): Promise<BackupManifest> {
    return invoke('create_backup', { parent, folderName });
  }

  inspectBackup(folder: string): Promise<BackupManifest> {
    return invoke('inspect_backup', { folder });
  }

  restoreBackup(folder: string): Promise<RestoreOutcome> {
    return invoke('restore_backup', { folder });
  }

  workspaceUsage(): Promise<WorkspaceUsage> {
    return invoke('workspace_usage');
  }

  freePreparedAudio(): Promise<PreparedAudioCleanup> {
    return invoke('free_prepared_audio');
  }

  recordingPermissions(): Promise<RecordingPermissions> {
    return invoke('recording_permissions');
  }

  openPrivacySettings(pane: 'screen' | 'microphone'): Promise<void> {
    return invoke('open_privacy_settings', { pane });
  }

  startRecording(meetingId: string): Promise<void> {
    return invoke('start_recording', { meetingId });
  }

  stopRecording(): Promise<WorkspaceData> {
    return invoke('stop_recording');
  }

  findIntroductions(meetingId: string): Promise<Introduction[]> {
    return invoke('find_introductions', { meetingId });
  }

  findNameCandidates(meetingId: string): Promise<NameCandidate[]> {
    return invoke('find_name_candidates', { meetingId });
  }

  proposeCorrections(meetingId: string) {
    return invoke<ProposedCorrection[]>('propose_corrections', { meetingId });
  }

  previewCorrection(meetingId: string, wrong: string, right: string): Promise<CorrectionMatch[]> {
    return invoke('preview_correction', { meetingId, wrong, right });
  }

  applyCorrection(
    meetingId: string,
    correction: AppliedCorrection,
  ): Promise<{ workspace: WorkspaceData; changed: number }> {
    return invoke('apply_correction', { meetingId, correction });
  }

  deleteTranscriptSegment(meetingId: string, segmentId: string): Promise<WorkspaceData> {
    return invoke('delete_transcript_segment', { meetingId, segmentId });
  }

  renameTranscriptSpeaker(
    meetingId: string,
    speaker: string,
    replacement: string,
  ): Promise<WorkspaceData> {
    return invoke('rename_transcript_speaker', { meetingId, speaker, replacement });
  }

  /// Dropping a recording onto the window is how most people expect to start,
  /// and it is also the only way that never asks them to find a file twice. The
  /// webview reports the drag as it happens so the target can show that it will
  /// accept the file, rather than only reacting once it has been let go.
  subscribeFileDrops(handler: (event: FileDropEvent) => void): () => void {
    let stop: UnlistenFn | null = null;
    let cancelled = false;
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (event.payload.type === 'enter' || event.payload.type === 'over') {
          handler({ kind: 'over' });
        } else if (event.payload.type === 'leave') {
          handler({ kind: 'leave' });
        } else if (event.payload.type === 'drop') {
          handler({ kind: 'dropped', paths: event.payload.paths });
        }
      })
      .then((unlisten) => {
        if (cancelled) unlisten();
        else stop = unlisten;
      });
    return () => {
      cancelled = true;
      stop?.();
    };
  }

  saveVocabularyEntry(entry: VocabularyDraft): Promise<WorkspaceData> {
    return invoke('save_vocabulary_entry', { entry });
  }

  deleteVocabularyEntry(entryId: string): Promise<WorkspaceData> {
    return invoke('delete_vocabulary_entry', { entryId });
  }

  autosaveProtocol(meetingId: string, markdown: string): Promise<WorkspaceData> {
    return invoke('autosave_protocol', { meetingId, markdown });
  }

  createProtocolRevision(meetingId: string): Promise<WorkspaceData> {
    return invoke('create_protocol_revision', { meetingId });
  }

  markProtocolReviewed(meetingId: string): Promise<WorkspaceData> {
    return invoke('mark_protocol_reviewed', { meetingId });
  }

  restoreProtocolRevision(meetingId: string, revisionId: string): Promise<WorkspaceData> {
    return invoke('restore_protocol_revision', { meetingId, revisionId });
  }

  saveWorkspaceLocation(
    meetingId: string,
    route: 'meeting' | 'transcript' | 'protocol',
  ): Promise<void> {
    return invoke('save_workspace_location', { meetingId, route });
  }

  subscribe(listener: (workspace: WorkspaceData) => void): Promise<UnlistenFn> {
    return listen<WorkspaceData>('workspace://changed', (event) => listener(event.payload));
  }

  getTranscriptionRuntimeStatus(): Promise<TranscriptionRuntimeStatus> {
    return invoke<TranscriptionRuntimeStatus>('transcription_runtime_status');
  }

  configureTranscriptionRuntime(executablePath: string): Promise<TranscriptionRuntimeStatus> {
    return invoke<TranscriptionRuntimeStatus>('configure_transcription_runtime', {
      executablePath,
    });
  }

  getSpeakerSeparationStatus(): Promise<SpeakerSeparationStatus> {
    return invoke<SpeakerSeparationStatus>('speaker_separation_status');
  }

  configureSpeakerRuntime(executablePath: string): Promise<SpeakerSeparationStatus> {
    return invoke<SpeakerSeparationStatus>('configure_speaker_runtime', { executablePath });
  }

  downloadSpeakerModels(): Promise<void> {
    return invoke('download_speaker_models');
  }

  subscribeSpeakerEvents(handler: (status: SpeakerSeparationStatus) => void): () => void {
    let stop: UnlistenFn | null = null;
    let cancelled = false;
    void listen<SpeakerSeparationStatus>('speakers://changed', (event) =>
      handler(event.payload),
    ).then((unlisten) => {
      if (cancelled) unlisten();
      else stop = unlisten;
    });
    return () => {
      cancelled = true;
      stop?.();
    };
  }

  async getRecordingReview(meetingId: string): Promise<RecordingReview | null> {
    return invoke('recording_review', { meetingId, buckets: 2000 });
  }

  async setRecordingEdits(meetingId: string, edits: RecordingEdits): Promise<void> {
    return invoke('set_recording_edits', { meetingId, edits });
  }

  async getMeetingAudio(meetingId: string): Promise<MeetingAudio | null> {
    const found = await invoke<{
      path: string;
      source?: string | null;
      durationMs: number | null;
    } | null>('meeting_audio', {
      meetingId,
    });
    if (!found) return null;
    // Linux supplies a loopback streaming URL because WebKitGTK cannot play
    // custom-scheme media reliably. Other hosts retain the asset protocol.
    return { source: found.source ?? convertFileSrc(found.path), durationMs: found.durationMs };
  }

  getTranscriptionCapability(): Promise<TranscriptionCapability> {
    return invoke<TranscriptionCapability>('transcription_capability');
  }

  setTranscriptionPreset(preset: TranscriptionPreset): Promise<TranscriptionCapability> {
    return invoke<TranscriptionCapability>('set_transcription_preset', { preset });
  }

  downloadTranscriptionModel(modelId: string): Promise<void> {
    return invoke('download_transcription_model', { modelId });
  }

  cancelTranscriptionDownload(modelId: string): Promise<void> {
    return invoke('cancel_transcription_download', { modelId });
  }

  removeTranscriptionModel(modelId: string): Promise<TranscriptionCapability> {
    return invoke<TranscriptionCapability>('remove_transcription_model', { modelId });
  }

  removeGenerationModel(modelId: string): Promise<void> {
    return invoke<void>('remove_generation_model', { modelId });
  }

  subscribeModelEvents(handlers: {
    onProgress: (progress: ModelDownloadProgress) => void;
    onChanged: (capability: TranscriptionCapability) => void;
    onError: (error: ModelDownloadError) => void;
  }): () => void {
    const pending = [
      listen<ModelDownloadProgress>('model://progress', (event) =>
        handlers.onProgress(event.payload),
      ),
      listen<TranscriptionCapability>('model://changed', (event) =>
        handlers.onChanged(event.payload),
      ),
      listen<ModelDownloadError>('model://error', (event) => handlers.onError(event.payload)),
    ];
    let stopped = false;
    const unlisteners: UnlistenFn[] = [];
    for (const promise of pending) {
      void promise.then((unlisten) => {
        // Listeners resolve asynchronously; honour an unsubscribe that arrived first.
        if (stopped) unlisten();
        else unlisteners.push(unlisten);
      });
    }
    return () => {
      stopped = true;
      for (const unlisten of unlisteners) unlisten();
    };
  }

  subscribeExternalModelProgress(
    onProgress: (progress: ExternalModelHashProgress) => void,
  ): () => void {
    const pending = listen<ExternalModelHashProgress>('external-model://progress', (event) =>
      onProgress(event.payload),
    );
    let stopped = false;
    let unlistener: UnlistenFn | undefined;
    void pending.then((unlisten) => {
      // Listeners resolve asynchronously; honour an unsubscribe that arrived first.
      if (stopped) unlisten();
      else unlistener = unlisten;
    });
    return () => {
      stopped = true;
      unlistener?.();
    };
  }

  async exportProtocol(
    meetingId: string,
    format: 'markdown' | 'text',
    title: string,
  ): Promise<boolean> {
    const extension = format === 'markdown' ? 'md' : 'txt';
    const destination = await saveDialog({
      title: strings().dialog.exportTitle(title),
      defaultPath: `${safeFileName(title)}.${extension}`,
      filters: [
        {
          name: format === 'markdown' ? 'Markdown' : strings().dialog.plainText,
          extensions: [extension],
        },
      ],
    });
    if (!destination) return false;
    await invoke('export_protocol', { meetingId, format, destination });
    return true;
  }

  async exportProtocolBytes(
    contents: Uint8Array,
    title: string,
    extension: string,
    formatName: string,
  ): Promise<boolean> {
    const destination = await saveDialog({
      title: strings().dialog.exportTitle(title),
      defaultPath: `${safeFileName(title)}.${extension}`,
      filters: [{ name: formatName, extensions: [extension] }],
    });
    if (!destination) return false;
    // Tauri's bridge carries JSON, so the bytes cross as numbers. A protocol is
    // tens of kilobytes; this is not the place that needs to be clever.
    await invoke('export_protocol_bytes', { destination, contents: Array.from(contents) });
    return true;
  }

  async exportPdf(title: string, sideMarginMm: number): Promise<boolean> {
    const destination = await saveDialog({
      title: strings().dialog.exportTitle(title),
      defaultPath: `${safeFileName(title)}.pdf`,
      filters: [{ name: 'PDF', extensions: ['pdf'] }],
    });
    if (!destination) return false;
    await invoke('export_pdf', { destination, sideMarginMm });
    return true;
  }

  printWindow(): Promise<void> {
    return invoke('print_window');
  }

  getProtocolProviderStatus(): Promise<ProtocolProviderStatus> {
    return invoke<ProtocolProviderStatus>('protocol_provider_status');
  }

  getGenerationRuntimeStatus(): Promise<ProtocolProviderStatus> {
    return invoke<ProtocolProviderStatus>('generation_runtime_status');
  }

  configureGenerationModel(model: string): Promise<ProtocolProviderStatus> {
    return invoke<ProtocolProviderStatus>('configure_generation_model', { model });
  }

  getModelTerms(): Promise<ModelTerms[]> {
    return invoke<ModelTerms[]>('model_terms');
  }

  acceptModelLicence(modelId: string): Promise<ModelTerms[]> {
    return invoke<ModelTerms[]>('accept_model_licence', { modelId });
  }

  configureProtocolProvider(model: string | null): Promise<ProtocolProviderStatus> {
    return invoke<ProtocolProviderStatus>('configure_protocol_provider', { model });
  }

  configureProtocolEndpoint(
    endpoint: string | null,
    acknowledged: boolean,
    apiKey?: string | null,
  ): Promise<ProtocolProviderStatus> {
    return invoke<ProtocolProviderStatus>('configure_protocol_endpoint', {
      endpoint,
      acknowledged,
      apiKey: apiKey ?? null,
    });
  }

  clearProtocolEndpointKey(): Promise<ProtocolProviderStatus> {
    return invoke<ProtocolProviderStatus>('clear_protocol_endpoint_key');
  }

  listProtocolConnections(): Promise<import('./types').SavedConnection[]> {
    return invoke<import('./types').SavedConnection[]>('list_protocol_connections');
  }

  saveProtocolConnection(
    address: string,
    format: string,
    model: string,
    acknowledged: boolean,
  ): Promise<import('./types').SavedConnection[]> {
    return invoke<import('./types').SavedConnection[]>('save_protocol_connection', {
      address,
      format,
      model,
      acknowledged,
    });
  }

  deleteProtocolConnection(id: string): Promise<import('./types').SavedConnection[]> {
    return invoke<import('./types').SavedConnection[]>('delete_protocol_connection', { id });
  }

  listExternalModels(): Promise<import('./types').ExternalModel[]> {
    return invoke<import('./types').ExternalModel[]>('list_external_models');
  }

  addExternalModel(path: string): Promise<import('./types').ExternalModel[]> {
    return invoke<import('./types').ExternalModel[]>('add_external_model', { path });
  }

  removeExternalModel(id: string): Promise<import('./types').ExternalModel[]> {
    return invoke<import('./types').ExternalModel[]>('remove_external_model', { id });
  }

  discoverExternalModels(): Promise<import('./types').DiscoveredModel[]> {
    return invoke<import('./types').DiscoveredModel[]>('discover_external_models');
  }
}

export function createNativeWorkspaceStore(): WorkspaceStore | undefined {
  if (typeof window === 'undefined' || !('__TAURI_INTERNALS__' in window)) return undefined;
  return new TauriWorkspaceStore();
}
