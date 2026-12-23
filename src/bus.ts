/** UI-internal signals shared by the sidebar and settings modules. Not part of the backend contract. */
const target = new EventTarget();

export const uiBus = {
  /** The sidebar gear, the tray menu and keyboard shortcuts call this. */
  openSettings(): void {
    target.dispatchEvent(new Event("open-settings"));
  },
  onOpenSettings(cb: () => void): () => void {
    target.addEventListener("open-settings", cb);
    return () => target.removeEventListener("open-settings", cb);
  },
  /** The settings module reports its open state so the sidebar can size the window to the visible shape. */
  setSettingsOpen(open: boolean): void {
    target.dispatchEvent(new CustomEvent("settings-open", { detail: open }));
  },
  onSettingsOpen(cb: (open: boolean) => void): () => void {
    const h = (e: Event) => cb((e as CustomEvent<boolean>).detail);
    target.addEventListener("settings-open", h);
    return () => target.removeEventListener("settings-open", h);
  },
};
