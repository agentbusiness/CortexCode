/// <reference types="chrome" />
import "./style.css";

const tabTitle = document.querySelector<HTMLParagraphElement>("#tab-title")!;

async function showActiveTab(): Promise<void> {
  // The dev server shows the popup as a plain page, where the extension API is missing.
  if (typeof chrome === "undefined" || !chrome.tabs) {
    tabTitle.textContent = "Load the built extension to see the current tab.";
    return;
  }
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  tabTitle.textContent = tab?.title ?? "No tab";
}

showActiveTab();
