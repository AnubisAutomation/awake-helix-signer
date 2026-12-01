// The Key section (always shown, first): the remembered key (its password on
// desktop, fingerprint / Face ID on phones), or a keystore file / private key
// / mnemonic with an optional "remember this key", and Load. Once loaded: the
// address and Forget. Secret fields are password inputs read once at use and
// cleared at once; nothing secret enters `store`.
import { changed, chooseRemembered, confirmForgetKey, loadKey, rememberNeedsPassword, store, useSecrets, usingRemembered, type KeyKind } from "../app";
import { field, h } from "../dom";
import { pickKeystore } from "../files";
import { t } from "../i18n";
import { plainMsg } from "../api";
import { isComposingEnter } from "../machines";
import { noteParts, partsNodes, show } from "./common";

export class KeyPanel {
  readonly root = h("section", { class: "card section", id: "section-key", "data-testid": "section-key" });
  private title = h("h2", { class: "section-title" });
  private panel = h("div", { class: "key-panel", "data-testid": "key-panel" });
  private loadButton = h("button", { type: "button", class: "primary wide", onclick: () => void loadKey(), "data-testid": "key-load" });
  private notice = h("p", { class: "notice", "data-testid": "notice" });
  /** Where the shell puts the status line when it is about the key. */
  readonly statusSlot = h("div", { class: "status-slot" });

  // The remembered key.
  private remembered = h("div", { class: "remembered", "data-testid": "key-remembered" });
  private rememberedText = h("p", { class: "remembered-text" });
  private rememberedAddress = h("span", { class: "mono address", "data-raw": "", "data-testid": "key-remembered-address" });
  private rememberedPassword = h("input", { type: "password", autocomplete: "current-password", "data-testid": "key-remembered-password" });
  private rememberedPasswordField: HTMLLabelElement;
  private biometricHint = h("p", { class: "hint" });
  private useAnother = h("button", { type: "button", class: "link-button", onclick: () => chooseRemembered(false), "data-testid": "key-use-another" });

  // A key typed or picked now.
  private form = h("div", { class: "key-form", "data-testid": "key-form" });
  private sourceTitle = h("legend", { class: "field-label" });
  private sources = new Map<KeyKind, HTMLInputElement>();
  private sourceLabels = new Map<KeyKind, HTMLSpanElement>();
  private fileButton = h("button", { type: "button", class: "secondary", "data-testid": "key-file" });
  private fileName = h("span", { class: "muted file-name", "data-testid": "key-file-name" });
  private password = h("input", { type: "password", autocomplete: "off", "data-testid": "key-password" });
  private privateKey = h("input", { type: "password", autocomplete: "off", spellcheck: false, "data-testid": "key-private" });
  private mnemonic = h("textarea", { rows: 2, autocomplete: "off", spellcheck: false, class: "secret", "data-testid": "key-mnemonic" });
  private index = h("input", { type: "text", inputmode: "numeric", value: "0", class: "short", "data-testid": "key-index" });
  private keystoreRow: HTMLElement;
  private privateRow: HTMLElement;
  private mnemonicRow: HTMLElement;
  private passwordLabel: HTMLLabelElement;
  private privateLabel: HTMLLabelElement;
  private mnemonicLabel: HTMLLabelElement;
  private indexLabel: HTMLLabelElement;
  private warning = h("p", { class: "hint warning" });
  private notStored = h("p", { class: "hint" });

  // Remember this key.
  private rememberBox = h("div", { class: "remember", "data-testid": "key-remember-box" });
  private remember = h("input", { type: "checkbox", "data-testid": "key-remember" });
  private rememberLabel = h("span", {});
  private rememberNote = h("p", { class: "hint" });
  private rememberWarning = h("p", { class: "hint warning" });
  private newPassword = h("input", { type: "password", autocomplete: "new-password", "data-testid": "key-new-password" });
  private repeatPassword = h("input", { type: "password", autocomplete: "new-password", "data-testid": "key-repeat-password" });
  private newPasswordLabel: HTMLLabelElement;
  private repeatPasswordLabel: HTMLLabelElement;
  private newPasswords: HTMLElement;
  private useRemembered = h("button", { type: "button", class: "link-button", onclick: () => chooseRemembered(true), "data-testid": "key-use-remembered" });

  // Unlocked.
  private loaded = h("div", { class: "key-loaded", "data-testid": "key-loaded" });
  private loadedText = h("span", { "data-testid": "key-address" });
  private forgetButton = h("button", { type: "button", class: "link-button", onclick: () => void confirmForgetKey(), "data-testid": "key-forget" });

  constructor() {
    useSecrets({
      read: () => ({
        password: this.password.value,
        privateKey: this.privateKey.value,
        mnemonic: this.mnemonic.value,
        newPassword: this.newPassword.value,
        repeatPassword: this.repeatPassword.value,
        rememberedPassword: this.rememberedPassword.value,
      }),
      clear: () => {
        for (const input of [this.password, this.privateKey, this.mnemonic, this.newPassword, this.repeatPassword, this.rememberedPassword]) input.value = "";
      },
    });
    // Enter in a secret field loads the key.
    for (const input of [this.password, this.privateKey, this.rememberedPassword, this.repeatPassword]) {
      input.addEventListener("keydown", (event) => {
        if (event.key === "Enter" && !isComposingEnter(event)) void loadKey();
      });
    }
    const radios = h("div", { class: "segmented", role: "radiogroup" });
    for (const kind of ["keystore", "privateKey", "mnemonic"] as const) {
      const input = h("input", {
        type: "radio",
        name: "key-source",
        value: kind,
        checked: kind === store.keyForm.source,
        onchange: () => {
          store.keyForm.source = kind;
          changed();
        },
        "data-testid": `key-source-${kind}`,
      });
      const label = h("span", {});
      this.sources.set(kind, input);
      this.sourceLabels.set(kind, label);
      radios.appendChild(h("label", { class: "segment" }, input, label));
    }
    this.fileButton.addEventListener("click", () => void this.pick());
    this.index.addEventListener("input", () => (store.keyForm.index = this.index.value));
    this.remember.addEventListener("change", () => {
      store.keyForm.remember = this.remember.checked;
      changed();
    });
    this.passwordLabel = field("", this.password);
    this.privateLabel = field("", this.privateKey);
    this.mnemonicLabel = field("", this.mnemonic);
    this.indexLabel = field("", this.index);
    this.rememberedPasswordField = field("", this.rememberedPassword);
    this.newPasswordLabel = field("", this.newPassword);
    this.repeatPasswordLabel = field("", this.repeatPassword);
    this.keystoreRow = h("div", { class: "stack" }, h("div", { class: "row wrap" }, this.fileButton, this.fileName), this.passwordLabel);
    this.privateRow = h("div", { class: "stack" }, this.privateLabel);
    this.mnemonicRow = h("div", { class: "stack" }, this.mnemonicLabel, this.indexLabel, this.warning);
    this.newPasswords = h("div", { class: "row wrap two" }, this.newPasswordLabel, this.repeatPasswordLabel);
    this.rememberBox.append(
      h("label", { class: "check" }, this.remember, this.rememberLabel),
      this.rememberNote,
      this.newPasswords,
      this.rememberWarning,
    );
    this.form.append(
      h("fieldset", { class: "plain" }, this.sourceTitle, radios),
      this.keystoreRow,
      this.privateRow,
      this.mnemonicRow,
      this.rememberBox,
      this.notStored,
      this.useRemembered,
    );
    this.rememberedText.append(this.rememberedAddress);
    this.remembered.append(this.rememberedText, this.rememberedPasswordField, this.biometricHint, this.useAnother);
    this.loaded.append(h("span", { class: "check-mark", "aria-hidden": "true" }), this.loadedText, h("span", { class: "spacer" }), this.forgetButton);
    this.panel.append(this.remembered, this.form, this.loaded);
    this.root.append(h("div", { class: "section-head" }, h("span", { class: "section-number", "aria-hidden": "true" }), this.title), this.panel, this.loadButton, this.notice, this.statusSlot);
    this.update();
  }

  private async pick(): Promise<void> {
    try {
      const picked = await pickKeystore(store.info?.mobile ?? false);
      if (!picked) return;
      store.keyForm.path = picked.path ?? "";
      store.keyForm.json = picked.json ?? "";
      store.keyForm.fileName = picked.name;
      changed();
    } catch (error) {
      // The dialog plugin's own text (English) is the detail.
      store.status = { key: "key.pickFailed", params: { message: plainMsg("io", String((error as Error)?.message ?? error)) }, tone: "error" };
      changed();
    }
  }

  update(): void {
    this.title.textContent = t("section.key");
    show(this.loadButton, !store.key);
    this.loadButton.disabled = store.keyBusy;
    this.loadButton.textContent = store.keyBusy ? t("status.working") : t("key.load");
    this.loadButton.setAttribute("aria-busy", String(store.keyBusy));
    show(this.notice, !!store.notice);
    this.notice.className = `notice ${store.notice?.tone ?? "info"}`;
    this.notice.replaceChildren(...partsNodes(noteParts(store.notice)));
    const form = store.keyForm;
    const vault = store.vault;
    const key = store.key;
    const using = usingRemembered();
    const remembered = vault?.remembered ?? null;
    show(this.loaded, !!key);
    show(this.remembered, !key && using);
    show(this.form, !key && !using);
    this.loadedText.replaceChildren(
      document.createTextNode(t("key.unlocked")),
      " ",
      h("span", { class: "mono address", "data-raw": "" }, key?.address ?? ""),
    );
    this.forgetButton.textContent = t("key.forget");

    // The remembered key.
    this.rememberedText.replaceChildren(document.createTextNode(t("key.remembered")), " ", this.rememberedAddress);
    this.rememberedAddress.textContent = remembered?.address ?? "";
    const biometric = remembered?.method === "biometric";
    show(this.rememberedPasswordField, !biometric);
    (this.rememberedPasswordField.firstChild as HTMLElement).textContent = t("key.rememberedPassword");
    show(this.biometricHint, biometric);
    this.biometricHint.textContent = t("key.biometricHint");
    this.useAnother.textContent = t("key.useAnother");

    // A key typed or picked now.
    this.sourceTitle.textContent = t("key.source");
    for (const [kind, label] of this.sourceLabels) label.textContent = t(`key.source.${kind}`);
    for (const [kind, input] of this.sources) input.checked = kind === form.source;
    this.fileButton.textContent = t("key.chooseFile");
    this.fileName.textContent = form.fileName || t("key.noFile");
    this.fileName.toggleAttribute("data-raw", !!form.fileName);
    (this.passwordLabel.firstChild as HTMLElement).textContent = t("key.password");
    (this.privateLabel.firstChild as HTMLElement).textContent = t("key.privateKey");
    (this.mnemonicLabel.firstChild as HTMLElement).textContent = t("key.mnemonic");
    (this.indexLabel.firstChild as HTMLElement).textContent = t("key.index");
    this.warning.textContent = t("key.mnemonicWarning");
    this.notStored.textContent = t("key.notStored");
    show(this.keystoreRow, form.source === "keystore");
    show(this.privateRow, form.source === "privateKey");
    show(this.mnemonicRow, form.source === "mnemonic");

    // Remember this key (only where this device can).
    show(this.rememberBox, !!vault?.method);
    this.remember.checked = form.remember;
    this.rememberLabel.textContent = remembered ? t("key.rememberReplace", { address: remembered.address }) : t("key.remember");
    const note = vault?.method === "biometric" ? "key.rememberNoteBiometric" : form.source === "keystore" ? "key.rememberNoteKeystore" : "key.rememberNotePassword";
    this.rememberNote.textContent = t(note);
    show(this.rememberNote, form.remember);
    show(this.newPasswords, rememberNeedsPassword());
    (this.newPasswordLabel.firstChild as HTMLElement).textContent = t("key.newPassword");
    (this.repeatPasswordLabel.firstChild as HTMLElement).textContent = t("key.repeatPassword");
    this.rememberWarning.textContent = t("key.rememberWarning");
    show(this.rememberWarning, form.remember);
    this.useRemembered.textContent = t("key.useRemembered");
    show(this.useRemembered, !!remembered);

    for (const input of [this.password, this.privateKey, this.mnemonic, this.index, this.fileButton, this.remember, this.newPassword, this.repeatPassword, this.rememberedPassword]) {
      input.disabled = store.keyBusy;
    }
  }
}
