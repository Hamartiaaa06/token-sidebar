import { uiBus } from "../bus";
import type { Backend, Connection, LimitWindow, Project, ProviderId, Settings, Snapshot } from "../contract";
import { providerLimits, PROVIDERS } from "../usage";
import { h, setNote, setText } from "./dom";
import { activityIn, chartView, connectionText, lastActiveText, limitView, projectsIn, projectsNote, scanText, shareText, statsText, type ChartView, type Range } from "./model";
import { followSettings, createSaver, type Saver } from "./saver";

/** Logical px. The sidebar sizes the OS window to at least this while the panel is open. */
export const SETTINGS_PANEL = { widthPx: 440, heightPx: 600 } as const;

const errText = (e: unknown): string => (typeof e === "string" ? e : e instanceof Error ? e.message : "Something went wrong");
const errorLine = (): HTMLElement => h("div", { class: "s-err", role: "alert", hidden: true });

// Each part builds its elements once and returns how to update them, so a refresh never loses focus or scroll.

function limitBlock(provider: ProviderId, title: string) {
  const percent = h("span", { class: "s-percent" });
  const status = h("span", { class: "s-status" });
  const fill = h("div", { class: "s-meter-fill" });
  const detail = h("div"), updated = h("div", { class: "s-dim" });
  const el = h("div", { class: "s-limit" },
    h("div", { class: "s-limit-top" }, h("h4", {}, title), status, percent),
    h("div", { class: "s-meter", "aria-hidden": "true" }, fill),
    h("div", { class: "s-limit-foot" }, detail, updated));
  return {
    el,
    update(w: LimitWindow, connection: Connection, now: number): void {
      const v = limitView(w, provider, connection, now);
      el.dataset["level"] = v.level;
      setText(percent, v.percent); setText(status, v.status);
      fill.style.setProperty("--fill", `${v.fill}%`);
      setText(detail, v.detail); setText(updated, v.updated);
    },
  };
}

function projectRow(open: (key: string) => Promise<unknown>) {
  let key = "";
  const name = h("span", { class: "s-name" }), when = h("span", { class: "s-when" });
  const title = h("div", { class: "s-title" }), stats = h("span", { class: "s-stats" }), share = h("span", { class: "s-share" });
  const fill = h("div", { class: "s-bar-fill" });
  const error = errorLine();
  const folder = h("button", {
    type: "button", class: "s-folder",
    onclick: () => {
      setNote(error, null);
      open(key).catch((e: unknown) => setNote(error, `Could not open the folder: ${errText(e)}`));
    },
  });
  const el = h("li", { class: "s-proj" }, h("span", { class: "s-chip" }),
    h("div", { class: "s-proj-main" },
      h("div", { class: "s-proj-top" }, name, when), title,
      h("div", { class: "s-proj-stats" }, stats, h("div", { class: "s-bar", "aria-hidden": "true" }, fill), share), error),
    folder);
  return {
    el,
    update(p: Project, range: Range, now: number): void {
      key = p.projectKey;
      const a = activityIn(p, range);
      el.style.setProperty("--color", `var(--ring-${p.colorIndex % 8})`);
      el.classList.toggle("working", p.working);
      setText(name, p.name); name.title = p.name;
      setText(when, lastActiveText(p, now));
      setText(title, p.latestTitle ?? "Untitled session"); title.title = p.latestTitle ?? "";
      setText(stats, statsText(a));
      setText(share, shareText(a.share)); share.title = "Share of your activity (est.)";
      fill.style.setProperty("--fill", `${a.share * 100}%`);
      folder.disabled = !p.folderFound;
      folder.title = p.folderFound ? "Open folder" : "Folder not found";
      folder.setAttribute("aria-label", `${folder.title}: ${p.name}`);
    },
  };
}

function rangeToggle(onChange: (r: Range) => void): HTMLElement {
  const options: readonly (readonly [Range, string])[] = [["today", "Today"], ["last7Days", "7 days"]];
  const group = h("div", { class: "s-seg", role: "radiogroup", "aria-label": "Period" });
  const buttons = options.map(([range, text]) => h("button", { type: "button", role: "radio", onclick: () => { mark(range); onChange(range); } }, text));
  const mark = (range: Range): void => buttons.forEach((b, i) => {
    const on = options[i]?.[0] === range;
    b.setAttribute("aria-checked", String(on)); b.tabIndex = on ? 0 : -1;
  });
  group.addEventListener("keydown", (e) => {
    if (!e.key.startsWith("Arrow")) return;
    e.preventDefault();
    const other = buttons.find((b) => b.tabIndex === -1);
    other?.focus(); other?.click();
  });
  group.append(...buttons);
  mark("last7Days");
  return group;
}

function activeChart() {
  const summary = h("p", { class: "s-hint", id: "s-chart-summary" });
  const grid = h("div", { "aria-hidden": "true" });
  const bars = Array.from({ length: 7 }, (_, i) => {
    const value = h("span", { class: "s-day-value" }), label = h("span", { class: "s-day-label" });
    // One tab stop for the whole chart, arrow keys inside it.
    const el = h("div", { class: "s-day", role: "img", tabindex: i === 6 ? "0" : "-1" },
      h("div", { class: "s-day-plot" }, h("div", { class: "s-day-bar" }, value)), label);
    return { el, value, label };
  });
  const el = h("div", { class: "s-chart", role: "group", "aria-label": "Active time per day", "aria-describedby": "s-chart-summary" },
    grid, h("div", { class: "s-days" }, ...bars.map((b) => b.el)));
  el.addEventListener("keydown", (e) => {
    const i = bars.findIndex((b) => b.el === document.activeElement);
    const next = e.key === "ArrowRight" ? i + 1 : e.key === "ArrowLeft" ? i - 1 : e.key === "Home" ? 0 : e.key === "End" ? 6 : -1;
    const target = bars[next];
    if (i < 0 || !target) return;
    e.preventDefault();
    for (const b of bars) b.el.tabIndex = b === target ? 0 : -1;
    target.el.focus();
  });
  return {
    summary, el,
    update(v: ChartView): void {
      setText(summary, v.summary);
      grid.replaceChildren(...v.ticks.map((t) => {
        const line = h("div", { class: "s-grid-line" }, h("span", {}, t.label));
        line.style.setProperty("--at", String(t.ratio));
        return line;
      }));
      bars.forEach((bar, i) => {
        const b = v.bars[i];
        if (!b) return;
        setText(bar.value, b.value); setText(bar.label, b.label);
        bar.el.classList.toggle("today", b.today);
        bar.el.setAttribute("aria-label", b.spoken);
        bar.el.style.setProperty("--at", String(b.ratio));
      });
    },
  };
}

function switchRow(id: string, title: string, hint: string, flip: () => void) {
  const button = h("button", { type: "button", role: "switch", class: "s-switch", disabled: true, "aria-checked": "false", "aria-labelledby": id, "aria-describedby": `${id}-hint`, onclick: flip }, h("span", { class: "s-knob" }));
  const el = h("div", { class: "s-row" }, h("div", {}, h("div", { id }, title), h("div", { id: `${id}-hint`, class: "s-hint" }, hint)), button);
  return { el, update(on: boolean): void { button.disabled = false; button.setAttribute("aria-checked", String(on)); } };
}

const section = (title: string, extra: Node | null, ...kids: Node[]): HTMLElement =>
  h("section", { class: "s-section" }, h("div", { class: "s-section-head" }, h("h2", {}, title), extra), ...kids);

export function mountSettings(root: HTMLElement, backend: Backend): void {
  let snap: Snapshot | null = null;
  let saver: Saver | null = null;
  let range: Range = "last7Days";
  let open = false;
  let ticker = 0;
  let loadId = 0;
  let changingConnection = false;

  // ---------- usage ----------
  const loadError = errorLine();
  const providers = PROVIDERS.map(({ id, name }) => {
    const fiveHour = limitBlock(id, "5-hour limit"), sevenDay = limitBlock(id, "Weekly limit");
    return { id, fiveHour, sevenDay, el: h("div", { class: "s-provider", role: "group", "aria-label": name }, h("h3", {}, name), fiveHour.el, sevenDay.el) };
  });
  const connectNote = h("p"), connectError = errorLine();
  const connectBtn = h("button", { type: "button", class: "s-btn primary", onclick: () => void changeConnection("connect_usage") }, "Connect");
  const connectBox = h("div", { class: "s-connect", hidden: true }, connectNote, connectBtn, connectError);

  // ---------- projects ----------
  const rows = new Map<string, ReturnType<typeof projectRow>>();
  const projectNote = h("p", { class: "s-empty", hidden: true });
  const projectList = h("ul", { class: "s-list" });
  const footnote = h("p", { class: "s-hint" }, "Time and share are estimates (est.) from your Claude Code logs. Share compares your projects and is not part of the official limit.");

  // ---------- active time ----------
  const chart = activeChart();
  const chartNote = h("p", { class: "s-empty", hidden: true });

  // ---------- preferences ----------
  const flip = (key: keyof Settings) => (): void => { if (saver) void saver.change({ [key]: !saver.shown[key] }); };
  const alerts = switchRow("s-alerts", "Notify me at 80%", "One Windows notification when a limit reaches 80%.", flip("alertsEnabled"));
  const startup = switchRow("s-startup", "Start with Windows", "Open the sidebar when you sign in.", flip("startWithWindows"));
  const hover = switchRow("s-hover", "Open on hover", "Hover a side tab to open it. Turn off to click to open.", flip("openOnHover"));
  const monitor = switchRow("s-monitor", "Show Agent Monitor", "A small window showing your running agents.", flip("showAgentMonitor"));
  const background = switchRow("s-monitor-background", "Keep Agent Monitor in the background", "Let other windows cover the monitor. Turn off to keep it on top.", flip("monitorInBackground"));
  const saveError = errorLine(), disconnectError = errorLine();
  const disconnectBtn = h("button", { type: "button", class: "s-btn", onclick: () => { askDisconnect(true); cancelBtn.focus(); } }, "Disconnect");
  const cancelBtn = h("button", { type: "button", class: "s-btn", onclick: () => cancelDisconnect() }, "Cancel");
  const confirmBtn = h("button", { type: "button", class: "s-btn danger", onclick: () => void changeConnection("disconnect_usage") }, "Disconnect");
  const connectedRow = h("div", { class: "s-row" },
    h("div", {}, h("div", {}, "Claude Code status line"), h("div", { class: "s-hint" }, "Connected. A second source for Claude's limits.")), disconnectBtn);
  const confirmBox = h("div", { class: "s-confirm", role: "group", "aria-labelledby": "s-confirm-text", hidden: true },
    h("p", { id: "s-confirm-text" }, "Disconnect? This removes only this app's status line from your Claude Code settings. Claude's limits then come from T3 Code alone."),
    h("div", { class: "s-actions" }, cancelBtn, confirmBtn));
  const connectedBox = h("div", { hidden: true }, connectedRow, confirmBox, disconnectError);

  // ---------- skeleton ----------
  const data = h("div", { class: "s-data", hidden: true },
    section("Usage", null, connectBox, ...providers.map((p) => p.el)),
    section("Projects", rangeToggle((r) => { range = r; render(); }), projectNote, projectList, footnote),
    section("Active time (est.)", null, chartNote, chart.summary, chart.el));
  const body = h("div", { class: "s-body" }, loadError, data,
    section("Preferences", null, alerts.el, startup.el, hover.el, monitor.el, background.el, saveError, connectedBox));
  const panel = h("div", { class: "s-panel", role: "dialog", tabindex: "-1", "aria-labelledby": "s-heading" },
    h("header", { class: "s-head" }, h("h1", { id: "s-heading" }, "Token Sidebar"),
      h("button", { type: "button", class: "s-close", "aria-label": "Close", onclick: () => close() }, "✕")), body);
  panel.style.setProperty("width", `${SETTINGS_PANEL.widthPx}px`);
  panel.style.setProperty("height", `${SETTINGS_PANEL.heightPx}px`);
  const el = h("div", { id: "settings-root", class: "s-root", hidden: true }, panel);
  root.append(el);

  // ---------- rendering ----------
  function render(): void {
    if (!snap) return;
    const now = Date.now();
    const { connection } = snap.limits;
    const focused = document.activeElement;
    data.hidden = false;

    for (const p of providers) {
      const limits = providerLimits(snap, p.id);
      p.fiveHour.update(limits.fiveHour, connection, now);
      p.sevenDay.update(limits.sevenDay, connection, now);
    }
    // The status line is only worth offering while T3 Code reports nothing for Claude.
    const claude = providerLimits(snap, "claude");
    const hasClaude = claude.fiveHour.kind !== "unknown" || claude.sevenDay.kind !== "unknown";
    setNote(connectNote, hasClaude ? null : connectionText(connection));
    connectBox.hidden = connectNote.hidden;
    connectBtn.hidden = connection.kind !== "notConnected";
    connectedBox.hidden = connection.kind !== "connected";
    if (connectedBox.hidden) askDisconnect(false);

    renderProjects(snap, now);
    const v = chartView(snap.days);
    setNote(chartNote, v ? null : (scanText(snap.scan) ?? "No active time in the last 7 days."));
    chart.el.hidden = chart.summary.hidden = v === null;
    if (v) chart.update(v);

    if (focused instanceof HTMLElement && focused !== document.body) keepFocus(focused);
  }

  /** Moving or hiding the focused element drops focus to the page, where Escape would no longer close the panel. */
  function keepFocus(focused: HTMLElement): void {
    if (!open || (focused.isConnected && !panel.contains(focused))) return;
    const usable = focused.isConnected && focused.offsetParent !== null && !focused.matches(":disabled");
    const target = usable ? focused : panel;
    if (document.activeElement !== target) target.focus({ preventScroll: true });
  }

  function renderProjects(s: Snapshot, now: number): void {
    const shown = projectsIn(s.projects, range);
    setNote(projectNote, projectsNote(s, range));
    footnote.hidden = projectList.hidden = shown.length === 0;
    const keys = new Set(shown.map((p) => p.projectKey));
    for (const [key, row] of rows) if (!keys.has(key)) { row.el.remove(); rows.delete(key); }
    shown.forEach((p, i) => {
      const row = rows.get(p.projectKey) ?? projectRow((projectKey) => backend.call("open_project", { projectKey }));
      rows.set(p.projectKey, row);
      row.update(p, range, now);
      const at = projectList.children[i] ?? null;
      if (at !== row.el) projectList.insertBefore(row.el, at);
    });
  }

  function askDisconnect(asking: boolean): void {
    connectedRow.hidden = asking;
    confirmBox.hidden = !asking;
    if (asking) setNote(disconnectError, null);
  }
  function cancelDisconnect(): void {
    askDisconnect(false);
    disconnectBtn.focus();
  }

  // ---------- backend ----------
  async function loadSnapshot(): Promise<void> {
    const id = ++loadId;
    try {
      const next = await backend.call("get_snapshot", {});
      if (id !== loadId) return;
      snap = next;
      setNote(loadError, null);
      render();
    } catch (e) {
      if (id === loadId) setNote(loadError, `Could not load your usage: ${errText(e)}`);
    }
  }

  function showSettings(s: Settings, error: unknown): void {
    alerts.update(s.alertsEnabled);
    startup.update(s.startWithWindows);
    hover.update(s.openOnHover);
    monitor.update(s.showAgentMonitor);
    background.update(s.monitorInBackground);
    setNote(saveError, error === null ? null : `Could not save: ${errText(error)}`);
  }

  function receiveSettings(s: Settings): void {
    saver ??= createSaver(s, (settings) => backend.call("set_settings", { settings }), showSettings);
    saver.receive(s);
  }

  async function changeConnection(command: "connect_usage" | "disconnect_usage"): Promise<void> {
    if (changingConnection) return;
    changingConnection = true;
    const [error, verb] = command === "connect_usage" ? [connectError, "connect"] as const : [disconnectError, "disconnect"] as const;
    setNote(error, null);
    try {
      const connection = await backend.call(command, {});
      if (snap) snap = { ...snap, limits: { ...snap.limits, connection } };
      render();
      await loadSnapshot();
    } catch (e) {
      setNote(error, `Could not ${verb}: ${errText(e)}`);
    }
    changingConnection = false;
  }

  // ---------- open and close ----------
  function openPanel(): void {
    if (open) { panel.focus(); return; }
    open = true;
    el.hidden = false;
    uiBus.setSettingsOpen(true);
    body.scrollTop = 0;
    render();
    void loadSnapshot();
    ticker = window.setInterval(render, 30_000);
    panel.focus();
  }

  function close(): void {
    window.clearInterval(ticker);
    askDisconnect(false);
    for (const note of [connectError, disconnectError, saveError]) setNote(note, null);
    open = false; el.hidden = true;
    uiBus.setSettingsOpen(false);
  }

  panel.addEventListener("keydown", (e) => {
    if (e.key !== "Tab") return;
    const stops = [...panel.querySelectorAll<HTMLElement>("button, [tabindex]")].filter((s) => s.tabIndex >= 0 && s.offsetParent !== null && !s.matches(":disabled"));
    const at = document.activeElement;
    const target = e.shiftKey ? (at === stops[0] || at === panel ? stops.at(-1) : null) : (at === stops.at(-1) ? stops[0] : null);
    if (!target) return;
    e.preventDefault();
    target.focus();
  });
  // On the window: focus can be outside the panel, for example after a press on the gear that was dragged off.
  window.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || !open) return;
    e.stopPropagation();
    if (confirmBox.hidden) close(); else cancelDisconnect();
  }, true);

  uiBus.onOpenSettings(openPanel);
  void backend.listen("usage-updated", () => { if (open) void loadSnapshot(); });
  void followSettings(backend, receiveSettings).catch((e) => setNote(saveError, `Could not load your preferences: ${errText(e)}`));
}
