const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("autonomicsBrowser", {
  setBounds: (bounds) => ipcRenderer.send("browser:bounds", bounds),
  command: (action, address) => ipcRenderer.invoke("browser:command", action, address),
  selection: () => ipcRenderer.invoke("browser:selection"),
  onOpen: (listener) => {
    const receive = () => listener();
    ipcRenderer.on("browser:open", receive);
    return () => ipcRenderer.removeListener("browser:open", receive);
  },
  onSelectionOpened: (listener) => {
    const receive = (_event, selection) => listener(selection);
    ipcRenderer.on("browser:selection-opened", receive);
    return () => ipcRenderer.removeListener("browser:selection-opened", receive);
  },
  subscribe: (listener) => {
    const receive = (_event, state) => listener(state);
    ipcRenderer.on("browser:state", receive);
    return () => ipcRenderer.removeListener("browser:state", receive);
  },
});

contextBridge.exposeInMainWorld("autonomicsDesktop", {
  openExternalLink: (address) => ipcRenderer.invoke("desktop:open-external-link", address),
  saveFile: (filename, bytes) => ipcRenderer.invoke("desktop:save-file", filename, bytes),
  openAcpWorkspaceFile: (workspaceId, path, action) =>
    ipcRenderer.invoke("desktop:open-acp-workspace-file", workspaceId, path, action),
  pickFolder: (title) => ipcRenderer.invoke("desktop:pick-folder", title),
});
