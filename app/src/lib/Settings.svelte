<script lang="ts">
  import { onMount } from "svelte";
  import { m } from "./paraglide/messages.js";
  import { clampSize, FALLBACK } from "./codefont.svelte";
  import Hotkeys from "./Hotkeys.svelte";
  import SnippetWriter from "./SnippetWriter.svelte";
  import {
    autostartEnabled,
    checkUpdates,
    getOnboarding,
    parseGlobs,
    saveSettings,
    setAutostart,
    updateStatus,
    type Onboarding,
    type Settings,
    type UpdateStatus,
  } from "./settings";

  interface Props {
    settings: Settings;
    onsaved: (settings: Settings) => void;
    onwizard: () => void;
    onclose: () => void;
  }
  let { settings, onsaved, onwizard, onclose }: Props = $props();

  let updates = $state<UpdateStatus>();
  let checking = $state(false);
  let upToDate = $state(false);
  onMount(() => {
    updateStatus().then((status) => (updates = status ?? undefined), () => {});
  });
  async function checkNow() {
    checking = true;
    upToDate = false;
    error = "";
    try {
      const version = await checkUpdates();
      upToDate = !version;
      updates = (await updateStatus()) ?? updates;
    } catch (failure) {
      error = String(failure);
    } finally {
      checking = false;
    }
  }

  const fonts = [
    "Cascadia Code",
    "Cascadia Mono",
    "JetBrains Mono",
    "Fira Code",
    "Source Code Pro",
    "Consolas",
    "Menlo",
    "Monaco",
    "Courier New",
  ];
  // svelte-ignore state_referenced_locally
  let draft = $state<Settings>(structuredClone($state.snapshot(settings)));
  // svelte-ignore state_referenced_locally
  let globs = $state(settings.indentation_sensitive.join("\n"));
  let autostart = $state(false);
  let info = $state<Onboarding>();
  let adding = $state(false);
  let hotkeys = $state(false);
  let snippet = $state("");
  let saved = $state(false);
  let error = $state("");

  onMount(() => {
    autostartEnabled().then((on) => (autostart = on), () => {});
    getOnboarding().then((i) => {
      info = i;
      snippet = i.snippet;
    }, () => {});
  });

  const channels: [keyof Settings["feedback_channels"], () => string][] = [
    ["queue", m.channel_queue],
    ["copy_prompt", m.channel_copy_prompt],
    ["pr_comment", m.channel_pr_comment],
    ["request_changes", m.channel_request_changes],
  ];

  async function save() {
    saved = false;
    try {
      const next = { ...$state.snapshot(draft), indentation_sensitive: parseGlobs(globs) };
      next.retention_days = Math.max(0, Math.floor(Number(next.retention_days) || 0));
      await saveSettings(next);
      await setAutostart(autostart);
      onsaved(next);
      saved = true;
      error = "";
    } catch (e) {
      error = String(e);
    }
  }

  function keydown(event: KeyboardEvent) {
    if (event.key === "Escape" && !event.defaultPrevented) {
      if (hotkeys) hotkeys = false;
      else onclose();
    }
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
      event.preventDefault();
      void save();
    }
  }
</script>

<svelte:window onkeydown={keydown} />

{#if hotkeys}
  <Hotkeys onback={() => (hotkeys = false)} />
{:else}
<section class="settings">
  <h1>{m.settings_title()}</h1>

  <label>
    {m.setting_when_closed()}
    <select bind:value={draft.when_app_closed}>
      <option value="launch">{m.when_closed_launch()}</option>
      <option value="wait">{m.when_closed_wait()}</option>
    </select>
  </label>
  <label>
    {m.setting_theme()}
    <select bind:value={draft.theme}>
      <option value="system">{m.theme_system()}</option>
      <option value="light">{m.theme_light()}</option>
      <option value="dark">{m.theme_dark()}</option>
      <option value="high_contrast">{m.theme_high_contrast()}</option>
    </select>
  </label>
  <label><input type="checkbox" bind:checked={draft.split_view} /> {m.setting_split()}</label>
  <fieldset class="code">
    <label>
      {m.setting_code_font()}
      <input
        type="text"
        list="code-fonts"
        placeholder="Cascadia Code"
        bind:value={draft.code_font}
      />
      <datalist id="code-fonts">
        {#each fonts as font (font)}<option value={font}></option>{/each}
      </datalist>
    </label>
    <label>
      {m.setting_code_size()}
      <input
        type="number"
        min="8"
        max="32"
        value={draft.code_font_size}
        onchange={(event) => (draft.code_font_size = clampSize(Number(event.currentTarget.value)))}
      />
    </label>
    <label>
      <input type="checkbox" bind:checked={draft.code_ligatures} />
      {m.setting_ligatures()}
    </label>
    <p
      class="preview"
      aria-label={m.code_preview()}
      style:font-family={draft.code_font.trim()
        ? `"${draft.code_font.trim().replace(/["\\]/g, "")}", ${FALLBACK}`
        : FALLBACK}
      style:font-size="{draft.code_font_size}px"
      style:font-variant-ligatures={draft.code_ligatures ? "normal" : "none"}
    >
      const arrow = (a, b) =&gt; a !== b &amp;&amp; a &lt;= b; // -&gt; =&gt; != &lt;= ===
    </p>
  </fieldset>
  <label>
    <input type="checkbox" bind:checked={draft.notifications} />
    {m.setting_notifications()}
  </label>
  <label><input type="checkbox" bind:checked={autostart} /> {m.setting_autostart()}</label>
  <label>
    {m.setting_retention()}
    <input type="number" min="0" bind:value={draft.retention_days} />
  </label>
  <label>
    {m.setting_sensitive()}
    <textarea rows="3" bind:value={globs}></textarea>
  </label>
  <fieldset>
    <legend>{m.setting_channels()}</legend>
    {#each channels as [key, label] (key)}
      <label><input type="checkbox" bind:checked={draft.feedback_channels[key]} /> {label()}</label>
    {/each}
  </fieldset>

  {#if updates?.enabled}
    <div class="updates">
      <button onclick={checkNow} disabled={checking}>
        {checking ? m.update_checking() : m.update_check()}
      </button>
      {#if updates.version}
        <span role="status">{m.update_waiting({ version: updates.version })}</span>
      {:else if upToDate}
        <span role="status">{m.update_latest()}</span>
      {/if}
    </div>
  {/if}

  <div class="buttons">
    <button onclick={save} title="Ctrl+S">{m.save()}</button>
    <button onclick={onwizard}>{m.run_wizard()}</button>
    <button onclick={() => (hotkeys = true)}>{m.hotkeys_button()}</button>
    <button onclick={() => (adding = !adding)} aria-expanded={adding}>{m.add_to_project()}</button>
    <button title="{m.close()} (Esc)" onclick={onclose}>{m.close()}</button>
  </div>
  {#if saved}<p role="status">{m.settings_saved()}</p>{/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if adding && info}
    <SnippetWriter agents={info.agents} bind:snippet projectOnly />
  {/if}
</section>
{/if}

<style>
  .settings {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 0 20px 20px;
    max-width: 640px;
    overflow: auto;
  }
  label {
    display: block;
  }
  select,
  textarea,
  input[type="text"],
  input[type="number"] {
    display: block;
    margin-top: 2px;
  }
  textarea {
    width: 100%;
    box-sizing: border-box;
  }
  .preview {
    margin: 6px 0 0;
    padding: 8px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    white-space: pre-wrap;
  }
  fieldset label {
    display: block;
  }
  .updates {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .error {
    color: var(--danger);
  }
</style>
