import type { Backend, ShortcutItem, ShortcutsConfig, ShortcutsState, VaultReport } from "../contract";
import { createSaver, followSettings, type Saver } from "../settings/saver";
import { MORPH_MS, morphMs } from "../sidebar/motion";
import { groupIcon, h, icon, ICONS, itemArt, tile } from "./dom";
import { CARD, createIntent, type Spot } from "./intent";
import {
  bodyTop, cardKey, computeLayout, configOf, createGroup, deleteGroup, G, groupCenterY, groupKey, hiddenItems, hideItem,
  initialUi, itemsInGroup, MANAGE_KEY, maxBodyHeight, moveItem, placeMenu, reduce, renameGroup, SEARCH_KEY, searchItems,
  stripHeight, unhideItem, type CardBox, type Layout, type UiEvent, type UiState,
} from "./model";
import { availHeight, createSizer, dockFrame } from "./sizer";

const errText = (e: unknown): string => (e instanceof Error ? e.message : String(e));
const EMPTY: ShortcutsState = { groups: [], items: [], vaultCount: 0, desktopCount: 0 };

export function mountShortcuts(root: HTMLElement, backend: Backend): void {
  // ---------- state ----------
  let ui: UiState = initialUi;
  let data: ShortcutsState = EMPTY;
  let loaded = false;
  /** Bumped on every new state, so the card and strip know when to rebuild. */
  let version = 0;
  let notice: { text: string; error: boolean } | null = null;
  let busy = false;
  let query = "";
  let fetchSeq = 0;
  let saving: Promise<void> = Promise.resolve();
  let dragged: string | null = null;
  let focusSearch = false;

  const sizer = createSizer(backend, () => dockFrame(availHeight()));
  document.documentElement.style.setProperty("--morph-ms", `${MORPH_MS}ms`);

  // ---------- DOM ----------
  const searchButton = h("button", { class: "sc-cat sc-cat-search", type: "button", "data-key": SEARCH_KEY, "aria-label": "Search", title: "Search" }, icon(ICONS.search, 20), h("span", { class: "sc-label" }, "Search"));
  const list = h("div", { class: "sc-groups", role: "group", "aria-label": "Categories" });
  const strip = h("div", { class: "sc-strip" }, searchButton, h("div", { class: "sc-divider" }), list);
  const body = h("div", { class: "sc-body" }, h("span", { class: "sc-mark", "aria-hidden": "true" }, icon(ICONS.grid, 18)), strip);

  const title = h("h2", { class: "sc-title" });
  const count = h("span", { class: "sc-count" });
  const input = h("input", { class: "sc-search", type: "search", placeholder: "Search everything", "aria-label": "Search all shortcuts", autocomplete: "off", spellcheck: "false" });
  const grid = h("div", { class: "sc-grid" });
  const manage = h("div", { class: "sc-manage" });
  // Outside `manage`, which is rebuilt on every data change and would drop the switch's focus.
  const hoverSwitch = h("button", { class: "sc-switch", type: "button", role: "switch", "aria-checked": "false", "aria-labelledby": "sc-hover", "aria-describedby": "sc-hover-hint" }, h("span", { class: "sc-knob" }));
  const hoverRow = h("div", { class: "sc-pref" },
    h("div", {}, h("div", { id: "sc-hover" }, "Open on hover"), h("div", { id: "sc-hover-hint", class: "sc-dim" }, "Hover a side tab to open it. Turn off to click to open.")),
    hoverSwitch);
  hoverSwitch.disabled = true;
  const status = h("div", { class: "sc-notice", role: "status" });
  const content = h("div", { class: "sc-card-content" }, h("div", { class: "sc-head" }, title, count), input, grid, hoverRow, manage, status);
  const menu = h("div", { class: "sc-menu", role: "menu", hidden: true });
  const card = h("div", { class: "sc-card" }, h("div", { class: "sc-card-inner" }, content, menu));
  const gear = h("button", { class: "sc-gear", type: "button", "data-key": MANAGE_KEY, "aria-label": "Manage shortcuts and desktop vault", title: "Manage" }, icon(ICONS.manage, 20));
  const stage = h("div", { id: "shortcuts-root", class: "sc", "data-shell": "collapsed" }, body, card, gear);
  root.append(stage);

  // ---------- state machine plumbing ----------
  function dispatch(e: UiEvent): void {
    const next = reduce(ui, e);
    if (next === ui) return;
    ui = next;
    sync();
  }
  const focused = (): Element | null => { const a = document.activeElement; return a && stage.contains(a) && a.matches(":focus-visible") ? a : null; };
  const spotOf = (el: Element | null): Spot => (el === null ? null : card.contains(el) ? CARD : el.closest<HTMLElement>("[data-key]")?.dataset["key"] ?? null);
  const shown = (): string | undefined => cardKey(ui) ?? undefined;
  const keyOf = (el: Element | null): string | undefined => { const spot = spotOf(el); return spot === CARD ? shown() : spot ?? undefined; };
  const intent = createIntent({ dispatch, shown, focusInside: () => focused() !== null, focusKey: () => keyOf(focused()), openMs: morphMs });

  function close(): void {
    hideMenu();
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    dispatch({ t: "escape" });
  }

  // ---------- commands ----------
  function fail(what: string, err: unknown): void {
    notice = { text: `${what} ${errText(err)}`, error: true };
    sync();
  }

  function accept(next: ShortcutsState): void {
    data = next;
    loaded = true;
    version++;
    ui = reduce(ui, { t: "keys", keys: [SEARCH_KEY, MANAGE_KEY, ...next.groups.map((g) => groupKey(g.id))] });
    sync();
  }

  async function load(): Promise<void> {
    const mine = ++fetchSeq;
    try {
      const next = await backend.call("get_shortcuts", {});
      if (mine === fetchSeq) accept(next);
    } catch (err) {
      if (mine === fetchSeq) fail("Couldn't load your shortcuts.", err);
    }
  }

  /** Edits queue up, so each one builds on the result of the one before. */
  function save(edit: (c: ShortcutsConfig) => ShortcutsConfig): void {
    saving = saving.then(async () => {
      const before = configOf(data);
      const config = edit(before);
      if (config === before) return;
      try {
        const next = await backend.call("save_shortcuts_config", { config });
        fetchSeq++;
        notice = null;
        accept(next);
      } catch (err) {
        fail("Couldn't save.", err);
      }
    });
  }

  async function launch(item: ShortcutItem): Promise<void> {
    hideMenu();
    try {
      await backend.call("launch_shortcut", { path: item.path });
      notice = null;
      close();
    } catch (err) {
      fail(`Couldn't open ${item.name}.`, err);
    }
  }

  async function openLocation(item: ShortcutItem): Promise<void> {
    try {
      await backend.call("open_shortcut_location", { path: item.path });
      close();
    } catch (err) {
      fail("Couldn't open the folder.", err);
    }
  }

  async function vault(command: "tidy_desktop" | "restore_desktop"): Promise<void> {
    if (busy) return;
    busy = true;
    notice = null;
    version++;
    sync();
    try {
      const report: VaultReport = await backend.call(command, {});
      const moved = `Moved ${report.moved} ${report.moved === 1 ? "item" : "items"}.`;
      notice = { text: report.skipped.length ? `${moved} Skipped ${report.skipped.length}: ${report.skipped.join(", ")}` : moved, error: false };
    } catch (err) {
      notice = { text: `Couldn't move the files. ${errText(err)}`, error: true };
    }
    busy = false;
    version++;
    await load();
  }

  // ---------- context menu ----------
  function hideMenu(): void {
    menu.hidden = true;
    menu.replaceChildren();
  }

  function menuItem(label: string, run: () => void, current = false): HTMLButtonElement {
    const b = h("button", { class: "sc-menu-item", type: "button", role: "menuitem", "aria-current": current ? "true" : undefined }, label);
    b.addEventListener("click", () => { hideMenu(); run(); });
    return b;
  }

  function showMenu(item: ShortcutItem, x: number, y: number): void {
    menu.replaceChildren(
      menuItem("Open", () => void launch(item)),
      menuItem("Open folder location", () => void openLocation(item)),
      h("div", { class: "sc-menu-head" }, "Move to group"),
      ...data.groups.map((g) => menuItem(g.name, () => save((c) => moveItem(c, item.id, g.id)), g.id === item.groupId)),
      h("div", { class: "sc-menu-rule" }),
      menuItem("Hide from sidebar", () => save((c) => hideItem(c, item.id))),
    );
    menu.hidden = false;
    const box = card.getBoundingClientRect();
    menu.style.removeProperty("--menu-max");
    const at = placeMenu(x - box.left, y - box.top, menu.offsetWidth, menu.scrollHeight, box.width, box.height);
    menu.style.setProperty("--menu-x", `${at.x}px`);
    menu.style.setProperty("--menu-y", `${at.y}px`);
    menu.style.setProperty("--menu-max", `${at.maxH}px`);
  }

  // ---------- render ----------
  function categoryButton(id: string): HTMLButtonElement {
    const key = groupKey(id);
    const b = h("button", { class: "sc-cat", type: "button", "data-key": key, "data-group": id });
    b.addEventListener("click", (e) => { if (intent.press(key, e.detail > 0)) dispatch({ t: "pin", key }); });
    b.addEventListener("dragover", (e) => { if (dragged === null) return; e.preventDefault(); b.classList.add("is-drop"); });
    b.addEventListener("dragleave", () => b.classList.remove("is-drop"));
    b.addEventListener("drop", (e) => {
      e.preventDefault();
      b.classList.remove("is-drop");
      const item = dragged;
      if (item !== null) save((c) => moveItem(c, item, id));
    });
    return b;
  }

  let stripVersion = -1;
  function renderStrip(active: string | null): void {
    if (stripVersion !== version) {
      stripVersion = version;
      const old = new Map([...list.querySelectorAll<HTMLButtonElement>("[data-group]")].map((b) => [b.dataset["group"], b]));
      list.replaceChildren(...data.groups.map((g) => {
        const b = old.get(g.id) ?? categoryButton(g.id);
        const n = itemsInGroup(data.items, g.id).length;
        b.setAttribute("aria-label", `${g.name}, ${n} ${n === 1 ? "item" : "items"}`);
        b.title = `${g.name} (${n})`;
        b.replaceChildren(groupIcon(g), h("span", { class: "sc-label" }, g.name));
        return b;
      }));
    }
    for (const b of [searchButton, gear, ...list.querySelectorAll<HTMLButtonElement>("[data-group]")]) {
      b.classList.toggle("is-active", b.dataset["key"] === active);
      b.setAttribute("aria-pressed", String(b.dataset["key"] === ui.pinned));
    }
  }

  let drawn = "";
  let drawnKey = "";
  function renderCard(key: string): void {
    if (key !== drawnKey) {
      drawnKey = key;
      query = input.value = "";
      hideMenu();
    }
    status.textContent = notice?.text ?? "";
    status.hidden = notice === null;
    status.classList.toggle("is-error", notice?.error ?? false);
    const signature = `${key}|${version}|${query}`;
    if (signature === drawn) return;
    drawn = signature;

    const isManage = key === MANAGE_KEY;
    input.hidden = grid.hidden = isManage;
    manage.hidden = hoverRow.hidden = !isManage;
    if (isManage) {
      title.textContent = "Manage";
      count.textContent = "";
      renderManage();
      return;
    }
    manage.replaceChildren();
    const group = data.groups.find((g) => groupKey(g.id) === key);
    const items = query.trim() ? searchItems(data.items, query) : group ? itemsInGroup(data.items, group.id) : searchItems(data.items, "");
    title.textContent = query.trim() || !group ? "Search" : group.name;
    count.textContent = `${items.length} ${items.length === 1 ? "item" : "items"}`;
    const empty = !loaded ? "Loading your shortcuts." : query.trim() ? "No matches." : "Nothing here yet. Drag an item onto this category.";
    grid.replaceChildren(...(items.length ? items.map(tile) : [h("p", { class: "sc-empty" }, empty)]));
  }

  function smallButton(label: string, run: () => void, cls = ""): HTMLButtonElement {
    const b = h("button", { class: `sc-small ${cls}`, type: "button" }, label);
    b.addEventListener("click", run);
    return b;
  }

  function renderManage(): void {
    const tidy = smallButton("Tidy Desktop", () => void vault("tidy_desktop"), "sc-primary");
    const restore = smallButton("Restore to Desktop", () => void vault("restore_desktop"));
    tidy.disabled = restore.disabled = busy;

    const name = h("input", { class: "sc-field", type: "text", placeholder: "New group name", "aria-label": "New group name", maxlength: 40 });
    const add = (): void => {
      const value = name.value;
      name.value = "";
      save((c) => createGroup(c, value, `custom-${Date.now().toString(36)}`));
    };
    name.addEventListener("keydown", (e) => { if (e.key === "Enter") add(); });

    const groups = data.groups.map((g) => {
      const field = h("input", { class: "sc-field", type: "text", value: g.name, "aria-label": `Rename ${g.name}`, maxlength: 40 });
      field.addEventListener("change", () => {
        if (field.value.trim()) save((c) => renameGroup(c, g.id, field.value));
        else field.value = g.name;
      });
      field.addEventListener("keydown", (e) => { if (e.key === "Enter") field.blur(); });
      return h("div", { class: "sc-row" }, field, ...(g.custom ? [smallButton("Delete", () => save((c) => deleteGroup(c, g.id)))] : []));
    });

    const hidden = hiddenItems(data.items).map((item) =>
      h("div", { class: "sc-row" }, itemArt(item), h("span", { class: "sc-row-name" }, item.name), smallButton("Unhide", () => save((c) => unhideItem(c, item.id)))));

    manage.replaceChildren(
      h("h3", {}, "Desktop cleanup"),
      h("p", { class: "sc-dim" }, `${data.vaultCount} in sidebar vault · ${data.desktopCount} on Desktop`),
      h("div", { class: "sc-row" }, tidy, restore),
      h("h3", {}, "Groups"),
      h("div", { class: "sc-row" }, name, smallButton("Add", add)),
      ...groups,
      h("h3", {}, "Hidden items"),
      ...(hidden.length ? hidden : [h("p", { class: "sc-dim" }, "Nothing is hidden.")]),
    );
  }

  function cardBox(key: string | null, maxBodyH: number): CardBox | null {
    if (key === null) return null;
    const bodyH = stripHeight(data.groups.length, maxBodyH);
    if (key === SEARCH_KEY || key === MANAGE_KEY) return { items: null, centerY: bodyH / 2 };
    const at = data.groups.findIndex((g) => groupKey(g.id) === key);
    const group = data.groups[at];
    return group ? { items: itemsInGroup(data.items, group.id).length, centerY: groupCenterY(at, data.groups.length, bodyH, list.scrollTop) } : null;
  }

  function applyLayout(l: Layout, bodyY: number): void {
    const set = (k: string, v: number): void => stage.style.setProperty(k, `${v}px`);
    set("--body-w", l.bodyW); set("--body-h", l.bodyH); set("--body-y", bodyY);
    set("--card-w", l.cardW);
    stage.toggleAttribute("data-glide", stage.dataset["card"] === "open");
    if (l.cardW > 0) {
      set("--card-h", l.cardH); set("--card-y", l.cardY);
      stage.toggleAttribute("data-join-top", l.joinTop);
      stage.toggleAttribute("data-join-bottom", l.joinBottom);
    }
    if (stage.dataset["shell"] !== l.shell) {
      stage.dataset["shell"] = l.shell;
      intent.shell(l.shell);
    }
    stage.dataset["card"] = l.cardW > 0 ? "open" : "closed";
    strip.inert = gear.inert = l.shell !== "strip";
    card.inert = l.cardW === 0;
    if (focusSearch && l.cardW > 0) {
      focusSearch = false;
      input.focus({ preventScroll: true });
    }
  }

  function sync(): void {
    const key = cardKey(ui);
    const maxBodyH = maxBodyHeight(availHeight());
    renderStrip(key);
    const next = computeLayout(ui.shell, data.groups.length, maxBodyH, cardBox(key, maxBodyH));
    const bodyY = bodyTop(availHeight(), next.bodyH, ui.shell === "strip");
    if (key === null) hideMenu();
    void sizer.set({ w: next.winW, h: next.winH, y: bodyY - G.flare, solid: next.solid, hit: next.hit }, () => {
      if (key !== null) renderCard(key);
      applyLayout(next, bodyY);
    });
  }

  // ---------- preferences ----------
  let saver: Saver | null = null;
  function showSettings(openOnHover: boolean, error: unknown): void {
    hoverSwitch.disabled = false;
    hoverSwitch.setAttribute("aria-checked", String(openOnHover));
    intent.setOpenOnHover(openOnHover);
    stage.dataset["openMode"] = openOnHover ? "hover" : "click";
    if (error !== null) fail("Couldn't save.", error);
  }
  hoverSwitch.addEventListener("click", () => { if (saver) void saver.change({ openOnHover: !saver.shown.openOnHover }); });

  // ---------- input ----------
  body.addEventListener("click", (e) => {
    if (intent.suppressRepeat(e)) e.stopImmediatePropagation();
    else intent.clickTab(e);
  }, true);
  searchButton.addEventListener("click", (e) => {
    if (!intent.press(SEARCH_KEY, e.detail > 0)) return;
    focusSearch = true;
    dispatch({ t: "open", key: SEARCH_KEY });
    if (focusSearch && ui.pinned === SEARCH_KEY && !card.inert) input.focus({ preventScroll: true });
  });
  gear.addEventListener("click", (e) => { if (intent.press(MANAGE_KEY, e.detail > 0)) dispatch({ t: "pin", key: MANAGE_KEY }); });

  // Typing or renaming pins the card and holds it there.
  card.addEventListener("focusin", (e) => {
    const key = cardKey(ui);
    if (key === null || !(e.target instanceof HTMLInputElement)) return;
    dispatch({ t: "open", key });
    dispatch({ t: "hold", on: true });
  });
  card.addEventListener("focusout", (e) => { if (!card.contains(e.relatedTarget as Node | null)) dispatch({ t: "hold", on: false }); });
  input.addEventListener("input", () => { query = input.value; hideMenu(); sync(); });
  input.addEventListener("keydown", (e) => {
    if (e.key !== "Enter" || e.isComposing || !query.trim()) return;
    const first = searchItems(data.items, query)[0];
    if (first) void launch(first);
  });

  const itemAt = (target: EventTarget | null): ShortcutItem | undefined => {
    const id = target instanceof Element ? target.closest<HTMLElement>(".sc-tile")?.dataset["id"] : undefined;
    return data.items.find((i) => i.id === id);
  };
  grid.addEventListener("click", (e) => { const item = itemAt(e.target); if (item) void launch(item); });
  grid.addEventListener("contextmenu", (e) => {
    const item = itemAt(e.target);
    if (!item) return;
    e.preventDefault();
    const key = cardKey(ui);
    if (key !== null) dispatch({ t: "open", key });
    const box = (e.target as Element).getBoundingClientRect();
    // The keyboard's menu key reports no pointer position.
    showMenu(item, e.clientX || box.left, e.clientY || box.top);
  });
  grid.addEventListener("dragstart", (e) => {
    const item = itemAt(e.target);
    const key = cardKey(ui);
    if (!item || key === null) return;
    hideMenu();
    dragged = item.id;
    e.dataTransfer?.setData("text/plain", item.id);
    dispatch({ t: "open", key });
    dispatch({ t: "hold", on: true });
  });
  grid.addEventListener("dragend", () => { dragged = null; dispatch({ t: "hold", on: false }); });
  stage.addEventListener("contextmenu", (e) => { if (!(e.target instanceof HTMLInputElement)) e.preventDefault(); });
  stage.addEventListener("pointerdown", (e) => { if (!menu.contains(e.target as Node)) hideMenu(); });
  list.addEventListener("scroll", () => { if (cardKey(ui) !== null) sync(); });

  window.addEventListener("keydown", (e) => {
    if (e.key !== "Escape") return;
    e.preventDefault();
    if (!menu.hidden) hideMenu();
    else close();
  });
  // A click on another window.
  window.addEventListener("blur", () => { if (dragged === null && ui.pinned !== null) close(); });

  // `pointerover` also reports a button that appears under a still pointer.
  for (const type of ["pointerover", "pointermove"] as const) stage.addEventListener(type, (e) => intent.at(spotOf(e.target as Element), e.clientX, e.clientY));
  stage.addEventListener("pointerleave", intent.leave);
  document.documentElement.addEventListener("mouseleave", intent.leave);
  stage.addEventListener("focusin", () => intent.focusIn(keyOf(focused())));
  stage.addEventListener("focusout", (e) => intent.focusOut(stage.contains(e.relatedTarget as Node | null)));

  // ---------- backend ----------
  void backend.listen("shortcuts-updated", () => void load());
  void backend.listen("show-sidebar", intent.show);
  if (backend.kind === "tauri") {
    void import("@tauri-apps/api/event").then(({ listen }) => listen<boolean>("shortcuts-pointer", (e) => intent.native(e.payload)));
  }

  followSettings(backend, (s) => {
    saver ??= createSaver(s, (settings) => backend.call("set_settings", { settings }), (shown, error) => showSettings(shown.openOnHover, error));
    saver.receive(s);
  }).catch((err: unknown) => fail("Couldn't load your preferences.", err));

  sync();
  void load();
}
