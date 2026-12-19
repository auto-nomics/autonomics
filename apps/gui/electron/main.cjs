const { app, BrowserWindow, Menu, WebContentsView, dialog, ipcMain, session, shell } = require("electron");
const path = require("node:path");
const os = require("node:os");
const net = require("node:net");
const fs = require("node:fs/promises");
const { existsSync, readFileSync } = require("node:fs");
const { spawn } = require("node:child_process");
const { startAgentBrowser } = require("./agent-browser.cjs");
const { captureBrowserSelection } = require("./browser-selection.cjs");

const stateDir = process.env.AUTONOMICS_STATE_DIR || path.join(os.homedir(), ".autonomics");
function publishedAddress() {
  try {
    return readFileSync(path.join(stateDir, "gateway.addr"), "utf8").trim();
  } catch {
    return "";
  }
}
const useVite = !app.isPackaged && process.argv.includes("--vite");
let gateway;
let workbench;
let agentBrowser;

function resolveGatewayUrl() {
  const url = new URL(`http://${process.env.AUTONOMICS_HTTP_API_ADDR || publishedAddress() || "127.0.0.1:8765"}`);
  if (url.hostname === "0.0.0.0") url.hostname = "127.0.0.1";
  if (url.hostname === "[::]") url.hostname = "[::1]";
  return url;
}

function bundledBackendPath() {
  const name = process.platform === "win32" ? "autonomics.exe" : "autonomics";
  if (process.env.AUTONOMICS_BACKEND_BINARY) return path.resolve(process.env.AUTONOMICS_BACKEND_BINARY);
  return app.isPackaged ? path.join(process.resourcesPath, name) : "";
}

function runBackend(executable, args, timeoutMs) {
  return new Promise((resolve, reject) => {
    const child = spawn(executable, args, {
      env: { ...process.env, AUTONOMICS_STATE_DIR: stateDir },
      stdio: ["ignore", "pipe", "pipe"],
      windowsHide: true,
    });
    let stdout = "";
    let stderr = "";
    let settled = false;
    const capture = (current, chunk) => (current + chunk).slice(-64 * 1024);
    const timer = setTimeout(() => {
      settled = true;
      child.kill();
      reject(new Error(`${path.basename(executable)} ${args.join(" ")} timed out after ${Math.round(timeoutMs / 1000)}s`));
    }, timeoutMs);
    child.stdout.on("data", (chunk) => { stdout = capture(stdout, chunk); });
    child.stderr.on("data", (chunk) => { stderr = capture(stderr, chunk); });
    child.on("error", (error) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      reject(error);
    });
    child.on("close", (code, signal) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve({ code, signal, stdout, stderr });
    });
  });
}

async function ensureBundledBackend() {
  if (useVite || process.env.AUTONOMICS_HTTP_API_ADDR || process.env.AUTONOMICS_HTTP_API_TOKEN) return;
  const executable = bundledBackendPath();
  if (!executable) return;
  if (!existsSync(executable)) {
    if (app.isPackaged) throw new Error(`Bundled Autonomics backend not found at ${executable}.`);
    return;
  }
  // Reuse a resident daemon started by an earlier launch.
  const status = await runBackend(executable, ["serve", "status"], 20_000);
  if (status.code === 0) return;
  // `autonomics serve` spawns the detached daemon and exits once it is ready.
  const started = await runBackend(executable, ["serve"], 120_000);
  if (started.code !== 0) {
    const detail = (started.stderr || started.stdout || "").trim().split("\n").slice(-15).join("\n");
    const reason = started.code === null ? `signal ${started.signal}` : `exit ${started.code}`;
    throw new Error(`Autonomics backend failed to start (${reason}).${detail ? `\n${detail}` : ""}`);
  }
}

async function gatewayToken() {
  return (
    process.env.AUTONOMICS_HTTP_API_TOKEN ||
    (await fs.readFile(path.join(stateDir, "gateway.token"), "utf8").catch(() => ""))
  ).trim();
}

function isLoopbackHost(hostname) {
  const host = hostname.replace(/^\[|\]$/g, "");
  if (host === "localhost") return true;
  const family = net.isIP(host);
  if (family === 4) return host.split(".")[0] === "127";
  if (family === 6) return host === "::1" || host === "0:0:0:0:0:0:0:1";
  return false;
}

function allowedPage(address) {
  const url = URL.parse(address);
  if (!url || !["http:", "https:"].includes(url.protocol) || url.username || url.password) {
    return false;
  }
  // The dev proxy attaches the gateway token. Keep its port and the gateway
  // endpoint outside the guest session, including requests from subframes.
  return url.origin !== workbench.origin && url.origin !== gateway.origin
    && (!workbench.port || url.port !== workbench.port)
    && url.port !== String(agentBrowser?.port)
    && (!gateway.port || url.port !== gateway.port);
}

if (!app.requestSingleInstanceLock()) app.quit();

app.on("second-instance", () => {
  const window = BrowserWindow.getAllWindows()[0];
  if (window?.isMinimized()) window.restore();
  window?.focus();
});

app.whenReady().then(async () => {
  const icon = path.join(__dirname, "../public/icons/autonomics-512.png");
  app.dock?.setIcon(icon);
  await ensureBundledBackend();
  gateway = resolveGatewayUrl();
  workbench = useVite
    ? new URL(`http://127.0.0.1:${process.env.AUTONOMICS_ELECTRON_DEV_PORT ?? "1420"}`)
    : gateway;

  const guest = session.fromPartition("autonomics-browser");
  guest.setPermissionRequestHandler((_contents, _permission, callback) => callback(false));
  guest.setPermissionCheckHandler(() => false);
  guest.on("will-download", (event) => event.preventDefault());
  guest.webRequest.onBeforeRequest((details, callback) => {
    const url = URL.parse(details.url);
    const network = url && ["http:", "https:", "ws:", "wss:"].includes(url.protocol);
    if (url?.protocol === "ws:") url.protocol = "http:";
    if (url?.protocol === "wss:") url.protocol = "https:";
    callback({ cancel: url?.protocol === "file:" || Boolean(network && !allowedPage(url.href)) });
  });

  const shellSession = session.fromPartition("persist:autonomics-workbench");
  if (!useVite) {
    shellSession.webRequest.onBeforeSendHeaders({ urls: [`${gateway.origin}/api/v1/*`] },
      async (details, callback) => {
        if (URL.parse(details.url)?.origin !== gateway.origin) {
          callback({ requestHeaders: details.requestHeaders });
          return;
        }
        const token = process.env.AUTONOMICS_HTTP_API_TOKEN ||
          await fs.readFile(path.join(stateDir, "gateway.token"), "utf8").catch(() => "");
        if (token.trim()) details.requestHeaders.Authorization = `Bearer ${token.trim()}`;
        callback({ requestHeaders: details.requestHeaders });
      });
  }
  const window = new BrowserWindow({
    icon,
    title: "Autonomics",
    width: 1280,
    height: 850,
    webPreferences: { session: shellSession, preload: path.join(__dirname, "preload.cjs"), sandbox: true, contextIsolation: true },
  });
  if (process.platform === "linux" || process.platform === "win32") {
    window.removeMenu();
  }
  const view = new WebContentsView({
    webPreferences: { session: guest, sandbox: true, contextIsolation: true, nodeIntegration: false },
  });
  view.setVisible(false);
  window.contentView.addChildView(view);
  const page = view.webContents;
  const shellContents = window.webContents;
  agentBrowser = await startAgentBrowser(page, stateDir, allowedPage);
  const fromWorkbench = (event) => event.sender === shellContents && event.senderFrame === shellContents.mainFrame
    && URL.parse(event.senderFrame.url)?.origin === workbench.origin;

  async function openWorkbenchLink(address) {
    if (!allowedPage(address) || URL.parse(shellContents.getURL())?.origin !== workbench.origin) return;
    shellContents.send("browser:open");
    await page.loadURL(address);
  }

  shellContents.setWindowOpenHandler(({ url }) => {
    const target = URL.parse(url);
    if (target?.origin === "https://auth.openai.com"
        && target.pathname === "/api/accounts/authorize"
        && !target.username && !target.password) {
      void shell.openExternal(target.href).catch(() => {
        console.error("Could not open the system browser for ChatGPT sign-in.");
      });
    } else {
      void openWorkbenchLink(url).catch(console.error);
    }
    return { action: "deny" };
  });
  for (const name of ["will-frame-navigate", "will-redirect"]) {
    shellContents.on(name, (event) => {
      if (URL.parse(event.url)?.origin === workbench.origin) return;
      event.preventDefault();
      if (name === "will-frame-navigate" && event.isMainFrame) {
        void openWorkbenchLink(event.url).catch(console.error);
      }
    });
  }
  shellContents.on("did-start-navigation", (event) => {
    if (event.isMainFrame && !event.isSameDocument) {
      view.setVisible(false);
      if (agentBrowser?.agent) void agentBrowser.share(null).catch(console.error);
    }
  });
  page.setWindowOpenHandler(() => ({ action: "deny" }));
  for (const name of ["will-frame-navigate", "will-redirect"]) {
    page.on(name, (event) => {
      if (!allowedPage(event.url)) event.preventDefault();
    });
  }

  let error = "";
  function state() {
    return {
      url: allowedPage(page.getURL()) ? page.getURL() : "",
      title: page.getTitle(),
      loading: page.isLoading(),
      canGoBack: page.navigationHistory.canGoBack(),
      canGoForward: page.navigationHistory.canGoForward(),
      error,
      sharedAgent: agentBrowser?.agent ?? null,
    };
  }

  function publish() {
    if (!shellContents.isDestroyed()) shellContents.send("browser:state", state());
  }

  for (const name of ["did-navigate", "did-navigate-in-page", "page-title-updated", "did-stop-loading"]) {
    page.on(name, publish);
  }
  page.on("did-start-loading", () => {
    error = "";
    publish();
  });
  page.on("did-fail-load", (_event, code, description, _url, mainFrame) => {
    if (!mainFrame || code === -3) return;
    error = description;
    publish();
  });

  async function selectedText(frame, point) {
    if (!view.getVisible() || !frame || !allowedPage(page.getURL()) || !allowedPage(frame.url)) return null;
    return captureBrowserSelection(page, frame, point).catch(() => null);
  }

  page.on("context-menu", (_event, params) => {
    if (!params.selectionText.trim() || params.isEditable) return;
    const label = app.getLocale().startsWith("zh") ? "询问网页选区" : "Ask about page selection";
    Menu.buildFromTemplate([
      { role: "copy" },
      { label, click: async () => {
        const selection = await selectedText(params.frame ?? page.mainFrame, { x: params.x, y: params.y, height: 1 });
        if (selection && !shell.isDestroyed()) shell.send("browser:selection-opened", selection);
      } },
    ]).popup({ window });
  });

  ipcMain.handle("browser:selection", (event) => {
    if (!fromWorkbench(event)) throw new Error("Unknown browser selection sender");
    return selectedText(page.focusedFrame ?? page.mainFrame);
  });

  ipcMain.on("browser:bounds", (event, bounds) => {
    if (!fromWorkbench(event)) return;
    if (bounds === null) {
      view.setVisible(false);
      return;
    }
    const { x, y, width, height } = bounds;
    if (![x, y, width, height].every(Number.isSafeInteger) || x < 0 || y < 0 || width < 1 || height < 1) return;
    const [clientWidth, clientHeight] = window.getContentSize();
    if (x >= clientWidth || y >= clientHeight) return;
    view.setBounds({ x, y, width: Math.min(width, clientWidth - x), height: Math.min(height, clientHeight - y) });
    view.setVisible(true);
  });

  ipcMain.handle("browser:command", async (event, action, address) => {
    if (!fromWorkbench(event)) throw new Error("Unknown browser command sender");
    if (action === "close") {
      view.setVisible(false);
      const revoke = agentBrowser.share(null);
      await page.loadURL("about:blank");
      page.navigationHistory.clear();
      await revoke;
    } else if (action === "share") {
      if (address !== null && !allowedPage(page.getURL())) throw new Error("Open a page before sharing.");
      await agentBrowser.share(address);
      publish();
    } else if (action === "go") {
      if (typeof address !== "string" || !allowedPage(address)) {
        throw new Error("Enter an HTTP or HTTPS address outside the Autonomics service ports.");
      }
      await page.loadURL(address);
    } else if (action === "back" && page.navigationHistory.canGoBack()) {
      page.navigationHistory.goBack();
    } else if (action === "forward" && page.navigationHistory.canGoForward()) {
      page.navigationHistory.goForward();
    } else if (action === "reload" && page.getURL()) {
      page.reload();
    }
    return state();
  });

  ipcMain.handle("desktop:open-external-link", async (event, address) => {
    if (!fromWorkbench(event)) throw new Error("Untrusted external link request");
    const url = typeof address === "string" ? URL.parse(address) : null;
    if (!url || !["http:", "https:", "mailto:"].includes(url.protocol)) {
      throw new Error("Unsupported external link");
    }
    if (url.protocol === "mailto:") {
      await shell.openExternal(url.href);
    } else {
      if (!allowedPage(url.href)) throw new Error("Unsupported browser address");
      await openWorkbenchLink(url.href);
    }
  });

  ipcMain.handle("desktop:save-file", async (event, filename, bytes) => {
    if (!fromWorkbench(event) || typeof filename !== "string" || !(bytes instanceof Uint8Array)) {
      throw new Error("Invalid desktop save request");
    }
    const basename = path.win32.basename(path.posix.basename(filename)) || "export";
    const result = await dialog.showSaveDialog(window, { defaultPath: basename });
    if (result.canceled || !result.filePath) return null;
    await fs.writeFile(result.filePath, bytes);
    return result.filePath;
  });

  ipcMain.handle("desktop:open-acp-workspace-file", async (event, workspaceId, filePath, action) => {
    if (!fromWorkbench(event)) throw new Error("Invalid desktop file request");
    if (!isLoopbackHost(gateway.hostname)) {
      throw new Error("System file actions require a local ACP gateway.");
    }
    if (typeof workspaceId !== "string" || !/^[A-Za-z0-9_-]+$/.test(workspaceId)) {
      throw new Error("Invalid ACP workspace ID.");
    }
    if (
      typeof filePath !== "string" ||
      !filePath ||
      filePath.includes("\0") ||
      path.isAbsolute(filePath) ||
      !["default_app", "containing_folder"].includes(action)
    ) {
      throw new Error("Invalid ACP workspace file path.");
    }
    const token = await gatewayToken();
    const response = await fetch(
      `${gateway.origin}/api/v1/acp/workspaces/${encodeURIComponent(workspaceId)}`,
      { headers: token ? { Authorization: `Bearer ${token}` } : {} },
    );
    const payload = await response.json().catch(() => null);
    if (!response.ok) {
      throw new Error(payload?.error ?? `${response.status} ${response.statusText}`);
    }
    const root = payload?.root_path;
    if (typeof root !== "string" || !path.isAbsolute(root)) {
      throw new Error("ACP workspace has no local root.");
    }
    const rootReal = await fs.realpath(root);
    const fileReal = await fs.realpath(path.join(rootReal, filePath));
    const relative = path.relative(rootReal, fileReal);
    if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) {
      throw new Error("File is outside the ACP workspace or is not a regular file.");
    }
    const status = await fs.stat(fileReal);
    if (!status.isFile()) {
      throw new Error("File is outside the ACP workspace or is not a regular file.");
    }
    if (action === "default_app") {
      const failure = await shell.openPath(fileReal);
      if (failure) throw new Error(failure);
    } else {
      shell.showItemInFolder(fileReal);
    }
  });

  ipcMain.handle("desktop:pick-folder", async (event, title) => {
    if (!fromWorkbench(event)) throw new Error("Invalid desktop folder request");
    const result = await dialog.showOpenDialog(window, {
      properties: ["openDirectory"],
      ...(typeof title === "string" && title ? { title: title.slice(0, 200) } : {}),
    });
    if (result.canceled || !result.filePaths[0]) return null;
    return result.filePaths[0];
  });

  window.on("closed", () => {
    ipcMain.removeAllListeners("browser:bounds");
    ipcMain.removeHandler("browser:command");
    ipcMain.removeHandler("desktop:save-file");
    ipcMain.removeHandler("desktop:open-acp-workspace-file");
    ipcMain.removeHandler("desktop:pick-folder");
    page.close();
  });
  await window.loadURL(workbench.href);
}).catch((error) => {
  console.error("Unable to start the Autonomics desktop.", error);
  if (app.isPackaged) dialog.showErrorBox("Unable to start Autonomics", error.message);
  app.exit(1);
});

app.on("window-all-closed", () => app.quit());

app.on("before-quit", (event) => {
  if (!agentBrowser) return;
  event.preventDefault();
  const bridge = agentBrowser;
  agentBrowser = undefined;
  void bridge.close().catch(console.error).finally(() => app.quit());
});
