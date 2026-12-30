<script lang="ts">
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import LibraryView from './lib/components/LibraryView.svelte';
  import MeetingView from './lib/components/MeetingView.svelte';
  import NewMeetingView from './lib/components/NewMeetingView.svelte';
  import NewProjectView from './lib/components/NewProjectView.svelte';
  import ProjectView from './lib/components/ProjectView.svelte';
  import ProjectsView from './lib/components/ProjectsView.svelte';
  import ProtocolView from './lib/components/ProtocolView.svelte';
  import SettingsView from './lib/components/SettingsView.svelte';
  import Sidebar from './lib/components/Sidebar.svelte';
  import StartView from './lib/components/StartView.svelte';
  import RecordingReviewView from './lib/components/RecordingReviewView.svelte';
  import RecordingView from './lib/components/RecordingView.svelte';
  import TranscriptView from './lib/components/TranscriptView.svelte';
  import Icon from './lib/components/Icon.svelte';
  import WindowControls from './lib/components/WindowControls.svelte';
  import {
    DEFAULT_APPEARANCE,
    EMPTY_FURNITURE,
    SPEAKER_SEPARATION_UNREADY,
  } from './lib/workflow/types';
  import { buildDocx } from './lib/protocol/docx';
  import { documentFacts, formatMeetingDate } from './lib/protocol/document';
  import type { ProtocolDocument } from './lib/protocol/document';
  import { printProtocol } from './lib/protocol/print';
  import { transcriptToMarkdown, transcriptToText } from './lib/protocol/transcriptExport';
  import {
    DEFAULT_SIDEBAR_WIDTH,
    SIDEBAR_WIDTH_STORAGE_KEY,
    clampSidebarWidth,
    parseStoredSidebarWidth,
  } from './lib/layout/sidebarSizing';
  import {
    resolveWindowChrome,
    parseWindowControlsChoice,
    WINDOW_CONTROLS_KEY,
    type WindowControlsChoice,
  } from './lib/platform/windowChrome';
  import { FakeWorkflowBridge } from './lib/workflow/fakeBridge';
  import { createNativeWorkspaceStore } from './lib/workflow/workspaceStore';
  import { errorMessage } from './lib/errors';
  import { stageText, startLanguage, t } from './lib/i18n';
  import { formatBytes } from './lib/bytes';
  import type {
    AppRoute,
    ExportFormat,
    FakeJobOutcome,
    StyleEdit,
    RecordingStatus,
    AppearancePreset,
    SetAsideSection,
    NewMeetingInput,
    NewProjectInput,
    ProtocolProviderStatus,
    SavedConnection,
    ModelTerms,
    ExternalModel,
    DiscoveredModel,
    RecordingReview,
    SpeakerSeparationStatus,
    WorkflowSnapshot,
    TranscriptionCapability,
    TranscriptionPreset,
    TranscriptionRuntimeStatus,
    AppliedCorrection,
  } from './lib/workflow/types';

  let windowChrome: ReturnType<typeof resolveWindowChrome> = 'standard';
  let windowControlsChoice: WindowControlsChoice = 'auto';
  let tilingSession = false;
  function updateWindowChrome() {
    windowChrome = resolveWindowChrome(
      navigator.userAgent,
      isDesktop,
      windowControlsChoice,
      tilingSession,
    );
    document.documentElement.dataset.windowChrome = windowChrome;
  }
  function chooseWindowControls(choice: WindowControlsChoice) {
    windowControlsChoice = choice;
    localStorage.setItem(WINDOW_CONTROLS_KEY, choice);
    updateWindowChrome();
  }

  /// Whether this is the desktop shell rather than a browser preview. A browser can
  /// fall back to a download; the desktop shell blocks it, so a failure there has to
  /// be said out loud rather than quietly retried.
  const isDesktop = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

  // The shell already depends on the boundary that future Rust-backed adapters will implement.
  const workspaceStore = createNativeWorkspaceStore();
  const bridge = new FakeWorkflowBridge({ workspaceStore });
  let snapshot: WorkflowSnapshot | null = null;
  // A cancel click should feel instant: the interface shows the job as
  // cancelled at once while the backend stops within seconds. The override
  // applies only while the real state is still active, so a job that finished
  // before the cancel landed still shows its real outcome.
  let optimisticCancels: string[] = [];
  let lastRealSnapshot: WorkflowSnapshot | null = null;
  const ACTIVE_JOB_STATES = ['queued', 'running', 'cancelling'];
  let route: AppRoute = { name: 'start' };
  /// What the person chose, which is not the same as what is on screen.
  ///
  /// Most systems switch themselves between light and dark during the day, and an
  /// application that picked one at launch and kept it is out of step by the evening.
  /// So "auto" is a real choice and the default, and following the system means
  /// listening rather than reading once.
  let themeChoice: 'auto' | 'light' | 'dark' = 'auto';
  /// Which export the protocol editor offers first.
  ///
  /// An interface preference rather than workspace data, so it lives beside the
  /// theme in local storage: it describes how this person likes to work on this
  /// machine, not anything about the meetings.
  let defaultExport: ExportFormat = 'pdf';
  let workspacePath: string | null = null;

  /// Whether anything is being recorded, known everywhere rather than only on the
  /// screen that started it.
  ///
  /// The written direction is plain about this: a recording in progress must be
  /// unmistakable at a glance, because hiding it would be dishonest. It was visible
  /// only on the recording screen, so navigating away — to another project, to
  /// settings — left a live recorder with nothing anywhere saying so.
  ///
  /// Asked only while there is something to ask about.
  ///
  /// It ran every ten seconds for the life of the application when nothing was being
  /// recorded, which is a timer that can never learn anything: this application is
  /// the only thing that starts a recording, so it knows when one begins because it
  /// began it. One reading at startup catches a recorder left behind by a crash, and
  /// after that the loop runs only while a recording is actually going — where the
  /// second-by-second reading is genuinely needed, for the live level and the clock,
  /// and where it also catches a recorder that has died on its own.
  let recording: RecordingStatus = {
    available: false,
    recording: false,
    meetingId: null,
    seconds: 0,
    systemPeak: 0,
    microphonePeak: 0,
    stoppedUnexpectedly: false,
    notes: [],
  };
  let recordingTimer: ReturnType<typeof setTimeout> | null = null;

  async function pollRecording() {
    // Any pending tick is dropped first: this is called directly after starting and
    // stopping as well as on its own schedule, and two timers would double the rate
    // every time somebody pressed record.
    if (recordingTimer) clearTimeout(recordingTimer);
    try {
      recording = await bridge.recordingStatus();
    } catch {
      // A status that cannot be read is not a reason to stop asking.
    }
    // Nothing is scheduled when nothing is being recorded; starting one calls this
    // again, which is what restarts the loop.
    if (recording.recording) {
      recordingTimer = setTimeout(() => void pollRecording(), 1000);
    }
  }

  onMount(() => {
    void pollRecording();
    return () => {
      if (recordingTimer) clearTimeout(recordingTimer);
    };
  });

  $: recordingMeeting = recording.recording
    ? (snapshot?.meetings.find((meeting) => meeting.id === recording.meetingId) ?? null)
    : null;

  /// Saved ways of presenting a protocol, read once and kept as they change.
  let appearancePresets: AppearancePreset[] = [];
  let presetsRead = false;
  /* eslint-disable no-useless-assignment, svelte/infinite-reactive-loop --
     A run-once guard, which neither rule can model. `presetsRead` is written so the
     *next* evaluation skips the block, and the assignments inside the callbacks are to
     `appearancePresets`, which the guard does not depend on. There is no loop to run. */
  $: if (!presetsRead && route.name === 'protocol') {
    presetsRead = true;
    void bridge
      .appearancePresets()
      .then((found) => {
        appearancePresets = found;
      })
      .catch(() => {
        appearancePresets = [];
      });
  }
  /* eslint-enable no-useless-assignment, svelte/infinite-reactive-loop */

  /// Sections taken out of the open protocol and kept in case they are wanted back.
  /// Read when a protocol is opened rather than held in the workspace snapshot,
  /// because it belongs to one meeting's working draft and nothing else reads it.
  let protocolSetAside: SetAsideSection[] = [];
  let setAsideFor = '';
  /* eslint-disable no-useless-assignment, svelte/infinite-reactive-loop --
     The same guard, keyed on which meeting is open rather than on a flag. */
  $: if (route.name === 'protocol' && route.meetingId !== setAsideFor) {
    setAsideFor = route.meetingId;
    protocolSetAside = [];
    void bridge
      .protocolSetAside(route.meetingId)
      .then((held) => {
        protocolSetAside = held;
      })
      .catch(() => {
        protocolSetAside = [];
      });
  }
  /* eslint-enable no-useless-assignment, svelte/infinite-reactive-loop */
  let theme: 'light' | 'dark' = 'light';
  let sidebarOpen = false;
  let sidebarWidth = DEFAULT_SIDEBAR_WIDTH;
  let lastHandledJobId: string | null = null;
  let announcement = '';
  let exportNotice = '';
  let exportBusy = false;
  let exportHasError = false;
  let exportMeetingId: string | null = null;
  let startupError = '';
  let locationRestored = false;
  let runtimeStatus: TranscriptionRuntimeStatus = {
    executablePath: null,
    modelPath: null,
    executableFound: false,
    modelFound: false,
    runtimeVersion: null,
    modelDigest: null,
    modelByteCount: null,
  };
  let runtimeError: string | null = null;
  let speakerStatus: SpeakerSeparationStatus = SPEAKER_SEPARATION_UNREADY;
  let speakerError: string | null = null;
  let capability: TranscriptionCapability = { selectedPreset: 'balanced', presets: [] };
  // modelId → percent, present only while a download is in flight.
  let downloading: Record<string, number> = {};
  // Checksum progress of the from-disk registration currently in flight.
  let externalHashProgress: { path: string; percent: number } | null = null;
  let modelError: string | null = null;
  // Keep a download failure beside the model that failed.
  let downloadErrors: Record<string, string> = {};
  let providerError: string | null = null;
  // The connection being activated, while the server roundtrips run. The card
  // marks itself immediately and springs back if the activation fails.
  let activatingConnectionId: string | null = null;

  function presetDisplayName(preset: TranscriptionPreset) {
    return $t.settings.transcriptionPreset[preset]?.name ?? $t.shell.notSelected;
  }

  function withoutModel<T>(entries: Record<string, T>, modelId: string) {
    const next = { ...entries };
    delete next[modelId];
    return next;
  }

  /// Fetch a transcription model, from wherever it was asked for.
  ///
  /// Settings has always been able to do this. The start screen now asks for the
  /// same thing on a new installation, and two copies of it would be two chances
  /// to forget the optimistic zero below.
  /// Stop a download, from wherever it was started.
  async function cancelModelDownload(modelId: string) {
    await bridge.cancelTranscriptionDownload(modelId);
    downloading = withoutModel(downloading, modelId);
  }

  async function downloadModel(modelId: string) {
    downloadErrors = withoutModel(downloadErrors, modelId);
    // Show the download as started before the first progress event arrives.
    downloading = { ...downloading, [modelId]: 0 };
    try {
      await bridge.downloadTranscriptionModel(modelId);
    } catch (error) {
      downloading = withoutModel(downloading, modelId);
      downloadErrors = { ...downloadErrors, [modelId]: errorMessage(error) };
    }
  }
  /// What every catalogued model is and under what terms.
  ///
  /// Read once at start and replaced when a licence is accepted, rather than per
  /// render: these are facts about files on the disk, and the answer changes when
  /// somebody accepts terms or a download finishes, not while they type.
  let modelTerms: ModelTerms[] = [];

  async function acceptLicence(modelId: string) {
    try {
      modelTerms = await bridge.acceptModelLicence(modelId);
      downloadErrors = withoutModel(downloadErrors, modelId);
    } catch (error) {
      downloadErrors = { ...downloadErrors, [modelId]: errorMessage(error) };
    }
  }

  let providerStatus: ProtocolProviderStatus = {
    endpoint: 'http://127.0.0.1:11434',
    serverReachable: false,
    runtimeVersion: null,
    models: [],
    selectedModel: null,
    selectedModelDigest: null,
    selectedModelReady: false,
    message: 'ollamaUnchecked',
    machineMemoryGb: null,
  };

  let generationStatus: ProtocolProviderStatus = {
    ...providerStatus,
    endpoint: '',
    message: 'generationModelNotDownloaded',
    active: true,
  };

  /// The saved custom-server connections, shown as cards in Settings.
  let connections: SavedConnection[] = [];

  /// The model files registered from disk, shown as cards beside the catalogue.
  let externalModels: ExternalModel[] = [];

  /// Candidate model files discovery found in the well-known locations.
  let discoveredModels: DiscoveredModel[] = [];

  async function refreshGenerationModels() {
    try {
      const [terms, status, external, saved, fromDisk, discovered] = await Promise.all([
        bridge.getModelTerms(),
        bridge.getGenerationRuntimeStatus(),
        bridge.getProtocolProviderStatus(),
        bridge.listProtocolConnections(),
        bridge.listExternalModels(),
        bridge.discoverExternalModels(),
      ]);
      modelTerms = terms;
      generationStatus = status;
      providerStatus = external;
      connections = saved;
      externalModels = fromDisk;
      discoveredModels = discovered;
      downloading = Object.fromEntries(
        Object.entries(downloading).filter(
          ([id]) => !terms.some((model) => model.modelId === id && model.installed),
        ),
      );
    } catch (error) {
      modelError = errorMessage(error);
    }
  }

  // Route-derived context keeps project and meeting selection in one predictable place.
  $: meetingId = 'meetingId' in route ? route.meetingId : null;
  $: meeting = meetingId
    ? (snapshot?.meetings.find((candidate) => candidate.id === meetingId) ?? null)
    : null;
  // The sidebar names the meeting the work belongs to, which is the one thing the
  // panel inside that meeting never has to say.
  $: activeJobMeeting =
    snapshot?.meetings.find((entry) => entry.id === snapshot?.activeJob?.meetingId)?.title ?? null;

  $: currentProjectId = meeting?.projectId ?? ('projectId' in route ? route.projectId : null);
  $: project = currentProjectId
    ? (snapshot?.projects.find((candidate) => candidate.id === currentProjectId) ?? null)
    : null;
  $: protocol = meeting && snapshot ? (snapshot.protocols[meeting.id] ?? null) : null;
  // Resolve from the meeting's own style so transcript review can show it before generation.
  $: protocolStyle = snapshot
    ? (snapshot.styles.find(
        (candidate) => candidate.id === (protocol?.styleId ?? meeting?.styleId),
      ) ?? null)
    : null;

  // A recording dropped on the window is an import wherever the person happens to
  // be looking. Held here rather than in the import step because the commonest
  // moment to drop one is before that step exists — on the start screen, with
  // nothing open yet.
  onMount(() => {
    return bridge.subscribeFileDrops((event) => {
      if (event.kind === 'over') {
        draggingFile = true;
      } else if (event.kind === 'leave') {
        draggingFile = false;
      } else {
        draggingFile = false;
        const usable = event.paths.find((path) => isRecording(path));
        if (!usable) {
          droppedRefusal = event.paths[0]
            ? `LocaLog cannot read a ${extensionOf(event.paths[0]).toUpperCase()} file. Drop an audio or video recording.`
            : '';
          return;
        }
        droppedRefusal = '';
        droppedRecording = usable;
        if (route.name !== 'new-meeting') {
          navigate({ name: 'new-meeting', projectId: currentProjectId });
        }
      }
    });
  });

  onMount(() => {
    windowControlsChoice = parseWindowControlsChoice(localStorage.getItem(WINDOW_CONTROLS_KEY));
    updateWindowChrome();
    if (windowChrome === 'linux-integrated' || windowChrome === 'linux-borderless') {
      void invoke<boolean>('window_environment')
        .then((tiled) => {
          tilingSession = tiled;
          updateWindowChrome();
        })
        .catch(() => {
          /* Unknown hosts retain controls unless explicitly hidden. */
        });
    }

    sidebarWidth = parseStoredSidebarWidth(localStorage.getItem(SIDEBAR_WIDTH_STORAGE_KEY));

    // Demo and screenshot runs open straight at a view (LOCALOG_START_VIEW,
    // read through the backend because the webview cannot see the environment).
    invoke<string | null>('demo_start_view')
      .then((view) => {
        if (view) applyDemoView(view);
      })
      .catch(() => {
        /* Outside the app shell there is no demo view to apply. */
      });

    // A screenshot run can ask for a theme. Applied to this window only,
    // never written to localStorage, so the capture leaves the person's own
    // choice untouched.
    invoke<string | null>('demo_theme')
      .then((choice) => {
        if (choice === 'light' || choice === 'dark') {
          theme = choice;
          applyTheme();
        }
      })
      .catch(() => {
        /* Outside the app shell there is no demo theme to apply. */
      });

    // Before anything is drawn, so nothing appears in English and then changes.
    startLanguage();
    const savedExport = localStorage.getItem('localog-default-export');
    if (
      savedExport === 'pdf' ||
      savedExport === 'docx' ||
      savedExport === 'markdown' ||
      savedExport === 'text'
    ) {
      defaultExport = savedExport;
    }
    void bridge
      .workspaceLocation()
      .then((where) => (workspacePath = where))
      .catch(() => (workspacePath = null));
    const saved = localStorage.getItem('localog-theme');
    themeChoice = saved === 'light' || saved === 'dark' ? saved : 'auto';
    const system = window.matchMedia('(prefers-color-scheme: dark)');
    const settle = () => {
      theme = themeChoice === 'auto' ? (system.matches ? 'dark' : 'light') : themeChoice;
      applyTheme();
    };
    settle();
    // Following the system means following it, not sampling it once at launch.
    system.addEventListener('change', settle);
    followSystem = settle;
    bridge.getTranscriptionRuntimeStatus().then((status) => (runtimeStatus = status));
    bridge.getSpeakerSeparationStatus().then((status) => (speakerStatus = status));
    void refreshGenerationModels();
    bridge
      .getTranscriptionCapability()
      .then((next) => (capability = next))
      .catch((error) => (modelError = errorMessage(error)));

    const stopModelEvents = bridge.subscribeModelEvents({
      onProgress: ({ modelId, percent }) => {
        downloading = { ...downloading, [modelId]: percent };
      },
      onChanged: (next) => {
        capability = next;
        // The backend permits one heavy download at a time. Completion also covers cancellation.
        downloading = {};
        void refreshGenerationModels();
        // A newly installed model can make transcription possible.
        bridge.getTranscriptionRuntimeStatus().then((status) => (runtimeStatus = status));
      },
      onError: ({ modelId, message }) => {
        downloading = withoutModel(downloading, modelId);
        downloadErrors = { ...downloadErrors, [modelId]: errorMessage(message) };
      },
    });
    const stopExternalHashProgress = bridge.subscribeExternalModelProgress(
      (progress) => (externalHashProgress = progress),
    );
    const stopSpeakerEvents = bridge.subscribeSpeakerEvents((status) => {
      speakerStatus = status;
      downloading = withoutModel(downloading, 'speaker-separation');
    });

    const stopWorkspace = bridge.subscribe(
      (nextSnapshot) => {
        lastRealSnapshot = nextSnapshot;
        // Drop overrides whose real state has moved on; until then the
        // interface keeps showing the cancel the person already clicked.
        optimisticCancels = optimisticCancels.filter((id) => {
          const job = nextSnapshot.jobs.find((candidate) => candidate.id === id);
          return job ? ACTIVE_JOB_STATES.includes(job.state) : false;
        });
        snapshot = withOptimisticCancels(nextSnapshot);
        if (!locationRestored && nextSnapshot.activeMeetingId && nextSnapshot.activeRoute) {
          const restoredMeeting = nextSnapshot.meetings.find(
            (candidate) => candidate.id === nextSnapshot.activeMeetingId,
          );
          // A fresh transcript invalidates the old protocol as the current stage.
          // Reopen review rather than showing a document generated from stale text.
          const restoredRoute =
            nextSnapshot.activeRoute === 'protocol' &&
            !['protocol_draft', 'reviewed'].includes(restoredMeeting?.lifecycle ?? '')
              ? 'transcript'
              : nextSnapshot.activeRoute;
          route = {
            name: restoredRoute,
            meetingId: nextSnapshot.activeMeetingId,
          };
          locationRestored = true;
        } else if (!locationRestored) {
          locationRestored = true;
        }
        handleCompletedJob(nextSnapshot);
      },
      (message) => {
        startupError = message;
      },
    );

    return () => {
      stopModelEvents();
      stopExternalHashProgress();
      stopSpeakerEvents();
      stopWorkspace();
    };
  });

  // Demo and screenshot runs can open at any view, including a settings
  // section, which is otherwise only reachable by clicking. The view comes
  // from LOCALOG_START_VIEW via the demo_start_view command.
  let demoSettingsSection = 'General';

  function applyDemoView(view: string) {
    const [name, argument = ''] = view.split(':');
    switch (name) {
      case 'start':
        route = { name: 'start' };
        break;
      case 'projects':
        route = { name: 'projects' };
        break;
      case 'project':
        route = { name: 'project', projectId: argument };
        break;
      case 'new-project':
        route = { name: 'new-project', returnToImport: false };
        break;
      case 'new-meeting':
        route = { name: 'new-meeting', projectId: argument || null };
        break;
      case 'meeting':
        route = { name: 'meeting', meetingId: argument };
        break;
      case 'recording':
        route = { name: 'recording', meetingId: argument };
        break;
      case 'recording-review':
        route = { name: 'recording-review', meetingId: argument };
        break;
      case 'transcript':
        route = { name: 'transcript', meetingId: argument };
        break;
      case 'protocol':
        route = { name: 'protocol', meetingId: argument };
        break;
      case 'styles':
        route = { name: 'styles' };
        break;
      case 'vocabulary':
        route = { name: 'vocabulary' };
        break;
      case 'settings':
        demoSettingsSection = argument || 'General';
        route = { name: 'settings' };
        break;
    }
    // Keep the workspace restore from overriding the requested view.
    locationRestored = true;
  }

  function withOptimisticCancels(next: WorkflowSnapshot): WorkflowSnapshot {
    if (optimisticCancels.length === 0) return next;
    const apply = (job: WorkflowSnapshot['jobs'][number]) =>
      optimisticCancels.includes(job.id) && ACTIVE_JOB_STATES.includes(job.state)
        ? { ...job, state: 'cancelled' as const, stage: 'cancelled' }
        : job;
    return {
      ...next,
      jobs: next.jobs.map(apply),
      activeJob: next.activeJob ? apply(next.activeJob) : next.activeJob,
    };
  }

  async function cancelActiveJob(meetingId: string): Promise<void> {
    const current = snapshot;
    const job = current?.jobs.find(
      (candidate) =>
        candidate.meetingId === meetingId && ACTIVE_JOB_STATES.includes(candidate.state),
    );
    if (!job) return;
    optimisticCancels = [...optimisticCancels, job.id];
    snapshot = withOptimisticCancels(current as WorkflowSnapshot);
    try {
      await bridge.cancelActiveJob(meetingId);
    } catch (error) {
      optimisticCancels = optimisticCancels.filter((id) => id !== job.id);
      if (lastRealSnapshot) snapshot = withOptimisticCancels(lastRealSnapshot);
      throw error;
    }
  }

  function handleCompletedJob(nextSnapshot: WorkflowSnapshot) {
    const job = nextSnapshot.activeJob;
    if (!job || job.state !== 'completed' || job.id === lastHandledJobId) return;
    lastHandledJobId = job.id;
    announcement = stageText(job.stage);
    if (job.outcome !== 'succeeded') return;
    // Background completion must not pull someone away from a different meeting or view.
    if (routeMeetingId() !== job.meetingId) return;
    if (job.kind === 'transcription') navigate({ name: 'transcript', meetingId: job.meetingId });
    if (job.kind === 'generation') navigate({ name: 'protocol', meetingId: job.meetingId });
  }

  function routeMeetingId() {
    return 'meetingId' in route ? route.meetingId : null;
  }

  function compactJobStatus(job: NonNullable<WorkflowSnapshot['activeJob']>) {
    if (job.requiresDuplicateConfirmation) return $t.shell.jobNeedsDecision;
    if (job.state === 'queued') return $t.shell.jobReadyToContinue;
    if (job.state === 'cancelling') return $t.shell.jobCancelling;
    if (job.kind === 'import' && job.totalBytes !== null) {
      return `${formatBytes(job.progressBytes)} of ${formatBytes(job.totalBytes)} copied`;
    }
    return `${job.progress}%`;
  }

  // What the import stage reads. Named rather than complete: a person can check a
  // list, and anything not on it is refused by name instead of ignored.
  const RECORDING_TYPES = [
    'mp3',
    'm4a',
    'wav',
    'aac',
    'flac',
    'ogg',
    'opus',
    'wma',
    'aiff',
    'aif',
    'mp4',
    'mov',
    'm4v',
    'mkv',
    'avi',
    'webm',
  ];
  let draggingFile = false;
  let droppedRecording: string | null = null;
  let droppedRefusal = '';

  function extensionOf(path: string): string {
    return path.split('.').pop()?.toLowerCase() ?? '';
  }
  function isRecording(path: string): boolean {
    return RECORDING_TYPES.includes(extensionOf(path));
  }

  let recordingReview: RecordingReview | null = null;
  let reviewedMeeting = '';
  // Fetched when the screen is opened rather than kept in the workspace snapshot:
  // a waveform is a few thousand numbers and only this screen wants them.
  $: if (route.name === 'recording-review' && route.meetingId !== reviewedMeeting) {
    reviewedMeeting = route.meetingId;
    recordingReview = null;
    const wanted = route.meetingId;
    void bridge.getRecordingReview(wanted).then((found) => {
      // Not a loop: this block's condition reads `route` and `reviewedMeeting`, and
      // `reviewedMeeting` was set above, so assigning the review cannot retrigger it.
      // The guard is for a second meeting opened while the first was still loading.
      // eslint-disable-next-line svelte/infinite-reactive-loop
      if (reviewedMeeting === wanted) recordingReview = found;
    });
  }

  function navigate(nextRoute: AppRoute) {
    route = nextRoute;
    // Reviewing a recording is a step somebody is in the middle of, not a place
    // to be returned to on the next launch: they would land in an editor for a
    // meeting they had finished editing.
    if (
      nextRoute.name === 'meeting' ||
      nextRoute.name === 'transcript' ||
      nextRoute.name === 'protocol'
    ) {
      void bridge.saveWorkspaceLocation(nextRoute.meetingId, nextRoute.name);
    }
    sidebarOpen = false;
    requestAnimationFrame(() => document.querySelector<HTMLElement>('#main-content h1')?.focus());
  }

  function applyTheme() {
    document.documentElement.dataset.theme = theme;
    document.documentElement.style.colorScheme = theme;
  }

  /// Re-settles the theme when the system changes, while the choice is auto.
  let followSystem: (() => void) | null = null;

  /// The sidebar's one-key cycle through the same three states, which names the one
  /// it is in rather than only the one it would move to.
  function toggleTheme() {
    chooseTheme(themeChoice === 'auto' ? 'light' : themeChoice === 'light' ? 'dark' : 'auto');
  }

  /// Choose the theme, including letting the system choose it.
  ///
  /// This was a button that cycled through the three, labelled only with the one it
  /// would move to next — so somebody on automatic was never told they were on it,
  /// and clicking twice to get back to it looked like the control was stuck. Three
  /// named states, one of them showing as chosen, says what the application is doing.
  function chooseTheme(choice: 'auto' | 'light' | 'dark') {
    themeChoice = choice;
    if (choice === 'auto') {
      localStorage.removeItem('localog-theme');
      followSystem?.();
      return;
    }
    theme = choice;
    localStorage.setItem('localog-theme', choice);
    applyTheme();
  }

  function resizeSidebar(width: number) {
    sidebarWidth = clampSidebarWidth(width);
  }

  function finishSidebarResize(width: number) {
    resizeSidebar(width);
    // Persist once at interaction end instead of writing synchronously for every pointer movement.
    localStorage.setItem(SIDEBAR_WIDTH_STORAGE_KEY, String(sidebarWidth));
  }

  async function createProject(input: NewProjectInput, returnToImport: boolean) {
    const created = await bridge.createProject(input);
    navigate(
      returnToImport
        ? { name: 'new-meeting', projectId: created.id }
        : { name: 'project', projectId: created.id },
    );
  }

  async function createMeeting(input: NewMeetingInput, forRecording = false) {
    const created = await bridge.createMeeting(input);
    if (forRecording) {
      // Nothing to import: the recorder writes the source. Straight to it, because
      // somebody who chose "Record a meeting" is standing in front of the meeting.
      navigate({ name: 'recording', meetingId: created.id });
      return;
    }
    await bridge.startImport(created.id);
    navigate({ name: 'meeting', meetingId: created.id });
  }

  function cancelNewProject(returnToImport: boolean) {
    navigate(returnToImport ? { name: 'new-meeting', projectId: null } : { name: 'start' });
  }

  function cancelNewMeeting(projectId: string | null) {
    navigate(projectId ? { name: 'project', projectId } : { name: 'start' });
  }

  async function exportProtocol(
    format: ExportFormat,
    pageStarts: number[] = [],
    currentMarkdown?: string,
  ) {
    if (exportBusy || !meeting) return;
    const meetingId = meeting.id;
    exportBusy = true;
    exportNotice = '';
    exportHasError = false;
    exportMeetingId = meetingId;
    try {
      // Export what is on screen even when the 420ms autosave is still pending.
      if (currentMarkdown !== undefined) await bridge.autosaveProtocol(meetingId, currentMarkdown);
      await performProtocolExport(format, pageStarts, meetingId);
    } catch (cause) {
      reportExport(
        $t.shell.exportFailed(
          format === 'pdf'
            ? 'PDF'
            : format === 'docx'
              ? $t.shell.formatWordDocument
              : format === 'markdown'
                ? 'Markdown'
                : $t.shell.formatPlainText,
          errorMessage(cause),
        ),
        true,
      );
    } finally {
      exportBusy = false;
    }
  }

  function reportExport(message: string, failed = false) {
    exportNotice = message;
    exportHasError = failed;
    announcement = message;
  }

  async function performProtocolExport(
    format: ExportFormat,
    pageStarts: number[],
    meetingId: string,
  ) {
    const meeting = snapshot?.meetings.find((item) => item.id === meetingId);
    const protocol = snapshot?.protocols[meetingId];
    if (!meeting || !snapshot || !protocol) throw new Error('protocolNeededBeforeExport');

    // One document, handed to whichever exporter was asked for. print.ts and
    // docx.ts already take the same type for the same reason: a field added for
    // one of them and forgotten for the other is a difference nothing reports.
    const project = snapshot.projects.find((candidate) => candidate.id === meeting.projectId);
    const exported: ProtocolDocument = {
      title: meeting.title,
      subtitle: [project?.name, formatMeetingDate(meeting.occurredAt, $t)]
        .filter(Boolean)
        .join(' · '),
      markdown: protocol.markdown,
      appearance: project?.appearance ?? DEFAULT_APPEARANCE,
      furniture: project?.furniture ?? EMPTY_FURNITURE,
      facts: documentFacts(project, meeting, protocol, $t),
    };

    // Linux can save the rendered pages straight to PDF. Other platforms keep
    // their existing native print route until direct saving is implemented there.
    if (format === 'pdf') {
      try {
        if (isDesktop && windowChrome.startsWith('linux')) {
          let saved = false;
          await printProtocol(
            exported,
            async (sideMarginMm) => {
              saved = await bridge.exportPdf(exported.title, sideMarginMm);
            },
            pageStarts,
          );
          if (saved) reportExport($t.shell.exportSaved('PDF'));
        } else {
          await printProtocol(
            exported,
            async () => {
              await bridge.nativePrint()?.();
            },
            pageStarts,
          );
        }
      } catch (cause) {
        reportExport($t.shell.exportFailed('PDF', errorMessage(cause)), true);
      }
      return;
    }
    // Word is built here too, from the same blocks the screen and the PDF use,
    // and only the writing of it happens in Rust.
    if (format === 'docx') {
      try {
        const saved = await bridge.exportProtocolBytes(
          buildDocx(exported),
          meeting.title,
          'docx',
          $t.shell.formatWordDocument,
        );
        if (saved) reportExport($t.shell.exportSaved($t.shell.formatWordDocument));
        else if (!isDesktop) reportExport($t.shell.exportNeedsDesktop($t.shell.formatWordDocument));
      } catch (cause) {
        reportExport($t.shell.exportFailed($t.shell.formatWordDocument, errorMessage(cause)), true);
      }
      return;
    }

    const name = format === 'markdown' ? 'Markdown' : $t.shell.formatPlainText;
    // Saying what went wrong rather than falling quietly through to a browser
    // download the desktop shell blocks. Exporting was silently doing nothing for
    // exactly that reason: the save dialog needed a permission it had not been
    // granted, the call threw, and the fallback could not run either.
    try {
      const nativeExported = await bridge.exportProtocol(meeting.id, format, meeting.title);
      if (nativeExported) {
        reportExport($t.shell.exportSaved(name));
        return;
      }
      // A cancelled dialog is a choice, not a failure, and says nothing.
      if (isDesktop) return;
    } catch (cause) {
      reportExport($t.shell.exportFailed(name, errorMessage(cause)), true);
      return;
    }
    const content =
      format === 'markdown'
        ? protocol.markdown
        : protocol.markdown.replace(/^#{1,6}\s+/gm, '').replace(/[*_`]/g, '');
    // Browser development keeps a download fallback; Tauri uses the native verified file boundary.
    const blob = new Blob([content], { type: 'text/plain;charset=utf-8' });
    const href = URL.createObjectURL(blob);
    const anchor = document.createElement('a');
    anchor.href = href;
    anchor.download = `${meeting.title.toLowerCase().replace(/[^a-z0-9]+/g, '-')}.${format === 'markdown' ? 'md' : 'txt'}`;
    anchor.click();
    URL.revokeObjectURL(href);
    reportExport(
      $t.shell.exportPrepared(format === 'markdown' ? 'Markdown' : $t.shell.formatPlainText),
    );
  }
</script>

<svelte:head
  ><meta name="theme-color" content={theme === 'light' ? '#f5f2ec' : '#1a1917'} /></svelte:head
>

<a class="skip-link" href="#main-content">{$t.shell.skipToWorkspace}</a>
<div class="app-shell" style={`--sidebar-width: ${sidebarWidth}px`}>
  {#if windowChrome === 'linux-integrated'}<WindowControls />{/if}
  <div class="window-drag-region" data-tauri-drag-region aria-hidden="true"></div>
  {#if snapshot}
    <Sidebar
      projects={snapshot.projects}
      {route}
      {currentProjectId}
      activeJob={snapshot.activeJob}
      {activeJobMeeting}
      {recording}
      recordingMeeting={recordingMeeting?.title ?? null}
      width={sidebarWidth}
      open={sidebarOpen}
      {themeChoice}
      onNavigate={navigate}
      onClose={() => (sidebarOpen = false)}
      onArchiveProject={async (projectId: string) => {
        const wasCurrent = currentProjectId === projectId;
        await bridge.setProjectArchived(projectId, true);
        if (wasCurrent) navigate({ name: 'start' });
        announcement = $t.shell.projectArchived;
      }}
      onRenameProject={(projectId: string, name: string) =>
        bridge.updateProjectName(projectId, name)}
      onToggleTheme={toggleTheme}
      onResize={resizeSidebar}
      onResizeEnd={finishSidebarResize}
    />

    <div class="app-main">
      <div class="mobile-topbar" data-tauri-drag-region>
        <button
          class="icon-button"
          aria-label={$t.shell.openNavigation}
          onclick={() => (sidebarOpen = true)}><Icon name="menu" /></button
        >
        <button class="mobile-wordmark" onclick={() => navigate({ name: 'start' })}>LocaLog</button>
        <button
          class="icon-button"
          aria-label={themeChoice === 'auto'
            ? $t.sidebar.themeFollowingSystem
            : themeChoice === 'light'
              ? $t.sidebar.themeAlwaysLight
              : $t.sidebar.themeAlwaysDark}
          title={themeChoice === 'auto'
            ? $t.sidebar.themeFollowingShort
            : themeChoice === 'light'
              ? $t.sidebar.themeAlwaysLightShort
              : $t.sidebar.themeAlwaysDarkShort}
          onclick={toggleTheme}
          ><Icon
            name={themeChoice === 'auto' ? 'monitor' : themeChoice === 'light' ? 'sun' : 'moon'}
          /></button
        >
      </div>

      {#if snapshot.activeJob && ['queued', 'running', 'cancelling'].includes(snapshot.activeJob.state) && routeMeetingId() !== snapshot.activeJob.meetingId}
        <button
          class="global-job-strip"
          onclick={() => navigate({ name: 'meeting', meetingId: snapshot!.activeJob!.meetingId })}
          ><span class="processing-dot"></span><span
            ><strong>{stageText(snapshot.activeJob.stage)}</strong><small
              >{compactJobStatus(snapshot.activeJob)}</small
            ></span
          ><Icon name="arrow" /></button
        >
      {/if}

      {#if route.name === 'start'}
        <StartView
          onNavigate={navigate}
          {capability}
          {downloading}
          {modelError}
          providerStatus={generationStatus.active === true ? generationStatus : providerStatus}
          {downloadErrors}
          onDownloadModel={downloadModel}
          onCancelDownload={cancelModelDownload}
        />
      {:else if route.name === 'new-project'}
        <NewProjectView
          returnToImport={route.returnToImport}
          onCancel={() => cancelNewProject(route.name === 'new-project' && route.returnToImport)}
          onCreate={(input) =>
            createProject(input, route.name === 'new-project' && route.returnToImport)}
        />
      {:else if route.name === 'new-meeting'}
        <NewMeetingView
          forRecording={route.name === 'new-meeting' && route.forRecording === true}
          projects={snapshot.projects}
          initialProjectId={route.projectId}
          styles={snapshot.styles}
          onCancel={() => cancelNewMeeting(route.name === 'new-meeting' ? route.projectId : null)}
          onCreateProject={() => navigate({ name: 'new-project', returnToImport: true })}
          onSelectNativeSource={workspaceStore?.selectMediaSource.bind(workspaceStore)}
          onCreate={(input: NewMeetingInput) =>
            createMeeting(input, route.name === 'new-meeting' && route.forRecording === true)}
          {draggingFile}
          {droppedRecording}
          {droppedRefusal}
        />
      {:else if route.name === 'projects'}
        <ProjectsView
          projects={snapshot.projects}
          meetings={snapshot.meetings}
          styles={snapshot.styles}
          onNavigate={navigate}
          onUpdateProject={(projectId, input) => bridge.updateProjectDetails(projectId, input)}
          onArchivedWork={() => bridge.archivedWork()}
          onUnarchiveProject={(projectId) => bridge.setProjectArchived(projectId, false)}
        />
      {:else if route.name === 'project' && project}
        <ProjectView
          {project}
          styles={snapshot.styles}
          meetings={snapshot.meetings
            .filter((candidate) => candidate.projectId === project.id)
            .sort((a, b) => b.occurredAt.localeCompare(a.occurredAt))}
          startEditingDetails={route.edit === true}
          onNavigate={navigate}
          onDeleteMeeting={(meetingId: string) => bridge.deleteMeeting(meetingId)}
          onRenameProject={(name) => bridge.updateProjectName(project.id, name)}
          onUpdateProject={(input) => bridge.updateProjectDetails(project.id, input)}
          onArchiveMeeting={async (meetingId: string) => {
            await bridge.setMeetingArchived(meetingId, true);
            announcement = $t.shell.meetingArchived;
          }}
          onArchiveProject={async (projectId: string) => {
            await bridge.setProjectArchived(projectId, true);
            // The project it was showing is gone from the list, so the view goes
            // with it rather than sitting on a project nothing can reach.
            navigate({ name: 'start' });
            announcement = $t.shell.projectArchived;
          }}
        />
      {:else if route.name === 'meeting' && project && meeting}
        <MeetingView
          {project}
          {meeting}
          presetLabel={presetDisplayName(capability.selectedPreset)}
          job={snapshot.jobs.find((job) => job.meetingId === meeting.id) ?? snapshot.activeJob}
          onNavigate={navigate}
          onTranscribe={(speakers) => bridge.startTranscription(meeting.id, speakers)}
          {speakerStatus}
          speakerPreparing={downloading['speaker-separation'] !== undefined}
          speakerDownloadPercent={downloading['speaker-separation'] ?? 0}
          onPrepareSpeakerModels={async () => {
            speakerError = null;
            downloading = { ...downloading, 'speaker-separation': 0 };
            try {
              await bridge.downloadSpeakerModels();
            } catch (error) {
              downloading = withoutModel(downloading, 'speaker-separation');
              speakerError = errorMessage(error);
            }
          }}
          onCancel={() => cancelActiveJob(meeting.id)}
          onRetry={() => bridge.retryActiveJob(meeting.id)}
          onUpdateLanguage={(language) => bridge.updateMeetingLanguage(meeting.id, language)}
          onConfirmDuplicate={() => bridge.confirmDuplicateImport(meeting.id)}
          onReselectSource={() => bridge.reselectImportSource(meeting.id)}
          onRename={(title) => bridge.updateMeetingTitle(meeting.id, title)}
        />
      {:else if route.name === 'recording' && meeting}
        <RecordingView
          {meeting}
          onNavigate={navigate}
          status={recording}
          onStart={async (meetingId: string) => {
            await bridge.startRecording(meetingId);
            // Asked for at once rather than at the next idle tick: a recording that
            // takes ten seconds to admit it is running is its own small dishonesty.
            await pollRecording();
          }}
          onCheckPermissions={() => bridge.recordingPermissions()}
          onOpenSettings={(pane) => bridge.openPrivacySettings(pane)}
          onStop={async () => {
            await bridge.stopRecording();
            await pollRecording();
          }}
        />
      {:else if route.name === 'recording-review' && meeting}
        <RecordingReviewView
          {meeting}
          review={recordingReview}
          onNavigate={navigate}
          onSave={(edits) => bridge.setRecordingEdits(meeting.id, edits)}
          onContinue={() => navigate({ name: 'meeting', meetingId: meeting.id })}
        />
      {:else if route.name === 'transcript' && project && meeting}
        <TranscriptView
          {protocolStyle}
          onExportTranscript={async (format: 'markdown' | 'text') => {
            const held = snapshot?.transcripts[meeting.id] ?? null;
            if (!held || !project) return;
            // Built here from the same document the screen is showing, and
            // written by the same command that saves a Word file. A transcript
            // rendered in Rust would be a second renderer to keep in agreement
            // with this one, and the first would lose.
            const context = {
              meetingTitle: meeting.title,
              projectName: project.name,
              occurredAt: meeting.occurredAt,
            };
            const rendered =
              format === 'markdown'
                ? transcriptToMarkdown(held, context)
                : transcriptToText(held, context);
            const saved = await bridge.exportProtocolBytes(
              new TextEncoder().encode(rendered),
              `${meeting.title} transcript`,
              format === 'markdown' ? 'md' : 'txt',
              format === 'markdown' ? 'Markdown' : $t.shell.formatPlainText,
            );
            if (saved) announcement = $t.shell.transcriptExported;
            else if (!isDesktop)
              announcement = $t.shell.exportNeedsDesktop(
                format === 'markdown' ? 'Markdown' : $t.shell.formatPlainText,
              );
          }}
          onLoadAudio={(meetingId: string) => bridge.getMeetingAudio(meetingId)}
          onFindIntroductions={(meetingId: string) => bridge.findIntroductions(meetingId)}
          projectHasNames={Boolean(
            snapshot?.vocabulary.some((entry) => entry.projectId === project?.id),
          )}
          onFindNameCandidates={(meetingId: string) => bridge.findNameCandidates(meetingId)}
          onProposeCorrections={(meetingId: string) => bridge.proposeCorrections(meetingId)}
          onPreviewCorrection={(meetingId: string, wrong: string, right: string) =>
            bridge.previewCorrection(meetingId, wrong, right)}
          onApplyCorrection={(meetingId: string, correction: AppliedCorrection) =>
            bridge.applyCorrection(meetingId, correction)}
          {project}
          {meeting}
          transcript={snapshot.transcripts[meeting.id] ?? null}
          job={snapshot.jobs.find((job) => job.meetingId === meeting.id) ?? snapshot.activeJob}
          onNavigate={navigate}
          onGenerate={() => bridge.startGeneration(meeting.id)}
          onCancel={() => cancelActiveJob(meeting.id)}
          onRetry={() => bridge.retryActiveJob(meeting.id)}
          onRerunTranscription={(speakers) => bridge.startTranscription(meeting.id, speakers)}
          onUpdateLanguage={(language) => bridge.updateMeetingLanguage(meeting.id, language)}
          styles={snapshot.styles}
          onUpdateStyle={(styleId) => bridge.updateMeetingStyle(meeting.id, styleId)}
          onDeleteSegment={(segmentId) => bridge.deleteTranscriptSegment(meeting.id, segmentId)}
          onUpdateSegment={(segmentId, text) =>
            bridge.updateTranscriptSegment(meeting.id, segmentId, text)}
          onUpdateSpeaker={(speaker, replacement) =>
            bridge.renameTranscriptSpeaker(meeting.id, speaker, replacement)}
        />
      {:else if route.name === 'protocol' && project && meeting && protocol && protocolStyle}
        <ProtocolView
          {project}
          {meeting}
          {protocol}
          style={protocolStyle}
          onNavigate={navigate}
          onSave={(markdown) => bridge.autosaveProtocol(meeting.id, markdown)}
          onCreateRevision={() => bridge.createProtocolRevision(meeting.id)}
          onMarkReviewed={() => bridge.markProtocolReviewed(meeting.id)}
          onRestoreRevision={(revisionId) => bridge.restoreProtocolRevision(meeting.id, revisionId)}
          onExport={exportProtocol}
          exportNotice={exportMeetingId === meeting.id ? exportNotice : ''}
          {exportBusy}
          {exportHasError}
          onSetAppearance={(appearance) => bridge.setProjectAppearance(project.id, appearance)}
          onSetFurniture={(furniture) => bridge.setProjectFurniture(project.id, furniture)}
          transcript={snapshot.transcripts[meeting.id] ?? null}
          onPreviewReplacement={(text: string, wrong: string, right: string) =>
            bridge.previewNameReplacement(text, wrong, right)}
          presets={appearancePresets}
          onApplyPreset={(presetId: string) => bridge.applyAppearancePreset(project.id, presetId)}
          {defaultExport}
          onDeletePreset={async (presetId: string) => {
            appearancePresets = await bridge.deleteAppearancePreset(presetId);
          }}
          onSavePreset={async (name: string) => {
            appearancePresets = await bridge.saveAppearancePreset(
              name,
              `Saved from ${project.name}.`,
              project.appearance,
              project.furniture,
            );
          }}
          setAside={protocolSetAside}
          onSectionsChanged={async (markdown: string, stash: SetAsideSection[]) => {
            await bridge.setProtocolSections(meeting.id, markdown, stash);
            protocolSetAside = stash;
          }}
          onRefine={(passage: string, instruction: string) =>
            bridge.refinePassage(meeting.id, passage, instruction)}
        />
      {:else if route.name === 'styles' || route.name === 'vocabulary'}
        <LibraryView
          kind={route.name}
          styles={snapshot.styles}
          vocabulary={snapshot.vocabulary}
          projects={snapshot.projects}
          onOpenStyle={(styleId: string) => bridge.protocolStyleDetail(styleId)}
          onDuplicateStyle={(styleId: string, name: string) =>
            bridge.duplicateProtocolStyle(styleId, name)}
          onUpdateStyle={(styleId: string, edit: StyleEdit) =>
            bridge.updateProtocolStyle(styleId, edit)}
          onDeleteStyle={(styleId: string) => bridge.deleteProtocolStyle(styleId)}
          onSaveTerm={(entry) => bridge.saveVocabularyEntry(entry)}
          onDeleteTerm={(entryId) => bridge.deleteVocabularyEntry(entryId)}
        />
      {:else if route.name === 'settings'}
        <SettingsView
          initialSection={demoSettingsSection}
          {windowControlsChoice}
          windowControlsAvailable={windowChrome === 'linux-integrated' ||
            windowChrome === 'linux-borderless'}
          onChooseWindowControls={chooseWindowControls}
          {theme}
          {themeChoice}
          {runtimeStatus}
          {runtimeError}
          {speakerStatus}
          {speakerError}
          {providerStatus}
          {connections}
          {activatingConnectionId}
          {modelTerms}
          {externalModels}
          {discoveredModels}
          hashProgress={externalHashProgress}
          {generationStatus}
          onConfigureGeneration={async (model) => {
            try {
              generationStatus = await bridge.configureGenerationModel(model);
              providerStatus = await bridge.getProtocolProviderStatus();
              providerError = null;
            } catch (error) {
              providerError = errorMessage(error);
            }
          }}
          onAddExternalModel={async (path) => {
            try {
              await bridge.addExternalModel(path);
              await refreshGenerationModels();
              modelError = null;
            } catch (error) {
              modelError = errorMessage(error);
            } finally {
              externalHashProgress = null;
            }
          }}
          onRemoveExternalModel={async (id) => {
            try {
              await bridge.removeExternalModel(id);
              await refreshGenerationModels();
              modelError = null;
            } catch (error) {
              modelError = errorMessage(error);
            }
          }}
          onAcceptLicence={acceptLicence}
          {capability}
          {downloading}
          {modelError}
          {providerError}
          {downloadErrors}
          nextJobOutcome={snapshot.nextJobOutcome}
          onChooseTheme={chooseTheme}
          onSetNextJobOutcome={(outcome: FakeJobOutcome) => bridge.setNextJobOutcome(outcome)}
          onSelectPreset={async (preset: TranscriptionPreset) => {
            try {
              capability = await bridge.setTranscriptionPreset(preset);
              modelError = null;
              runtimeStatus = await bridge.getTranscriptionRuntimeStatus();
            } catch (error) {
              modelError = errorMessage(error);
            }
          }}
          onDownloadModel={downloadModel}
          onCancelDownload={cancelModelDownload}
          onRemoveModel={async (modelId: string) => {
            try {
              capability = await bridge.removeTranscriptionModel(modelId);
              modelError = null;
              runtimeStatus = await bridge.getTranscriptionRuntimeStatus();
            } catch (error) {
              modelError = errorMessage(error);
            }
          }}
          onRemoveGenerationModel={async (modelId: string) => {
            try {
              await bridge.removeGenerationModel(modelId);
              await refreshGenerationModels();
              modelError = null;
            } catch (error) {
              modelError = errorMessage(error);
            }
          }}
          {defaultExport}
          onChooseDefaultExport={(format: ExportFormat) => {
            defaultExport = format;
            localStorage.setItem('localog-default-export', format);
          }}
          {workspacePath}
          onRevealWorkspace={() => bridge.revealWorkspace()}
          onArchivedWork={() => bridge.archivedWork()}
          onUnarchiveProject={(projectId) => bridge.setProjectArchived(projectId, false)}
          onUnarchiveMeeting={(meetingId) => bridge.setMeetingArchived(meetingId, false)}
          onCreateBackup={(parent, folderName) => bridge.createBackup(parent, folderName)}
          onInspectBackup={(folder) => bridge.inspectBackup(folder)}
          onRestoreBackup={(folder) => bridge.restoreBackup(folder)}
          onWorkspaceUsage={() => bridge.workspaceUsage()}
          onFreePreparedAudio={() => bridge.freePreparedAudio()}
          onConfigureRuntime={async (executablePath) => {
            try {
              runtimeStatus = await bridge.configureTranscriptionRuntime(executablePath);
              runtimeError = null;
            } catch (error) {
              runtimeError = errorMessage(error);
            }
          }}
          onRefreshSpeaker={async () => {
            try {
              speakerStatus = await bridge.getSpeakerSeparationStatus();
              speakerError = null;
            } catch (error) {
              speakerError = errorMessage(error);
            }
          }}
          onDownloadSpeaker={async () => {
            speakerError = null;
            downloading = { ...downloading, 'speaker-separation': 0 };
            try {
              await bridge.downloadSpeakerModels();
              // The browser preview has no native downloader; complete the fake path
              // immediately so its progress state cannot remain stuck at 0%.
              if (!workspaceStore) {
                speakerStatus = {
                  ...speakerStatus,
                  modelsInstalled: true,
                  runtimeConfigured: true,
                  runtimeHealthy: true,
                  runtimeVersion: 'Synthetic runtime',
                  runtimePath: speakerStatus.runtimePath,
                };
                downloading = withoutModel(downloading, 'speaker-separation');
              }
            } catch (error) {
              downloading = withoutModel(downloading, 'speaker-separation');
              speakerError = errorMessage(error);
            }
          }}
          onRefreshProvider={async () => {
            try {
              providerStatus = await bridge.getProtocolProviderStatus();
              providerError = null;
            } catch (error) {
              providerError = errorMessage(error);
            }
          }}
          onConfigureProvider={async (model) => {
            try {
              providerStatus = await bridge.configureProtocolProvider(model);
              // Each model chosen on a server is its own card, so models on the
              // same server can be switched between. The acknowledgment comes
              // from any card already saved for that address.
              const acknowledged = connections.some(
                (c) => c.address === providerStatus.endpoint && c.acknowledged,
              );
              if (providerStatus.customEndpoint && providerStatus.endpoint && model) {
                connections = await bridge.saveProtocolConnection(
                  providerStatus.endpoint,
                  providerStatus.endpointFormat ?? '',
                  model,
                  acknowledged,
                );
              }
              generationStatus = await bridge.getGenerationRuntimeStatus();
              providerError = null;
            } catch (error) {
              providerError = errorMessage(error);
            }
          }}
          onConfigureEndpoint={async (endpoint, acknowledged, apiKey) => {
            try {
              providerStatus = await bridge.configureProtocolEndpoint(
                endpoint,
                acknowledged,
                apiKey,
              );
              // A connected server is remembered as a card, so it can be
              // switched back to without retyping anything. Re-connecting an
              // address already saved keeps its remembered acknowledgment and
              // model; a fresh connection records the model only when the
              // server actually lists it.
              if (providerStatus.customEndpoint && providerStatus.endpoint) {
                const existing = connections.find((c) => c.address === providerStatus.endpoint);
                const selected = providerStatus.selectedModel;
                const listed =
                  selected && providerStatus.models.some((m) => m.name === selected)
                    ? selected
                    : '';
                connections = await bridge.saveProtocolConnection(
                  providerStatus.endpoint,
                  providerStatus.endpointFormat ?? '',
                  existing?.model ?? listed,
                  acknowledged || (existing?.acknowledged ?? false),
                );
              }
              providerError = null;
            } catch (error) {
              providerError = errorMessage(error);
            }
          }}
          onUseConnection={async (connection) => {
            // Marked at once; the roundtrips below confirm or roll back.
            activatingConnectionId = connection.id;
            providerError = null;
            try {
              providerStatus = await bridge.configureProtocolEndpoint(
                connection.address,
                connection.acknowledged,
                null,
              );
              // A connection without a chosen model activates the server and
              // leaves the choice to the dropdown, rather than clearing it.
              if (connection.model) {
                providerStatus = await bridge.configureProtocolProvider(connection.model);
              }
              generationStatus = await bridge.getGenerationRuntimeStatus();
            } catch (error) {
              providerError = errorMessage(error);
            } finally {
              activatingConnectionId = null;
            }
          }}
          onDeleteConnection={async (id) => {
            try {
              connections = await bridge.deleteProtocolConnection(id);
              providerStatus = await bridge.getProtocolProviderStatus();
              generationStatus = await bridge.getGenerationRuntimeStatus();
              providerError = null;
            } catch (error) {
              providerError = errorMessage(error);
            }
          }}
          onClearEndpointKey={async () => {
            try {
              providerStatus = await bridge.clearProtocolEndpointKey();
              providerError = null;
            } catch (error) {
              providerError = errorMessage(error);
            }
          }}
        />
      {:else}
        <StartView
          onNavigate={navigate}
          {capability}
          {downloading}
          {modelError}
          providerStatus={generationStatus.active === true ? generationStatus : providerStatus}
          {downloadErrors}
          onDownloadModel={downloadModel}
          onCancelDownload={cancelModelDownload}
        />
      {/if}
    </div>
  {:else if startupError}
    <main class="startup-failure" id="main-content">
      <p class="eyebrow">{$t.shell.workspace}</p>
      <h1 tabindex="-1">{$t.shell.workspaceFailed}</h1>
      <p>{startupError} {$t.shell.workspaceFailedDetail}</p>
      <button class="secondary-action" onclick={() => window.location.reload()}
        >{$t.shell.tryAgain}</button
      >
    </main>
  {:else}
    <div class="app-loading" aria-live="polite">
      <span class="processing-dot"></span>{$t.shell.preparingWorkspace}
    </div>
  {/if}
</div>

<p class="sr-only" aria-live="polite">{announcement}</p>
