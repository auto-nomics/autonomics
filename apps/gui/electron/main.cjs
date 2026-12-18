const { app, BrowserWindow, WebContentsView, dialog, ipcMain, session } = require("electron");
const path = require("node:path");
const os = require("node:os");
const fs = require("node:fs/promises");
const { readFileSync } = require("node:fs");
const { startAgentBrowser } = require("./agent-browser.cjs");

const stateDir = process.env.AUTONOMICS_STATE_DIR || path.join(os.homedir(), ".autonomics");
function publishedAddress() {
  try {
    return readFileSync(path.join(stateDir, "gateway.addr"), "utf8").trim();
  } catch {
    return "";
  }
}
const gateway = new URL(`http://${process.env.AUTONOMICS_HTTP_API_ADDR || publishedAddress() || "127.0.0.1:8765"}`);
if (gateway.hostname === "0.0.0.0") gateway.hostname = "127.0.0.1";
if (gateway.hostname === "[::]") gateway.hostname = "[::1]";
const useVite = !app.isPackaged && process.argv.includes("--vite");
const workbench = useVite
  ? new URL(`http://127.0.0.1:${process.env.AUTONOMICS_ELECTRON_DEV_PORT ?? "1420"}`)
  : gateway;
let agentBrowser;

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
    title: "Autonomics",
    width: 1280,
    height: 850,
    webPreferences: { session: shellSession, preload: path.join(__dirname, "preload.cjs"), sandbox: true, contextIsolation: true },
  });
  const view = new WebContentsView({
    webPreferences: { session: guest, sandbox: true, contextIsolation: true, nodeIntegration: false },
  });
  view.setVisible(false);
  window.contentView.addChildView(view);
  const page = view.webContents;
  const shell = window.webContents;
  agentBrowser = await startAgentBrowser(page, stateDir, allowedPage);
  const fromWorkbench = (event) => event.sender === shell && event.senderFrame === shell.mainFrame
    && URL.parse(event.senderFrame.url)?.origin === workbench.origin;

  shell.setWindowOpenHandler(() => ({ action: "deny" }));
  for (const name of ["will-frame-navigate", "will-redirect"]) {
    shell.on(name, (event) => {
      if (URL.parse(event.url)?.origin !== workbench.origin) event.preventDefault();
    });
  }
  shell.on("did-start-navigation", (event) => {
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
    if (!shell.isDestroyed()) shell.send("browser:state", state());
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

  window.on("closed", () => {
    ipcMain.removeAllListeners("browser:bounds");
    ipcMain.removeHandler("browser:command");
    ipcMain.removeHandler("desktop:save-file");
    page.close();
  });
  await window.loadURL(workbench.href);
}).catch((error) => {
  console.error("Unable to start the Autonomics desktop. Start the gateway with autonomics serve.", error.message);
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
