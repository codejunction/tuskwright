// CodeMirror 6 as Svelte actions: a read-only SQL view and a side-by-side merge view.
// Colors come from CSS variables, so both follow the light/dark theme.

import { EditorView, lineNumbers, highlightActiveLineGutter, drawSelection, keymap } from '@codemirror/view';
import { basicSetup } from 'codemirror';
import { EditorState, Prec, type Extension } from '@codemirror/state';
import { sql, PostgreSQL } from '@codemirror/lang-sql';
import { syntaxHighlighting, HighlightStyle, foldGutter } from '@codemirror/language';
import { MergeView } from '@codemirror/merge';
import { undo, redo } from '@codemirror/commands';
import { tags as t } from '@lezer/highlight';

const highlight = HighlightStyle.define([
  { tag: t.keyword, color: 'var(--syn-keyword)', fontWeight: '600' },
  { tag: [t.typeName, t.standard(t.name)], color: 'var(--syn-type)' },
  { tag: [t.string, t.special(t.string)], color: 'var(--syn-string)' },
  { tag: [t.number, t.bool, t.null], color: 'var(--syn-number)' },
  { tag: [t.lineComment, t.blockComment], color: 'var(--syn-comment)', fontStyle: 'italic' },
  { tag: [t.operator, t.punctuation], color: 'var(--syn-punct)' },
  { tag: t.special(t.name), color: 'var(--syn-name)' }
]);

const theme = EditorView.theme({
  '&': { height: '100%', fontSize: '12.5px', background: 'transparent', color: 'var(--text)' },
  '.cm-scroller': { fontFamily: 'var(--mono)', lineHeight: '1.6' },
  '.cm-content': { padding: '12px 0' },
  '.cm-gutters': { background: 'transparent', border: 'none', color: 'var(--faint)' },
  '.cm-activeLineGutter': { background: 'transparent', color: 'var(--muted)' },
  '&.cm-focused': { outline: 'none' },
  '.cm-selectionBackground, &.cm-focused .cm-selectionBackground': { background: 'var(--selection) !important' },
  '.cm-changedLine': { background: 'var(--diff-line) !important' },
  '.cm-changedText': { background: 'var(--diff-text) !important' },
  '.cm-deletedChunk': { background: 'var(--diff-del) !important' },
  '.cm-mergeSpacer': { background: 'var(--surface-2)' },
  '.cm-collapsedLines': { background: 'var(--surface-2)', color: 'var(--muted)' },
  '.cm-activeLine': { background: 'color-mix(in srgb, var(--accent) 6%, transparent)' },
  '.cm-cursor': { borderLeftColor: 'var(--accent)' },
  '.cm-tooltip': { background: 'var(--surface)', border: '1px solid var(--border)', color: 'var(--text)' },
  '.cm-panels': { background: 'var(--surface-2)', color: 'var(--text)' },
  '.cm-searchMatch': { background: 'var(--changed-soft)' }
});

function base(): Extension[] {
  return [
    lineNumbers(),
    highlightActiveLineGutter(),
    foldGutter(),
    drawSelection(),
    sql({ dialect: PostgreSQL }),
    syntaxHighlighting(highlight),
    theme,
    EditorState.readOnly.of(true),
    EditorView.editable.of(false),
    EditorView.lineWrapping
  ];
}

/** `use:sqlView={text}` */
export function sqlView(node: HTMLElement, text: string) {
  const view = new EditorView({ parent: node, state: EditorState.create({ doc: text, extensions: base() }) });
  return {
    update(next: string) {
      if (next !== view.state.doc.toString()) {
        view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: next } });
      }
    },
    destroy: () => view.destroy()
  };
}

/** `use:mergeView={{ a, b }}`: A on the left, B on the right. */
export function mergeView(node: HTMLElement, docs: { a: string; b: string }) {
  let view: MergeView | null = null;
  const build = (d: { a: string; b: string }) => {
    view?.destroy();
    view = new MergeView({
      parent: node,
      a: { doc: d.a, extensions: base() },
      b: { doc: d.b, extensions: base() },
      collapseUnchanged: { margin: 3, minSize: 6 },
      gutter: true
    });
  };
  build(docs);
  return { update: build, destroy: () => view?.destroy() };
}

/**
 * `use:sqlEditor={{ doc, onchange, onsave, onrun }}`: an editable SQL file. Recreate it (`{#key}`) per file.
 * `onrun` (Ctrl+Enter, F5) gets the selected text, or the whole text when nothing is selected.
 */
export function sqlEditor(
  node: HTMLElement,
  p: { doc: string; onchange: (text: string) => void; onsave?: () => void; onrun?: (text: string) => void }
) {
  let cur = p;
  const view = new EditorView({
    parent: node,
    state: EditorState.create({
      doc: p.doc,
      extensions: [
        basicSetup,
        sql({ dialect: PostgreSQL }),
        syntaxHighlighting(highlight),
        theme,
        Prec.highest(
          keymap.of([
            { key: 'Mod-s', preventDefault: true, run: () => (cur.onsave?.(), true) },
            ...['Mod-Enter', 'F5'].map((key) => ({ key, preventDefault: true, run: (v: EditorView) => (cur.onrun?.(runText(v)), true) }))
          ])
        ),
        EditorView.updateListener.of((u) => u.docChanged && cur.onchange(u.state.doc.toString()))
      ]
    })
  });
  view.focus();
  Object.assign(node as EditorEl, {
    runText: () => runText(view),
    undo: () => (undo(view), view.focus()),
    redo: () => (redo(view), view.focus())
  });
  return { update: (next: typeof p) => (cur = next), destroy: () => view.destroy() };
}

/** The element `sqlEditor` is on, with its commands. */
export type EditorEl = HTMLElement & { runText?: () => string; undo?: () => void; redo?: () => void };

function runText(v: EditorView) {
  const s = v.state.selection.main;
  return s.empty ? v.state.doc.toString() : v.state.sliceDoc(s.from, s.to);
}
