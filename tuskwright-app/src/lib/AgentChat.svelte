<script lang="ts">
  // The assistant (ADR-027): Devin or Claude Code in the project folder, with Tuskwright's own
  // tools. Those run without asking (they have their own guardrails: no deploys, read-only
  // queries, only the project's .sql files); anything else the agent wants to do is asked here.
  import { onDestroy, tick } from 'svelte';
  import { agent, isDesktop, type AgentEvent, type AgentOption } from './api';
  import { openUrl } from '@tauri-apps/plugin-opener';
  import { markdown } from './markdown';
  import { load, store } from './prefs';
  import { errText } from './toast.svelte';
  import Select from './Select.svelte';

  let { dir, onchanged, onclose }: { dir: string; onchanged?: () => void; onclose?: () => void } = $props();

  type Item =
    | { kind: 'user' | 'text' | 'note'; text: string }
    | { kind: 'tool'; id: string; title: string; status: string }
    | { kind: 'ask'; key: string; title: string; options: AgentOption[]; answer?: string };

  const names: Record<string, string> = { claude: 'Claude Code', devin: 'Devin' };
  let which = $state(load('tw.agent', 'claude'));
  let id = $state('');
  let ready = $state(false);
  let busy = $state(false);
  let items = $state<Item[]>([]);
  let input = $state('');
  let listEl = $state<HTMLElement>();

  async function start() {
    stop();
    store('tw.agent', which);
    items = [];
    ready = busy = false;
    try {
      id = await agent.start(dir, which);
      poll(id);
    } catch (e) {
      items.push({ kind: 'note', text: errText(e) });
    }
  }

  async function poll(me: string) {
    while (id === me) {
      let r;
      try {
        r = await agent.read(me);
      } catch (e) {
        if (id === me) items.push({ kind: 'note', text: errText(e) });
        r = { events: [], closed: true };
      }
      if (id !== me) return;
      r.events.forEach(apply);
      if (r.closed) id = '';
      await tick();
      listEl?.scrollTo({ top: listEl.scrollHeight });
    }
    ready = busy = false;
  }

  function apply(e: AgentEvent) {
    const last = items[items.length - 1];
    if (e.type === 'ready') ready = true;
    else if (e.type === 'text') {
      if (last?.kind === 'text') last.text += e.text ?? '';
      else items.push({ kind: 'text', text: e.text ?? '' });
    } else if (e.type === 'tool') {
      const t = items.find((i) => i.kind === 'tool' && i.id === e.id) as Extract<Item, { kind: 'tool' }> | undefined;
      // An update for a call never announced, without a title, is the agent's own retry: skip it.
      if (!t) {
        if (e.title) items.push({ kind: 'tool', id: e.id ?? '', title: e.title, status: e.status ?? 'pending' });
      }
      else {
        if (e.title) t.title = e.title;
        if (e.status) t.status = e.status;
      }
    } else if (e.type === 'ask') items.push({ kind: 'ask', key: e.key ?? '', title: e.title ?? 'A tool', options: e.options ?? [] });
    else if (e.type === 'done') {
      busy = false;
      if (e.error) items.push({ kind: 'note', text: e.error });
      onchanged?.();
    } else if (e.type === 'exit') items.push({ kind: 'note', text: e.text ? `${names[which]} stopped: ${e.text}` : `${names[which]} stopped.` });
  }

  async function send() {
    const text = input.trim();
    if (!text || !id || !ready || busy) return;
    input = '';
    items.push({ kind: 'user', text });
    busy = true;
    await tick();
    listEl?.scrollTo({ top: listEl.scrollHeight });
    try {
      await agent.send(id, text);
    } catch (e) {
      busy = false;
      items.push({ kind: 'note', text: errText(e) });
    }
  }

  async function answer(a: Extract<Item, { kind: 'ask' }>, o: AgentOption) {
    a.answer = o.kind.startsWith('allow') ? 'Allowed' : 'Denied';
    await agent.answer(id, a.key, o.optionId).catch((e) => items.push({ kind: 'note', text: errText(e) }));
  }

  async function cancel() {
    for (const i of items) if (i.kind === 'ask' && !i.answer) i.answer = 'Cancelled';
    busy = false;
    await agent.cancel(id).catch(() => {});
  }

  function stop() {
    if (!id) return;
    const x = id;
    id = '';
    agent.close(x).catch(() => {});
  }
  onDestroy(stop);

  /** In the agent's text: a link opens in the browser, a code block is copied (unless text in it is selected). */
  async function click(e: MouseEvent) {
    const el = e.target as Element;
    const a = el.closest('a');
    if (a) {
      e.preventDefault();
      if (isDesktop) await openUrl(a.href);
      else window.open(a.href, '_blank', 'noopener');
      return;
    }
    const block = el.closest<HTMLElement>('.code');
    if (!block || getSelection()?.toString()) return;
    await navigator.clipboard.writeText(block.querySelector('pre')?.textContent ?? '');
    block.dataset.copied = '';
    setTimeout(() => delete block.dataset.copied, 1200);
  }
  const mark: Record<string, string> = { completed: '✓', failed: '✕' };
</script>

<div class="chat">
  <div class="head">
    <span class="label">Assistant</span>
    <Select bind:value={which} label="Agent" options={[{ value: 'claude', label: 'Claude Code' }, { value: 'devin', label: 'Devin' }]} onchange={() => id && start()} />
    <div class="grow"></div>
    {#if id}<button class="btn ghost tiny" onclick={start} title="End this conversation and start a new one">New chat</button>{/if}
    <button class="btn ghost icon" onclick={onclose} title="Close the assistant" aria-label="Close the assistant">
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4 4l8 8M12 4l-8 8" /></svg>
    </button>
  </div>

  <div class="list" bind:this={listEl}>
    {#if !id && !items.length}
      <div class="intro">
        <p>{names[which]} works in this project with Tuskwright's tools: it can find objects, read and change the project's SQL files, build, compare with an environment, check for changes made by hand, write docs and run read-only queries.</p>
        <p>It cannot deploy: its changes are git changes you review and publish. Prod is out of its reach, and it never sees a password. Anything else it wants to do, it asks you here first.</p>
        <p class="muted">Uses the <code>{which}</code> command on this computer, signed in to your own account.</p>
        <button class="btn primary" onclick={start}>Start {names[which]}</button>
      </div>
    {/if}
    {#each items as it, i (i)}
      {#if it.kind === 'user'}
        <div class="user">{it.text}</div>
      {:else if it.kind === 'text'}
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
        <div class="text" onclick={click}>{@html markdown(it.text)}</div>
      {:else if it.kind === 'tool'}
        <div class="tool" class:bad={it.status === 'failed'} title={it.title}>
          {#if mark[it.status]}<span class="mk">{mark[it.status]}</span>{:else}<span class="spinner"></span>{/if}
          <span class="t">{it.title}</span>
        </div>
      {:else if it.kind === 'ask'}
        <div class="ask">
          <div><strong>Allow?</strong> <code>{it.title}</code></div>
          {#if it.answer}
            <span class="muted">{it.answer}</span>
          {:else}
            <div class="opts">
              {#each it.options as o (o.optionId)}
                <button class="btn" class:primary={o.kind === 'allow_once'} onclick={() => answer(it, o)}>{o.name}</button>
              {/each}
            </div>
          {/if}
        </div>
      {:else}
        <div class="note">{it.text}</div>
      {/if}
    {/each}
    {#if id && ready && !items.length}<p class="muted hint">Ask about the schema, a query, or a change to make. For example: which tables have no primary key?</p>{/if}
    {#if id && !ready}<div class="tool"><span class="spinner"></span> Starting {names[which]}…</div>{/if}
    {#if busy}<div class="tool muted"><span class="spinner"></span> Working…</div>{/if}
  </div>

  {#if id || items.length}
    <div class="compose">
      <textarea
        bind:value={input}
        rows="3"
        placeholder={id ? (ready ? `Ask ${names[which]} (Enter to send, Shift+Enter for a new line)` : 'Starting…') : 'Start a new chat to continue'}
        disabled={!id}
        onkeydown={(e) => {
          if (e.key === 'Enter' && !e.shiftKey) {
            e.preventDefault();
            send();
          }
        }}
      ></textarea>
      <div class="row">
        {#if !id}<button class="btn" onclick={start}>New chat</button>{/if}
        <div class="grow"></div>
        {#if busy}
          <button class="btn" onclick={cancel}>Stop</button>
        {:else}
          <button class="btn primary" onclick={send} disabled={!ready || !input.trim()}>Send</button>
        {/if}
      </div>
    </div>
  {/if}
</div>

<style>
  .chat { display: flex; flex-direction: column; height: 100%; min-height: 0; }
  .head { display: flex; align-items: center; gap: 6px; padding: 6px 8px 6px 12px; border-bottom: 1px solid var(--border); flex: none; }
  .label { font-size: 11px; font-weight: 600; letter-spacing: 0.06em; text-transform: uppercase; color: var(--muted); }
  .head .icon { width: 26px; height: 26px; }
  .head svg { width: 14px; height: 14px; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; }
  .tiny { height: 26px; padding: 0 8px; font-size: 12px; }
  .grow { flex: 1; }
  .list { flex: 1; min-height: 0; overflow: auto; padding: 10px 12px; display: flex; flex-direction: column; gap: 8px; font-size: 13px; }
  .intro p { margin: 0 0 10px; line-height: 1.5; }
  .muted { color: var(--muted); }
  .hint { margin: auto 0 0; font-size: 12.5px; line-height: 1.5; }
  .user { align-self: flex-end; max-width: 90%; background: var(--accent-soft); border-radius: 10px 10px 2px 10px; padding: 6px 10px; white-space: pre-wrap; }
  .text { line-height: 1.5; overflow-wrap: anywhere; }
  .text :global(:is(p, ul, ol, blockquote, table, .code, h1, h2, h3, h4, h5, h6)) { margin: 0 0 8px; }
  .text :global(:is(h1, h2, h3, h4, h5, h6)) { font-size: 13.5px; font-weight: 650; margin-top: 12px; }
  .text :global(h1) { font-size: 15px; }
  .text :global(h2) { font-size: 14px; }
  .text :global(:is(ul, ol)) { padding-left: 20px; }
  .text :global(li) { margin: 2px 0; }
  .text :global(li > :is(ul, ol, p)) { margin: 2px 0; }
  .text :global(blockquote) { padding: 2px 10px; border-left: 3px solid var(--border-strong); color: var(--muted); }
  .text :global(hr) { border: 0; border-top: 1px solid var(--border); margin: 10px 0; }
  .text :global(a) { color: var(--accent); }
  .text :global(code) { font: 12px var(--mono); background: var(--surface-2); padding: 0 3px; border-radius: 3px; }
  .text :global(table) { border-collapse: collapse; font-size: 12px; display: block; overflow-x: auto; }
  .text :global(:is(th, td)) { border: 1px solid var(--border); padding: 3px 8px; text-align: left; }
  .text :global(th) { background: var(--surface-2); font-weight: 600; }
  .text :global(.code) { position: relative; border: 1px solid var(--border); border-radius: 6px; background: var(--surface-2); cursor: copy; }
  .text :global(.code:hover) { border-color: var(--border-strong); }
  .text :global(.code pre) { margin: 0; padding: 8px 10px; overflow-x: auto; }
  .text :global(.code code) { background: none; padding: 0; }
  .text :global(.code .lang) { position: absolute; top: 4px; right: 8px; font-size: 10.5px; color: var(--faint); }
  .text :global(.code:hover .lang), .text :global(.code[data-copied] .lang) { visibility: hidden; }
  .text :global(.code::after) { content: 'Copy'; position: absolute; top: 4px; right: 6px; padding: 1px 6px; border-radius: 4px; font-size: 11px; background: var(--surface); border: 1px solid var(--border); color: var(--muted); opacity: 0; transition: opacity 0.12s; }
  .text :global(.code:hover::after) { opacity: 1; }
  .text :global(.code[data-copied]::after) { content: 'Copied'; opacity: 1; color: var(--accent); }
  .text :global(:is(p, li, ul, ol, table, .code):last-child) { margin-bottom: 0; }
  .tool { display: flex; align-items: center; gap: 6px; font-size: 12px; color: var(--muted); min-width: 0; }
  .tool .t { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .tool .mk { color: var(--accent); width: 12px; text-align: center; }
  .tool.bad .mk { color: var(--danger); }
  .ask { border: 1px solid color-mix(in srgb, var(--accent) 45%, var(--border)); border-radius: 8px; padding: 8px 10px; display: flex; flex-direction: column; gap: 6px; }
  .ask code { font: 12px var(--mono); word-break: break-all; }
  .opts { display: flex; flex-wrap: wrap; gap: 6px; }
  .opts .btn { height: 28px; font-size: 12.5px; }
  .ask { background: color-mix(in srgb, var(--accent-soft) 45%, var(--surface)); }
  .note { font-size: 12px; color: var(--danger); white-space: pre-wrap; }
  .compose { border-top: 1px solid var(--border); padding: 8px; flex: none; display: flex; flex-direction: column; gap: 6px; }
  .compose textarea { width: 100%; min-height: 64px; resize: vertical; font: inherit; font-size: 13px; line-height: 1.45; padding: 8px 10px; border: 1px solid var(--border); border-radius: 8px; background: var(--bg); color: var(--text); outline: 0; transition: border-color 0.12s, box-shadow 0.12s; }
  .compose textarea::placeholder { color: var(--faint); }
  .compose textarea:focus { border-color: var(--accent); box-shadow: 0 0 0 3px var(--accent-soft); }
  .compose textarea:disabled { opacity: 0.6; }
  .row { display: flex; gap: 6px; align-items: center; }
</style>
