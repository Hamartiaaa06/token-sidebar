/** The agent monitor window: a draggable pill that expands into a card. */
import type { AgentEntry, AgentsSnapshot, Backend, MonitorSize, ResizeEdge } from "../contract";
import { h, setText } from "../settings/dom";
import { icon } from "../sidebar/dom";
import { agoText } from "../usage";
import { elapsedText, headline, monitorSize, providerKey, STATUS_ICON, STATUS_TEXT } from "./model";

/** Pointer travel before a press is a drag rather than a click. */
const DRAG_PX = 4;
const EDGES: ResizeEdge[] = ["n", "s", "e", "w", "ne", "nw", "se", "sw"];
/** The card body's bottom margin, which keeps the scrollbar clear of the resize grip. Mirrors monitor.css. */
const BODY_GAP_PX = 12;
const sizeKey = (s: MonitorSize): string => `${s.widthPx}x${s.heightPx}`;
const CHEVRON_DOWN = ["m6 9 6 6 6-6"], CHEVRON_UP = ["m18 15-6-6-6 6"];

const badge = (a: AgentEntry): HTMLElement =>
  h("span", { class: `mon-badge p-${providerKey[a.provider]}`, title: a.model ?? a.provider }, a.provider);

export function mountMonitor(root: HTMLElement, backend: Backend): void {
  let snap: AgentsSnapshot | null = null;
  let collapsed = true;
  let loadId = 0;
  let sized = "";
  /** The card size the user chose. null fits the content. */
  let custom: MonitorSize | null = null;
  /** Timers that tick without rebuilding their rows. */
  let timers: { el: HTMLElement; since: number }[] = [];
  let ages: { el: HTMLElement; since: number }[] = [];

  // ---------- dragging ----------
  let press: { x: number; y: number } | null = null;
  let dragged = false;
  function draggable(el: HTMLElement): void {
    el.addEventListener("pointerdown", (e) => {
      dragged = false;
      // Buttons inside the header keep their own clicks.
      const onControl = e.target instanceof Element && e.target.closest("button") !== null && e.target.closest("button") !== el;
      press = e.button === 0 && !onControl ? { x: e.screenX, y: e.screenY } : null;
      if (press) el.setPointerCapture(e.pointerId);
    });
    for (const event of ["pointerup", "pointercancel", "lostpointercapture"]) {
      el.addEventListener(event, () => { press = null; });
    }
    el.addEventListener("pointermove", (e) => {
      if (!press || !(e.buttons & 1) || Math.hypot(e.screenX - press.x, e.screenY - press.y) < DRAG_PX) return;
      press = null;
      dragged = true;
      if (el.hasPointerCapture(e.pointerId)) el.releasePointerCapture(e.pointerId);
      void backend.call("start_monitor_drag", {});
    });
  }

  // ---------- resizing ----------
  /** Resize commands run one after another, in the order the pointer produced them. */
  let queue: Promise<unknown> = Promise.resolve();
  const queued = (task: () => unknown): void => { queue = queue.then(task).catch(() => {}); };
  /** Drags the backend has not finished. Until then, the page must not size the window itself. */
  let drags = 0;
  let held = false;
  let moving = false;

  function resizeHandle(edge: ResizeEdge): HTMLElement {
    const grip = h("div", { class: `mon-resize mon-resize-${edge}`, "aria-hidden": "true" });
    grip.addEventListener("pointerdown", (e) => {
      if (e.button !== 0 || held) return;
      e.preventDefault();
      grip.setPointerCapture(e.pointerId);
      held = true;
      drags += 1;
      queued(() => backend.call("begin_monitor_resize", { edge }));
    });
    grip.addEventListener("pointermove", () => {
      if (!held || moving) return;
      moving = true;
      queued(() => backend.call("update_monitor_resize", {}).finally(() => { moving = false; }));
    });
    for (const event of ["pointerup", "pointercancel", "lostpointercapture"]) grip.addEventListener(event, endResize);
    return grip;
  }

  function endResize(): void {
    if (!held) return;
    held = false;
    queued(async () => {
      const size = await backend.call("end_monitor_resize", {}).finally(() => { drags -= 1; });
      if (size) {
        custom = size;
        // The window already has this size.
        if (!collapsed) sized = sizeKey(size);
        await save();
      }
      resize();
    });
  }

  /** Back to the standard width and a height that follows the content. */
  function autoSize(): void {
    queued(async () => {
      custom = null;
      await save();
      resize();
    });
  }

  // ---------- collapsed ----------
  const pillDot = h("span", { class: "mon-dot" }), pillText = h("span", { class: "mon-count" }), pips = h("span", { class: "mon-pips", "aria-hidden": "true" });
  const pill = h("button", {
    type: "button", class: "mon-pill", title: "Show agents",
    // detail 0: from the keyboard. A drag must not also open the card.
    onclick: (e: Event) => { if (!dragged || (e as MouseEvent).detail === 0) setCollapsed(false); },
  }, pillDot, pillText, pips, icon(CHEVRON_DOWN, 14));
  draggable(pill);

  // ---------- expanded ----------
  const cardDot = h("span", { class: "mon-dot" }), cardTitle = h("h1", { class: "mon-count" });
  const collapseBtn = h("button", { type: "button", class: "mon-btn", "aria-label": "Collapse", title: "Collapse", onclick: () => setCollapsed(true) }, icon(CHEVRON_UP, 14));
  const hideBtn = h("button", { type: "button", class: "mon-btn", "aria-label": "Hide agent monitor", title: "Hide. Bring it back from the tray menu.", onclick: () => void hide() }, "✕");
  const head = h("header", { class: "mon-head" }, cardDot, cardTitle, collapseBtn, hideBtn);
  draggable(head);

  const activeList = h("ul", { class: "mon-list" }), recentList = h("ul", { class: "mon-list" });
  const activeEmpty = h("p", { class: "mon-empty" });
  const recentBox = h("section", {}, h("h2", {}, "Recent progress"), recentList);
  const content = h("div", { class: "mon-content" }, h("section", {}, h("h2", {}, "Working now"), activeEmpty, activeList), recentBox);
  const handles = EDGES.map(resizeHandle);
  handles[EDGES.indexOf("se")]!.addEventListener("dblclick", autoSize);
  const card = h("div", { class: "mon-card", hidden: true }, head, h("div", { class: "mon-body" }, content), ...handles);
  const el = h("div", { class: "mon" }, pill, card);
  root.append(el);

  function activeRow(a: AgentEntry): HTMLElement {
    const time = h("span", { class: "mon-time" });
    timers.push({ el: time, since: a.startedAtMs });
    // "Needs your answer" already says it needs input.
    const label = !a.detail ? STATUS_TEXT[a.status] : a.status === "needsInput" ? a.detail : `${STATUS_TEXT[a.status]} · ${a.detail}`;
    const li = h("li", { class: a.isSubagent ? "mon-row sub" : "mon-row", "data-status": a.status },
      h("div", { class: "mon-line" }, badge(a), h("span", { class: "mon-title", title: a.title }, a.title), time),
      h("div", { class: "mon-sub", title: a.parentTitle ? `Subagent of ${a.parentTitle}` : label },
        a.isSubagent ? `↳ Subagent · ${label}` : label));
    return li;
  }

  function recentRow(a: AgentEntry): HTMLElement {
    const time = h("span", { class: "mon-time" });
    ages.push({ el: time, since: a.updatedAtMs });
    return h("li", { class: "mon-row done", "data-status": a.status },
      h("div", { class: "mon-line" },
        h("span", { class: "mon-icon", role: "img", "aria-label": STATUS_TEXT[a.status], title: a.detail ?? STATUS_TEXT[a.status] }, STATUS_ICON[a.status]),
        h("span", { class: "mon-title", title: a.title }, a.title), badge(a), time));
  }

  function tick(): void {
    const now = Date.now();
    for (const t of timers) setText(t.el, elapsedText(t.since, now));
    for (const t of ages) setText(t.el, agoText(t.since, now));
  }

  function render(): void {
    const top = headline(snap);
    el.dataset["dot"] = top.dot;
    setText(pillText, top.text);
    setText(cardTitle, top.text);
    pips.replaceChildren(...top.providers.map((p) => h("span", { class: `mon-pip p-${providerKey[p]}` })));
    pill.hidden = !collapsed;
    card.hidden = collapsed;

    timers = [];
    ages = [];
    const active = snap?.active ?? [], recent = snap?.recent ?? [];
    activeList.replaceChildren(...active.map(activeRow));
    activeEmpty.hidden = active.length > 0;
    setText(activeEmpty, !snap ? "Loading…" : snap.t3Found ? "No agents are running." : "T3 Code was not found. Claude Code and Codex CLIs still show here.");
    recentList.replaceChildren(...recent.map(recentRow));
    recentBox.hidden = recent.length === 0;
    tick();
    resize();
  }

  function resize(): void {
    if (drags > 0) return;
    // The card's 1px border on both sides.
    const size = monitorSize(collapsed, collapsed ? 0 : head.offsetHeight + content.offsetHeight + BODY_GAP_PX + 2, custom);
    const key = sizeKey(size);
    if (key === sized) return;
    sized = key;
    void backend.call("set_monitor_size", size).catch(() => { sized = ""; });
  }

  const save = (): Promise<null> => backend.call("save_monitor_state", {
    x: null, y: null, collapsed, widthPx: custom?.widthPx ?? null, heightPx: custom?.heightPx ?? null,
  });

  function setCollapsed(next: boolean): void {
    collapsed = next;
    render();
    void save();
    if (!collapsed) collapseBtn.focus();
  }

  async function hide(): Promise<void> {
    const settings = await backend.call("get_settings", {});
    await backend.call("set_settings", { settings: { ...settings, showAgentMonitor: false } });
  }

  async function load(): Promise<void> {
    const id = ++loadId;
    const next = await backend.call("get_agents", {});
    if (id !== loadId) return;
    snap = next;
    render();
  }

  window.addEventListener("keydown", (e) => { if (e.key === "Escape" && !collapsed) setCollapsed(true); });
  window.setInterval(tick, 1000);
  let dpi = window.devicePixelRatio;
  window.addEventListener("resize", () => {
    if (dpi !== window.devicePixelRatio) {
      dpi = window.devicePixelRatio;
      sized = "";
    }
    resize();
  });
  void (async () => {
    const state = await backend.call("get_monitor_state", {});
    collapsed = state.collapsed;
    if (state.widthPx !== null && state.heightPx !== null) custom = { widthPx: state.widthPx, heightPx: state.heightPx };
    render();
    await backend.listen("agents-updated", () => void load());
    await load();
  })();
}
