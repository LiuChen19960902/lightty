import { useLayoutEffect, useRef } from "react";
import { Compartment, EditorState, type Extension } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { StreamLanguage, syntaxHighlighting } from "@codemirror/language";
import { classHighlighter } from "@lezer/highlight";
import { basicSetup } from "codemirror";
import { extension, writable, type WorkspaceStore } from "../state/workspaceStore";
import type { TabId } from "../types/domain";

async function language(ext: string): Promise<Extension> {
  switch (ext) {
    case "html":
    case "htm":
      return (await import("@codemirror/lang-html")).html();
    case "css":
      return (await import("@codemirror/lang-css")).css();
    case "ts":
    case "tsx":
    case "js":
    case "mjs":
    case "jsx":
    case "cjs":
      return (await import("@codemirror/lang-javascript")).javascript({
        typescript: ext.startsWith("ts"),
        jsx: ext.endsWith("x"),
      });
    case "json":
      return (await import("@codemirror/lang-json")).json();
    case "md":
    case "mdx":
    case "markdown":
      return (await import("@codemirror/lang-markdown")).markdown();
    case "svg":
    case "xml":
      return (await import("@codemirror/lang-xml")).xml();
    case "py":
      return (await import("@codemirror/lang-python")).python();
    case "rs":
      return (await import("@codemirror/lang-rust")).rust();
    case "yml":
    case "yaml":
      return (await import("@codemirror/lang-yaml")).yaml();
    case "toml":
      return StreamLanguage.define((await import("@codemirror/legacy-modes/mode/toml")).toml);
    case "bash":
    case "sh":
    case "zsh":
    case "bashrc":
    case "zshrc":
      return StreamLanguage.define((await import("@codemirror/legacy-modes/mode/shell")).shell);
    default:
      return [];
  }
}

interface SavedEditor {
  state: EditorState;
  generation: number;
  top: number;
  left: number;
}
const syntax = new Compartment();
function cursor(state: EditorState) {
  const head = state.selection.main.head;
  const line = state.doc.lineAt(head);
  return `Ln ${line.number}, Col ${head - line.from + 1}`;
}

export function SharedCodeMirror({
  store,
  position,
}: {
  store: WorkspaceStore;
  position: (text: string) => void;
}) {
  const host = useRef<HTMLDivElement>(null);
  const editor = useRef<EditorView | null>(null);
  const states = useRef(new Map<TabId, SavedEditor>());
  const tab = store.active;

  useLayoutEffect(() => {
    const view = new EditorView({ parent: host.current! });
    editor.current = view;
    return () => {
      view.destroy();
      editor.current = null;
    };
  }, []);

  useLayoutEffect(() => {
    for (const id of states.current.keys())
      if (!store.tabs.some((t) => t.id === id)) states.current.delete(id);
  });

  useLayoutEffect(() => {
    const view = editor.current!;
    if (!tab || tab.diff || tab.service || tab.meta.status === "binary" || tab.meta.status === "too_large") {
      // When switching to a space without open files, pending completion callbacks may still read current state.
      view.setState(EditorState.create({ extensions: [basicSetup, EditorView.editable.of(false)] }));
      position("");
      return;
    }
    const generation = tab.generation;
    const saved = states.current.get(tab.id);
    const cached = saved?.generation === generation ? saved : undefined;
    const state =
      cached?.state ??
      EditorState.create({
        doc: tab.text,
        extensions: [
          basicSetup,
          syntaxHighlighting(classHighlighter),
          syntax.of([]),
          EditorState.tabSize.of(2),
          EditorState.readOnly.of(!writable(tab)),
          EditorView.editable.of(writable(tab)),
          EditorView.contentAttributes.of({ "aria-label": "Code Editor", spellcheck: "false" }),
          EditorView.updateListener.of((update) => {
            if (update.docChanged) store.edit(tab, update.state.doc);
            if (update.selectionSet || update.docChanged) position(cursor(update.state));
          }),
        ],
      });
    view.setState(state);
    position(cursor(state));
    view.scrollDOM.scrollTop = cached?.top ?? 0;
    view.scrollDOM.scrollLeft = cached?.left ?? 0;
    let current = true;
    store.run(
      language(extension(tab.path)).then((ext) => {
        if (current) view.dispatch({ effects: syntax.reconfigure(ext) });
      }),
    );
    return () => {
      current = false;
      if (store.tabs.includes(tab))
        states.current.set(tab.id, {
          state: view.state,
          generation,
          top: view.scrollDOM.scrollTop,
          left: view.scrollDOM.scrollLeft,
        });
    };
  }, [tab, tab?.generation, tab?.path, position, store]);
  return <div className="editor-host" ref={host} />;
}
