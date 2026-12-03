// CodeMirror 6 as Svelte actions: a read-only SQL view and a side-by-side merge view.
// Colors come from CSS variables, so both follow the light/dark theme.

import { EditorView, lineNumbers, highlightActiveLineGutter, drawSelection } from '@codemirror/view';
import { EditorState, type Extension } from '@codemirror/state';
import { sql, PostgreSQL } from '@codemirror/lang-sql';
import { syntaxHighlighting, HighlightStyle, foldGutter } from '@codemirror/language';
import { MergeView } from '@codemirror/merge';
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
  '.cm-collapsedLines': { background: 'var(--surface-2)', color: 'var(--muted)' }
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
