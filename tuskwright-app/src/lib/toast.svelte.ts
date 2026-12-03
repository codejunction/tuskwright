export type Toast = { id: number; text: string; kind: 'ok' | 'error' };
export const toasts = $state<Toast[]>([]);
let n = 0;

export function toast(text: string, kind: Toast['kind'] = 'ok') {
  const id = ++n;
  toasts.push({ id, text, kind });
  setTimeout(
    () => {
      const i = toasts.findIndex((t) => t.id === id);
      if (i >= 0) toasts.splice(i, 1);
    },
    kind === 'error' ? 7000 : 3500
  );
}

export const errText = (e: unknown) => String(e instanceof Error ? e.message : e);
export const fail = (e: unknown) => toast(errText(e), 'error');
