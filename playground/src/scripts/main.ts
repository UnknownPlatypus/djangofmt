import AnsiToHtml from "ansi-to-html";
import init, { ast, doc_tree, format, lint } from "../../pkg/djangofmt_wasm.js";
import { writeClipboardText } from "./clipboard";
import { createEditors, monaco } from "./monaco-editor";
import { openGithubIssue, savePermalinkToClipboard } from "./permalink";

window.monaco = monaco;
createEditors();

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
  const formatted = orError(() => format(source, width, indent, mode.toLowerCase()));
  const duration = performance.now() - start;
  return { formatted, duration };
}

const ansiConverter = new AnsiToHtml({ escapeXML: true });

function lintCode(source: string, mode: string): { html: string; errorCount: number } {
  try {
    const result = lint(source, mode.toLowerCase());
    const html = result.output ? ansiConverter.toHtml(result.output) : "✓ No lint issues found.";
    return { html, errorCount: result.error_count };
  } catch (e) {
    return { html: ansiConverter.toHtml(`Error: ${e}`), errorCount: 1 };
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

init().then(() => {
  window.formatCode = formatCode;
  window.lintCode = lintCode;
  window.astView = (source, mode) => orError(() => ast(source, mode));
  window.docTreeView = (source, width, indent, mode) => orError(() => doc_tree(source, width, indent, mode));
  window.savePermalinkToClipboard = savePermalinkToClipboard;
  window.writeClipboardText = writeClipboardText;
  window.openGithubIssue = openGithubIssue;

  import("https://cdn.jsdelivr.net/gh/starfederation/datastar@v1.0.2/bundles/datastar.js");
});
