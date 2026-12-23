import type { Backend, Snapshot } from "../contract";
import { uiBus } from "../bus";
import { followSettings } from "../settings/saver";
import { createCard } from "./card";
import { h, icon, ICONS, svg } from "./dom";
import {
  bodyTop, buildContent, cardTarget, computeLayout, G, initialUi, maxBodyHeight, reduce, STATUS_KEY, targets,
  type Content, type Layout, type ProjectVM, type UiEvent, type UiState, type UsageVM,
} from "./model";
import { CARD, createIntent, type Spot } from "./intent";
import { MORPH_MS, morphMs } from "./motion";
import { availHeight, createSizer, dockFrame } from "./sizer";

/** Keeps "2h ago" and "Resets in" moving between data updates. */
const TICK_MS = 30_000;

const errText = (e: unknown): string => (e instanceof Error ? e.message : String(e));

function ringArt(size: number, stroke: number): SVGElement {
  const mid = size / 2, r = mid - stroke / 2 - 1.5;
  const circle = (cls: string) => svg("circle", { class: cls, cx: mid, cy: mid, r, pathLength: 100 });
  return svg("svg", { class: "sb-ring-svg", viewBox: `0 0 ${size} ${size}`, width: size, height: size, "aria-hidden": "true" }, circle("sb-ring-track"), circle("sb-ring-arc"));
}

export function mountSidebar(root: HTMLElement, backend: Backend): void {
  // ---------- state ----------
  let ui: UiState = initialUi;
  let snap: Snapshot | null = null;
  let loadError: string | null = null;
  let openError: { key: string; text: string } | null = null;
  let fetchSeq = 0;

  const read = (): Content => buildContent(snap, loadError, Date.now(), maxBodyHeight(availHeight()), ui.pinned);
  let content = read();

  const sizer = createSizer(backend, () => dockFrame(availHeight()));
  const doc = document.documentElement;
  doc.style.setProperty("--morph-ms", `${MORPH_MS}ms`);

  // ---------- DOM ----------
  const usageBox = h("div", { class: "sb-usage", role: "group", "aria-label": "Usage limits" });
  const projectsBox = h("div", { class: "sb-projects", role: "group", "aria-label": "Projects" });
  const statusText = h("span", { class: "sb-status-text" });
  const status = h("button", { class: "sb-status", type: "button", "data-key": STATUS_KEY }, ringArt(36, 3.5), statusText);
  const more = h("button", { class: "sb-more", type: "button" });
  const strip = h("div", { class: "sb-strip" }, usageBox, h("div", { class: "sb-divider" }), projectsBox, status, more);
  const body = h("div", { class: "sb-body" }, h("span", { class: "sb-dot", "aria-hidden": "true" }), strip);
  const card = createCard({
    pin: () => { const t = cardTarget(ui, content); if (t) dispatch({ t: "pin", key: t.key }); },
    openSettings: () => uiBus.openSettings(),
    openProject: (projectKey) => void openProject(projectKey),
  });
  const gear = h("button", { class: "sb-gear", type: "button", "aria-label": "Settings", title: "Settings" }, icon(ICONS.gear, 20));
  const stage = h("div", { id: "sidebar-root", class: "sb", "data-shell": "collapsed" }, body, card.el, gear);
  root.append(stage);

  /** The last input came from the keyboard, so losing focus would strand the user. */
  let keyboard = false;
  let opener: HTMLElement | null = null;
  let returnFocus = false;

  // ---------- state machine plumbing ----------
  function dispatch(e: UiEvent): void {
    const next = reduce(ui, e);
    if (next === ui) return;
    ui = next;
    sync();
  }
  const focused = (): Element | null => { const a = document.activeElement; return a && stage.contains(a) && a.matches(":focus-visible") ? a : null; };
  const spotOf = (el: Element | null): Spot => (el === null ? null : card.el.contains(el) ? CARD : el.closest<HTMLElement>("[data-key]")?.dataset["key"] ?? null);
  const shownKey = (): string | undefined => cardTarget(ui, content)?.key;
  /** The ring whose card belongs to this part of the sidebar. */
  const keyOf = (el: Element | null): string | undefined => { const spot = spotOf(el); return spot === CARD ? shownKey() : spot ?? undefined; };
  const intent = createIntent({ dispatch, shown: shownKey, focusInside: () => focused() !== null, focusKey: () => keyOf(focused()), openMs: morphMs });

  // ---------- render ----------
  const rings = new Map<string, HTMLButtonElement>();

  function makeRing(key: string, cls: string, size: number, stroke: number, ...extra: Node[]): HTMLButtonElement {
    const b = h("button", { class: `sb-ring ${cls}`, type: "button", "data-key": key },
      h("span", { class: "sb-ring-art" }, ringArt(size, stroke), h("span", { class: "sb-ring-text" }), h("span", { class: "sb-pinned", "aria-hidden": "true" }, icon(ICONS.pin, 9))), ...extra);
    b.addEventListener("click", (e) => { if (intent.press(key, e.detail > 0)) dispatch({ t: "pin", key }); });
    return b;
  }

  function paintRing(el: HTMLButtonElement, vm: UsageVM | ProjectVM, text: string, active: string | undefined): void {
    el.style.setProperty("--fill", vm.fill.toFixed(2));
    el.toggleAttribute("data-empty", vm.fill <= 0);
    el.setAttribute("aria-label", vm.aria);
    el.setAttribute("aria-pressed", String(ui.pinned === vm.key));
    const label = el.querySelector(".sb-ring-text");
    if (label && label.textContent !== text) label.textContent = text;
    el.classList.toggle("is-pinned", ui.pinned === vm.key);
    el.classList.toggle("is-active", active === vm.key);
  }

  function renderUsage(active: string | undefined): void {
    for (const u of content.usage) {
      let el = rings.get(u.key);
      if (!el) {
        el = makeRing(u.key, "sb-ring-usage", 48, 4.5, h("span", { class: "sb-ring-label" }, u.name));
        rings.set(u.key, el);
        usageBox.append(el);
      }
      el.dataset["state"] = u.state;
      el.dataset["level"] = u.level;
      paintRing(el, u, u.center, active);
    }
  }

  function renderProjects(active: string | undefined): void {
    const area = content.area;
    const shown = area.tag === "projects" ? area.shown : [];
    const els = shown.map((p) => {
      const el = rings.get(p.key) ?? makeRing(p.key, "sb-ring-project", 36, 3.5);
      rings.set(p.key, el);
      el.dataset["color"] = String(p.color);
      el.classList.toggle("is-working", p.working);
      paintRing(el, p, p.initials, active);
      return el;
    });
    for (const old of [...projectsBox.children] as HTMLButtonElement[]) {
      if (!els.includes(old)) { old.remove(); rings.delete(old.dataset["key"] ?? ""); }
    }
    // Moving an element drops its focus, so the others move around the focused one.
    const still = Math.max(0, els.findIndex((el) => el === document.activeElement));
    const anchor = els[still];
    if (anchor && els.some((el, i) => projectsBox.children[i] !== el)) {
      if (anchor.parentElement !== projectsBox) projectsBox.append(anchor);
      els.slice(0, still).forEach((el) => anchor.before(el));
      projectsBox.append(...els.slice(still + 1));
    }

    more.hidden = area.tag !== "projects" || area.hidden === 0;
    if (area.tag === "projects" && area.hidden > 0) {
      more.textContent = `+${area.hidden}`;
      more.title = "Show all projects";
      more.setAttribute("aria-label", `Show all projects, ${area.hidden} more`);
    }
    status.hidden = area.tag !== "status";
    if (area.tag === "status") {
      status.dataset["state"] = area.state;
      statusText.textContent = area.text;
      status.setAttribute("aria-label", area.card.kind === "message" ? `${area.text}. ${area.card.text}` : area.text);
    }
  }

  function applyLayout(l: Layout, bodyY: number): void {
    const set = (k: string, v: number): void => doc.style.setProperty(k, `${v}px`);
    set("--flare", G.flare); set("--strip-w", G.stripW); set("--body-w", l.bodyW); set("--body-h", l.bodyH); set("--body-y", bodyY);
    set("--card-w", l.cardW);
    // An open card glides. A closed one starts at its ring, and keeps its last place while it fades out.
    stage.toggleAttribute("data-glide", stage.dataset["card"] === "open");
    if (l.cardW > 0) {
      set("--card-h", l.cardH); set("--card-y", l.cardY);
      stage.toggleAttribute("data-join-top", l.joinTop);
      stage.toggleAttribute("data-join-bottom", l.joinBottom);
    }
    if (stage.dataset["shell"] !== l.shell) {
      stage.dataset["from"] = stage.dataset["shell"];
      stage.dataset["shell"] = l.shell;
      intent.shell(l.shell);
    }
    stage.dataset["card"] = l.cardW > 0 ? "open" : "closed";
    strip.inert = l.shell !== "strip";
    gear.inert = !l.gear;
    card.el.inert = l.cardW === 0;
    gear.setAttribute("aria-expanded", String(l.shell === "settings"));
    if (returnFocus && l.shell === "strip") {
      returnFocus = false;
      (opener?.isConnected && !opener.closest("[inert]") ? opener : gear).focus();
    }
  }

  function sync(): void {
    const target = cardTarget(ui, content);
    if (openError && openError.key !== target?.key) openError = null;
    stage.dataset["alert"] = content.alert;
    renderUsage(target?.key);
    renderProjects(target?.key);
    const error = openError?.text ?? null;
    const next = computeLayout(ui, content, target, error !== null);
    const bodyY = bodyTop(availHeight(), next.bodyH, next.gear);
    // The layout's rects start at the top of the upper flare.
    void sizer.set({ w: next.winW, h: next.winH, y: bodyY - G.flare, solid: next.solid, hit: next.hit }, () => {
      if (target) card.paint(target.card, target.key === ui.pinned, error);
      applyLayout(next, bodyY);
    });
  }

  // ---------- data ----------
  function refresh(): void {
    content = read();
    ui = reduce(ui, { t: "keys", keys: targets(content).map((t) => t.key) });
    sync();
  }

  async function load(): Promise<void> {
    const mine = ++fetchSeq;
    try {
      const next = await backend.call("get_snapshot", {});
      if (mine !== fetchSeq) return;
      snap = next; loadError = null;
    } catch (err) {
      if (mine !== fetchSeq) return;
      loadError = errText(err);
    }
    refresh();
  }

  async function openProject(projectKey: string): Promise<void> {
    openError = null;
    sync();
    try {
      await backend.call("open_project", { projectKey });
    } catch (err) {
      openError = { key: `project:${projectKey}`, text: `Couldn't open the folder. ${errText(err)}` };
      sync();
    }
  }

  // ---------- keyboard ----------
  /** The card sits right after its ring in the tab order, wherever it is in the page. */
  function onTab(e: KeyboardEvent): void {
    const key = cardTarget(ui, content)?.key;
    const owner = key === STATUS_KEY ? status : key === undefined ? undefined : rings.get(key);
    const at = document.activeElement;
    if (!owner || !at) return;
    const stops = [...strip.querySelectorAll<HTMLElement>("button:not([hidden])"), gear];
    stops.splice(stops.indexOf(owner) + 1, 0, ...card.stops());
    const i = stops.findIndex((b) => b === at);
    const to = i < 0 ? undefined : stops[i + (e.shiftKey ? -1 : 1)];
    if (!to) return;
    e.preventDefault();
    to.focus();
  }

  window.addEventListener("keydown", (e) => {
    if (e.key === "Tab" && ui.shell === "strip") onTab(e);
    if (e.key !== "Escape") return;
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    dispatch({ t: "escape" });
  });

  // ---------- pointer and backend events ----------
  body.addEventListener("click", (e) => {
    if (intent.suppressRepeat(e)) e.stopImmediatePropagation();
    else intent.clickTab(e);
  }, true);
  status.addEventListener("click", () => uiBus.openSettings());
  more.addEventListener("click", () => uiBus.openSettings());
  gear.addEventListener("click", () => uiBus.openSettings());

  // `pointerover` also reports a ring that appears under a still pointer.
  for (const type of ["pointerover", "pointermove"] as const) stage.addEventListener(type, (e) => intent.at(spotOf(e.target as Element), e.clientX, e.clientY));
  stage.addEventListener("pointerleave", intent.leave);
  doc.addEventListener("mouseleave", intent.leave);
  stage.addEventListener("focusin", () => intent.focusIn(keyOf(focused())));
  stage.addEventListener("focusout", (e) => intent.focusOut(stage.contains(e.relatedTarget as Node | null)));

  window.addEventListener("keydown", () => { keyboard = true; }, true);
  window.addEventListener("pointerdown", () => { keyboard = false; }, true);
  uiBus.onSettingsOpen((open) => {
    // Only an opener used from the keyboard gets focus back. After a click, it would hold the strip open with the pointer gone.
    if (open) opener = document.activeElement instanceof HTMLElement && focused() ? document.activeElement : null;
    // The strip collapsed behind the full window. Reopen it, and give focus back once its buttons are usable again.
    returnFocus = !open && keyboard && opener !== null;
    if (returnFocus) dispatch({ t: "enter" });
    dispatch({ t: "settings", open });
  });

  void backend.listen("usage-updated", () => void load());
  void backend.listen("show-sidebar", intent.show);
  // A failed read keeps the default, hover.
  void followSettings(backend, (s) => {
    intent.setOpenOnHover(s.openOnHover);
    stage.dataset["openMode"] = s.openOnHover ? "hover" : "click";
  });
  // Backstop: WebView2 can miss pointerenter and pointerleave. The backend watches the cursor and reports both.
  if (backend.kind === "tauri") {
    void import("@tauri-apps/api/event").then(({ listen }) => listen<boolean>("sidebar-pointer", (e) => intent.native(e.payload)));
  }

  window.setInterval(refresh, TICK_MS);
  sync();
  void load();
}
