<script lang="ts">
  // A dropdown in the app's theme (the native <select> list is drawn by the OS): a button and a
  // listbox. Arrow keys move, Enter or Space picks, Escape closes.
  // `group` starts a heading; an `action` option (Edit…, New…) only calls `onchange`. `controlled`:
  // the parent changes `value` itself, after `onchange` (a switch that can fail). `bare`: no
  // border until hovered, for pickers that sit in a bordered box. `--h` sets the height.
  type Option = { value: string; label: string; hint?: string; group?: string; action?: boolean };
  let {
    value = $bindable(''),
    options,
    label,
    disabled = false,
    controlled = false,
    bare = false,
    wide = false,
    onchange
  }: {
    value?: string;
    options: Option[];
    label: string;
    disabled?: boolean;
    controlled?: boolean;
    bare?: boolean;
    wide?: boolean;
    onchange?: (v: string) => void;
  } = $props();

  let open = $state(false);
  let at = $state(0);
  let root = $state<HTMLElement>();
  /** The list's place on screen: fixed, so a dialog or a scrolling panel does not clip it. */
  let place = $state('');
  const current = $derived(options.find((o) => o.value === value));

  function show() {
    if (disabled || !root) return;
    at = Math.max(0, options.findIndex((o) => o.value === value));
    const r = root.getBoundingClientRect();
    const below = innerHeight - r.bottom > Math.min(320, r.top);
    const left = Math.min(r.left, innerWidth - 220);
    place = `left:${left}px;min-width:${r.width}px;` + (below ? `top:${r.bottom + 4}px;max-height:${Math.min(320, innerHeight - r.bottom - 12)}px` : `bottom:${innerHeight - r.top + 4}px;max-height:${Math.min(320, r.top - 12)}px`);
    open = true;
  }
  function pick(o: Option) {
    open = false;
    if (o.value === value) return;
    if (!o.action && !controlled) value = o.value;
    onchange?.(o.value);
  }
  function key(e: KeyboardEvent) {
    if (!open) {
      if (['ArrowDown', 'ArrowUp', 'Enter', ' '].includes(e.key)) {
        e.preventDefault();
        show();
      }
      return;
    }
    if (e.key === 'Escape') open = false;
    else if (e.key === 'ArrowDown') at = Math.min(options.length - 1, at + 1);
    else if (e.key === 'ArrowUp') at = Math.max(0, at - 1);
    else if (e.key === 'Enter' || e.key === ' ') pick(options[at]);
    else return;
    e.preventDefault();
  }
</script>

<svelte:window
  onpointerdown={(e) => open && !root?.contains(e.target as Node) && (open = false)}
  onresize={() => (open = false)}
  onscrollcapture={(e) => open && !(e.target as Element).closest?.('.list') && (open = false)}
/>

<div class="select" class:bare class:wide bind:this={root}>
  <button
    type="button"
    class="trigger"
    class:open
    {disabled}
    aria-label={label}
    aria-haspopup="listbox"
    aria-expanded={open}
    onclick={() => (open ? (open = false) : show())}
    onkeydown={key}
  >
    <span class="cur" title={current?.label}>{current?.label ?? ''}</span>
    <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4 6l4 4 4-4" /></svg>
  </button>
  {#if open}
    <ul class="list" role="listbox" aria-label={label} style={place}>
      {#each options as o, i (o.value)}
        {#if o.group && o.group !== options[i - 1]?.group}<li class="group" role="presentation">{o.group}</li>{/if}
        <li class:action={o.action} role="option" aria-selected={o.value === value} class:at={i === at} onpointerenter={() => (at = i)} onpointerdown={(e) => (e.preventDefault(), pick(o))}>
          <span class="check" aria-hidden="true">{o.value === value ? '✓' : ''}</span>
          <span>{o.label}{#if o.hint}<em>{o.hint}</em>{/if}</span>
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .select { position: relative; display: inline-flex; min-width: 0; }
  .select.wide { display: flex; }
  .wide .trigger { width: 100%; }
  .wide .cur { flex: 1; text-align: left; }
  .trigger { display: inline-flex; align-items: center; gap: 6px; height: var(--h, 26px); padding: 0 6px 0 9px; border: 1px solid var(--border); border-radius: 7px; background: var(--surface); color: var(--text); font-size: 12.5px; font-weight: 600; min-width: 0; transition: background 0.12s, border-color 0.12s; }
  .trigger:hover:not(:disabled), .trigger.open { background: var(--hover); border-color: var(--border-strong); }
  .bare .trigger { border-color: transparent; background: transparent; }
  .bare .trigger:hover:not(:disabled), .bare .trigger.open { border-color: var(--border); background: var(--bg); }
  .cur { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .trigger svg { width: 12px; height: 12px; flex: none; fill: none; stroke: var(--muted); stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; transition: transform 0.12s; }
  .trigger.open svg { transform: rotate(180deg); }
  .list { position: fixed; z-index: 100; overflow-y: auto; margin: 0; padding: 4px; list-style: none; background: var(--surface); border: 1px solid var(--border); border-radius: 8px; box-shadow: var(--shadow); }
  li { display: flex; align-items: center; gap: 6px; padding: 5px 10px 5px 6px; border-radius: 5px; font-size: 12.5px; white-space: nowrap; cursor: pointer; }
  li.at { background: var(--hover); }
  li.group { padding: 8px 10px 3px 24px; font-size: 10.5px; font-weight: 600; letter-spacing: 0.06em; text-transform: uppercase; color: var(--faint); cursor: default; }
  li.action { color: var(--accent); border-top: 1px solid var(--border); border-radius: 0 0 5px 5px; margin-top: 3px; }
  li[aria-selected='true'] { color: var(--accent); font-weight: 600; }
  .check { width: 12px; font-size: 11px; text-align: center; }
  em { margin-left: 8px; font-style: normal; font-weight: 400; color: var(--faint); }
  @media (prefers-reduced-motion: reduce) { .trigger svg { transition: none; } }
</style>
