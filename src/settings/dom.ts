/** Tiny DOM helpers for the full window. */
type Child = Node | string | null;
type Attrs = Record<string, string | boolean | ((e: Event) => void)>;

export function h<K extends keyof HTMLElementTagNameMap>(tag: K, attrs: Attrs = {}, ...kids: Child[]): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (typeof v === "function") el.addEventListener(k.replace(/^on/, ""), v);
    else if (typeof v === "boolean") el.toggleAttribute(k, v);
    else el.setAttribute(k, v);
  }
  for (const c of kids) if (c) el.append(c);
  return el;
}

/** Leaves unchanged text alone, so a refresh keeps the user's selection and live regions stay quiet. */
export function setText(el: Element, text: string): void {
  if (el.textContent !== text) el.textContent = text;
}

/** Shows the text, or hides the element when there is none. */
export function setNote(el: HTMLElement, text: string | null): void {
  setText(el, text ?? "");
  el.hidden = !text;
}
