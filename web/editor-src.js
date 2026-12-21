// The editor: CodeMirror 6 core with no language modes. Code is highlighted
// where it is read, on the pin page (kunai-render). A Markdown mode alone
// would nearly double this bundle, because it pulls in the HTML, CSS and
// JavaScript parsers. Bundled by scripts/build-web.sh into
// crates/kunai-server/static/editor.js.
//
// The editor lives in a shadow root. CodeMirror injects its styles at run
// time; in a document it does that with a <style> element, which kunai's
// content security policy (style-src 'self') blocks, and in a shadow root
// it uses constructable style sheets, which the policy allows.
import { EditorState } from '@codemirror/state';
import { EditorView, keymap, lineNumbers, drawSelection, highlightActiveLine, placeholder } from '@codemirror/view';
import { defaultKeymap, history, historyKeymap } from '@codemirror/commands';

/// Mount an editor in `parent`. `onChange(text)` runs on every edit,
/// `onPaste(text)` after a paste.
export function mount(host, { doc = '', hint = '', onChange, onPaste } = {}) {
  const root = host.shadowRoot || host.attachShadow({ mode: 'open' });
  const view = new EditorView({
    parent: root,
    root,
    state: EditorState.create({
      doc,
      extensions: [
        lineNumbers(),
        history(),
        drawSelection(),
        highlightActiveLine(),
        EditorView.lineWrapping,
        EditorView.theme({
          '&': { minHeight: '60vh', border: '1px solid #8884', borderRadius: '4px', fontSize: '13px' },
          '.cm-scroller': { fontFamily: 'ui-monospace, monospace', lineHeight: '1.45' },
          '.cm-content, .cm-gutter': { minHeight: '60vh' },
        }),
        keymap.of([...defaultKeymap, ...historyKeymap]),
        placeholder(hint),
        EditorView.contentAttributes.of({ 'aria-label': 'Pin text', spellcheck: 'false' }),
        EditorView.updateListener.of((u) => {
          if (!u.docChanged) return;
          const text = u.state.doc.toString();
          if (onChange) onChange(text);
          if (onPaste && u.transactions.some((t) => t.isUserEvent('input.paste'))) onPaste(text);
        }),
      ],
    }),
  });
  return {
    view,
    getText: () => view.state.doc.toString(),
    setText: (t) => view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: t } }),
    focus: () => view.focus(),
  };
}
