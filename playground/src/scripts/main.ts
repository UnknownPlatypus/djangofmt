import AnsiToHtml from "ansi-to-html";
import init, { ast, doc_tree, format, lint } from "../../pkg/djangofmt_wasm.js";
import { writeClipboardText } from "./clipboard";
import { createEditors, monaco } from "./monaco-editor";
import { openGithubIssue, savePermalinkToClipboard } from "./permalink";

window.monaco = monaco;
createEditors();

// The wasm views throw on invalid options, e.g. a permalink with `width=0`.
function orError(render: () => string): string {
  try {
    return render();
  } catch (e) {
    return String(e);
  }
}

function formatCode(
  source: string,
  width: number,
  indent: number,
  mode: string,
): { formatted: string; duration: number } {
  const start = performance.now();
  const formatted = orError(() => format(source, width, indent, mode));
  const duration = performance.now() - start;
  return { formatted, duration };
}

const ansiConverter = new AnsiToHtml({ escapeXML: true });

function lintCode(source: string, mode: string): { text: string; errorCount: number } {
  try {
    // `ansiConverter` hangs on a malformed escape sequence, so it must only see the renderer's own.
    const result = lint(source.replaceAll("\x1b", ""), mode);
    const text = result.output ? ansiConverter.toHtml(result.output) : "✓ No lint issues found.";
    return { text, errorCount: result.error_count };
  } catch (e) {
    return { text: ansiConverter.toHtml(`Error: ${e}`), errorCount: 1 };
  }
}
declare global {
  interface Window {
    MonacoEnvironment?: monaco.Environment;
    monaco: typeof monaco;
    formatCode: typeof formatCode;
    lintCode: typeof lintCode;
    astView: typeof ast;
    docTreeView: typeof doc_tree;
    writeClipboardText: typeof writeClipboardText;
    savePermalinkToClipboard: typeof savePermalinkToClipboard;
    openGithubIssue: typeof openGithubIssue;
  }
}

// Initialize WASM & expose some functions globally for Datastar expressions
init().then(() => {
  window.formatCode = formatCode;
  window.lintCode = lintCode;
  window.astView = (source, mode) => orError(() => ast(source, mode));
  window.docTreeView = (source, width, indent, mode) => orError(() => doc_tree(source, width, indent, mode));
  window.savePermalinkToClipboard = savePermalinkToClipboard;
  window.writeClipboardText = writeClipboardText;
  window.openGithubIssue = openGithubIssue;

  import(
    // @ts-expect-error
    "https://cdn.jsdelivr.net/gh/starfederation/datastar@v1.0.2/bundles/datastar.js"
  );
});
