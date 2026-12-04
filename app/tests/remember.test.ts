// The three sections and "remember this key" against the scripted backend:
// Key, New grant and Grant management are always shown; remembering is off by
// default; on desktop a new password (or the keystore's own) unlocks it next
// time; on a phone the biometric prompt does, and no password field is shown;
// a phone without biometrics never offers it; Settings forgets it.
import { setTransport } from "../src/api";
import { handleUrl, start, store } from "../src/app";
import { setLanguage } from "../src/i18n";
import { initialGrants, initialRequest } from "../src/machines";
import { Shell } from "../src/views/shell";
import { $, click, FakeBackend, OWNER, settle, type } from "./fixtures";

let backend: FakeBackend;

async function boot(vault?: Partial<FakeBackend["vault"]>, mobile = false): Promise<void> {
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) {
    this.setAttribute("open", "");
  };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) {
    this.removeAttribute("open");
  };
  setLanguage("en");
  Object.assign(store, {
    settingsOpen: false, planCode: "", scanning: false, grantsWanted: false, focus: null, statusArea: "app", vault: null, notice: null,
    link: null, key: null, request: initialRequest, grants: initialGrants, logs: { request: [], grants: [] }, status: null, ping: null,
  });
  store.keyForm = { source: "keystore", path: "", json: "", fileName: "", remember: false, useRemembered: true };
  backend = new FakeBackend();
  Object.assign(backend.vault, vault ?? {});
  if (mobile) {
    const info = backend.answers.app_info;
    backend.answers.app_info = (args) => ({ ...(info(args) as object), os: "android", mobile: true });
  }
  setTransport(backend);
  document.body.replaceChildren(new Shell().root);
  await start();
  await settle();
}

const signLink = () => handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
const privateKey = () => {
  $<HTMLInputElement>("key-source-privateKey").click();
  type("key-private", "0x" + "11".repeat(32));
};
const tick = (id: string) => {
  const box = $<HTMLInputElement>(id);
  box.checked = !box.checked;
  box.dispatchEvent(new Event("change"));
};
const callsOf = (command: string) => backend.calls.filter(([name]) => name === command).map(([, args]) => args);

describe("the three sections and settings", () => {
  beforeEach(() => boot());

  it("always shows Key, New grant and Grant management, in that order, with no tabs", async () => {
    const sections = [...document.querySelectorAll("main.sections > section")].map((section) => section.getAttribute("data-testid"));
    // Auto top-up sits between them, hidden unless the account's auto top-up is on.
    expect(sections).toEqual(["section-key", "page-request", "page-topup", "page-grants"]);
    for (const id of ["section-key", "page-request", "page-grants"]) expect($(id).hidden, id).toBe(false);
    expect($("page-topup").hidden).toBe(true);
    expect(document.querySelector('[role="tablist"]')).toBeNull();
    expect($("section-key").textContent).toContain("Key");
    expect($("page-request").textContent).toContain("New grant");
    expect($("page-grants").textContent).toContain("Grant management");
    // Empty start: a plan code field, nothing to sign, grant management waits for the key.
    expect($<HTMLInputElement>("plan-code").value).toBe("");
    expect($("plan-empty").hidden).toBe(false);
    expect($("request").hidden).toBe(true);
    expect($<HTMLButtonElement>("grants-load").disabled).toBe(true);
    expect($("key-load").hidden).toBe(false);
  });

  it("never calls the plan code a link, a URL or a token", () => {
    const text = document.body.textContent!.toLowerCase() + [...document.querySelectorAll("[placeholder]")].map((input) => input.getAttribute("placeholder")).join(" ").toLowerCase();
    for (const word of ["link", "url", "token", "anubisauto://"]) expect(text, word).not.toContain(word);
    expect($<HTMLInputElement>("plan-code").placeholder).toBe("Paste the plan code");
  });

  it("shows a refused plan code in New grant", async () => {
    await handleUrl("anubisauto://sign?plan=x&api=https://evil.example");
    expect($("page-request").contains($("status"))).toBe(true);
    expect($("status").textContent).toContain("Plan code refused");
  });

  it("keeps language, theme, this computer and the key in Settings", async () => {
    expect($("settings-overlay").hidden).toBe(true);
    await click("settings-open");
    expect($("settings-overlay").hidden).toBe(false);
    expect($("setup-links").textContent).toBe("Plan codes from the website open in this app (anubisauto-signer-app-handler.desktop).");
    expect($("setup-register").textContent).toBe("Open plan codes from the website in this app");
    expect($("settings-remembered").textContent).toBe("No key is remembered on this device.");
    expect($("settings-key").textContent).toBe("No key is loaded.");
    expect($("setup-forget").hidden).toBe(true);
    expect($("setup-version").textContent).toContain("0.5.2");
    $<HTMLSelectElement>("language").value = "zh-Hant";
    $<HTMLSelectElement>("language").dispatchEvent(new Event("change"));
    expect($("settings").querySelector("h1")!.textContent).toBe("設定");
    setLanguage("en");
    await click("settings-close");
    expect($("settings-overlay").hidden).toBe(true);
  });

  it("closing a plan empties the plan code field", async () => {
    await signLink();
    await click("request-close");
    expect($("request").hidden).toBe(true);
    expect($<HTMLInputElement>("plan-code").value).toBe("");
  });
});

describe("remember this key: desktop", () => {
  beforeEach(() => boot());

  it("is off by default and saves nothing", async () => {
    privateKey();
    expect($<HTMLInputElement>("key-remember").checked).toBe(false);
    expect($("key-new-password").closest("[hidden]")).not.toBeNull();
    await click("key-load");
    expect(store.key?.address).toBe(OWNER);
    expect(callsOf("remember_key")).toEqual([]);
  });

  it("asks a new password for a private key, then unlocks with it", async () => {
    privateKey();
    tick("key-remember");
    expect($("key-new-password").closest("[hidden]")).toBeNull();
    expect($("key-remember-box").textContent).toContain("Recommended only for a dedicated bot account.");
    // Too short, then different: refused before anything is loaded; the fields are cleared.
    type("key-new-password", "short");
    type("key-repeat-password", "short");
    await click("key-load");
    expect($("status").textContent).toBe("Refused: Use a password of at least 8 characters.");
    expect(callsOf("load_key")).toEqual([]);
    expect($<HTMLInputElement>("key-private").value).toBe("");
    privateKey();
    type("key-new-password", "correct horse");
    type("key-repeat-password", "correct horsE");
    await click("key-load");
    expect($("status").textContent).toBe("Refused: The two passwords differ.");
    privateKey();
    type("key-new-password", "correct horse");
    type("key-repeat-password", "correct horse");
    await click("key-load");
    expect(store.key?.address).toBe(OWNER);
    expect(callsOf("remember_key")).toEqual([{ password: "correct horse", prompt: { title: "Remember this key on this device", subtitle: "Anubis Automation Script Signer", cancel: "Cancel" } }]);
    expect($("notice").textContent).toBe(`This key is now remembered on this device (${OWNER}).`);
    for (const id of ["key-new-password", "key-repeat-password", "key-private"]) expect($<HTMLInputElement>(id).value, id).toBe("");

    // Sign a plan: the key is wiped as before; the Key section offers the remembered key.
    await signLink();
    type("confirm-word", "AUTHORIZE");
    await click("sign");
    expect(store.key).toBeNull();
    expect($("key-remembered").hidden).toBe(false);
    expect($("key-form").hidden).toBe(true);
    expect($("key-remembered-address").textContent).toBe(OWNER);
    type("key-remembered-password", "wrong password");
    await click("key-load");
    expect(store.key).toBeNull();
    expect($("status").textContent).toContain("Wrong keystore password");
    type("key-remembered-password", "correct horse");
    await click("key-load");
    expect(store.key?.address).toBe(OWNER);
    expect(callsOf("unlock_remembered").at(-1)).toMatchObject({ password: "correct horse" });
    expect($<HTMLInputElement>("key-remembered-password").value).toBe("");
  });

  it("saves a keystore as it is: no new password, its own password unlocks it", async () => {
    store.keyForm = { ...store.keyForm, path: "/home/u/UTC--key.json", fileName: "UTC--key.json" };
    tick("key-remember");
    expect($("key-new-password").closest("[hidden]")).not.toBeNull();
    expect($("key-remember-box").textContent).toContain("next time only its password is asked");
    type("key-password", "keystore pw");
    await click("key-load");
    expect(callsOf("remember_key")).toEqual([expect.objectContaining({ password: null })]);
    expect(backend.rememberedPassword).toBe("keystore pw");
  });

  it("can use another key, and replace the remembered one", async () => {
    backend.vault.remembered = { address: "0x0000000000000000000000000000000000000001", method: "password" };
    await boot(backend.vault);
    expect($("key-remembered").hidden).toBe(false);
    await click("key-use-another");
    expect($("key-form").hidden).toBe(false);
    expect($("key-use-remembered").hidden).toBe(false);
    expect($("key-remember-box").textContent).toContain("replaces 0x0000000000000000000000000000000000000001");
    await click("key-use-remembered");
    expect($("key-remembered").hidden).toBe(false);
  });

  it("loads the key even when remembering fails", async () => {
    backend.answers.remember_key = () => {
      throw { kind: "error", message: "Could not save the remembered key: disk full", msg: { code: "vault.saveFailed", params: {}, text: "Could not save the remembered key: disk full" } };
    };
    privateKey();
    tick("key-remember");
    type("key-new-password", "correct horse");
    type("key-repeat-password", "correct horse");
    await click("key-load");
    expect(store.key?.address).toBe(OWNER);
    expect($("notice").textContent).toBe("Error: Could not save the remembered key.");
    expect($("notice").className).toContain("error");
  });

  it("is forgotten from Settings after asking", async () => {
    backend.vault.remembered = { address: OWNER, method: "password" };
    await boot(backend.vault);
    await click("settings-open");
    expect($("settings-remembered").textContent).toBe(OWNER);
    expect($("settings").textContent).toContain("Unlocked by its password.");
    $("settings-forget-remembered").click();
    await settle();
    expect($("confirm-dialog").textContent).toContain("Delete the remembered key from this device?");
    await click("confirm-yes");
    expect(callsOf("forget_remembered")).toHaveLength(1);
    expect($("settings-remembered").textContent).toBe("No key is remembered on this device.");
    expect($("status").textContent).toBe("The remembered key was deleted from this device.");
  });
});

describe("remember this key: phones", () => {
  it("uses the biometric prompt and never a password", async () => {
    await boot({ method: "biometric", biometry: "face" }, true);
    privateKey();
    tick("key-remember");
    expect($("key-new-password").closest("[hidden]")).not.toBeNull();
    expect($("key-remember-box").textContent).toContain("fingerprint or Face ID unlocks it");
    await click("key-load");
    expect(callsOf("remember_key")).toEqual([expect.objectContaining({ password: null })]);
    expect(backend.prompts.map((prompt) => prompt.title)).toEqual(["Remember this key on this device"]);
    await signLink();
    type("confirm-word", "AUTHORIZE");
    await click("sign");

    expect($("key-remembered").hidden).toBe(false);
    expect($("key-remembered-password").closest("[hidden]")).not.toBeNull();
    expect($("key-remembered").textContent).toContain("Your fingerprint or Face ID unlocks it");
    await click("key-load");
    expect(store.key?.address).toBe(OWNER);
    expect(callsOf("unlock_remembered").at(-1)).toMatchObject({ password: null, prompt: { title: "Unlock your remembered key", cancel: "Cancel" } });
    expect(backend.prompts).toHaveLength(2);
  });

  it("shows the QR code button next to the plan code", async () => {
    await boot({ method: "biometric", biometry: "face" }, true);
    expect($("plan-scan").hidden).toBe(false);
    expect($("plan-scan").textContent).toBe("Scan QR code");
  });

  it("is not offered without biometrics", async () => {
    await boot({ method: null }, true);
    expect($("key-remember-box").hidden).toBe(true);
    await click("settings-open");
    expect($("settings").textContent).toContain("Set up a fingerprint or Face ID on this device to remember a key.");
  });

  it("asks again with the key after the remembered one became invalid", async () => {
    await boot({ method: "biometric", biometry: "fingerprint", remembered: { address: OWNER, method: "biometric" } }, true);
    backend.answers.unlock_remembered = () => {
      backend.vault.remembered = null;
      throw { kind: "refused", message: "gone", msg: { code: "vault.invalidated", params: {}, text: "gone" } };
    };
    await click("key-load");
    expect(store.key).toBeNull();
    expect($("status").textContent).toContain("The remembered key is no longer available");
    expect($("key-form").hidden).toBe(false);
  });
});
