// The window: a slim top bar (name, settings gear) and three sections, always
// shown top to bottom: Key, New grant (the plan code and its plan), Grant
// management. The status line appears in the section it is about. Plus a
// notice above them for each watched account another platform took, the
// settings sheet, the camera overlay (phones) and the install-check overlay.
import { cancelScan, closePing, lostAccounts, openDashboard, openSettings, stopWatching, store, subscribe, dismissTopUp } from "../app";
import { short } from "../links";
import { h } from "../dom";
import { msgParts, onLanguage, t } from "../i18n";
import { noteParts, partsNodes, show } from "./common";
import { GrantsView } from "./grants";
import { KeyPanel } from "./key";
import { RequestView } from "./request";
import { SettingsView } from "./settings";
import { TopUpView } from "./topup";
import { daiOf } from "../summary";

const SVG = "http://www.w3.org/2000/svg";

/** A small line icon (24x24 viewBox) from path data. */
function icon(paths: string[], label?: string): SVGSVGElement {
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "20");
  svg.setAttribute("height", "20");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.8");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  if (label) svg.setAttribute("aria-label", label);
  else svg.setAttribute("aria-hidden", "true");
  for (const d of paths) {
    const path = document.createElementNS(SVG, "path");
    path.setAttribute("d", d);
    svg.appendChild(path);
  }
  return svg;
}

/** A shield with a check: the app's mark. */
export const markIcon = () => icon(["M12 3 5 6v5c0 4.4 3 8.3 7 9.5 4-1.2 7-5.1 7-9.5V6l-7-3Z", "m9 12 2 2 4-4"]);
const gearIcon = () =>
  icon([
    "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6Z",
    "M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z",
  ]);

export class Shell {
  readonly root = h("div", { class: "shell" });
  private title = h("span", { class: "brand-name" });
  private settingsButton = h("button", { type: "button", class: "icon-button", onclick: () => openSettings(true), "data-testid": "settings-open" }, gearIcon());
  private dev = h("p", { class: "banner warning" });
  readonly keys = new KeyPanel();
  private request = new RequestView();
  private grants = new GrantsView();
  private topUp = new TopUpView();
  private settings = new SettingsView();
  /** The status line, shown in the section it is about ("app": above the sections). */
  private status = h("p", { class: "status", role: "status", "aria-live": "polite", "data-testid": "status" });
  private appSlot = h("div", { class: "status-slot" });
  /** An account another platform took: what happened and the one next action. */
  private notices = h("div", { class: "watch-notices", "data-testid": "watch-notices" });
  private noticesFor = "";
  private focused = 0;
  private scan = h("div", { class: "scan-overlay", "data-testid": "scan-overlay" });
  private scanHint = h("p", { class: "scan-hint" });
  private scanCancel = h("button", { type: "button", class: "primary", onclick: () => void cancelScan(), "data-testid": "scan-cancel" });
  private ping = h("div", { class: "overlay", "data-testid": "ping" });

  constructor() {
    this.scan.append(h("div", { class: "scan-frame", "aria-hidden": "true" }), this.scanHint, this.scanCancel);
    this.root.append(
      h("header", { class: "topbar" }, h("span", { class: "brand" }, h("span", { class: "brand-mark" }, markIcon()), this.title), h("span", { class: "spacer" }), this.settingsButton),
      this.dev,
      h("main", { class: "sections" }, this.notices, this.appSlot, this.keys.root, this.request.root, this.topUp.root, this.grants.root),
      this.settings.root,
      this.scan,
      this.ping,
    );
    subscribe(() => this.update());
    onLanguage(() => this.update());
    this.update();
  }

  update(): void {
    const info = store.info;
    this.title.textContent = t("app.title");
    this.settingsButton.setAttribute("aria-label", t("settings.title"));
    this.settingsButton.title = t("settings.title");
    this.dev.textContent = t("app.development");
    show(this.dev, !!info?.development);
    this.updateNotices();
    this.keys.update();
    this.request.update();
    this.grants.update();
    this.topUp.update();
    this.settings.update();

    // The status line goes into the section it is about.
    const slot = { key: this.keys.statusSlot, plan: this.request.statusSlot, grants: this.grants.statusSlot, app: this.appSlot }[store.statusArea];
    if (this.status.parentElement !== slot) slot.appendChild(this.status);
    // Not repeated where the section says it already (the done screen, the REVOKE prompt).
    const said =
      (store.statusArea === "plan" && store.request.phase === "done") ||
      (store.statusArea === "grants" && store.grants.phase === "pending" && store.status === store.grants.message);
    this.status.replaceChildren(...partsNodes(noteParts(store.status)));
    this.status.className = `status ${store.status?.tone ?? "info"}`;
    show(this.status, !!store.status && !said);

    // A plan code or a grant-management request from the website brings its section into view.
    const focus = store.focus;
    if (focus && focus.serial !== this.focused) {
      this.focused = focus.serial;
      const section = { key: this.keys.root, plan: this.request.root, grants: this.grants.root, app: this.appSlot }[focus.area];
      section.scrollIntoView?.({ behavior: "smooth", block: "start" });
      section.classList.remove("flash");
      void section.offsetWidth;
      section.classList.add("flash");
    }

    // Phones: the page turns transparent over the camera while it scans.
    document.documentElement.classList.toggle("scanning", store.scanning);
    show(this.scan, store.scanning);
    this.scanHint.textContent = t("scan.hint");
    this.scanCancel.textContent = t("common.cancel");
    this.updatePing();
  }

  private updateNotices(): void {
    const lost = lostAccounts();
    const topUps = store.topUpNotices;
    show(this.notices, lost.length > 0 || topUps.length > 0);
    // Rebuilt only when the accounts, the top-ups or the language change.
    const key = `${lost.join(",")} ${JSON.stringify(topUps)} ${document.documentElement.lang}`;
    if (key === this.noticesFor) return;
    this.noticesFor = key;
    this.notices.replaceChildren(
      ...topUps.map((notice, index) =>
        h(
          "section",
          { class: "watch-notice info", role: "status", "data-testid": "topup-notice" },
          h("p", {}, t("watch.topUpNotice", { amount: daiOf(notice.amount), address: short(notice.address) })),
          h("div", { class: "row" }, h("button", { type: "button", class: "secondary", onclick: () => dismissTopUp(index), "data-testid": "topup-notice-close" }, t("common.close"))),
        ),
      ),
      ...lost.map((address) =>
        h(
          "section",
          { class: "watch-notice", role: "alert", "data-testid": "watch-notice" },
          h("h2", {}, t("watch.noticeTitle")),
          h("p", {}, t("watch.noticeBody", { address: short(address) })),
          h(
            "div",
            { class: "row" },
            h("button", { type: "button", class: "primary", onclick: () => void openDashboard(), "data-testid": "watch-open-site" }, t("watch.openSite")),
            h("button", { type: "button", class: "secondary", onclick: () => void stopWatching(address), "data-testid": "watch-stop" }, t("watch.stop")),
          ),
        ),
      ),
    );
  }

  private updatePing(): void {
    const ping = store.ping;
    show(this.ping, !!ping);
    if (!ping) {
      this.ping.replaceChildren();
      return;
    }
    const text =
      ping.phase === "sending"
        ? { text: t("ping.sending", { api: ping.api || store.link?.api || store.info?.defaultApi || "" }), raw: [] }
        : ping.phase === "linked" && ping.result
          ? { text: t("ping.linked"), raw: [] }
          : ping.message
            ? (() => {
                const parts = msgParts(ping.message);
                return { text: t("ping.failed", { message: parts.text }), raw: parts.raw };
              })()
            : { text: t("ping.failed", { message: "" }), raw: [] };
    this.ping.replaceChildren(
      h(
        "div",
        { class: "sheet modal-card" },
        h("h2", {}, t("ping.title")),
        h("p", { "data-testid": "ping-text", class: ping.phase === "failed" ? "error-text" : "" }, partsNodes(text)),
        ping.result ? h("p", { class: "hint" }, t("ping.details", { ...ping.result })) : null,
        ping.countdown ? h("p", { class: "hint" }, t("ping.closes", { seconds: ping.countdown })) : null,
        h("div", { class: "row end" }, h("button", { type: "button", class: "primary", onclick: () => closePing(), "data-testid": "ping-close", disabled: ping.phase === "sending" }, t("common.close"))),
      ),
    );
  }
}
