import "./styles/tokens.css";
import "./styles/sidebar.css";
import "./styles/settings.css";
import "./styles/shortcuts.css";
import "./styles/monitor.css";
import { createBackend } from "./backend";
import { uiBus } from "./bus";
import { mountMonitor } from "./monitor";
import { mountSettings } from "./settings";
import { mountShortcuts } from "./shortcuts";
import { mountSidebar } from "./sidebar";

const root = document.getElementById("app");
if (!root) throw new Error("#app missing");

const backend = await createBackend();
const view = new URLSearchParams(window.location.search).get("window");
if (view === "shortcuts") {
  mountShortcuts(root, backend);
} else if (view === "monitor") {
  mountMonitor(root, backend);
} else {
  mountSidebar(root, backend);
  mountSettings(root, backend);
  void backend.listen("open-settings", () => uiBus.openSettings());
}
