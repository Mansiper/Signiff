// The window is an app, not a web page: no browser menu (Refresh, Save as, Print, Inspect)
// and none of its shortcuts. Text fields keep their own Cut/Copy/Paste menu.
function editable(target: EventTarget | null): boolean {
  return target instanceof HTMLElement && target.closest("input, textarea, [contenteditable]") !== null;
}

export function blockedShortcut(event: KeyboardEvent): boolean {
  const key = event.key.toLowerCase();
  const ctrl = event.ctrlKey || event.metaKey;
  if (key === "f5" || key === "f12") return true;
  if (ctrl && event.shiftKey && ["i", "j", "c", "r"].includes(key)) return true;
  return ctrl && !event.shiftKey && ["r", "p", "u"].includes(key);
}

export function lockdown(target: Window = window) {
  target.addEventListener("contextmenu", (event) => {
    if (!editable(event.target)) event.preventDefault();
  });
  target.addEventListener(
    "keydown",
    (event) => {
      if (blockedShortcut(event)) event.preventDefault();
    },
    true,
  );
}
