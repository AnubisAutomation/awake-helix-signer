// Settings (the gear): language and theme, the remembered key, the key in
// memory, the accounts checked for another platform's connection, this
// computer's link and command setup, the install check, and which website,
// chain and RPC this window uses.
import { confirmForgetKey, forgetRemembered, installCli, openSettings, registerLinks, setWatchEnabled, stopWatching, store } from "../app";
import { h } from "../dom";
import { getLanguage, LANGUAGES, NAMES, setLanguage, t, type Language } from "../i18n";
import { setTheme, storedTheme, type Theme } from "../theme";
import { show } from "./common";

export class SettingsView {
  readonly root = h("div", { class: "overlay settings-overlay", "data-testid": "settings-overlay" });
  private panel = h("div", { class: "sheet", role: "dialog", "aria-modal": "true", "data-testid": "settings" });
  private title = h("h1", { "data-testid": "settings-title" });
  private closeButton = h("button", { type: "button", class: "icon-button", onclick: () => openSettings(false), "data-testid": "settings-close" }, "×");
  /** A second way out at the end of the sheet (full screen on phones). */
  private doneButton = h("button", { type: "button", class: "secondary", onclick: () => openSettings(false), "data-testid": "settings-done" });
  private language = h("select", { "data-testid": "language" });
  private theme = h("select", { "data-testid": "theme" });
  private languageLabel = h("span", { class: "field-label" });
  private themeLabel = h("span", { class: "field-label" });

  private rememberedTitle = h("h2", {});
  private rememberedText = h("p", { "data-testid": "settings-remembered" });
  private rememberedMethod = h("p", { class: "hint" });
  private forgetRemembered = h("button", { type: "button", class: "secondary", onclick: () => void forgetRemembered(), "data-testid": "settings-forget-remembered" });
  private rememberedNote = h("p", { class: "hint" });

  private keyTitle = h("h2", {});
  private keyText = h("p", { "data-testid": "settings-key" });
  private forgetButton = h("button", { type: "button", class: "secondary", onclick: () => void confirmForgetKey(), "data-testid": "setup-forget" });

  // The accounts checked for another platform's connection.
  private watchTitle = h("h2", {});
  private watchToggle = h("input", { type: "checkbox", "data-testid": "settings-watch-toggle" });
  private watchToggleLabel = h("span", {});
  private watchHelp = h("p", { class: "hint", "data-testid": "settings-watch-help" });
  private watchList = h("ul", { class: "watch-list", "data-testid": "settings-watch-list" });
  private watchEmpty = h("p", { class: "hint", "data-testid": "settings-watch-empty" });
  private watchFor = "";

  private deviceTitle = h("h2", {});
  private links = h("p", { "data-testid": "setup-links" });
  private command = h("p", { "data-testid": "setup-command" });
  private mobileNote = h("p", { class: "hint" });
  private registerButton = h("button", { type: "button", class: "secondary", onclick: () => void registerLinks(), "data-testid": "setup-register" });
  private cliButton = h("button", { type: "button", class: "secondary", onclick: () => void installCli(), "data-testid": "setup-cli" });

  private checkTitle = h("h2", {});
  private checkHelp = h("p", { class: "hint" });

  private aboutTitle = h("h2", {});
  private version = h("p", { "data-testid": "setup-version" });
  private site = h("p", { class: "hint", "data-testid": "settings-site" });
  private chain = h("p", { class: "hint" });
  private rpc = h("p", { class: "hint" });
  private dev = h("p", { class: "hint warning" });

  constructor() {
    // Each language is named in its own language (the one place another language shows).
    for (const language of LANGUAGES) this.language.appendChild(h("option", { value: language, lang: language, "data-raw": "" }, NAMES[language]));
    this.language.addEventListener("change", () => setLanguage(this.language.value as Language));
    for (const theme of ["auto", "light", "dark"] as const) this.theme.appendChild(h("option", { value: theme }));
    this.theme.value = storedTheme();
    this.theme.addEventListener("change", () => setTheme(this.theme.value as Theme));
    this.watchToggle.addEventListener("change", () => void setWatchEnabled(this.watchToggle.checked));
    this.root.addEventListener("click", (event) => {
      if (event.target === this.root) openSettings(false);
    });
    this.root.addEventListener("keydown", (event) => {
      if (event.key === "Escape") openSettings(false);
    });
    this.panel.append(
      h("div", { class: "row sheet-head" }, this.title, h("span", { class: "spacer" }), this.closeButton),
      h("div", { class: "row wrap two" }, h("label", { class: "field" }, this.languageLabel, this.language), h("label", { class: "field" }, this.themeLabel, this.theme)),
      h("section", { class: "setting" }, this.rememberedTitle, this.rememberedText, this.rememberedMethod, this.rememberedNote, h("div", { class: "row wrap" }, this.forgetRemembered)),
      h("section", { class: "setting" }, this.keyTitle, this.keyText, h("div", { class: "row wrap" }, this.forgetButton)),
      h(
        "section",
        { class: "setting", "data-testid": "settings-watch" },
        this.watchTitle,
        h("label", { class: "check" }, this.watchToggle, this.watchToggleLabel),
        this.watchHelp,
        this.watchEmpty,
        this.watchList,
      ),
      h("section", { class: "setting" }, this.deviceTitle, this.links, this.command, this.mobileNote, h("div", { class: "row wrap" }, this.registerButton, this.cliButton)),
      h("section", { class: "setting" }, this.checkTitle, this.checkHelp),
      h("section", { class: "setting" }, this.aboutTitle, this.version, this.site, this.chain, this.rpc, this.dev),
      h("div", { class: "row end sheet-foot" }, this.doneButton),
    );
    this.root.append(this.panel);
    this.update();
  }

  update(): void {
    show(this.root, store.settingsOpen);
    const setup = store.setup;
    const info = store.info;
    const os = setup?.os ?? info?.os ?? "linux";
    const mobile = setup?.mobile ?? info?.mobile ?? false;
    this.title.textContent = t("settings.title");
    this.closeButton.setAttribute("aria-label", t("common.close"));
    this.doneButton.textContent = t("common.close");
    this.closeButton.title = t("common.close");
    this.languageLabel.textContent = t("settings.language");
    this.themeLabel.textContent = t("settings.theme");
    this.language.value = getLanguage();
    const labels: Record<Theme, string> = { auto: t("theme.auto"), light: t("theme.light"), dark: t("theme.dark") };
    [...this.theme.options].forEach((option) => (option.textContent = labels[option.value as Theme]));
    this.theme.setAttribute("aria-label", t("settings.theme"));
    this.language.setAttribute("aria-label", t("settings.language"));

    // The remembered key.
    const vault = store.vault;
    const remembered = vault?.remembered ?? null;
    this.rememberedTitle.textContent = t("settings.remembered");
    this.rememberedText.replaceChildren(
      remembered ? h("span", { class: "mono address", "data-raw": "" }, remembered.address) : document.createTextNode(t("settings.noRemembered")),
    );
    show(this.rememberedMethod, !!remembered);
    this.rememberedMethod.textContent = remembered ? t(remembered.method === "biometric" ? "settings.method.biometric" : "settings.method.password") : "";
    show(this.rememberedNote, !remembered);
    this.rememberedNote.textContent = vault?.method ? t("settings.rememberHow") : t("settings.rememberUnavailable");
    this.forgetRemembered.textContent = t("settings.forgetRemembered");
    show(this.forgetRemembered, !!remembered);

    // The key in memory.
    this.keyTitle.textContent = t("computer.keyTitle");
    this.keyText.replaceChildren(store.key ? h("span", { class: "mono address", "data-raw": "" }, store.key.address) : document.createTextNode(t("computer.noKey")));
    this.forgetButton.textContent = t("key.forget");
    show(this.forgetButton, !!store.key);

    // The accounts checked for another platform's connection (on once something is watched).
    const watch = store.watch;
    const watched = watch?.entries ?? [];
    this.watchTitle.textContent = t("settings.watch");
    this.watchToggleLabel.textContent = t("settings.watchToggle");
    this.watchToggle.checked = !!watch?.enabled && watched.length > 0;
    this.watchToggle.disabled = watched.length === 0;
    this.watchHelp.textContent = t(!mobile ? "settings.watchHelpDesktop" : os === "ios" ? "settings.watchHelpIos" : "settings.watchHelpPhone");
    this.watchEmpty.textContent = t("settings.watchEmpty");
    show(this.watchEmpty, watched.length === 0);
    show(this.watchList, watched.length > 0);
    const watchKey = `${JSON.stringify(watched.map((entry) => [entry.address, entry.state]))} ${getLanguage()}`;
    if (watchKey !== this.watchFor) {
      this.watchFor = watchKey;
      this.watchList.replaceChildren(
        ...watched.map((entry) =>
          h(
            "li",
            { "data-testid": "settings-watch-entry" },
            h("span", { class: "mono address", "data-raw": "" }, entry.address),
            h("span", { class: entry.state === "lost" ? "lost" : "muted" }, t(entry.state === "lost" ? "settings.watchLost" : "settings.watchOurs")),
            h("button", { type: "button", class: "secondary", onclick: () => void stopWatching(entry.address), "data-testid": "settings-watch-remove" }, t("settings.watchRemove")),
          ),
        ),
      );
    }

    // This computer / device.
    this.deviceTitle.textContent = t(mobile ? "tabs.device" : "tabs.computer");
    if (mobile) this.links.textContent = t("computer.linksMobile");
    else if (os === "macos") this.links.textContent = setup?.handler ? t("computer.linksMac", { handler: setup.handler }) : t("computer.linksMacMissing");
    else this.links.textContent = setup?.handler ? t("computer.links", { handler: setup.handler }) : t("computer.linksMissing");
    if (os === "windows") this.command.textContent = t("computer.cliWindows");
    else this.command.textContent = setup?.command ? t("computer.cli", { path: setup.command }) : t("computer.cliMissing");
    show(this.command, !mobile);
    this.mobileNote.textContent = t("computer.mobile");
    show(this.mobileNote, mobile);
    this.registerButton.textContent = t("computer.register");
    show(this.registerButton, !!setup?.canRegister);
    this.cliButton.textContent = t("computer.installCli");
    show(this.cliButton, !!setup?.canInstallCli);

    this.checkTitle.textContent = t("computer.checkTitle");
    this.checkHelp.textContent = t("computer.checkHelp");

    // About.
    this.aboutTitle.textContent = t("settings.about");
    this.version.textContent = info ? t("computer.version", { version: info.version, os: info.os, arch: info.arch }) : "";
    const api = store.link?.api ?? info?.defaultApi ?? "";
    this.site.textContent = api ? t("app.website", { api }) : "";
    this.chain.textContent = info ? t("app.chain", { chainId: info.chainId }) : "";
    this.rpc.textContent = info ? t("app.rpc", { rpc: info.rpc }) : "";
    this.dev.textContent = t("app.development");
    show(this.dev, !!info?.development);
  }
}
