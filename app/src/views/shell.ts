// The window: a slim top bar (name, settings gear), one card (the idle
// screen, a request, or the revoke-grants request), the status line, the
// settings sheet and the install-check overlay. No tabs: everything starts
// on the website, this window only confirms and signs.
import { closePing, openSettings, store, subscribe } from "../app";
import { h } from "../dom";
import { msgParts, onLanguage, t } from "../i18n";
import { noteParts, partsNodes, show } from "./common";
import { GrantsView } from "./grants";
import { KeyPanel } from "./key";
import { RequestView } from "./request";
import { SettingsView } from "./settings";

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
  private request = new RequestView(this.keys);
  private grants = new GrantsView(this.keys);
  private settings = new SettingsView();
  private status = h("p", { class: "status", role: "status", "aria-live": "polite", "data-testid": "status" });
  private ping = h("div", { class: "overlay", "data-testid": "ping" });

  constructor() {
    this.root.append(
      h("header", { class: "topbar" }, h("span", { class: "brand" }, h("span", { class: "brand-mark" }, markIcon()), this.title), h("span", { class: "spacer" }), this.settingsButton),
      this.dev,
      h("main", { class: "card" }, this.request.root, this.grants.root, this.status),
      this.settings.root,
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
    show(this.request.root, store.screen === "request");
    show(this.grants.root, store.screen === "grants");
    this.keys.update();
    this.request.update();
    this.grants.update();
    this.settings.update();
    // Not repeated where the screen says it already (the done screen, a refused link on the idle screen).
    const request = store.request;
    const said =
      (store.screen === "request" && (request.phase === "done" || (request.phase === "empty" && store.status === request.message))) ||
      (store.screen === "grants" && store.grants.phase === "pending" && store.status === store.grants.message);
    this.status.replaceChildren(...partsNodes(noteParts(store.status)));
    this.status.className = `status ${store.status?.tone ?? "info"}`;
    show(this.status, !!store.status && !said);
    this.updatePing();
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
