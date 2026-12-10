// Narrow desktop bridge. The renderer never receives ipcRenderer or Node.
'use strict';

const { contextBridge, ipcRenderer } = require('electron');

function subscribe(channel, callback) {
  const listener = (_event, payload) => callback(payload);
  ipcRenderer.on(channel, listener);
  return () => ipcRenderer.removeListener(channel, listener);
}

const appearanceFlag = '--cutbot-appearance=';
const initial = process.argv.find(arg => arg.startsWith(appearanceFlag))?.slice(appearanceFlag.length);
contextBridge.exposeInMainWorld('cutbotDesktop', {
  appearance: {
    initial: JSON.parse(initial || '{}'),
    save: (name, value) => ipcRenderer.send('cutbot:appearance', name, value),
  },
  magpie: {
    status: () => ipcRenderer.invoke('cutbot:magpie:status'),
    install: () => ipcRenderer.invoke('cutbot:magpie:install'),
    start: () => ipcRenderer.invoke('cutbot:magpie:start'),
    stop: () => ipcRenderer.invoke('cutbot:magpie:stop'),
    upgrade: () => ipcRenderer.invoke('cutbot:magpie:upgrade'),
    login: provider => ipcRenderer.invoke('cutbot:magpie:login', provider),
    open: () => ipcRenderer.invoke('cutbot:magpie:open'),
    refresh: () => ipcRenderer.invoke('cutbot:magpie:refresh'),
    onStatus: callback => subscribe('cutbot:magpie:status', callback),
    onChanged: callback => subscribe('cutbot:magpie:changed', callback),
  },
});
