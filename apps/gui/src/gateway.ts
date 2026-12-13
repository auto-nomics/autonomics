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

const isTauri =
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
const WEB_API_PREFIX = "/api/v1";
/** Session endpoints live outside the `/api/v1` namespace. */
const WEB_SESSION_PATH = "/api/session";
let webEventsStarted = false;

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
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

async function tauriInvoke<T>(command: string, args?: unknown): Promise<T> {
  const core = await import("@tauri-apps/api/core");
  return core.invoke<T>(command, args as any);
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
    if (isTauri) void tauriInvoke("cancel_api_request", {requestId:id}).catch(() => {});
    else if (search) void fetch(webApiPath("/bib/search/cancel"), {method:"POST",credentials:"same-origin",keepalive:true,headers:{"Content-Type":"application/json"},body:JSON.stringify({request_id:id})}).catch(() => {});
  };
  signal?.addEventListener("abort",cancel,{once:true});
  try {
    if (isTauri) {
      const result = await tauriInvoke<{data:any}>("api",{method,path:normalizeApiPath(path),body:body===undefined?null:body,requestId:id??null});
      signal?.throwIfAborted();return result.data;
    }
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
  if (isTauri) {
    // The desktop app reads the token from the local state directory
    // and attaches it in Rust — there is nothing to exchange.
    return;
  }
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
  if (isTauri) return;
  await fetch(WEB_SESSION_PATH, {
    method: "DELETE",
    credentials: "same-origin",
  }).catch(() => {});
}

export async function probeGateway(): Promise<GatewayProbe> {
  if (isTauri) {
    const view = await tauriInvoke<{
      running: boolean;
      addr: string;
    }>("probe");
    return {
      running: view.running,
      addr: view.addr,
    };
  }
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
  if (isTauri) {
    const events = await import("@tauri-apps/api/event");
    await Promise.all([
      events.listen<GatewayFrame>(
        "gateway-frame",
        (event) => coalesced.onFrame(event.payload),
      ),
      events.listen<"disconnected" | "reconnected">(
        "gateway-status",
        (event) => coalesced.onStatus(event.payload),
      ),
    ]);
    return tauriInvoke("start_events", { lastSeq });
  }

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

export async function pickUploadFiles(): Promise<Array<File | string>> {
  if (!isTauri) {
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
  const dialog = await import("@tauri-apps/plugin-dialog");
  const result = await dialog.open({
    multiple: true, directory: false, title: "Select attachments",
    filters: [{ name: "All files", extensions: ["*"] }, { name: "Documents", extensions: ["pdf", "html", "htm", "txt"] }, { name: "Images", extensions: ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "svg", "tif", "tiff"] }, { name: "Tables", extensions: ["csv", "tsv", "xlsx", "xlsm", "xls", "ods"] }],
  });
  return result ? (Array.isArray(result) ? result : [result]) : [];
}

export async function uploadBibFulltext(
  articleId: string,
  file: File | string,
): Promise<any> {
  const path = normalizeApiPath(
    `/bib/articles/${encodeURIComponent(articleId)}/fulltext`,
  );
  if (isTauri) {
    return tauriInvoke("upload_bib_fulltext", {
      request: { articleId, path: file },
    });
  }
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
  if (isTauri) {
    const total = file instanceof File ? file.size : 0;
    onProgress?.({ loaded: 0, total, percent: null });
    let result: any;
    if (file instanceof File) {
      if (file.size > 50 * 1024 * 1024) throw new Error("Attachment exceeds 50 MiB upload limit");
      const bytes = new Uint8Array(await file.arrayBuffer());
      const parts: string[] = [];
      for (let offset = 0; offset < bytes.length; offset += 32768) parts.push(String.fromCharCode(...bytes.subarray(offset, offset + 32768)));
      result = await tauriInvoke("upload_bib_fulltext", { request: { articleId, filename: file.name, dataBase64: btoa(parts.join("")), append: true, ...uploadOptions } });
    } else {
      result = await tauriInvoke("upload_bib_fulltext", { request: { articleId, path: file, append: true, ...uploadOptions } });
    }
    onProgress?.({ loaded: total, total, percent: 100 });
    return result;
  }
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
  if (isTauri) {
    const result = await tauriInvoke<{
      data_base64: string;
      content_type: string;
    }>("bib_fulltext_raw", { articleId, attachmentKey: attachmentKey ?? null, expectedHash: expectedHash ?? null });
    const binary = atob(result.data_base64);
    const bytes = new Uint8Array(binary.length);
    for (let index = 0; index < binary.length; index += 1) {
      bytes[index] = binary.charCodeAt(index);
    }
    return { bytes, contentType: result.content_type };
  }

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
    if (isTauri) {
      return tauriInvoke<{
        data_base64: string;
        content_length: string | null;
        content_range: string | null;
        etag: string | null;
      }>("bib_attachment_preview_read", {
        articleId, attachmentKey, expectedHash, range: range ?? null,
      });
    }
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
        if ("response" in result) await result.response.body?.cancel();
        throw new Error("Attachment changed while loading its preview");
      }
      const bytes = "response" in result
        ? new Uint8Array(await result.response.arrayBuffer())
        : Uint8Array.from(atob(result.data_base64), (character) => character.charCodeAt(0));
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
  if (isTauri) {
    const dialog = await import("@tauri-apps/plugin-dialog");
    const path = await dialog.save({ title: "Download attachment", defaultPath: name });
    if (!path) return null;
    await tauriInvoke("save_bib_attachment", {
      articleId, attachmentKey: attachmentKey ?? null, expectedHash: expectedHash ?? null, path,
    });
    return path;
  }
  const { bytes, contentType } = await fetchBibFulltextRaw(articleId, attachmentKey, expectedHash);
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
  if (isTauri) {
    const dialog = await import("@tauri-apps/plugin-dialog");
    const path = await dialog.save({
      title: "Save export",
      defaultPath,
    });
    if (!path) return null;
    await tauriInvoke("save_bib_export", {
      request: { path, contents },
    });
    return path;
  }

  const url = URL.createObjectURL(new Blob([contents], { type: contentType }));
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = defaultPath;
  anchor.click();
  URL.revokeObjectURL(url);
  return defaultPath;
}

export function reportFrontendReady(
  stage: string,
  detail: Record<string, unknown>,
): void {
  if (!isTauri) return;
  void tauriInvoke("frontend_ready", { stage, detail }).catch(() => {});
}

// JSON long polling uses the same authenticated bridge in web and Tauri.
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

/** One enrollment request; never replay a deployment after a dropped stream. */
export async function gatewayEnrollment<T>(
  request: unknown,
  onProgress: (event: { stage: string; message: string; uploaded_bytes?: number; total_bytes?: number }) => void,
): Promise<T> {
  if (isTauri) {
    const { Channel } = await import("@tauri-apps/api/core");
    const channel = new Channel<Parameters<typeof onProgress>[0]>();
    channel.onmessage = onProgress;
    return tauriInvoke<T>("enroll_compute", { request, onProgress: channel });
  }
  const response = await fetch(webApiPath("/compute/enroll/stream"), {
    method: "POST", credentials: "same-origin",
    headers: { "Content-Type": "application/json", Accept: "text/event-stream" },
    body: JSON.stringify(request),
  });
  if (!response.ok) {
    const payload = await response.json().catch(() => null);
    throw new GatewayHttpError(response.status, payload?.error ?? i18n.t("workbench:gateway.enrollFailed", { status: response.status }));
  }
  if (!response.body) throw new Error(i18n.t("workbench:gateway.noStream"));
  const { readSseJson } = await import("./gateway-stream");
  try {
  for await (const raw of readSseJson(response.body)) {
    const event = raw as { type: string; stage: string; message: string; state: T; uploaded_bytes?: number; total_bytes?: number };
    if (event.type === "progress") onProgress(event);
    else if (event.type === "result") return event.state;
    else if (event.type === "error") throw new GatewayHttpError(400, event.message);
    else throw new Error(i18n.t("workbench:gateway.unrecognizedProgress"));
  }
  } catch (error) {
    if (error instanceof GatewayHttpError) throw error;
    throw new Error(i18n.t("workbench:gateway.progressDisconnected"));
  }
  throw new Error(i18n.t("workbench:gateway.progressDisconnected"));
}

/** Load an immutable compiler artifact through the authenticated transport. */
export async function fetchManuscriptArtifact(projectId: string, buildId: string, kind: "pdf" = "pdf"): Promise<Uint8Array> {
  if (isTauri) {
    const result = await tauriInvoke<{data_base64: string}>("manuscript_artifact_raw", { projectId, buildId });
    return Uint8Array.from(atob(result.data_base64), character => character.charCodeAt(0));
  }
  const response = await fetch(webApiPath(`/bib/manuscripts/${encodeURIComponent(projectId)}/builds/${encodeURIComponent(buildId)}/${kind}`), {credentials: "same-origin"});
  if (!response.ok) {
    const payload = await response.json().catch(() => null);
    throw new Error(payload?.error ?? `Unable to load manuscript PDF (${response.status})`);
  }
  return new Uint8Array(await response.arrayBuffer());
}

/** Save binary exports with a native file chooser on desktop. */
export async function saveBinaryFile(defaultPath: string, bytes: Uint8Array, contentType: string): Promise<string | null> {
  const filename = defaultPath.split(/[\\/]/).pop()?.replace(/[\x00-\x1f]/g, "_") || "export";
  if (isTauri) {
    const dialog = await import("@tauri-apps/plugin-dialog");
    const path = await dialog.save({title: "Save export", defaultPath: filename});
    if (!path) return null;
    let binary = "";
    for (let offset = 0; offset < bytes.length; offset += 8192) binary += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
    await tauriInvoke("save_binary_export", {path, dataBase64: btoa(binary)});
    return path;
  }
  const url = URL.createObjectURL(new Blob([bytes.slice()], {type: contentType}));
  const anchor = document.createElement("a"); anchor.href = url; anchor.download = filename; anchor.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  return filename;
}
