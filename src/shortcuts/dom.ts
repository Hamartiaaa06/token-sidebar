/** Icons and item tiles. The element helpers are the right sidebar's. */
import type { ShortcutGroup, ShortcutItem, ShortcutKind } from "../contract";
import { h, icon } from "../sidebar/dom";

export { h, icon, svg } from "../sidebar/dom";

const box = (x: number, y: number): string => `M${x} ${y}h6v6h-6z`;

export const ICONS = {
  grid: [box(4, 4), box(14, 4), box(4, 14), box(14, 14)],
  search: ["M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14z", "M20 20l-4-4"],
  manage: ["M4 7h10", "M18 7h2", "M4 17h2", "M10 17h10", "M16 5v4", "M8 15v4"],
  games: ["M7 8h10a5 5 0 0 1 5 5v1a3 3 0 0 1-5.4 1.8L15 14H9l-1.6 1.8A3 3 0 0 1 2 14v-1a5 5 0 0 1 5-5z", "M8 10v3", "M6.5 11.5h3", "M16 11h.01"],
  create: ["M12 20h9", "M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"],
  study: ["M2 9l10-5 10 5-10 5z", "M6 11v5c3 2.5 9 2.5 12 0v-5"],
  tools: ["M14.7 6.3a4 4 0 0 0-5.4 5.4L3 18l3 3 6.3-6.3a4 4 0 0 0 5.4-5.4l-2.5 2.5-3-3z"],
  apps: ["M4 4h16v16H4z", "M4 9h16"],
  folder: ["M3 6a1 1 0 0 1 1-1h5l2 2h9a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1z"],
  file: ["M6 3h8l4 4v14H6z", "M14 3v4h4"],
  custom: ["M12 3l2.7 5.6 6.1.8-4.5 4.2 1.2 6L12 16.7 6.5 19.6l1.2-6L3.2 9.4l6.1-.8z"],
} as const;

const ALIASES: Record<string, keyof typeof ICONS> = {
  game: "games", games: "games", create: "create", creative: "create", study: "study", school: "study", browsers: "study",
  tools: "tools", tool: "tools", app: "apps", apps: "apps", folder: "folder", folders: "folder", file: "file", files: "file",
};

export function groupIcon(g: ShortcutGroup, size = 20): SVGElement {
  const name = ALIASES[g.icon.toLowerCase()] ?? ALIASES[g.id.toLowerCase()] ?? "custom";
  return icon(ICONS[name], size);
}

const KIND_ICON: Record<ShortcutKind, keyof typeof ICONS> = { app: "apps", folder: "folder", file: "file" };

export function itemArt(item: ShortcutItem): Element {
  return item.iconDataUrl === null
    ? h("span", { class: "sc-art" }, icon(ICONS[KIND_ICON[item.kind]], 26))
    : h("img", { class: "sc-art", src: item.iconDataUrl, alt: "", draggable: "false" });
}

export function tile(item: ShortcutItem): HTMLButtonElement {
  return h("button", { class: "sc-tile", type: "button", draggable: "true", title: item.name, "data-id": item.id },
    itemArt(item), h("span", { class: "sc-name" }, item.name));
}
