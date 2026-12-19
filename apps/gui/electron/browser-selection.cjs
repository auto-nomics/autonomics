function readPageSelection() {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount !== 1) return null;
  const range = selection.getRangeAt(0);
  const start = readPoint(range.startContainer, range.startOffset);
  const end = readPoint(range.endContainer, range.endOffset);
  const text = selection.toString().slice(0, 16_384);
  if (!start || !end || !text.trim()) return null;
  const rect = Array.from(range.getClientRects()).at(-1);
  return { text, start, end, rect: rect ? { x: rect.x, y: rect.y, height: rect.height } : null };

  function readPoint(node, offset) {
    const element = node instanceof Element ? node : node.parentElement;
    if (!element || element.closest("input, textarea, [contenteditable]") || !document.body?.contains(element)) return null;
    const path = [];
    for (let current = element; current; current = current.parentElement) {
      if (current.id && document.getElementById(current.id) === current) {
        path.unshift("#" + CSS.escape(current.id));
        break;
      }
      let index = 1;
      for (let sibling = current.previousElementSibling; sibling; sibling = sibling.previousElementSibling) {
        if (sibling.localName === current.localName) index++;
      }
      path.unshift(CSS.escape(current.localName) + ":nth-of-type(" + index + ")");
    }
    return {
      selector: path.join(" > "),
      childNodeIndex: node === element ? null : Array.prototype.indexOf.call(element.childNodes, node),
      offset,
    };
  }
}

const SELECTION_SCRIPT = "(" + readPageSelection.toString() + ")()";

async function captureBrowserSelection(contents, frame, point) {
  const pageUrl = contents.getURL();
  const frameUrl = frame.url;
  const inMainFrame = frame === contents.mainFrame;
  const selection = await (inMainFrame
    ? contents.executeJavaScriptInIsolatedWorld(140, [{ code: SELECTION_SCRIPT }])
    : frame.executeJavaScript(SELECTION_SCRIPT));
  if (!selection || contents.isDestroyed() || contents.getURL() !== pageUrl || frame.url !== frameUrl) return null;
  const screenshot = await contents.capturePage().catch(() => null);
  if (contents.isDestroyed() || contents.getURL() !== pageUrl || frame.url !== frameUrl) return null;
  const zoom = contents.getZoomFactor();
  const rect = selection.rect;
  return {
    pageUrl,
    frameUrl,
    title: contents.getTitle(),
    text: selection.text,
    start: selection.start,
    end: selection.end,
    anchor: point ?? (inMainFrame && rect ? { x: rect.x * zoom, y: rect.y * zoom, height: rect.height * zoom } : null),
    preview: screenshot && !screenshot.isEmpty() ? screenshot.toDataURL() : null,
  };
}

module.exports = { captureBrowserSelection };
