<script lang="ts">
  import type {
    DiscoveredModel,
    ExternalModel,
    ModelTerms,
    ProtocolProviderStatus,
  } from '../workflow/types';
  import { memoryClasses, modelLadder, withoutModel } from '../models/modelLadder';
  import { formatModelSize } from '../models/modelSize';
  import { openDialog } from '../platform/fileDialog';
  import { strings, t } from '../i18n';
  import { errorMessage } from '../errors';
  import Icon from './Icon.svelte';
  import ModelCard from './ModelCard.svelte';
  import ModelClass from './ModelClass.svelte';

  export let terms: ModelTerms[];
  export let status: ProtocolProviderStatus;
  export let providerStatus: ProtocolProviderStatus;
  export let memoryGb: number | null;
  export let downloading: Record<string, number>;
  export let downloadErrors: Record<string, string> = {};
  export let onAcceptLicence: (model: string) => Promise<void>;
  export let onDownloadModel: (model: string) => Promise<void>;
  export let onCancelDownload: (model: string) => Promise<void>;
  export let onChoose: (model: string) => Promise<void>;
  export let onChooseProvider: (model: string) => Promise<void>;
  export let onRemoveModel: (modelId: string) => Promise<void> = async () => undefined;
  export let externalModels: ExternalModel[] = [];
  export let discoveredModels: DiscoveredModel[] = [];
  export let onAddExternalModel: (path: string) => Promise<void> = async () => undefined;
  export let onRemoveExternalModel: (id: string) => Promise<void> = async () => undefined;
  export let hashProgress: { path: string; percent: number } | null = null;

  $: ladder = modelLadder(terms, providerStatus.models, memoryGb);
  $: groups = memoryClasses(ladder);
  $: recommended = ladder.find((model) => model.recommended) ?? null;
  $: recommendedId = recommended?.entry.id ?? null;
  $: more = withoutModel(groups, recommendedId ?? '');
  $: selected = status.selectedModel ?? providerStatus.selectedModel;
  $: selectedIsListed =
    selected === null ||
    ladder.some(
      (model) => model.bundled?.modelId === selected || model.provider?.name === selected,
    ) ||
    externalModels.some((model) => model.id === selected);
  $: shared = {
    status,
    providerStatus,
    downloading,
    onAcceptLicence,
    onDownloadModel,
    onCancelDownload,
    onChoose,
    onChooseProvider,
    onRemoveModel,
    downloadErrors,
  };

  /// The backend's own facts about a registered file — whether it is still
  /// there at its registered size, and the memory class estimated from that
  /// size — read from the terms the same list call already carries.
  function termsFor(id: string): ModelTerms | undefined {
    return terms.find((term) => term.modelId === id);
  }

  /// The path of the file currently being hashed, if any — picked through the
  /// dialog or added from the discovered list. Hashing a large model takes
  /// half a minute, so the button that started it says so rather than looking
  /// broken, and no second add starts meanwhile.
  let addingPath: string | null = null;

  async function addExternal(path: string) {
    addingPath = path;
    try {
      await onAddExternalModel(path);
    } finally {
      addingPath = null;
    }
  }

  /// The busy label carries the live percentage once the backend reports it:
  /// half a minute of a motionless "reading" label looks broken.
  $: addingText =
    addingPath === null
      ? ''
      : `${$t.settings.hashingModelFile}${
          hashProgress?.path === addingPath ? ` — ${Math.round(hashProgress.percent)}%` : ''
        }`;

  async function pickExternalModel() {
    const path = await openDialog({
      multiple: false,
      directory: false,
      title: strings().settings.useModelFileFromDisk,
      filters: [{ name: strings().settings.ggufFile, extensions: ['gguf'] }],
    });
    if (!path || typeof path !== 'string') return;
    await addExternal(path);
  }
</script>

<section aria-label={$t.settings.curatedModels}>
  <p class="model-kicker">{$t.settings.curatedModels}</p>
  <p class="setting-hint">{$t.settings.downloadIntro}</p>
  <p class="setting-hint">
    {memoryGb === null ? $t.settings.memoryUnknown : $t.settings.memoryReported(memoryGb)}
  </p>
  {#if memoryGb !== null && memoryGb <= 8}<p class="setting-hint">{$t.settings.memoryTight}</p>{/if}
  {#if memoryGb !== null && memoryGb < 8}<p class="setting-hint">
      {$t.settings.memoryBelowMinimum}
    </p>{/if}
  <p class="setting-hint">{$t.settings.qualityCaution}</p>
  {#if !status.serverReachable}<p class="setting-hint">{errorMessage(status.message)}</p>{/if}

  {#if recommended}
    <section class="recommended-models" aria-label={$t.settings.recommendedForMachine}>
      <p class="model-kicker">{$t.settings.recommendedForMachine}</p>
      <div class="model-catalog">
        <ModelCard option={recommended} {...shared} />
      </div>
    </section>
  {/if}

  {#if selected !== null && !selectedIsListed}<p class="setting-hint">
      {$t.settings.selectedModelNotOffered}
    </p>{/if}

  {#if more.length}
    <p class="model-kicker more-models">{$t.settings.moreModels}</p>
  {/if}
  {#each more as group (group.minimumMemoryGb)}
    <ModelClass {...shared} {group} />
  {/each}

  <p class="model-kicker more-models">{$t.settings.fromDisk}</p>
  <p class="setting-hint">{$t.settings.externalModelsIntro}</p>
  {#if externalModels.length}
    <div class="model-catalog">
      {#each externalModels as external (external.id)}
        {@const info = termsFor(external.id)}
        {@const installed = info?.installed === true}
        {@const minimumMemoryGb = info?.minimumMemoryGb ?? null}
        {@const fits = memoryGb === null || minimumMemoryGb === null || memoryGb >= minimumMemoryGb}
        {@const isSelected = status.active !== false && status.selectedModel === external.id}
        <article class="model-card" class:active={isSelected}>
          <div class="model-card-copy">
            <div class="model-card-heading">
              <h3>{external.name}</h3>
              <span class="model-badge quiet">{$t.settings.fromDisk}</span>
            </div>
            <div class="model-meta">
              <span>{formatModelSize(external.byteCount)}</span>
              <span>{external.path}</span>
            </div>
            {#if !fits && minimumMemoryGb !== null}<p class="setting-hint">
                {$t.settings.memoryTooSmall(minimumMemoryGb)}
              </p>{/if}
          </div>
          <div class="model-card-action">
            <span class="model-status"
              >{installed
                ? $t.settings.modelStatus.installed
                : $t.settings.modelStatus.notInstalled}</span
            >
            <button
              class="secondary-action"
              disabled={isSelected || !installed || !fits || !status.serverReachable}
              onclick={() => onChoose(external.id)}
              >{isSelected ? $t.settings.modelSelected : $t.settings.useThisModel}</button
            >
            <button
              class="quiet-action"
              aria-label={$t.settings.removeExternalModel}
              title={$t.settings.removeExternalModel}
              onclick={() => onRemoveExternalModel(external.id)}
              ><Icon name="close" size={14} /></button
            >
          </div>
        </article>
      {/each}
    </div>
  {/if}
  <details class="advanced-disclosure found-on-this-computer">
    <summary>{$t.settings.foundOnThisComputer}</summary>
    {#if discoveredModels.length}
      <div class="model-catalog">
        {#each discoveredModels as candidate (candidate.path)}
          <article class="model-card">
            <div class="model-card-copy">
              <div class="model-card-heading">
                <h3>{candidate.name}</h3>
              </div>
              <div class="model-meta">
                <span>{formatModelSize(candidate.byteCount)}</span>
                <span>{candidate.path}</span>
              </div>
            </div>
            <div class="model-card-action">
              <button
                class="secondary-action"
                disabled={addingPath !== null}
                onclick={() => addExternal(candidate.path)}
                >{addingPath === candidate.path ? addingText : $t.settings.addThisModel}</button
              >
            </div>
          </article>
        {/each}
      </div>
    {/if}
    <p class="picker-row">
      <button class="secondary-action" disabled={addingPath !== null} onclick={pickExternalModel}>
        {addingPath !== null ? addingText : $t.settings.useModelFileFromDisk}
      </button>
    </p>
  </details>
</section>
