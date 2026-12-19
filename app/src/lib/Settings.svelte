<script lang="ts">
  import { onMount } from "svelte";
  import { m } from "./paraglide/messages.js";
  import SnippetWriter from "./SnippetWriter.svelte";
  import {
    autostartEnabled,
    getOnboarding,
    parseGlobs,
    saveSettings,
    setAutostart,
    type Onboarding,
    type Settings,
  } from "./settings";

  interface Props {
    settings: Settings;
    onsaved: (settings: Settings) => void;
    onwizard: () => void;
    onclose: () => void;
  }
  let { settings, onsaved, onwizard, onclose }: Props = $props();

  // svelte-ignore state_referenced_locally
  let draft = $state<Settings>(structuredClone($state.snapshot(settings)));
  // svelte-ignore state_referenced_locally
  let globs = $state(settings.indentation_sensitive.join("\n"));
  let autostart = $state(false);
  let info = $state<Onboarding>();
  let adding = $state(false);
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
</script>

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

  <div class="buttons">
    <button onclick={save}>{m.save()}</button>
    <button onclick={onwizard}>{m.run_wizard()}</button>
    <button onclick={() => (adding = !adding)} aria-expanded={adding}>{m.add_to_project()}</button>
    <button onclick={onclose}>{m.close()}</button>
  </div>
  {#if saved}<p role="status">{m.settings_saved()}</p>{/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if adding && info}
    <SnippetWriter agents={info.agents} bind:snippet projectOnly />
  {/if}
</section>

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
  input[type="number"] {
    display: block;
    margin-top: 2px;
  }
  textarea {
    width: 100%;
    box-sizing: border-box;
  }
  fieldset label {
    display: block;
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .error {
    color: #d1242f;
  }
</style>
