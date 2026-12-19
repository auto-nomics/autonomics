export type GatewayProbe = {
  running: boolean;
  addr: string;
};

import type { GatewayFrame } from "./types";
import i18n from "@/i18n";

export type GatewayFrameHandler = (frame: GatewayFrame) => void;

export type GatewayStatusHandler = (
  status: "connected" | "disconnected" | "reconnected",
) => void;

const WEB_API_PREFIX = "/api/v1";
/** Session endpoints live outside the `/api/v1` namespace. */
const WEB_SESSION_PATH = "/api/session";
let webEventsStarted = false;

export type AcpFileOpenAction = "default_app" | "containing_folder";

declare global {
  interface Window {
    autonomicsDesktop?: {
      openExternalLink?(address: string): Promise<void>;
      saveFile(filename: string, bytes: Uint8Array): Promise<string | null>;
      openAcpWorkspaceFile?(workspaceId: string, path: string, action: AcpFileOpenAction): Promise<void>;
      pickFolder?(title?: string): Promise<string | null>;
    };
  }
}

/**
 * An HTTP failure that carries the response status.
 *
 * The SPA needs the status to tell "not authenticated" (401 — show the
 * login form) apart from a genuine error.
 */
export class GatewayHttpError extends Error {
  readonly status: number;

  constructor(status: number, message: string) {
    super(message);
    this.name = "GatewayHttpError";
    this.status = status;
  }
}

function isNotFound(error: unknown): boolean {
  if (error instanceof GatewayHttpError) return error.status === 404;
  return String(error).includes("404");
}

function normalizeApiPath(path: string): string {
  const trimmed = path.startsWith("/") ? path : `/${path}`;
  const queryStart = trimmed.indexOf("?");
  const pathname = queryStart < 0 ? trimmed : trimmed.slice(0, queryStart);
  const query = queryStart < 0 ? "" : trimmed.slice(queryStart);
  const agents = pathname.match(
    /^\/agents\/(.+)(\/(?:branch|browser|cancel|compact|config|context|dag|flow|messages|model|shutdown)|\/sessions\/.+)$/,
  );
  if (!agents) return trimmed;
  const agentPath = agents[1].includes("%")
    ? agents[1]
    : encodeURIComponent(agents[1]);
  return `/agents/${agentPath}${agents[2]}${query}`;
}

function webApiPath(path: string): string {
  return `${WEB_API_PREFIX}${normalizeApiPath(path)}`;
}

export function openAcpWorkspaceFileOnDesktop(workspaceId: string, path: string, action: AcpFileOpenAction): Promise<void> {
  const desktop = window.autonomicsDesktop;
  if (!desktop?.openAcpWorkspaceFile) {
    return Promise.reject(new Error("System file actions require the Autonomics desktop app."));
  }
  return desktop.openAcpWorkspaceFile(workspaceId, path, action);
}

export function pickSystemFolder(title?: string): Promise<string | null> {
  const desktop = window.autonomicsDesktop;
  if (!desktop?.pickFolder) return Promise.resolve(null);
  return desktop.pickFolder(title);
}

export function newGatewayRequestId(): string {
  if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 0x0f) | 0x40; bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, value => value.toString(16).padStart(2, "0")).join("");
  return `${hex.slice(0,8)}-${hex.slice(8,12)}-${hex.slice(12,16)}-${hex.slice(16,20)}-${hex.slice(20)}`;
}
export async function gatewayRequest(
  method: string, path: string, body?: unknown, options: { signal?: AbortSignal; requestId?: string } = {},
): Promise<any> {
  const signal = options.signal;
  signal?.throwIfAborted();
  const id = options.requestId ?? (signal ? newGatewayRequestId() : undefined);
  const search = /^\/bib\/(search\/(v2|export|explore)|articles\/[^/]+\/search-evidence)$/.test(path.split("?")[0]);
  const discoveryCreate = method.toUpperCase() === "POST" && path === "/bib/search/sessions";
  const cancel = () => {
    if (!id) return;
    if (search) void fetch(webApiPath("/bib/search/cancel"), {method:"POST",credentials:"same-origin",keepalive:true,headers:{"Content-Type":"application/json"},body:JSON.stringify({request_id:id})}).catch(() => {});
  };
  signal?.addEventListener("abort",cancel,{once:true});
  try {
    const response = await fetch(webApiPath(path), {
      method, signal, credentials:"same-origin", cache:"no-store",
      headers:{...(body===undefined?{}:{"Content-Type":"application/json"}),...(id&&search?{"x-search-request-id":id}:{}),...(id&&discoveryCreate?{"x-discovery-session-id":id}:{})},
      body:body===undefined?undefined:JSON.stringify(body),
    });
    const text = await response.text();
    let payload: any = null;
    if (text) {try {payload=JSON.parse(text);} catch {if(response.ok)throw new Error("Server returned an invalid JSON response");payload={error:text};}}
    if (!response.ok) throw new GatewayHttpError(response.status,payload?.error??`${response.status} ${response.statusText}`);
    return payload;
  } catch (error) { signal?.throwIfAborted();throw error; }
  finally {signal?.removeEventListener("abort",cancel);}
}

export async function gatewayRequestOptional<T = unknown>(path: string, signal?: AbortSignal): Promise<T | null> {
  try {
    return await gatewayRequest("GET", path, undefined, { signal });
  } catch (error) {
    if (isNotFound(error)) return null;
    throw error;
  }
}

/**
 * Exchange the gateway bearer token for a browser session cookie.
 *
 * The token is posted once and never stored in JavaScript: the server
 * answers with an `HttpOnly` cookie the browser sends on its own.
 */
export async function loginGateway(token: string): Promise<void> {
  const response = await fetch(WEB_SESSION_PATH, {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ token }),
  });
  if (!response.ok) {
    const payload = await response.json().catch(() => null);
    throw new GatewayHttpError(
      response.status,
      payload?.error ?? i18n.t("workbench:gateway.loginFailed", { status: response.status }),
    );
  }
}

/** Drop the browser session. */
export async function logoutGateway(): Promise<void> {
  await fetch(WEB_SESSION_PATH, {
    method: "DELETE",
    credentials: "same-origin",
  }).catch(() => {});
}

export async function probeGateway(): Promise<GatewayProbe> {
  // The web build does not pre-probe the session: any guarded call
  // (hydrate's `/state`) answers 401 on its own and flips the UI to the
  // login card. Pinging `/api/session` here would only put a
  // guaranteed-401 request in the console on every boot.
  return {
    running: true,
    addr: window.location.host,
  };
}

export async function startGatewayEvents(
  lastSeq: number,
  handlers: {
    onFrame: GatewayFrameHandler;
    onStatus: GatewayStatusHandler;
  },
): Promise<boolean> {
  // Coalesce frames into one onFrame batch per animation frame. Streaming N
  // agents delivers each token as its own SSE frame; without this, every
  // frame triggers its own reducer pass and its own React render of the
  // whole workbench. Batching caps renders at the display refresh rate and
  // lets React commit all frames of a batch in a single pass.
  const coalesced = coalesceFrameHandlers(handlers);

  if (!webEventsStarted) {
    webEventsStarted = true;
    void connectEvents(lastSeq, coalesced);
  }
  return true;
}

/** Wraps frame handlers so onFrame calls land in a buffer flushed once per
 *  animation frame (order preserved). rAF is suspended in background tabs,
 *  so an independent 50ms timer drains the queue there — frames still get
 *  processed, just not aligned to paint. */
function coalesceFrameHandlers(handlers: {
  onFrame: GatewayFrameHandler;
  onStatus: GatewayStatusHandler;
}): { onFrame: GatewayFrameHandler; onStatus: GatewayStatusHandler } {
  let pending: GatewayFrame[] = [];
  let scheduled = false;
  const flush = () => {
    scheduled = false;
    if (!pending.length) return;
    const batch = pending;
    pending = [];
    for (const frame of batch) handlers.onFrame(frame);
  };
  const schedule = () => {
    if (scheduled) return;
    scheduled = true;
    if (typeof requestAnimationFrame === "function") requestAnimationFrame(flush);
    setTimeout(flush, 50);
  };
  return {
    onFrame: (frame) => {
      pending.push(frame);
      schedule();
    },
    onStatus: handlers.onStatus,
  };
}

async function connectEvents(
  lastSeq: number,
  handlers: {
    onFrame: GatewayFrameHandler;
    onStatus: GatewayStatusHandler;
  },
): Promise<void> {
  let sequence = lastSeq;
  let disconnected = false;
  for (;;) {
    try {
      const response = await fetch(webApiPath("/events"), {
        credentials: "same-origin",
        headers: {
          "Last-Event-ID": String(sequence),
          Accept: "text/event-stream",
        },
      });
      if (!response.ok || !response.body) throw new Error(`SSE ${response.status}`);
      if (disconnected) {
        disconnected = false;
        handlers.onStatus("reconnected");
      }

      const reader = response.body.getReader();
      const decoder = new TextDecoder();
      let buffered = "";
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        buffered += decoder.decode(value, { stream: true });
        for (;;) {
          const boundary = buffered.search(/\r?\n\r?\n/);
          if (boundary < 0) break;
          const leading = buffered.match(/^\r?\n/);
          const skip = leading ? leading[0].length : 2;
          const rawEvent = buffered.slice(0, boundary);
          buffered = buffered.slice(boundary + skip);
          const frame = parseSseEvent(rawEvent);
          if (!frame || frame.seq <= sequence) continue;
          sequence = frame.seq;
          handlers.onFrame(frame);
        }
      }
    } catch {
      // Reconnect below.
    }
    if (!disconnected) {
      disconnected = true;
      handlers.onStatus("disconnected");
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

function parseSseEvent(raw: string): {
  seq: number;
  kind: GatewayFrame["kind"];
  data: any;
} | null {
  let id: number | null = null;
  let kind: string | null = null;
  let data = "";
  for (const line of raw.split(/\r?\n/)) {
    if (line.startsWith("id:")) id = Number(line.slice(3).trim());
    else if (line.startsWith("event:")) kind = line.slice(6).trim();
    else if (line.startsWith("data:")) {
      const value = line.slice(5).trimStart();
      data += data ? `\n${value}` : value;
    }
  }
  if (id === null || !data) return null;
  if (kind !== "agent" && kind !== "host" && kind !== "notice" && kind !== "wiki" && kind !== "acp" && kind !== "lag") {
    return null;
  }
  try {
    return { seq: id, kind, data: JSON.parse(data) };
  } catch {
    return null;
  }
}

/** A request that carries or returns bytes rather than JSON: the body goes
 *  out as given and the response comes back unread. Like `gatewayRequest`,
 *  it relies on the gateway session cookie, so the token never reaches a page. */
export async function gatewayBinaryRequest(
  method: string, path: string, body?: BodyInit, signal?: AbortSignal,
): Promise<Response> {
  signal?.throwIfAborted();
  // A body this call did not build itself (a `File`) must not be re-labelled.
  const headers: Record<string, string> = {};
  if (typeof body === "string") headers["Content-Type"] = "text/plain; charset=utf-8";
  const response = await fetch(webApiPath(path), {
    method, credentials: "same-origin", cache: "no-store", headers, body, signal,
  });
  if (!response.ok) {
    let message = `${response.status} ${response.statusText}`;
    try { message = (await response.json())?.error ?? message; } catch { /* not JSON */ }
    throw new GatewayHttpError(response.status, message);
  }
  return response;
}

export async function pickUploadFiles(): Promise<File[]> {
  return new Promise<File[]>((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    input.multiple = true;
    // Any file type is accepted: documents become full text, everything
    // else is stored as an opaque attachment.
    input.onchange = () => resolve(Array.from(input.files ?? []));
    input.oncancel = () => resolve([]);
    input.click();
  });
}

export async function uploadBibFulltext(
  articleId: string,
  file: File | string,
): Promise<any> {
  const path = normalizeApiPath(
    `/bib/articles/${encodeURIComponent(articleId)}/fulltext`,
  );
  if (!(file instanceof File)) throw new Error("A browser file is required");
  const form = new FormData();
  form.append("file", file, file.name);
  const response = await fetch(webApiPath(path), {
    method: "POST",
    credentials: "same-origin",
    body: form,
  });
  const text = await response.text();
  const payload = text ? JSON.parse(text) : null;
  if (!response.ok) throw new Error(payload?.error ?? `Upload ${response.status}`);
  return payload;
}

export interface UploadAttachmentProgress {
  loaded: number;
  total: number;
  percent: number | null;
}

export async function uploadBibAttachment(
  articleId: string,
  file: File | string,
  options: {
    preferred?: boolean;
    title?: string;
    onProgress?: (progress: UploadAttachmentProgress) => void;
  } = {},
): Promise<any> {
  const { onProgress, ...uploadOptions } = options;
  const path = normalizeApiPath(
    `/bib/articles/${encodeURIComponent(articleId)}/attachments`,
  );
  if (!(file instanceof File)) throw new Error("A browser file is required");
  const form = new FormData();
  form.append("file", file, file.name);
  if (uploadOptions.preferred !== undefined) form.append("preferred", String(uploadOptions.preferred));
  if (uploadOptions.title) form.append("title", uploadOptions.title);
  if (onProgress && typeof XMLHttpRequest !== "undefined") {
    return new Promise((resolve, reject) => {
      const xhr = new XMLHttpRequest();
      xhr.open("POST", webApiPath(path));
      xhr.withCredentials = true;
      xhr.upload.onprogress = (event) => {
        if (event.lengthComputable && event.total > 0) {
          onProgress({
            loaded: event.loaded,
            total: event.total,
            percent: Math.min(100, Math.round((event.loaded / event.total) * 100)),
          });
        } else {
          onProgress({ loaded: event.loaded, total: file.size, percent: null });
        }
      };
      xhr.onload = () => {
        const text = xhr.responseText ?? "";
        let payload: any = null;
        if (text) {
          try {
            payload = JSON.parse(text);
          } catch {
            if (xhr.status >= 200 && xhr.status < 300) {
              reject(new Error("Server returned an invalid JSON response"));
              return;
            }
            payload = { error: text };
          }
        }
        if (xhr.status < 200 || xhr.status >= 300) {
          reject(new Error(payload?.error ?? `Upload ${xhr.status}`));
          return;
        }
        onProgress({ loaded: file.size, total: file.size, percent: 100 });
        resolve(payload);
      };
      xhr.onerror = () => reject(new Error("Network error while uploading attachment"));
      xhr.onabort = () => reject(new Error("Attachment upload aborted"));
      xhr.send(form);
    });
  }
  const response = await fetch(webApiPath(path), {
    method: "POST",
    credentials: "same-origin",
    body: form,
  });
  const text = await response.text();
  const payload = text ? JSON.parse(text) : null;
  if (!response.ok) throw new Error(payload?.error ?? `Upload ${response.status}`);
  return payload;
}

export async function fetchBibFulltextRaw(
  articleId: string,
  attachmentKey?: string | null,
  expectedHash?: string | null,
): Promise<{ bytes: Uint8Array; contentType: string }> {

  const response = await fetch(
    webApiPath(`${attachmentKey ? `/bib/articles/${encodeURIComponent(articleId)}/attachments/${encodeURIComponent(attachmentKey)}/raw` : `/bib/articles/${encodeURIComponent(articleId)}/fulltext/raw`}${expectedHash ? `?expected_hash=${encodeURIComponent(expectedHash)}` : ""}`),
    { credentials: "same-origin" },
  );
  if (!response.ok) {
    const payload = await response.json().catch(() => null);
    throw new Error(payload?.error ?? `Unable to load PDF (${response.status})`);
  }
  return {
    bytes: new Uint8Array(await response.arrayBuffer()),
    contentType: response.headers.get("content-type") ?? "application/pdf",
  };
}

/** Open an attachment snapshot for bounded reads in the CSV/TSV preview. */
export async function openBibAttachmentPreview(
  articleId: string,
  attachmentKey: string,
  initialHash: string | null,
  signal: AbortSignal,
): Promise<{ size: number; read: (start: number, end: number) => Promise<Uint8Array<ArrayBuffer>> }> {
  let expectedHash = initialHash;
  const request = async (range?: [number, number]) => {
    signal.throwIfAborted();
    const path = `/bib/articles/${encodeURIComponent(articleId)}/attachments/${encodeURIComponent(attachmentKey)}/raw`;
    const url = expectedHash ? `${path}?expected_hash=${encodeURIComponent(expectedHash)}` : path;
    const response = await fetch(webApiPath(url), {
      credentials: "same-origin",
      method: range ? "GET" : "HEAD",
      headers: range ? { Range: `bytes=${range[0]}-${range[1] - 1}` } : undefined,
      signal,
    });
    if (response.status !== (range ? 206 : 200)) {
      await response.body?.cancel();
      throw new GatewayHttpError(response.status, `Unable to read attachment preview (${response.status})`);
    }
    return {
      response,
      content_length: response.headers.get("content-length"),
      content_range: response.headers.get("content-range"),
      etag: response.headers.get("etag"),
    };
  };

  const metadata = await request();
  const size = Number(metadata.content_length ?? NaN);
  if (!Number.isSafeInteger(size) || size < 0) {
    throw new Error("Invalid attachment size");
  }
  expectedHash ??= metadata.etag?.match(/^"([^"]+)"$/)?.[1] ?? null;
  return {
    size,
    async read(start, end) {
      const result = await request([start, end]);
      signal.throwIfAborted();
      if (
        Number(result.content_length) !== end - start ||
        result.content_range !== `bytes ${start}-${end - 1}/${size}` ||
        result.etag !== metadata.etag
      ) {
        await result.response.body?.cancel();
        throw new Error("Attachment changed while loading its preview");
      }
      const bytes = new Uint8Array(await result.response.arrayBuffer());
      if (bytes.length !== end - start) throw new Error("Incomplete attachment preview range");
      return bytes;
    },
  };
}

/** Save the original attachment through the authenticated web/native transport. */
export async function downloadBibAttachment(
  articleId: string,
  filename: string,
  attachmentKey?: string | null,
  expectedHash?: string | null,
): Promise<string | null> {
  // Metadata may contain a path; only suggest a filename to the save dialog.
  const name = filename.split(/[\\/]/).pop()?.replace(/[\x00-\x1f]/g, "_") || "attachment";
  const { bytes, contentType } = await fetchBibFulltextRaw(articleId, attachmentKey, expectedHash);
  if (window.autonomicsDesktop) return window.autonomicsDesktop.saveFile(name, bytes);
  const url = URL.createObjectURL(new Blob([new Uint8Array(bytes)], { type: contentType }));
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = name;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  // Allow the browser to consume the URL before releasing it.
  window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
  return name;
}

export async function saveTextFile(
  defaultPath: string,
  contents: string,
  contentType = "text/plain",
): Promise<string | null> {
  if (window.autonomicsDesktop) return window.autonomicsDesktop.saveFile(defaultPath, new TextEncoder().encode(contents));

  const url = URL.createObjectURL(new Blob([contents], { type: contentType }));
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = defaultPath;
  anchor.click();
  URL.revokeObjectURL(url);
  return defaultPath;
}

// JSON long polling uses the same authenticated transport in web and desktop.
export function watchBibCollections(onChange: () => void): () => void {
  let stopped = false;
  let revision: number | undefined;
  void (async () => {
    while (!stopped) {
      try {
        const response = await gatewayRequest("GET", `/bib/collections/changes${revision === undefined ? "" : `?since=${revision}`}`);
        if (stopped) return;
        if (typeof response.revision !== "number") throw new Error("Missing bibliography revision");
        if (revision !== undefined && revision !== response.revision) onChange();
        revision = response.revision;
      } catch { if (!stopped) await new Promise(resolve => setTimeout(resolve, 2000)); }
    }
  })();
  return () => { stopped = true; };
}

/** Load an immutable compiler artifact through the authenticated transport. */
export async function fetchManuscriptArtifact(projectId: string, buildId: string, kind: "pdf" = "pdf"): Promise<Uint8Array> {
  const response = await fetch(webApiPath(`/bib/manuscripts/${encodeURIComponent(projectId)}/builds/${encodeURIComponent(buildId)}/${kind}`), {credentials: "same-origin"});
  if (!response.ok) {
    const payload = await response.json().catch(() => null);
    throw new Error(payload?.error ?? `Unable to load manuscript PDF (${response.status})`);
  }
  return new Uint8Array(await response.arrayBuffer());
}

/** Save binary exports through the desktop chooser or browser download. */
export async function saveBinaryFile(defaultPath: string, bytes: Uint8Array, contentType: string): Promise<string | null> {
  const filename = defaultPath.split(/[\\/]/).pop()?.replace(/[\x00-\x1f]/g, "_") || "export";
  if (window.autonomicsDesktop) return window.autonomicsDesktop.saveFile(filename, bytes);
  const url = URL.createObjectURL(new Blob([bytes.slice()], {type: contentType}));
  const anchor = document.createElement("a"); anchor.href = url; anchor.download = filename; anchor.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  return filename;
}
