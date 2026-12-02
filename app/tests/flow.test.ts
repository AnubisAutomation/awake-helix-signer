// The whole page against a scripted backend (the Tauri invoke layer mocked):
// plan code -> verified summary (no key) -> load key -> edit -> apply ->
// authorize, and Grant management -> revoke one, revoke all, cancel; plus
// plan code refusals and the install check. The real backend is covered by the Rust tests and the
// end-to-end test.
import { setTransport } from "../src/api";
import { changed, checkWatch, handleUrl, REFRESH_POLL_MS, start, store } from "../src/app";
import { setLanguage } from "../src/i18n";
import { initialGrants, initialRequest, REFRESH_POLLS } from "../src/machines";
import { Shell } from "../src/views/shell";
import { $, click, FakeBackend, FOREIGN, listing, OWNER, restoreSession, session, settle, type } from "./fixtures";

let backend: FakeBackend;

async function loadPrivateKey(): Promise<void> {
  $<HTMLInputElement>("key-source-privateKey").click();
  type("key-private", "0x" + "11".repeat(32));
  await click("key-load");
}

beforeEach(async () => {
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) {
    this.setAttribute("open", "");
  };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) {
    this.removeAttribute("open");
  };
  setLanguage("en");
  Object.assign(store, { settingsOpen: false, planCode: "", scanning: false, grantsWanted: false, focus: null, statusArea: "app", vault: null, notice: null, link: null, key: null, request: initialRequest, grants: initialGrants, logs: { request: [], grants: [] }, status: null, ping: null, replaceForeign: false, watch: null });
  store.keyForm = { source: "keystore", path: "", json: "", fileName: "", index: "0", remember: false, useRemembered: true };
  backend = new FakeBackend();
  setTransport(backend);
  document.body.replaceChildren(new Shell().root);
  await start();
  await settle();
});

describe("New grant: plan code -> summary -> key -> edit -> authorize", () => {
  it("runs the whole authorization", async () => {
    // The plan code from the website fills the field and is checked at once, without a key.
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    expect($<HTMLInputElement>("plan-code").value).toBe(`anubisauto://sign?plan=${"A".repeat(32)}`);
    expect($("request-heading").textContent).toBe("Authorize a hosted bot");
    expect(store.request.phase).toBe("verified");
    expect(backend.commands()).not.toContain("load_key");
    expect($("summary").textContent).toContain("at most 256 bot operations");
    expect($("request-log").textContent).toContain("Fetching plan");
    // Sign waits for the key.
    expect($("sign-needs-key").hidden).toBe(false);
    type("confirm-word", "AUTHORIZE");
    expect($<HTMLButtonElement>("sign").disabled).toBe(true);

    // Private key: the secret leaves the field as soon as it is used.
    $<HTMLInputElement>("key-source-privateKey").click();
    type("key-private", "0x" + "11".repeat(32));
    await click("key-load");
    expect($<HTMLInputElement>("key-private").value).toBe("");
    expect($("key-address").textContent).toContain(OWNER);
    expect($("sign-needs-key").hidden).toBe(true);
    expect($<HTMLButtonElement>("sign").disabled).toBe(false);

    // Editing disables signing until the website re-planned and it was re-verified.
    type("edit-calls", "200");
    type("edit-call-0", "15");
    type("confirm-word", "AUTHORIZE");
    expect($<HTMLButtonElement>("sign").disabled).toBe(true);
    await click("edit-apply");
    const sent = backend.calls.find(([command]) => command === "customize")![1]!.request as Record<string, unknown>;
    expect(sent).toEqual({
      validUntil: 1794816462,
      remainingCalls: 200,
      rules: [{ index: 0, maxPerCall: "15", maxPerDay: "10" }, { index: 1, maxPerCall: "1", maxPerDay: "24" }],
    });
    expect($("summary").textContent).toContain("at most 200 bot operations");
    type("confirm-word", "AUTHORIZE");
    expect($<HTMLButtonElement>("sign").disabled).toBe(false);

    await click("sign");
    expect(store.request.phase).toBe("done");
    expect($("result").textContent).toContain("block 101");
    expect($("result").textContent).toContain("The website was notified.");
    expect(store.key).toBeNull(); // wiped after signing
    expect(backend.commands()).toEqual(expect.arrayContaining(["open_link", "prepare_request", "load_key", "customize", "sign", "key_status"]));
    // Close: the field empties for the next plan code.
    await click("done-close");
    expect($<HTMLInputElement>("plan-code").value).toBe("");
    expect($("plan-empty").hidden).toBe(false);
  });

  it("names each rule with its contract and keeps a counted rule at one per call", async () => {
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    const names = [...document.querySelectorAll(".rule-name")].map((item) => item.textContent);
    expect(names).toEqual(["1. approve on DAI (DAI)", "2. claim on Burn Fixed (calls)"]);
    expect($<HTMLInputElement>("edit-call-1").readOnly).toBe(true);
    expect($<HTMLInputElement>("edit-call-0").readOnly).toBe(false);
    // The Origin rules of the summary: floors, the activation cap, counted calls, the own recipient.
    const text = $("summary").textContent!;
    for (const fragment of [
      "Moves from: 0xdaFCb6c6B3d2Af124d58c5e05Ce44ABd8C8ff56A (the version 1 Diamond; the grants stored in the account are kept)",
      "move the account from the version 1 to the version 2 Helix Diamond and install the grant",
      "every target is on the pinned HELIX and Origin allow-list",
      "4. participate on New Turbo 2.5x (0x0664F1369209677FEcb279F5EC3Df1E53a22212e)",
      "price floor: at least 10 LGNS per 1 DAI",
      "DAI back: at least 0.9 DAI back per 1 DAI paid",
      "limit: 500 LGNS per call, 500 LGNS per UTC day",
      "activation DAI: at most 50 DAI per call",
      "6. claim on Burn Fixed (0x3f403751975e1EB06d95901f7FF246513444E71F)",
      "limit: at most 24 calls per UTC day",
      "recipient: always your own account (the contract refuses any other)",
    ]) {
      expect(text).toContain(fragment);
    }
    expect(text).not.toContain("1 calls per call");
  });

  it("keeps the plan when the website refuses an edit", async () => {
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    $<HTMLInputElement>("key-source-privateKey").click();
    type("key-private", "0x" + "11".repeat(32));
    await click("key-load");
    type("edit-calls", "9999");
    expect($("edit-error").textContent).toContain("outside the range");
    await click("edit-apply");
    expect(store.request.phase).toBe("verified");
    // The website's message, by its code, in the page's language.
    expect($("edit-error").textContent).toContain("Calls allowed must be between 2 (the operations of one run) and 4,096");
    // The same refused values are not sent again.
    await click("edit-apply");
    expect(backend.commands().filter((command) => command === "customize")).toHaveLength(1);
    // Back to the plan's values: signing is possible again.
    type("edit-calls", "256");
    type("confirm-word", "AUTHORIZE");
    expect($<HTMLButtonElement>("sign").disabled).toBe(false);
  });

  it("refuses a bad key in Key, a wrong confirmation word, and another account's key", async () => {
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    $<HTMLInputElement>("key-source-privateKey").click();
    type("key-private", "0x1234");
    await click("key-load");
    expect($("status").textContent).toContain("Refused: A private key is 64 hexadecimal characters (optionally with 0x).");
    expect($("section-key").contains($("status"))).toBe(true);
    expect(store.request.phase).toBe("verified"); // the plan is not touched
    type("key-private", "0x" + "11".repeat(32));
    // Enter in the secret field loads the key.
    $<HTMLInputElement>("key-private").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    for (let i = 0; i < 5; i++) await settle();
    expect(store.key?.address).toBe(OWNER);
    // A wrong word keeps Sign disabled; Enter says what to type and keeps the text.
    type("confirm-word", "AUTHORIZ");
    expect($<HTMLButtonElement>("sign").disabled).toBe(true);
    $<HTMLInputElement>("confirm-word").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    await settle();
    expect($("status").textContent).toBe("Type AUTHORIZE exactly to sign.");
    expect($("page-request").contains($("status"))).toBe(true);
    expect($<HTMLInputElement>("confirm-word").value).toBe("AUTHORIZ");
    expect(backend.commands()).not.toContain("sign");
    // The Enter that commits an input method's composition never submits.
    type("confirm-word", "ＡＵＴＨＯＲＩＺＥ");
    $<HTMLInputElement>("confirm-word").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", isComposing: true }));
    await settle();
    expect(backend.commands()).not.toContain("sign");
    // Another account's key: said at once, Sign stays disabled.
    store.key = { address: "0x0000000000000000000000000000000000000009", source: "privateKey", derivationPath: null };
    changed();
    type("confirm-word", "AUTHORIZE");
    expect($("sign-wrong-key").hidden).toBe(false);
    expect($("sign-wrong-key").textContent).toContain("0x0000000000000000000000000000000000000009");
    expect($<HTMLButtonElement>("sign").disabled).toBe(true);
    store.key = { address: OWNER, source: "privateKey", derivationPath: null };
    changed();
    // Full-width or lower case: the word counts, and the canonical word is sent.
    type("confirm-word", "ＡＵＴＨＯＲＩＺＥ");
    expect($<HTMLButtonElement>("sign").disabled).toBe(false);
    await click("sign");
    expect(backend.calls.filter(([command]) => command === "sign").at(-1)![1]).toEqual({ word: "AUTHORIZE", replaceForeign: false });
  });

  it("keeps the verified plan when the key is forgotten", async () => {
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    $<HTMLInputElement>("key-source-privateKey").click();
    type("key-private", "0x" + "11".repeat(32));
    await click("key-load");
    const forgetting = click("key-forget");
    await settle();
    await click("confirm-yes");
    await forgetting;
    expect(store.key).toBeNull();
    expect(store.request.phase).toBe("verified");
    expect($("sign-needs-key").hidden).toBe(false);
  });

  it("refuses foreign websites and what is not a plan code, and asks before discarding a verified plan", async () => {
    await handleUrl("anubisauto://sign?plan=xxxxxxxxxxxxxxxxxxxxxxxx&api=https://evil.example");
    expect($("status").textContent).toBe("Plan code refused: This plan code points to https://evil.example, which is not the official Anubis Automation website (https://anubis.sivilization.com). It was refused.");
    await handleUrl("https://anubis.sivilization.com");
    expect($("status").textContent).toBe("This is not a plan code from Anubis Automation.");
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    const opening = handleUrl(`anubisauto://revoke?plan=${"R".repeat(32)}`);
    await settle();
    await click("confirm-no");
    await opening;
    expect(store.request.phase).toBe("verified");
    expect($("request-heading").textContent).toBe("Authorize a hosted bot");
    const again = handleUrl(`anubisauto://revoke?plan=${"R".repeat(32)}`);
    await settle();
    await click("confirm-yes");
    await again;
    expect($("request-heading").textContent).toBe("Revoke a hosted-bot grant");
  });

  it("still opens the awakehelix:// plan codes of the signers before 0.7.0, and refuses look-alikes", async () => {
    await handleUrl(`awakehelix://revoke?plan=${"R".repeat(32)}`);
    expect(backend.calls.filter(([command]) => command === "open_link").at(-1)![1]).toEqual({ url: `awakehelix://revoke?plan=${"R".repeat(32)}` });
    expect($("request-heading").textContent).toBe("Revoke a hosted-bot grant");
    const opened = backend.calls.filter(([command]) => command === "open_link").length;
    for (const url of [`anubisautox://sign?plan=${"A".repeat(32)}`, `awake-helix://sign?plan=${"A".repeat(32)}`]) {
      await handleUrl(url);
      expect($("status").textContent).toBe("This is not a plan code from Anubis Automation.");
    }
    expect(backend.calls.filter(([command]) => command === "open_link").length).toBe(opened);
  });

  it("opens a pasted bare plan code as a sign plan code", async () => {
    expect($<HTMLButtonElement>("plan-open").disabled).toBe(true);
    type("plan-code", "T".repeat(30));
    expect($<HTMLButtonElement>("plan-open").disabled).toBe(false);
    await click("plan-open");
    expect(backend.calls.find(([command]) => command === "open_link")![1]).toEqual({ url: `anubisauto://sign?plan=${"T".repeat(30)}` });
    expect(store.request.phase).toBe("verified");
  });

  it("shows the scan button only on phones", () => {
    expect($("plan-scan").hidden).toBe(true);
  });
});

describe("Grant management", () => {
  it("signs in, lists, revokes one after REVOKE, then revokes all", async () => {
    // Disabled until the key is loaded.
    expect($<HTMLButtonElement>("grants-load").disabled).toBe(true);
    expect($("grants-needs-key").hidden).toBe(false);
    await loadPrivateKey();
    expect($<HTMLButtonElement>("grants-load").disabled).toBe(false);
    expect($("grants-needs-key").hidden).toBe(true);
    await click("grants-load");
    expect(document.querySelectorAll('[data-testid="grant-row"]')).toHaveLength(3);
    expect($("status").textContent).toContain("3 grant(s) on");
    expect($<HTMLButtonElement>("grants-revoke-selected").disabled).toBe(true);

    $<HTMLInputElement>("grant-select-0xa1").click();
    await settle();
    expect($<HTMLButtonElement>("grants-revoke-selected").disabled).toBe(false);
    await click("grants-revoke-selected");
    expect($("grants-log").textContent).toContain("Grant ID: 0xa1 (policy grant)");
    // Confirm is enabled once the word is REVOKE (full-width / lower case count).
    expect($<HTMLButtonElement>("grants-confirm").disabled).toBe(true);
    type("grants-word", "revok");
    expect($<HTMLButtonElement>("grants-confirm").disabled).toBe(true);
    $<HTMLInputElement>("grants-word").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    await settle();
    expect($("status").textContent).toBe("Type REVOKE exactly to sign.");
    expect($<HTMLInputElement>("grants-word").value).toBe("revok");
    type("grants-word", "ｒｅｖｏｋｅ");
    expect($<HTMLButtonElement>("grants-confirm").disabled).toBe(false);
    await click("grants-confirm");
    expect($("status").textContent).toBe("Revoked 1 of 1 grant(s).");
    expect(document.querySelector('[data-grant="0xa1"]')!.className).toContain("status-revoked");

    await click("grants-revoke-all");
    expect(backend.calls.filter(([command]) => command === "grants_prepare").at(-1)![1]).toEqual({ grantIds: null });
    await click("grants-cancel");
    expect($("status").textContent).toBe("Cancelled; nothing was signed.");
    await click("grants-revoke-all");
    type("grants-word", "REVOKE");
    await click("grants-confirm");
    expect($("status").textContent).toBe("Revoked 1 of 1 grant(s).");
    expect($<HTMLButtonElement>("grants-revoke-all").disabled).toBe(true);
  });

  it("labels every status, explains it, and offers Revoke only where revocable", async () => {
    const base = listing().rows[0];
    const rows = [
      { ...base, grantId: "0xd1", status: "inactive", revocable: true, active: true, delegation: "none" },
      { ...base, grantId: "0xd2", status: "inactive", revocable: false, active: false, delegation: "other", notRevocableReason: "otherDelegation" },
      { ...base, grantId: "0xd3", status: "unavailable", revocable: false, active: false, remainingCalls: null },
      { ...base, grantId: "0xd4", status: "missing", revocable: false, active: false, remainingCalls: null },
      { ...base, grantId: "0xd5", status: "frozen_by_dao", revocable: false, active: false },
    ];
    backend.answers.grants_load = () => ({ ...listing(), rows });
    await loadPrivateKey();
    await click("grants-load");
    const statusOf = (id: string) => document.querySelector(`[data-grant="${id}"] .pill`)!.textContent;
    expect([statusOf("0xd1"), statusOf("0xd2"), statusOf("0xd3"), statusOf("0xd4")]).toEqual(["inactive", "inactive", "temporarily unreadable", "not installed"]);
    // An unknown (newer) status gets a neutral label and style; the list still renders.
    expect(statusOf("0xd5")).toBe("other status (frozen by dao)");
    expect(document.querySelector('[data-grant="0xd5"]')!.className).toContain("status-other");
    const notes = $("grants-notes").textContent!;
    expect(notes).toContain("it becomes active again if the account re-delegates");
    expect(notes).toContain("never overwrites someone else's delegation");
    expect(notes).toContain("Press Refresh to try again");
    expect(notes).toContain("never installed on chain");
    for (const id of ["0xd2", "0xd3", "0xd4", "0xd5"]) {
      $<HTMLInputElement>(`grant-select-${id}`).click();
      await settle();
      expect($<HTMLButtonElement>("grants-revoke-selected").disabled, id).toBe(true);
    }
    $<HTMLInputElement>("grant-select-0xd1").click();
    await settle();
    expect($<HTMLButtonElement>("grants-revoke-selected").disabled).toBe(false);
    expect($<HTMLButtonElement>("grants-revoke-all").disabled).toBe(false);
    // The retry hint points at the refresh button, which reloads the list.
    expect($("grants-refresh").textContent).toBe("Refresh");
    backend.answers.grants_load = () => listing();
    await click("grants-refresh");
    expect(document.querySelectorAll('[data-testid="grant-row"]')).toHaveLength(3);
    expect($("grants-notes").hidden).toBe(true);
  });

  it("shows the website's cached list and reads it again while the website refreshes it", async () => {
    await loadPrivateKey();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const flush = async () => {
        for (let i = 0; i < 10; i++) await vi.advanceTimersByTimeAsync(0);
      };
      let reads = 0;
      let fresh = 3;
      backend.answers.grants_load = () => {
        reads += 1;
        return { ...listing(), refreshing: reads < fresh };
      };
      $("grants-load").click();
      await flush();
      expect(reads).toBe(1);
      // The cached list is shown at once, with a note.
      expect(document.querySelectorAll('[data-testid="grant-row"]')).toHaveLength(3);
      expect($("grants-scan").textContent).toContain("Updating the statuses from the chain");
      await vi.advanceTimersByTimeAsync(REFRESH_POLL_MS - 100);
      expect(reads).toBe(1);
      await vi.advanceTimersByTimeAsync(100);
      await flush();
      expect(reads).toBe(2);
      await vi.advanceTimersByTimeAsync(REFRESH_POLL_MS);
      await flush();
      expect(reads).toBe(3);
      expect($("grants-scan").textContent).not.toContain("Updating");
      await vi.advanceTimersByTimeAsync(REFRESH_POLL_MS * 5);
      expect(reads).toBe(3);

      // Still cached after every read: at most REFRESH_POLLS more, the list stays.
      reads = 0;
      fresh = Infinity;
      $("grants-refresh").click();
      await flush();
      await vi.advanceTimersByTimeAsync(REFRESH_POLL_MS * (REFRESH_POLLS + 5));
      await flush();
      expect(reads).toBe(1 + REFRESH_POLLS);
      expect(document.querySelectorAll('[data-testid="grant-row"]')).toHaveLength(3);
      expect($("grants-scan").textContent).toContain("Updating the statuses from the chain");
      expect(backend.commands().filter((command) => command === "grants_load")).toHaveLength(3 + 1 + REFRESH_POLLS);
    } finally {
      vi.useRealTimers();
    }
  });

  it("translates the new statuses in every language", async () => {
    const { LANGUAGES, setLanguage } = await import("../src/i18n");
    const { statusText } = await import("../src/views/grants");
    const seen = new Set<string>();
    for (const language of LANGUAGES) {
      setLanguage(language);
      const labels = ["inactive", "missing", "unavailable"].map(statusText);
      labels.forEach((label) => expect(label.trim(), language).not.toBe(""));
      seen.add(labels.join("|"));
      expect(statusText("brand_new"), language).toContain("brand new");
      expect(statusText("<img src=x>"), language).not.toContain("<");
    }
    expect(seen.size).toBe(LANGUAGES.length);
    setLanguage("en");
  });

  it("switches language everywhere", async () => {
    $<HTMLSelectElement>("language").value = "ja";
    $<HTMLSelectElement>("language").dispatchEvent(new Event("change"));
    expect($("grants-heading").textContent).toBe("権限の管理");
    expect($("grants-load").textContent).toBe("権限を読み込む");
  });

  it("opens from the website's grant-management plan code, and loads once the key is loaded", async () => {
    await handleUrl("anubisauto://grants");
    expect(store.focus?.area).toBe("grants");
    expect($("status").textContent).toBe("Load your key in Key above to manage its grants.");
    expect(backend.commands()).not.toContain("grants_load");
    await loadPrivateKey();
    expect(backend.commands()).toContain("grants_load");
    expect(document.querySelectorAll('[data-testid="grant-row"]')).toHaveLength(3);
    // With the key already loaded, the next one loads the list at once.
    await handleUrl("anubisauto://grants");
    expect(backend.commands().filter((command) => command === "grants_load")).toHaveLength(2);
  });

  it("keeps an open plan while grants are managed", async () => {
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    await loadPrivateKey();
    await handleUrl("anubisauto://grants");
    expect(store.request.phase).toBe("verified");
    expect($("request-heading").textContent).toBe("Authorize a hosted bot");
  });
});

describe("install check", () => {
  it("answers a ping link in an overlay", async () => {
    await handleUrl(`anubisauto://ping?token=${"P".repeat(32)}`);
    expect($("ping-text").textContent).toContain("installed and connected");
    await click("ping-close");
    expect($("ping").hidden).toBe(true);
  });
});

describe("Another platform's connection and restore", () => {
  async function loadKey(): Promise<void> {
    $<HTMLInputElement>("key-source-privateKey").click();
    type("key-private", "0x" + "11".repeat(32));
    await click("key-load");
  }

  it("authorizes over another platform's connection only after the box is ticked", async () => {
    backend.answers.prepare_request = () => ({ ...session(256), foreignDelegation: FOREIGN, summaryData: { ...session(256).summaryData, grant: { ...session(256).summaryData.grant!, replaces: FOREIGN } } });
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    await loadKey();
    // The plain warning, with the platform's short address, and the box unticked.
    expect($("foreign").hidden).toBe(false);
    expect($("foreign").textContent).toContain("This wallet is being used by another platform");
    expect($("foreign-body").textContent).toContain("0xd313…852a");
    expect($("foreign-body").textContent).toContain("gas-free swaps");
    expect($<HTMLInputElement>("foreign-confirm").checked).toBe(false);
    expect($("summary").textContent).toContain(`Replaces: ${FOREIGN}`);
    type("confirm-word", "AUTHORIZE");
    expect($<HTMLButtonElement>("sign").disabled).toBe(true);
    // Enter in the word field: refused with what is missing, nothing is signed.
    $<HTMLInputElement>("confirm-word").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    await settle();
    expect(backend.commands()).not.toContain("sign");
    expect($("status").textContent).toBe("Tick the box about the other platform first.");
    // Ticked: the typed word is still needed, and the backend is told.
    $<HTMLInputElement>("foreign-confirm").click();
    expect(store.replaceForeign).toBe(true);
    type("confirm-word", "AUTHORIZ");
    expect($<HTMLButtonElement>("sign").disabled).toBe(true);
    type("confirm-word", "AUTHORIZE");
    expect($<HTMLButtonElement>("sign").disabled).toBe(false);
    await click("sign");
    expect(backend.calls.filter(([command]) => command === "sign").at(-1)![1]).toEqual({ word: "AUTHORIZE", replaceForeign: true });
    expect(store.request.phase).toBe("done");
    // The wallet is checked from now on; a desktop never asks to notify.
    expect(store.watch?.entries.map((entry) => entry.address)).toEqual([OWNER]);
    expect(backend.permissionAsked).toBe(0);
  });

  it("asks again for each plan, and never shows the box without another platform", async () => {
    backend.answers.prepare_request = () => ({ ...session(256), foreignDelegation: FOREIGN });
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    $<HTMLInputElement>("foreign-confirm").click();
    expect(store.replaceForeign).toBe(true);
    const next = handleUrl(`anubisauto://sign?plan=${"B".repeat(32)}`);
    await settle();
    await click("confirm-yes");
    await next;
    expect(store.request.phase).toBe("verified");
    expect(store.replaceForeign).toBe(false);
    expect($<HTMLInputElement>("foreign-confirm").checked).toBe(false);
    backend.answers.prepare_request = () => session(256);
    const plain = handleUrl(`anubisauto://sign?plan=${"C".repeat(32)}`);
    await settle();
    await click("confirm-yes");
    await plain;
    expect($("foreign").hidden).toBe(true);
  });

  it("restores a wallet another platform took: RESTORE, the box, then done", async () => {
    backend.word = "RESTORE";
    backend.answers.prepare_request = () => restoreSession("other", FOREIGN);
    await handleUrl(`anubisauto://restore?plan=${"R".repeat(32)}`);
    expect($("request-heading").textContent).toBe("Restore Anubis Automation's connection");
    expect($("request-lead").hidden).toBe(false);
    expect($("request-lead").textContent).toContain("Another platform changed this wallet's connection, so your bots stopped.");
    expect($("plain-summary").textContent).toContain("No funds move");
    expect($("summary").textContent).toContain("Call: none (no data): only the delegation changes");
    expect($("summary").textContent).toContain(`Replaces: ${FOREIGN}`);
    expect($("sign-needs-key").hidden).toBe(false);
    await loadKey();
    expect($("confirm-word").closest("label")!.textContent).toContain("Type RESTORE to sign");
    type("confirm-word", "RESTORE");
    expect($<HTMLButtonElement>("sign").disabled).toBe(true);
    $<HTMLInputElement>("foreign-confirm").click();
    expect($<HTMLButtonElement>("sign").disabled).toBe(false);
    await click("sign");
    expect(backend.calls.filter(([command]) => command === "sign").at(-1)![1]).toEqual({ word: "RESTORE", replaceForeign: true });
    expect($("done-restored").hidden).toBe(false);
    expect($("done-restored").textContent).toContain("connected to Anubis Automation again");
  });

  it("restores a wallet without a connection with RESTORE alone", async () => {
    backend.word = "RESTORE";
    backend.answers.prepare_request = () => restoreSession("plain");
    await handleUrl(`anubisauto://restore?plan=${"R".repeat(32)}`);
    expect($("foreign").hidden).toBe(true);
    await loadKey();
    type("confirm-word", "restore");
    expect($<HTMLButtonElement>("sign").disabled).toBe(false);
    await click("sign");
    expect(backend.calls.filter(([command]) => command === "sign").at(-1)![1]).toEqual({ word: "RESTORE", replaceForeign: false });
  });

  it("has nothing to sign when the wallet is already connected", async () => {
    backend.answers.prepare_request = () => restoreSession("v2", "0xa37ebf54868c76b52a35741859d9835609d48695");
    await handleUrl(`anubisauto://restore?plan=${"R".repeat(32)}`);
    expect($("nothing-to-sign").hidden).toBe(false);
    expect($("nothing-to-sign").textContent).toBe("This wallet is already connected to Anubis Automation. There is nothing to sign.");
    expect($("request-lead").hidden).toBe(true);
    expect($("confirm-word").closest("[hidden]")).not.toBeNull();
    expect($("status").textContent).toBe("This wallet is already connected to Anubis Automation. There is nothing to sign.");
  });

  it("asks a phone once whether it may notify, after the first authorization", async () => {
    store.info = { ...store.info!, mobile: true };
    try {
      localStorage.removeItem("anubisauto-signer.notify-asked");
    } catch {
      // No storage: asked every time, still after signing.
    }
    expect(backend.permissionAsked).toBe(0);
    for (const letter of ["A", "B"]) {
      await handleUrl(`anubisauto://sign?plan=${letter.repeat(32)}`);
      await loadKey();
      type("confirm-word", "AUTHORIZE");
      await click("sign");
      expect(store.request.phase).toBe("done");
    }
    expect(backend.permissionAsked).toBe(1);
  });
});

describe("Checked wallets", () => {
  it("shows a notice for a wallet another platform took, opens the website, stops checking it", async () => {
    expect(backend.commands()).toEqual(expect.arrayContaining(["watch_texts", "watch_check"]));
    expect(backend.calls.filter(([command]) => command === "watch_texts").at(-1)![1]).toEqual({
      title: "Anubis Automation stopped",
      body: "Another platform changed the connection of wallet {address}. Tap here to reconnect it.",
    });
    expect($("watch-notices").hidden).toBe(true);
    backend.watch.entries = [{ address: OWNER, state: "lost", target: FOREIGN, checked: 2 }];
    await checkWatch(true);
    expect($("watch-notices").hidden).toBe(false);
    expect($("watch-notice").textContent).toContain("Anubis Automation stopped");
    expect($("watch-notice").textContent).toContain("Another platform changed the connection of wallet 0x814C…3bDF, so its bots stopped.");
    // Throttled: focusing again right away reads nothing.
    const checks = backend.commands().filter((command) => command === "watch_check").length;
    window.dispatchEvent(new Event("focus"));
    await settle();
    expect(backend.commands().filter((command) => command === "watch_check").length).toBe(checks);
    await click("watch-open-site");
    expect(backend.commands()).toContain("open_dashboard");
    // The language follows (and so do the notification texts).
    setLanguage("zh-Hant");
    await settle();
    expect($("watch-notice").textContent).toContain("錢包 0x814C…3bDF 的連結被其他平台改走了");
    expect(backend.calls.filter(([command]) => command === "watch_texts").at(-1)![1]).toEqual({
      title: "Anubis Automation 已停止",
      body: "錢包 {address} 的連結被其他平台改走了，點這裡重新連結",
    });
    setLanguage("en");
    const stopping = click("watch-stop");
    await settle();
    await click("confirm-yes");
    await stopping;
    expect(backend.calls.filter(([command]) => command === "watch_remove").at(-1)![1]).toEqual({ address: OWNER });
    expect($("watch-notices").hidden).toBe(true);
  });

  it("lists the checked wallets in Settings with the background switch", async () => {
    await click("settings-open");
    expect($("settings-watch-empty").hidden).toBe(false);
    expect($<HTMLInputElement>("settings-watch-toggle").disabled).toBe(true);
    expect($("settings-watch-help").textContent).toContain("This computer checks whenever you open this app");
    backend.watch.entries = [
      { address: OWNER, state: "ours", target: "", checked: 1 },
      { address: "0x0000000000000000000000000000000000000009", state: "lost", target: FOREIGN, checked: 1 },
    ];
    await click("settings-done");
    await click("settings-open");
    expect(document.querySelectorAll('[data-testid="settings-watch-entry"]').length).toBe(2);
    expect($("settings-watch-list").textContent).toContain("connected");
    expect($("settings-watch-list").textContent).toContain("changed by another platform");
    const toggle = $<HTMLInputElement>("settings-watch-toggle");
    expect(toggle.disabled).toBe(false);
    expect(toggle.checked).toBe(true);
    toggle.click();
    await settle();
    expect(backend.calls.filter(([command]) => command === "watch_set_enabled").at(-1)![1]).toEqual({ enabled: false });
    // Switched off: no notice even for a lost wallet.
    expect($("watch-notices").hidden).toBe(true);
    expect($("settings-watch-toggle").getAttribute("data-testid")).toBe("settings-watch-toggle");
  });
});
