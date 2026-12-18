/** Classify Markdown destinations before resolving them against the session cwd. */
export function isAcpFileLink(href: string): boolean {
  if (/^(?:file:\/\/|[a-z]:[/\\]|[\w.-]+\.[\w-]+:\d+(?::\d+)?$)/i.test(href)) return true;
  if (/^[a-z][a-z\d+.-]*:|^\/\/|^[#?]/i.test(href)) return false;
  return /[/\\]|\.[\w-]+(?:[:#?]|$)|:\d+(?::\d+)?$/.test(href);
}

function normalizePath(path: string): string {
  const parts: string[] = [];
  for (const part of path.split("/")) {
    if (part === "..") parts.pop();
    else if (part && part !== ".") parts.push(part);
  }
  return "/" + parts.join("/");
}

export function resolveAcpFileLink(href: string, cwd: string) {
  let path = href;
  if (/^file:\/\//i.test(path)) {
    const localFile = /^file:\/\/(?:localhost)?(\/[^/].*)$/i.exec(path);
    if (!localFile) return null;
    path = localFile[1];
  }

  const location = /(?:#L(\d+)(?:C(\d+))?(?:-L\d+(?:C\d+)?)?|:(\d+)(?::(\d+))?)$/i.exec(path);
  if (location) path = path.slice(0, location.index);
  if (/[?#]/.test(path)) return null;
  try {
    path = decodeURIComponent(path);
  } catch {
    return null;
  }
  if (!path || /[\u0000-\u001f\u007f]/.test(path)) return null;

  const windows = /^[a-z]:[/\\]|^\\\\/i.test(cwd);
  if (windows) path = path.replaceAll("\\", "/").replace(/^\/([a-z]:\/)/i, "$1");
  if (path.endsWith("/") || (!windows && /^[a-z]:[/\\]/i.test(path))) return null;

  const root = normalizePath(windows ? cwd.replaceAll("\\", "/") : cwd);
  const absolute = normalizePath(/^\/|^[a-z]:\//i.test(path) ? path : root + "/" + path);
  const prefix = root === "/" ? root : root + "/";
  if (!(windows ? absolute.toLowerCase().startsWith(prefix.toLowerCase()) : absolute.startsWith(prefix))) return null;
  const relative = absolute.slice(prefix.length);
  if (!relative) return null;

  const line = Number(location?.[1] ?? location?.[3]);
  const column = Number(location?.[2] ?? location?.[4] ?? 1);
  const position = Number.isSafeInteger(line) && line > 0 && Number.isSafeInteger(column) && column > 0
    ? { lineNumber: line, column }
    : undefined;
  return { path: relative, position };
}
