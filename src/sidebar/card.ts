/** The hover card. Its elements are built once and only their text changes, so focus and hover survive every update. */
import { h, icon, ICONS } from "./dom";
import type { CardVM } from "./model";

interface CardActions { pin(): void; openSettings(): void; openProject(projectKey: string): void }

function setText(el: Element, text: string): void { if (el.textContent !== text) el.textContent = text; }

export function createCard(actions: CardActions) {
  let shown: CardVM | null = null;

  const title = h("span", { class: "sb-card-title" });
  const pinBtn = h("button", { class: "sb-pin", type: "button" }, icon(ICONS.pin, 15));
  const limit = () => {
    const label = h("span"), value = h("span", { class: "sb-limit-value" }), note = h("div", { class: "sb-line sb-dim" });
    const fill = h("div", { class: "sb-meter-fill" });
    const el = h("div", { class: "sb-limit" }, h("div", { class: "sb-limit-top" }, label, value), h("div", { class: "sb-meter", "aria-hidden": "true" }, fill), note);
    return { el, label, value, note, fill };
  };
  const limits = [limit(), limit()] as const;
  const updated = h("div", { class: "sb-line sb-dim sb-updated" });
  const usage = h("div", { class: "sb-kind", "data-for": "usage" }, ...limits.map((l) => l.el), updated);

  const msg = h("div", { class: "sb-msg" });
  const settingsBtn = h("button", { class: "sb-action", type: "button" });
  const message = h("div", { class: "sb-kind", "data-for": "message" }, msg, settingsBtn);

  const activity = h("div", { class: "sb-line sb-activity" });
  const latest = h("div", { class: "sb-line sb-dim sb-latest" });
  const stat = (caption: string) => { const v = h("span", { class: "sb-stat-v" }); return { v, el: h("div", { class: "sb-stat" }, v, h("span", { class: "sb-stat-c" }, caption)) }; };
  const stats = [stat("Active, est."), stat("Share, est."), stat("Sessions")] as const;
  const openBtn = h("button", { class: "sb-action", type: "button" });
  const openErr = h("div", { class: "sb-error", role: "alert" });
  const project = h("div", { class: "sb-kind", "data-for": "project" }, activity, latest,
    h("div", { class: "sb-caption" }, "Last 7 days"), h("div", { class: "sb-stats" }, ...stats.map((s) => s.el)), openBtn, openErr);

  const el = h("div", { class: "sb-card", role: "group" }, h("div", { class: "sb-card-inner" }, h("div", { class: "sb-card-content" },
    h("div", { class: "sb-card-head" }, title, pinBtn), usage, message, project)));

  pinBtn.addEventListener("click", actions.pin);
  settingsBtn.addEventListener("click", actions.openSettings);
  openBtn.addEventListener("click", () => { if (shown?.kind === "project") actions.openProject(shown.projectKey); });

  return {
    el,
    /** What Tab can reach inside the card right now. */
    stops: (): HTMLButtonElement[] => [pinBtn, settingsBtn, openBtn].filter((b) => !b.disabled && b.offsetParent !== null),
    paint(vm: CardVM, pinned: boolean, error: string | null): void {
      shown = vm;
      el.dataset["kind"] = vm.kind;
      el.setAttribute("aria-label", vm.title);
      setText(title, vm.title);
      title.title = vm.title;
      pinBtn.hidden = vm.kind === "message" && !vm.canPin;
      pinBtn.setAttribute("aria-pressed", String(pinned));
      pinBtn.setAttribute("aria-label", "Pin card");
      pinBtn.title = pinned ? "Unpin" : "Pin";
      switch (vm.kind) {
        case "usage":
          limits.forEach((l, i) => {
            const row = vm.limits[i];
            if (!row) return;
            l.el.dataset["level"] = row.level;
            setText(l.label, row.label); setText(l.value, row.value); setText(l.note, row.note);
            l.fill.style.setProperty("--fill", `${row.fill}%`);
          });
          setText(updated, vm.updated);
          return;
        case "message":
          setText(msg, vm.text); msg.title = vm.text;
          settingsBtn.hidden = vm.button === null; setText(settingsBtn, vm.button ?? "");
          return;
        case "project":
          setText(activity, vm.activity); activity.classList.toggle("is-working", vm.working);
          setText(latest, vm.latestTitle ?? ""); latest.title = vm.latestTitle ?? ""; latest.hidden = vm.latestTitle === null;
          stats.forEach((s, i) => setText(s.v, vm.stats[i] ?? ""));
          openBtn.disabled = !vm.folderFound;
          setText(openBtn, vm.folderFound ? "Open folder" : "Folder not found");
          setText(openErr, error ?? ""); openErr.title = error ?? ""; openErr.hidden = error === null;
      }
    },
  };
}
