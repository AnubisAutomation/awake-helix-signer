// "Remember this key" against the scripted backend: off by default; on
// desktop a new password (or the keystore's own) unlocks it next time; on a
// phone the biometric prompt does, and no password field is shown; a phone
// without biometrics never offers it; Settings forgets it. Plus the idle
// screen and settings sheet that replace the former tabs.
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
  Object.assign(store, { screen: "request", settingsOpen: false, vault: null, notice: null, link: null, key: null, request: initialRequest, grants: initialGrants, logs: { request: [], grants: [] }, status: null, ping: null });
  store.keyForm = { source: "keystore", path: "", json: "", fileName: "", index: "0", remember: false, useRemembered: true };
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

describe("idle screen and settings", () => {
  beforeEach(() => boot());

  it("starts on the idle screen, with no tabs", async () => {
    expect($("idle").hidden).toBe(false);
    expect($("request").hidden).toBe(true);
    expect(document.querySelector('[role="tablist"]')).toBeNull();
    expect($("idle").textContent).toContain("Waiting for a request");
    expect($("site-line").textContent).toContain("https://anubis.sivilization.com");
    // The paste box is a fallback, folded away.
    expect($("paste-input").closest("details")!.open).toBe(false);
    type("paste-input", `anubisauto://sign?plan=${"A".repeat(32)}`);
    await click("paste-open");
    expect(store.request.phase).toBe("ready");
    expect($("idle").hidden).toBe(true);
    expect($("origin").textContent).toContain("anubis.sivilization.com");
    expect($("origin").textContent).toContain("official website");
  });

  it("shows a refused link on the idle screen", async () => {
    await handleUrl("anubisauto://sign?plan=x&api=https://evil.example");
    expect($("idle").hidden).toBe(false);
    expect($("idle-message").textContent).toContain("Refused link");
    expect($("status").hidden).toBe(true); // said once, not twice
  });

  it("keeps language, theme, this computer and the key in Settings", async () => {
    expect($("settings-overlay").hidden).toBe(true);
    await click("settings-open");
    expect($("settings-overlay").hidden).toBe(false);
    expect($("setup-links").textContent).toContain("anubisauto-signer-app-handler.desktop");
    expect($("setup-register").hidden).toBe(false);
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

  it("closing a request goes back to the idle screen", async () => {
    await signLink();
    await click("request-close");
    expect($("idle").hidden).toBe(false);
  });
});

describe("remember this key: desktop", () => {
  beforeEach(() => boot());

  it("is off by default and saves nothing", async () => {
    await signLink();
    privateKey();
    expect($<HTMLInputElement>("key-remember").checked).toBe(false);
    expect($("key-new-password").closest("[hidden]")).not.toBeNull();
    await click("request-load");
    expect(store.request.phase).toBe("verified");
    expect(callsOf("remember_key")).toEqual([]);
  });

  it("asks a new password for a private key, then unlocks with it", async () => {
    await signLink();
    privateKey();
    tick("key-remember");
    expect($("key-new-password").closest("[hidden]")).toBeNull();
    expect($("key-remember-box").textContent).toContain("Recommended only for a dedicated bot wallet.");
    // Too short, then different: refused before anything is loaded; the fields are cleared.
    type("key-new-password", "short");
    type("key-repeat-password", "short");
    await click("request-load");
    expect($("status").textContent).toBe("Refused: Use a password of at least 8 characters.");
    expect(callsOf("load_key")).toEqual([]);
    expect($<HTMLInputElement>("key-private").value).toBe("");
    privateKey();
    type("key-new-password", "correct horse");
    type("key-repeat-password", "correct horsE");
    await click("request-load");
    expect($("status").textContent).toBe("Refused: The two passwords differ.");
    privateKey();
    type("key-new-password", "correct horse");
    type("key-repeat-password", "correct horse");
    await click("request-load");
    expect(store.request.phase).toBe("verified");
    expect(callsOf("remember_key")).toEqual([{ password: "correct horse", prompt: { title: "Remember this key on this device", subtitle: "Anubis Automation Script Signer", cancel: "Cancel" } }]);
    expect($("notice").textContent).toBe(`This key is now remembered on this device (${OWNER}).`);
    for (const id of ["key-new-password", "key-repeat-password", "key-private"]) expect($<HTMLInputElement>(id).value, id).toBe("");

    // Sign: the key is wiped as before; the next request offers the remembered key.
    type("confirm-word", "AUTHORIZE");
    await click("sign");
    expect(store.key).toBeNull();
    await click("done-close");
    await signLink();
    expect($("key-remembered").hidden).toBe(false);
    expect($("key-form").hidden).toBe(true);
    expect($("key-remembered-address").textContent).toBe(OWNER);
    type("key-remembered-password", "wrong password");
    await click("request-load");
    expect(store.request.phase).toBe("ready");
    expect($("status").textContent).toContain("Wrong keystore password");
    type("key-remembered-password", "correct horse");
    await click("request-load");
    expect(store.request.phase).toBe("verified");
    expect(callsOf("unlock_remembered").at(-1)).toMatchObject({ password: "correct horse" });
    expect($<HTMLInputElement>("key-remembered-password").value).toBe("");
  });

  it("saves a keystore as it is: no new password, its own password unlocks it", async () => {
    store.keyForm = { ...store.keyForm, path: "/home/u/UTC--key.json", fileName: "UTC--key.json" };
    await signLink();
    tick("key-remember");
    expect($("key-new-password").closest("[hidden]")).not.toBeNull();
    expect($("key-remember-box").textContent).toContain("next time only its password is asked");
    type("key-password", "keystore pw");
    await click("request-load");
    expect(callsOf("remember_key")).toEqual([expect.objectContaining({ password: null })]);
    expect(backend.rememberedPassword).toBe("keystore pw");
  });

  it("can use another key, and replace the remembered one", async () => {
    backend.vault.remembered = { address: "0x0000000000000000000000000000000000000001", method: "password" };
    await boot(backend.vault);
    await signLink();
    expect($("key-remembered").hidden).toBe(false);
    await click("key-use-another");
    expect($("key-form").hidden).toBe(false);
    expect($("key-use-remembered").hidden).toBe(false);
    expect($("key-remember-box").textContent).toContain("replaces 0x0000000000000000000000000000000000000001");
    await click("key-use-remembered");
    expect($("key-remembered").hidden).toBe(false);
  });

  it("goes on with the request when remembering fails", async () => {
    backend.answers.remember_key = () => {
      throw { kind: "error", message: "Could not save the remembered key: disk full", msg: { code: "vault.saveFailed", params: {}, text: "Could not save the remembered key: disk full" } };
    };
    await signLink();
    privateKey();
    tick("key-remember");
    type("key-new-password", "correct horse");
    type("key-repeat-password", "correct horse");
    await click("request-load");
    expect(store.request.phase).toBe("verified");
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
    await signLink();
    privateKey();
    tick("key-remember");
    expect($("key-new-password").closest("[hidden]")).not.toBeNull();
    expect($("key-remember-box").textContent).toContain("fingerprint or Face ID unlocks it");
    await click("request-load");
    expect(callsOf("remember_key")).toEqual([expect.objectContaining({ password: null })]);
    expect(backend.prompts.map((prompt) => prompt.title)).toEqual(["Remember this key on this device"]);
    type("confirm-word", "AUTHORIZE");
    await click("sign");
    await click("done-close");

    await signLink();
    expect($("key-remembered").hidden).toBe(false);
    expect($("key-remembered-password").closest("[hidden]")).not.toBeNull();
    expect($("key-remembered").textContent).toContain("Your fingerprint or Face ID unlocks it");
    await click("request-load");
    expect(store.request.phase).toBe("verified");
    expect(callsOf("unlock_remembered").at(-1)).toMatchObject({ password: null, prompt: { title: "Unlock your remembered key", cancel: "Cancel" } });
    expect(backend.prompts).toHaveLength(2);
  });

  it("is not offered without biometrics", async () => {
    await boot({ method: null }, true);
    await signLink();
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
    await signLink();
    await click("request-load");
    expect(store.request.phase).toBe("ready");
    expect($("status").textContent).toContain("The remembered key is no longer available");
  });
});
