<script lang="ts">
  // Offered where reading a database failed because there is no pg_dump: downloads the portable
  // PostgreSQL client tools into Tuskwright's data folder, then retries.
  import { api } from './api';
  import { toast, fail } from './toast.svelte';

  let { error, onready }: { error: string; onready: () => void } = $props();
  let busy = $state(false);

  /** The engine's hint (`live::PG_DUMP_MISSING`). */
  const needsPgDump = (e: string) => e.includes('needs pg_dump');

  async function download() {
    busy = true;
    try {
      const s = await api.pgToolsInstall();
      toast(`${s.version ?? 'pg_dump'} is ready`);
      onready();
    } catch (e) {
      fail(e);
    } finally {
      busy = false;
    }
  }
</script>

{#if needsPgDump(error)}
  <div class="pgtools">
    <p>
      Tuskwright can download the PostgreSQL 18 client tools (<code>pg_dump</code>, <code>psql</code>,
      <code>pg_restore</code>; 40–90 MB) into its own folder. Nothing else on this computer changes.
    </p>
    <button class="btn primary" disabled={busy} onclick={download}>
      {#if busy}<span class="spinner"></span> Downloading…{:else}Download client tools{/if}
    </button>
  </div>
{/if}

<style>
  .pgtools { display: grid; gap: 8px; justify-items: start; padding: 10px 12px; border: 1px solid var(--border); border-radius: 8px; background: var(--surface); color: var(--text); font-size: 12.5px; }
  .pgtools p { margin: 0; color: var(--muted); font-family: inherit; white-space: normal; }
  code { font: 11.5px var(--mono); color: var(--text); }
</style>
