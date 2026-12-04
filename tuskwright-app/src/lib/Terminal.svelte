<script lang="ts">
  // A shell in the project folder (PowerShell on Windows, $SHELL elsewhere), drawn by xterm.js.
  // Recreate it (`{#key}`) to restart the shell.
  import { onMount } from 'svelte';
  import { Terminal } from '@xterm/xterm';
  import { FitAddon } from '@xterm/addon-fit';
  import '@xterm/xterm/css/xterm.css';
  import { term } from './api';
  import { errText } from './toast.svelte';

  let { dir, onexit }: { dir: string; onexit?: (why: string) => void } = $props();
  let el: HTMLDivElement;

  const dark = () => {
    const t = document.documentElement.dataset.theme;
    return t ? t === 'dark' : matchMedia('(prefers-color-scheme: dark)').matches;
  };
  /** ANSI colors that stay readable on a light background (shells pick theirs for dark ones). */
  const light = {
    black: '#1f2328', red: '#cf222e', green: '#116329', yellow: '#7d5b00', blue: '#0969da', magenta: '#8250df', cyan: '#1b7c83', white: '#57606a',
    brightBlack: '#57606a', brightRed: '#a40e26', brightGreen: '#1a7f37', brightYellow: '#6c4a00', brightBlue: '#0550ae', brightMagenta: '#6639ba', brightCyan: '#0e5f66', brightWhite: '#424a53'
  };

  onMount(() => {
    const css = getComputedStyle(document.documentElement);
    const v = (n: string) => css.getPropertyValue(n).trim() || undefined;
    const xt = new Terminal({
      fontFamily: v('--mono') ?? 'monospace',
      fontSize: 12.5,
      cursorBlink: true,
      theme: { background: v('--surface'), foreground: v('--text'), cursor: v('--accent'), selectionBackground: v('--selection'), ...(dark() ? {} : light) }
    });
    const fit = new FitAddon();
    xt.loadAddon(fit);
    xt.open(el);
    fit.fit();

    let id = '';
    let alive = true;
    // Keystrokes go out one request at a time, in order.
    let pending = '';
    let sending = false;
    async function flush() {
      if (sending || !id) return;
      sending = true;
      while (pending && alive) {
        const text = pending;
        pending = '';
        await term.write(id, text).catch(() => {});
      }
      sending = false;
    }
    const input = xt.onData((d) => {
      pending += d;
      flush();
    });

    (async () => {
      try {
        id = await term.open(dir, xt.cols, xt.rows);
        if (!alive) return term.close(id);
        flush();
        while (alive) {
          const r = await term.read(id);
          if (r.text) xt.write(r.text);
          if (r.closed) return onexit?.('The shell has exited.');
        }
      } catch (e) {
        if (alive) onexit?.(errText(e));
      }
    })();

    const ro = new ResizeObserver(() => {
      if (!el.offsetParent) return;
      fit.fit();
      if (id) term.resize(id, xt.cols, xt.rows).catch(() => {});
    });
    ro.observe(el);
    xt.focus();

    return () => {
      alive = false;
      input.dispose();
      ro.disconnect();
      if (id) term.close(id).catch(() => {});
      xt.dispose();
    };
  });
</script>

<div class="term" bind:this={el}></div>

<style>
  .term { flex: 1; min-height: 0; padding: 4px 0 0 10px; background: var(--surface); }
  .term :global(.xterm) { height: 100%; }
  .term :global(.xterm-viewport) { background: transparent !important; }
</style>
