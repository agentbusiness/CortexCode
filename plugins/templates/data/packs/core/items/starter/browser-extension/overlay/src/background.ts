/// <reference types="chrome" />

// The background service worker: it wakes for events and may stop at any time,
// so anything it must remember goes to chrome.storage, not to variables.
chrome.runtime.onInstalled.addListener(() => {
  chrome.storage.local.set({ installedAt: Date.now() });
});
