<script lang="ts">
  // Edits the environments in promotion order (ADR-022). An environment can wait for its
  // connection: leave the URL empty.
  import type { Env } from './envs';
  let { envs = $bindable() }: { envs: Env[] } = $props();

  function up(i: number) {
    [envs[i - 1], envs[i]] = [envs[i], envs[i - 1]];
  }
</script>

<ol class="envs">
  {#each envs as e, i (i)}
    <li>
      <span class="n">{i + 1}</span>
      <input class="name" bind:value={e.name} placeholder="name" spellcheck="false" aria-label="Environment {i + 1} name" />
      {#if e.provider}
        <span class="url at" title="Set in .tuskwright/environments.json">{e.provider}: {e.provider_resource_id}</span>
      {:else}
      <input class="url" bind:value={e.url} placeholder="postgres://user@host/db (later)" spellcheck="false" aria-label="{e.name || `Environment ${i + 1}`} connection" />
      {/if}
      <button class="btn ghost icon" title="Move up" aria-label="Move {e.name} up" disabled={i === 0} onclick={() => up(i)}>↑</button>
      <button class="btn ghost icon" title="Remove" aria-label="Remove {e.name}" onclick={() => envs.splice(i, 1)}>×</button>
    </li>
  {/each}
</ol>
<button class="link" onclick={() => envs.push({ name: '', url: '' })}>+ Add environment</button>
<p class="hint">Changes are promoted down this list. Connections are saved in the project without passwords; passwords stay on this computer.</p>

<style>
  .envs { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
  li { display: grid; grid-template-columns: 18px 110px minmax(0, 1fr) auto auto; gap: 6px; align-items: center; }
  .n { color: var(--faint); font-size: 12px; text-align: right; }
  input { min-width: 0; height: 32px; padding: 0 8px; border: 1px solid var(--border); border-radius: 7px; background: var(--surface); color: var(--text); }
  .at { align-self: center; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .url { font: 12px var(--mono); }
  .hint { font-size: 12px; }
  .link { border: 0; background: none; color: var(--accent); font-size: 12.5px; padding: 0; justify-self: start; }
</style>
