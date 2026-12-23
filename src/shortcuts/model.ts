/**
 * Pure model for the left shortcuts sidebar: config edits, search, the open/hover/pin reducer and the layout.
 * No DOM here, so it is unit tested.
 */
import type { ShortcutItem, ShortcutsConfig, ShortcutsState, SolidRect } from "../contract";
import { bodyTop, G as RIGHT, maxBodyHeight } from "../sidebar/model";

export { bodyTop, maxBodyHeight };

// ---------- geometry, logical px ----------
export const G = {
  ...RIGHT,
  cardW: 340,
  searchSlot: 48,
  groupSlot: 56,
  /** So a flyout grid is usable even with only a few groups. */
  minBodyH: 360,
  /** Card header and search box. */
  cardHead: 92,
  tileRow: 92,
  columns: 3,
  minCardH: 250,
  menuPad: 8,
} as const;

export const SEARCH_KEY = "search";
export const MANAGE_KEY = "manage";
export const groupKey = (id: string): string => `group:${id}`;

// ---------- items ----------
const byName = (a: ShortcutItem, b: ShortcutItem): number => a.name.localeCompare(b.name, undefined, { sensitivity: "base", numeric: true });

export const visibleItems = (items: readonly ShortcutItem[]): ShortcutItem[] => items.filter((i) => !i.hidden).sort(byName);
export const itemsInGroup = (items: readonly ShortcutItem[], groupId: string): ShortcutItem[] => visibleItems(items).filter((i) => i.groupId === groupId);
export const hiddenItems = (items: readonly ShortcutItem[]): ShortcutItem[] => items.filter((i) => i.hidden).sort(byName);

/** Every non-hidden item whose name has all the words. Names that start with the query come first. */
export function searchItems(items: readonly ShortcutItem[], query: string): ShortcutItem[] {
  const q = query.trim().toLowerCase();
  const words = q.split(/\s+/);
  const rank = (i: ShortcutItem): number => (i.name.toLowerCase().startsWith(q) ? 0 : 1);
  return visibleItems(items).filter((i) => words.every((w) => i.name.toLowerCase().includes(w))).sort((a, b) => rank(a) - rank(b));
}

// ---------- config edits ----------
/**
 * The state does not say which assignments the user made, so every current one is saved.
 * That keeps an item where it is shown, whatever the backend would pick for it next time.
 */
export function configOf(s: ShortcutsState): ShortcutsConfig {
  return {
    groups: [...s.groups],
    overrides: Object.fromEntries(s.items.map((i) => [i.id, i.groupId])),
    hiddenIds: s.items.filter((i) => i.hidden).map((i) => i.id),
  };
}

export const moveItem = (c: ShortcutsConfig, itemId: string, groupId: string): ShortcutsConfig =>
  c.groups.some((g) => g.id === groupId) ? { ...c, overrides: { ...c.overrides, [itemId]: groupId } } : c;

export const hideItem = (c: ShortcutsConfig, itemId: string): ShortcutsConfig =>
  c.hiddenIds.includes(itemId) ? c : { ...c, hiddenIds: [...c.hiddenIds, itemId] };

export const unhideItem = (c: ShortcutsConfig, itemId: string): ShortcutsConfig => ({ ...c, hiddenIds: c.hiddenIds.filter((id) => id !== itemId) });

export function createGroup(c: ShortcutsConfig, name: string, id: string): ShortcutsConfig {
  const trimmed = name.trim();
  if (!trimmed || c.groups.some((g) => g.id === id)) return c;
  return { ...c, groups: [...c.groups, { id, name: trimmed, icon: "custom", custom: true }] };
}

export function renameGroup(c: ShortcutsConfig, id: string, name: string): ShortcutsConfig {
  const trimmed = name.trim();
  return trimmed ? { ...c, groups: c.groups.map((g) => (g.id === id ? { ...g, name: trimmed } : g)) } : c;
}

/** Only the user's own groups. Without an assignment, the backend puts their items back in their default group. */
export function deleteGroup(c: ShortcutsConfig, id: string): ShortcutsConfig {
  if (!c.groups.some((g) => g.id === id && g.custom)) return c;
  return {
    ...c,
    groups: c.groups.filter((g) => g.id !== id),
    overrides: Object.fromEntries(Object.entries(c.overrides).filter(([, group]) => group !== id)),
  };
}

// ---------- state machine ----------
export type Shell = "collapsed" | "strip";
export interface UiState {
  readonly shell: Shell;
  /** Pointer or focus is inside the sidebar. */
  readonly inside: boolean;
  readonly hover: string | null;
  readonly pinned: string | null;
  /** The user is typing or dragging in the pinned card, so hovering elsewhere must not replace it. */
  readonly hold: boolean;
}
export const initialUi: UiState = { shell: "collapsed", inside: false, hover: null, pinned: null, hold: false };

export type UiEvent =
  | { readonly t: "enter" }
  | { readonly t: "leave" }
  | { readonly t: "ringEnter"; readonly key: string }
  | { readonly t: "ringLeave"; readonly key: string }
  /** A click: pins, or unpins the pinned one. */
  | { readonly t: "pin"; readonly key: string }
  /** Pins without toggling. */
  | { readonly t: "open"; readonly key: string }
  | { readonly t: "hold"; readonly on: boolean }
  | { readonly t: "keys"; readonly keys: readonly string[] }
  | { readonly t: "escape" }
  | { readonly t: "show" };

const rest = (s: UiState): UiState => ({ ...s, shell: s.inside || s.pinned !== null ? "strip" : "collapsed" });

export function reduce(s: UiState, e: UiEvent): UiState {
  switch (e.t) {
    case "enter":
    case "show":
      return rest({ ...s, inside: true });
    case "leave":
      return rest({ ...s, inside: false, hover: null });
    case "ringEnter":
      return rest({ ...s, inside: true, hover: e.key });
    case "ringLeave":
      return s.hover === e.key ? { ...s, hover: null } : s;
    case "pin":
      // Unpinning also drops the hover, so a second click closes the card under the pointer.
      return s.pinned === e.key ? rest({ ...s, pinned: null, hover: null, hold: false }) : rest({ ...s, pinned: e.key, hover: e.key, hold: false });
    case "open":
      return rest({ ...s, pinned: e.key, hover: e.key });
    case "hold":
      return s.hold === e.on ? s : { ...s, hold: e.on };
    case "keys": {
      const keep = (k: string | null): string | null => (k !== null && e.keys.includes(k) ? k : null);
      const hover = keep(s.hover), pinned = keep(s.pinned);
      return hover === s.hover && pinned === s.pinned ? s : rest({ ...s, hover, pinned, hold: s.hold && pinned !== null });
    }
    case "escape":
      return rest({ ...s, pinned: null, hover: null, inside: false, hold: false });
  }
}

/** The key whose card shows. Hover wins over pin, except while the pinned card is in use. */
export function cardKey(s: UiState): string | null {
  if (s.shell !== "strip") return null;
  return s.hold && s.pinned !== null ? s.pinned : (s.hover ?? s.pinned);
}

// ---------- layout ----------
export interface CardBox {
  /** Item count for a group card; null for the search and manage cards, which use the whole strip height. */
  readonly items: number | null;
  readonly centerY: number;
}

export interface Layout {
  readonly shell: Shell;
  readonly bodyW: number;
  readonly bodyH: number;
  /** Card, right of the body. cardW 0 when closed. */
  readonly cardW: number;
  readonly cardH: number;
  readonly cardY: number;
  readonly joinTop: boolean;
  readonly joinBottom: boolean;
  readonly winW: number;
  readonly winH: number;
  readonly solid: readonly SolidRect[];
  readonly hit: readonly SolidRect[];
}

/** Padding, search button, divider and bottom padding: everything in the strip but the group list. */
const chromeH = G.padTop + G.searchSlot + G.dividerH + G.padBottom;

export const stripHeight = (groups: number, maxBodyH: number): number =>
  Math.min(maxBodyH, Math.max(G.minBodyH, chromeH + groups * G.groupSlot));

/** The y inside the body of a group button's middle. The list is centred in its space, and scrolls when it is too long. */
export function groupCenterY(index: number, groups: number, bodyH: number, scroll = 0): number {
  const spare = Math.max(0, bodyH - chromeH - groups * G.groupSlot);
  return G.padTop + G.searchSlot + G.dividerH + spare / 2 + (index + 0.5) * G.groupSlot - scroll;
}

export function computeLayout(shell: Shell, groups: number, maxBodyH: number, card: CardBox | null): Layout {
  const f = G.flare;
  const open = shell === "strip";
  const bodyW = open ? G.stripW : G.collapsedW;
  const bodyH = open ? stripHeight(groups, maxBodyH) : G.collapsedH;

  let cardW = 0, cardH = 100, cardY = 0, joinTop = false, joinBottom = false;
  if (open && card) {
    cardW = G.cardW;
    const wanted = card.items === null ? bodyH : G.cardHead + Math.max(1, Math.ceil(card.items / G.columns)) * G.tileRow;
    cardH = Math.min(bodyH, Math.max(G.minCardH, wanted));
    cardY = Math.max(0, Math.min(bodyH - cardH, Math.round(card.centerY - cardH / 2)));
    // Too close to an end for a fillet: line the card up with that end.
    if (cardY < G.joinGap) cardY = 0;
    if (bodyH - cardY - cardH < G.joinGap) cardY = bodyH - cardH;
    if (cardY < G.joinGap && cardY > 0) { cardY = 0; cardH = bodyH; }
    joinTop = cardY === 0;
    joinBottom = cardY + cardH === bodyH;
  }

  const gearRoom = G.gearGap + G.gearD + G.gearTail;
  const winH = f + bodyH + (open ? gearRoom : f);
  const winW = bodyW + cardW;
  const solid: SolidRect[] = [{ x: 0, y: 0, w: bodyW, h: winH }];
  const hit: SolidRect[] = [{ x: 0, y: f, w: bodyW, h: bodyH }, { x: 0, y: 0, w: f, h: f + bodyH + f }];
  if (open) hit.push({ x: (G.stripW - G.gearD) / 2, y: f + bodyH, w: G.gearD, h: G.gearGap + G.gearD });
  if (cardW > 0) {
    const above = joinTop ? 0 : G.cardFillet, below = joinBottom ? 0 : G.cardFillet;
    const parts = [{ x: bodyW, y: f + cardY, w: cardW, h: cardH }, { x: bodyW, y: f + cardY - above, w: G.cardFillet, h: cardH + above + below }];
    solid.push(...parts);
    hit.push(...parts);
  }
  return { shell, bodyW, bodyH, cardW, cardH, cardY, joinTop, joinBottom, winW, winH, solid, hit };
}

/** Where a context menu opened at (x, y) goes so it stays inside the card: a clipped window would cut it off. */
export function placeMenu(x: number, y: number, menuW: number, menuH: number, cardW: number, cardH: number): { x: number; y: number; maxH: number } {
  const pad = G.menuPad;
  const maxH = cardH - 2 * pad;
  const fit = (at: number, size: number, room: number): number => Math.round(Math.max(pad, Math.min(at, room - size - pad)));
  return { x: fit(x, menuW, cardW), y: fit(y, Math.min(menuH, maxH), cardH), maxH };
}
