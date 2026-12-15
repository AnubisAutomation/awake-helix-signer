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
import { $, bundleSession, click, FakeBackend, FOREIGN, listing, m, OWNER, restoreSession, session, settle, site, sliderSession, topUpSession, topUpStatus, type } from "./fixtures";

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
  store.keyForm = { source: "keystore", path: "", json: "", fileName: "", remember: false, useRemembered: true };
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

  it("while signing, says to wait instead of 'load the key', and after it that the key was wiped", async () => {
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    await loadPrivateKey();
    type("confirm-word", "AUTHORIZE");
    let answer: (() => void) | null = null;
    const quick = backend.answers.sign;
    backend.answers.sign = (args) => new Promise((done) => { answer = () => done(quick(args)); });
    $<HTMLButtonElement>("sign").click();
    await settle(); await settle();
    expect(store.request.phase).toBe("signing");
    // The key is in use (and wiped afterwards): no "load the key" anywhere, the grants wait.
    expect($("sign-needs-key").hidden).toBe(true);
    expect($("grants-needs-key").hidden).toBe(true);
    expect($("grants-wait-signing").hidden).toBe(false);
    expect($("grants-wait-signing").textContent).toBe("A request above is being signed; load the grants once it is done.");
    expect($<HTMLButtonElement>("grants-load").disabled).toBe(true);
    backend.answers.sign = quick;
    answer!();
    await settle(); await settle();
    expect(store.request.phase).toBe("done");
    expect($("grants-wait-signing").hidden).toBe(true);
    expect($("grants-needs-key").hidden).toBe(false);
    expect($("grants-needs-key").textContent).toBe("The signing is done and the key was wiped from memory; load it again above to manage grants.");
    await click("done-close");
    expect($("grants-needs-key").textContent).toBe("Load your key in Key above to manage its grants.");
  });

  it("spins while signing and can be cancelled, so a stuck signing never locks the app", async () => {
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    await loadPrivateKey();
    type("confirm-word", "AUTHORIZE");
    expect($("sign-cancel").hidden).toBe(true);
    let fail: ((error: unknown) => void) | null = null;
    backend.answers.sign = () => new Promise((_, reject) => { fail = reject; });
    backend.answers.cancel_sign = () => true;
    $<HTMLButtonElement>("sign").click();
    await settle(); await settle();
    expect(store.request.phase).toBe("signing");
    // A spinner in the busy button; Cancel below it.
    expect($("sign").querySelector(".spinner")).not.toBeNull();
    expect($("sign").getAttribute("aria-busy")).toBe("true");
    expect($("sign").textContent).toBe("Signing and broadcasting…");
    expect($("sign-cancel").hidden).toBe(false);
    expect($<HTMLButtonElement>("sign-cancel").disabled).toBe(false);
    expect($("sign-cancel-note").hidden).toBe(true);
    await click("sign-cancel");
    expect(backend.commands()).toContain("cancel_sign");
    expect($("sign-cancel").textContent).toBe("Cancelling…");
    expect($<HTMLButtonElement>("sign-cancel").disabled).toBe(true);
    expect($("sign-cancel-note").hidden).toBe(false);
    expect($("sign-cancel-note").textContent).toContain("A transaction not yet sent is not sent; one already sent may still be confirmed.");
    // The core stops at its next step: before the broadcast nothing was sent.
    fail!({ kind: "cancelled", message: "Cancelled: no transaction was sent.", msg: m("flow.cancelled", "Cancelled: no transaction was sent.") });
    await settle(); await settle();
    expect(store.request.phase).toBe("ready");
    expect($("status").textContent).toContain("Cancelled: no transaction was sent.");
    expect($("sign-cancel").hidden).toBe(true);
    expect($("sign").querySelector(".spinner")).toBeNull();
    expect(store.signCancelling).toBe(false);
  });

  it("shows the auto top-up section while it is on, and signs the owner's own change", async () => {
    expect($("page-topup").hidden).toBe(true);
    backend.answers.top_up_status = () => topUpStatus();
    await loadPrivateKey();
    await settle(); await settle();
    expect($("page-topup").hidden).toBe(false);
    expect($("topup-heading").textContent).toBe("Auto top-up");
    // The total as what remains; each limit with what its window already used.
    expect($<HTMLInputElement>("topup-remaining").value).toBe("50");
    expect($<HTMLInputElement>("topup-weeklyCap").value).toBe("60");
    expect($<HTMLInputElement>("topup-dailyCap").value).toBe("40");
    expect($("topup-used-week").textContent).toBe("topped up in the last 168 hours: 40 DAI");
    expect($("topup-used-day").textContent).toBe("topped up in the last 24 hours: 20 DAI");
    // The owner's threshold, without the platform's held fees.
    expect($<HTMLInputElement>("topup-threshold").value).toBe("10");
    expect($<HTMLInputElement>("topup-amount").value).toBe("20");
    expect($("topup-rule").textContent).toBe("When the gas wallet has less than  DAI, top up  DAI");
    expect($("topup-fee-note").textContent).toContain("up to 50 DAI of platform fees held in the gas wallet, so it checks for less than 60 DAI");
    expect($<HTMLButtonElement>("topup-apply").disabled).toBe(true);
    expect($("topup-raise").hidden).toBe(true);
    // Raising the total warns; the change is checked and shown above to sign.
    type("topup-remaining", "300");
    expect($("topup-raise").hidden).toBe(false);
    expect($<HTMLButtonElement>("topup-apply").disabled).toBe(false);
    await click("topup-apply");
    const wei = (dai: number) => (BigInt(dai) * 10n ** 18n).toString();
    expect(backend.calls.filter(([command]) => command === "top_up_edit").at(-1)![1]).toEqual({
      edit: { remaining: wei(300), weeklyCap: wei(60), dailyCap: wei(40), threshold: wei(10), amount: wei(20) },
    });
    expect(store.request.phase).toBe("verified");
    expect($("request-heading").textContent).toBe("Auto top-up of the gas wallet");
    expect($("status").textContent).toContain("Check the change above and sign it.");
    backend.word = "AUTHORIZE";
    type("confirm-word", "AUTHORIZE");
    const reads = backend.calls.filter(([command]) => command === "top_up_status").length;
    await click("sign");
    await settle(); await settle();
    expect(store.request.phase).toBe("done");
    expect(backend.calls.filter(([command]) => command === "top_up_status").length).toBeGreaterThan(reads);
  });

  it("refuses amounts that are not DAI before asking the chain", async () => {
    backend.answers.top_up_status = () => topUpStatus();
    await loadPrivateKey();
    await settle(); await settle();
    type("topup-dailyCap", "4O");
    await click("topup-apply");
    expect(backend.commands()).not.toContain("top_up_edit");
    expect($("status").textContent).toContain("Enter amounts in DAI (at most 18 decimals).");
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
    expect(backend.calls.filter(([command]) => command === "sign").at(-1)![1]).toEqual({ word: "AUTHORIZE", replaceForeign: false, biometric: false, language: "en" });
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
    expect($("foreign").textContent).toContain("This account is being used by another platform");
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
    expect(backend.calls.filter(([command]) => command === "sign").at(-1)![1]).toEqual({ word: "AUTHORIZE", replaceForeign: true, biometric: false, language: "en" });
    expect(store.request.phase).toBe("done");
    // The account is checked from now on; a desktop never asks to notify.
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

  it("restores an account another platform took: RESTORE, the box, then done", async () => {
    backend.word = "RESTORE";
    backend.answers.prepare_request = () => restoreSession("other", FOREIGN);
    await handleUrl(`anubisauto://restore?plan=${"R".repeat(32)}`);
    expect($("request-heading").textContent).toBe("Restore Anubis Automation's connection");
    expect($("request-lead").hidden).toBe(false);
    expect($("request-lead").textContent).toContain("Another platform changed this account's connection, so your bots stopped.");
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
    expect(backend.calls.filter(([command]) => command === "sign").at(-1)![1]).toEqual({ word: "RESTORE", replaceForeign: true, biometric: false, language: "en" });
    expect($("done-restored").hidden).toBe(false);
    expect($("done-restored").textContent).toContain("connected to Anubis Automation again");
  });

  it("shows an auto top-up with its worst case, signs it with AUTHORIZE and turns it off with REVOKE", async () => {
    backend.word = "AUTHORIZE";
    backend.answers.prepare_request = () => topUpSession("enable");
    await handleUrl(`anubisauto://sign?plan=${"T".repeat(32)}`);
    expect($("request-heading").textContent).toBe("Auto top-up of the gas wallet");
    const summary = $("summary").textContent!;
    for (const text of [
      "Contract: 0xbeFCfE1fC63A53C473C21Af4B8F3C7AEaAe4D14e (auto top-up, pinned, code hash verified)",
      "Recipient: 0x9C7d5D3F42c1E5ba1A8f2e1c7c0D6e3B5A4f2E10 (your gas wallet, attested by the platform key)",
      "Top-up: 20 DAI from this account when the gas wallet holds less than 60 DAI",
      "Daily limit: 40 DAI in any 24 hours (topped up in the last 24 hours: 0 DAI)",
      "Weekly limit: 60 DAI in any 168 hours (topped up in the last 168 hours: 0 DAI)",
      "Total left: 200 DAI more at most (0 DAI already sent)",
      "Worst case: even if the website were hacked, at most 40 DAI a day, 60 DAI a week and 200 DAI in all leave this account",
    ]) {
      expect(summary).toContain(text);
    }
    expect(summary).not.toContain("raises the daily or weekly limit");
    expect($("plain-summary").textContent).toContain("20 DAI, when the gas wallet holds less than 60 DAI");
    expect($("plain-summary").textContent).toContain("200 DAI more at most (0 DAI already sent)");
    await loadKey();
    expect($("confirm-word").closest("label")!.textContent).toContain("Type AUTHORIZE to sign");
    type("confirm-word", "AUTHORIZE");
    await click("sign");
    expect(backend.calls.filter(([command]) => command === "sign").at(-1)![1]).toEqual({ word: "AUTHORIZE", replaceForeign: false, biometric: false, language: "en" });
    await click("done-close");

    // A website change that raises a limit is flagged, with what each window already used.
    backend.answers.prepare_request = () => topUpSession("update", "150000000000000000000", true);
    await handleUrl(`anubisauto://sign?plan=${"V".repeat(32)}`);
    expect($("summary").textContent).toContain("The website raises the daily or weekly limit: check the numbers before signing.");
    expect($("summary").textContent).toContain("Weekly limit: 100 DAI in any 168 hours (topped up in the last 168 hours: 40 DAI)");
    expect($("summary").textContent).toContain("Total left: 50 DAI more at most (150 DAI already sent)");
    expect($("plain-warnings").textContent).toContain("The website raises the daily or weekly limit");
    await click("request-close");

    backend.word = "REVOKE";
    backend.answers.prepare_request = () => topUpSession("off", "40000000000000000000");
    await handleUrl(`anubisauto://sign?plan=${"U".repeat(32)}`);
    expect($("summary").textContent).toContain("Turns off: no more top-ups; the 40 DAI already sent stay counted in the total.");
    await loadKey();
    expect($("confirm-word").closest("label")!.textContent).toContain("Type REVOKE to sign");
  });

  it("restores an account without a connection with RESTORE alone", async () => {
    backend.word = "RESTORE";
    backend.answers.prepare_request = () => restoreSession("plain");
    await handleUrl(`anubisauto://restore?plan=${"R".repeat(32)}`);
    expect($("foreign").hidden).toBe(true);
    await loadKey();
    type("confirm-word", "restore");
    expect($<HTMLButtonElement>("sign").disabled).toBe(false);
    await click("sign");
    expect(backend.calls.filter(([command]) => command === "sign").at(-1)![1]).toEqual({ word: "RESTORE", replaceForeign: false, biometric: false, language: "en" });
  });

  it("has nothing to sign when the account is already connected", async () => {
    backend.answers.prepare_request = () => restoreSession("v2", "0xa37ebf54868c76b52a35741859d9835609d48695");
    await handleUrl(`anubisauto://restore?plan=${"R".repeat(32)}`);
    expect($("nothing-to-sign").hidden).toBe(false);
    expect($("nothing-to-sign").textContent).toBe("This account is already connected to Anubis Automation. There is nothing to sign.");
    expect($("request-lead").hidden).toBe(true);
    expect($("confirm-word").closest("[hidden]")).not.toBeNull();
    expect($("status").textContent).toBe("This account is already connected to Anubis Automation. There is nothing to sign.");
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

describe("Biometrics instead of the typed word (phones)", () => {
  async function loadKey(): Promise<void> {
    $<HTMLInputElement>("key-source-privateKey").click();
    type("key-private", "0x" + "11".repeat(32));
    await click("key-load");
  }

  async function phone(biometry: string): Promise<void> {
    store.info = { ...store.info!, mobile: true };
    backend.vault = { method: "biometric", biometry, remembered: null };
    store.vault = { ...backend.vault };
    try {
      localStorage.setItem("anubisauto-signer.notify-asked", "1");
    } catch {
      // No storage.
    }
  }

  it("signs a plan after the system prompt, and keeps the plan when it is cancelled", async () => {
    await phone("face");
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    await loadKey();
    const button = $<HTMLButtonElement>("sign-biometric");
    expect(button.hidden).toBe(false);
    expect(button.textContent).toBe("Sign and broadcast with Face ID");
    expect(button.disabled).toBe(false);
    expect(document.body.textContent).toContain("Or type AUTHORIZE to sign");
    // Cancelled: nothing signed, the plan stays.
    backend.bioNext = { kind: "cancelled", message: "Cancelled; nothing was signed.", msg: { code: "vault.confirmCancelled", text: "Cancelled; nothing was signed.", params: {} } } as never;
    await click("sign-biometric");
    expect(backend.calls.some(([command]) => command === "sign")).toBe(false);
    expect(store.request.phase).toBe("verified");
    expect(document.body.textContent).toContain("Cancelled; nothing was signed.");
    // Confirmed: signed without the word.
    await click("sign-biometric");
    expect(backend.prompts.at(-1)!.title).toBe("Confirm signing and broadcasting (AUTHORIZE)");
    expect(backend.calls.filter(([command]) => command === "sign").at(-1)![1]).toEqual({ word: "AUTHORIZE", replaceForeign: false, biometric: true, language: "en" });
    expect(store.request.phase).toBe("done");
  });

  it("still signs with the typed word, and names a fingerprint", async () => {
    await phone("fingerprint");
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    await loadKey();
    expect($("sign-biometric").textContent).toBe("Sign and broadcast with your fingerprint");
    type("confirm-word", "AUTHORIZE");
    await click("sign");
    expect(backend.calls.filter(([command]) => command === "sign").at(-1)![1]).toEqual({ word: "AUTHORIZE", replaceForeign: false, biometric: false, language: "en" });
    expect(store.request.phase).toBe("done");
  });

  it("revokes grants after the system prompt", async () => {
    await phone("");
    await loadPrivateKey();
    await click("grants-load");
    await settle();
    await click("grants-revoke-all");
    await settle();
    expect($("grants-biometric").hidden).toBe(false);
    expect($("grants-biometric").textContent).toBe("Sign and broadcast with fingerprint or Face ID");
    await click("grants-biometric");
    await settle();
    expect(backend.calls.filter(([command]) => command === "grants_confirm").at(-1)![1]).toEqual({ word: "REVOKE", biometric: true });
    expect(backend.pending).toEqual([]);
  });

  it("shows no biometric button on a desktop or a phone without biometrics", async () => {
    await handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    await loadKey();
    expect($("sign-biometric").hidden).toBe(true);
    store.info = { ...store.info!, mobile: true };
    store.vault = { method: null, biometry: "", remembered: null };
    changed();
    expect($("sign-biometric").hidden).toBe(true);
    expect(document.body.textContent).toContain("Type AUTHORIZE to sign");
  });
});

describe("Checked accounts", () => {
  it("tells each auto top-up the check read on chain once, until closed", async () => {
    backend.answers.watch_check = () => ({ ...structuredClone(backend.watch), topUps: [{ address: OWNER, amount: "20000000000000000000" }] });
    await checkWatch(true);
    expect($("topup-notice").textContent).toContain("Auto top-up: 20 DAI moved from 0x814C…3bDF to its gas wallet.");
    // The next check saw nothing new: the notice stays until closed.
    backend.answers.watch_check = () => structuredClone(backend.watch);
    await checkWatch(true);
    expect(document.querySelectorAll('[data-testid="topup-notice"]')).toHaveLength(1);
    await click("topup-notice-close");
    expect(document.querySelectorAll('[data-testid="topup-notice"]')).toHaveLength(0);
  });

  it("shows a notice for an account another platform took, opens the website, stops checking it", async () => {
    expect(backend.commands()).toEqual(expect.arrayContaining(["watch_texts", "watch_check"]));
    expect(backend.calls.filter(([command]) => command === "watch_texts").at(-1)![1]).toEqual({
      title: "Anubis Automation stopped",
      body: "Another platform changed the connection of account {address}. Tap here to reconnect it.",
      topUpTitle: "Auto top-up sent",
      topUpBody: "{amount} DAI moved from account {address} to its gas wallet.",
    });
    expect($("watch-notices").hidden).toBe(true);
    backend.watch.entries = [{ address: OWNER, state: "lost", target: FOREIGN, checked: 2 }];
    await checkWatch(true);
    expect($("watch-notices").hidden).toBe(false);
    expect($("watch-notice").textContent).toContain("Anubis Automation stopped");
    expect($("watch-notice").textContent).toContain("Another platform changed the connection of account 0x814C…3bDF, so its bots stopped.");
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
    expect($("watch-notice").textContent).toContain("帳戶 0x814C…3bDF 的連結被其他平台改走了");
    expect(backend.calls.filter(([command]) => command === "watch_texts").at(-1)![1]).toEqual({
      title: "Anubis Automation 已停止",
      body: "帳戶 {address} 的連結被其他平台改走了，點這裡重新連結",
      topUpTitle: "自動儲值已轉帳",
      topUpBody: "已從帳戶 {address} 轉 {amount} DAI 到它的 gas 錢包。",
    });
    setLanguage("en");
    const stopping = click("watch-stop");
    await settle();
    await click("confirm-yes");
    await stopping;
    expect(backend.calls.filter(([command]) => command === "watch_remove").at(-1)![1]).toEqual({ address: OWNER });
    expect($("watch-notices").hidden).toBe(true);
  });

  it("lists the checked accounts in Settings with the background switch", async () => {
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
    // Switched off: no notice even for a lost account.
    expect($("watch-notices").hidden).toBe(true);
    expect($("settings-watch-toggle").getAttribute("data-testid")).toBe("settings-watch-toggle");
  });
});

describe("How long to authorize", () => {
  const DAY = 86400;
  // The website's clock is an hour ahead of this device: days count from the website's.
  const deviceNow = 1_796_200_000;
  const serverNow = deviceNow + 3600;
  let customized: Record<string, unknown>[];

  async function tick(ms: number): Promise<void> {
    await vi.advanceTimersByTimeAsync(ms);
  }

  function slide(days: number): void {
    const slider = $<HTMLInputElement>("duration-slider");
    slider.value = String(days);
    slider.dispatchEvent(new Event("input"));
  }

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    vi.setSystemTime(deviceNow * 1000);
    customized = [];
    backend.answers.prepare_request = () => sliderSession(serverNow, serverNow + 30 * DAY, 120);
    // Like the website: without a call count it sets the recommended one for the expiry (4 a day).
    backend.answers.customize = ({ request }) => {
      const body = request as { validUntil: number; remainingCalls?: number };
      customized.push(body);
      const days = Math.round((body.validUntil - serverNow) / DAY);
      return sliderSession(serverNow, body.validUntil, body.remainingCalls ?? days * 4);
    };
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  async function open(): Promise<void> {
    const opening = handleUrl(`anubisauto://sign?plan=${"A".repeat(32)}`);
    await tick(10);
    await opening;
    $<HTMLInputElement>("key-source-privateKey").click();
    type("key-private", "0x" + "11".repeat(32));
    $<HTMLButtonElement>("key-load").click();
    await tick(10);
  }

  it("shows the days in plain words and re-plans after the slider rests, with Sign waiting for it", async () => {
    await open();
    expect($("duration").hidden).toBe(false);
    expect($("duration-days").textContent).toBe("Authorize for 30 days");
    expect($("duration-until").textContent).toContain("The bot can run on its own until");
    expect($("duration-runs").textContent).toBe("It runs about 60 times in this period");
    expect($("duration-long").hidden).toBe(true);
    expect($("duration-note").textContent).toContain("The website notifies you 7, 3 and 1 days before");
    // The slider first; What you allow, What the bot may do and Details under it, folded.
    expect($("editor-section").hidden).toBe(true);
    expect($("fold-details").hidden).toBe(false);
    expect($("fold-details").contains($("details"))).toBe(true);
    expect($("duration").contains($("details"))).toBe(false);
    expect($("details").textContent).toContain("Operation limit");
    expect($<HTMLInputElement>("edit-calls").value).toBe("120");
    expect($("edit-apply").hidden).toBe(true);
    expect($("edit-calls-mode").textContent).toBe("Follows the number of days automatically (recommended).");
    expect($("edit-calls-recommended").hidden).toBe(true);
    const slider = $<HTMLInputElement>("duration-slider");
    // 90 days from the website's clock when it planned: a moment later 89 whole days fit.
    expect([slider.min, slider.max, slider.value]).toEqual(["1", "89", "30"]);
    // A website offering 90 days (to signers before 0.7.6 it always does): no longer periods.
    expect($("duration-quick").hidden).toBe(true);
    expect($("duration-longterm").hidden).toBe(true);
    type("confirm-word", "AUTHORIZE");
    expect($<HTMLButtonElement>("sign").disabled).toBe(false);

    // Dragging: the words follow at once, the plan only after a 400 ms pause, Sign waits.
    slide(88);
    expect($("duration-days").textContent).toBe("Authorize for 88 days");
    expect($("duration-runs").textContent).toBe("It runs about 176 times in this period");
    expect($("duration-long").hidden).toBe(false);
    expect($("duration-long").textContent).toContain("Choose 85 days or fewer.");
    expect($("duration-updating").hidden).toBe(false);
    expect($<HTMLButtonElement>("sign").disabled).toBe(true);
    // Signing now is refused: what is signed must be what is shown.
    $<HTMLInputElement>("confirm-word").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    await tick(1);
    expect(backend.commands()).not.toContain("sign");
    expect($("status").textContent).toBe("Wait until the plan is updated before signing.");
    await tick(200);
    slide(60);
    await tick(399);
    expect(customized).toEqual([]);
    await tick(10);
    // One re-plan for the days the slider rests on, from the website's clock; the call count is left to the website.
    expect(customized).toHaveLength(1);
    expect(customized[0]).toEqual({
      validUntil: serverNow + 60 * DAY,
      rules: [{ index: 0, maxPerCall: "10", maxPerDay: "10" }, { index: 1, maxPerCall: "1", maxPerDay: "24" }],
    });
    expect($("duration-updating").hidden).toBe(true);
    expect($("duration-days").textContent).toBe("Authorize for 60 days");
    expect($("summary").textContent).toContain("at most 240 bot operations");
    expect($("duration-long").hidden).toBe(true);
    type("confirm-word", "AUTHORIZE");
    expect($<HTMLButtonElement>("sign").disabled).toBe(false);
  });

  it("offers half a year to 10 years when the website allows them, and says a long grant can be revoked any time", async () => {
    backend.answers.prepare_request = () => sliderSession(serverNow, serverNow + 30 * DAY, 120, [], 3653);
    backend.answers.customize = ({ request }) => {
      const body = request as { validUntil: number; remainingCalls?: number };
      customized.push(body);
      const days = Math.round((body.validUntil - serverNow) / DAY);
      return sliderSession(serverNow, body.validUntil, body.remainingCalls ?? days * 4, [], 3653);
    };
    await open();
    const slider = $<HTMLInputElement>("duration-slider");
    // Day by day to 90, then one step each for half a year, 1, 3, 5 and 10 years.
    expect([slider.min, slider.max, slider.value]).toEqual(["1", "95", "30"]);
    expect($("duration-quick").hidden).toBe(false);
    const chips = [...$("duration-quick").querySelectorAll("button")];
    expect(chips.map((chip) => chip.textContent)).toEqual(["6 mo", "1 yr", "3 yr", "5 yr", "10 yr"]);
    expect(chips.every((chip) => chip.getAttribute("aria-pressed") === "false")).toBe(true);
    expect($("duration-longterm").hidden).toBe(true);

    // One tap: a year at once, re-planned after the pause, with the long-term note.
    $<HTMLButtonElement>("duration-chip-365").click();
    expect($("duration-days").textContent).toBe("Authorize for 1 year");
    expect($("duration-chip-365").getAttribute("aria-pressed")).toBe("true");
    expect(slider.value).toBe("92");
    expect($("duration-longterm").hidden).toBe(false);
    expect($("duration-longterm").textContent).toContain("Revoke it in Grant management below");
    await tick(410);
    expect(customized.at(-1)).toMatchObject({ validUntil: serverNow + 365 * DAY });
    expect($("duration-days").textContent).toBe("Authorize for 1 year");
    expect($("duration-runs").textContent).toBe("It runs about 730 times in this period");

    // The slider's last step is 10 years.
    slide(95);
    expect($("duration-days").textContent).toBe("Authorize for 10 years");
    await tick(410);
    expect(customized.at(-1)).toMatchObject({ validUntil: serverNow + 3652 * DAY });
    expect($("duration-chip-3652").getAttribute("aria-pressed")).toBe("true");
    setLanguage("zh-Hant");
    expect($("duration-days").textContent).toBe("授權 10 年");
    expect([...$("duration-quick").querySelectorAll("button")].map((chip) => chip.textContent)).toEqual(["半年", "1 年", "3 年", "5 年", "10 年"]);
    expect($("duration-longterm").textContent).toContain("隨時可以在下方「授權管理」撤銷");
    setLanguage("en");

    // Back under a year: days again, no note.
    slide(45);
    expect($("duration-days").textContent).toBe("Authorize for 45 days");
    expect($("duration-longterm").hidden).toBe(true);
    expect([...$("duration-quick").querySelectorAll("button")].every((chip) => chip.getAttribute("aria-pressed") === "false")).toBe(true);
  });

  it("shows a bundle as one length for every bot and one block per bot, and lists each transaction when done", async () => {
    backend.answers.prepare_request = () => bundleSession(serverNow, serverNow + 365 * DAY, ["dai-power", "origin-burn-claim"]);
    backend.answers.customize = ({ request }) => {
      const body = request as { validUntil: number };
      customized.push(body);
      return bundleSession(serverNow, body.validUntil, ["dai-power", "origin-burn-claim"]);
    };
    await open();
    expect($("request-heading").textContent).toBe("Authorize 2 hosted bots");
    expect($("bundle-note").hidden).toBe(false);
    expect($("bundle-note").textContent).toContain("2 transactions, one per bot");
    const items = [...document.querySelectorAll('[data-testid="bundle-item"]')];
    expect(items.map((item) => item.querySelector(".bundle-item-title")!.textContent)).toEqual(["Bot 1 of 2dai-power", "Bot 2 of 2origin-burn-claim"]);
    expect(items[0].querySelector('[data-testid="bundle-fold-allowed"]')!.textContent).toContain("dai-power");
    // One block for the length; no single-grant blocks, no calls or caps to edit, no run estimate.
    expect($("duration").hidden).toBe(false);
    expect($("duration-days").textContent).toBe("Authorize for 1 year");
    expect($("fold-allowed").hidden).toBe(true);
    expect($("fold-details").hidden).toBe(true);
    expect($("duration-runs").hidden).toBe(true);
    // The length is the only edit, for every bot.
    $<HTMLButtonElement>("duration-chip-1826").click();
    await tick(410);
    expect(customized.at(-1)).toMatchObject({ validUntil: serverNow + 1826 * DAY });
    expect($("duration-days").textContent).toBe("Authorize for 5 years");
    setLanguage("zh-Hant");
    expect($("request-heading").textContent).toBe("授權 2 個託管 Bot");
    expect([...document.querySelectorAll(".bundle-item-title")].map((title) => title.textContent)).toEqual(["第 1 個 Bot（共 2 個）dai-power", "第 2 個 Bot（共 2 個）origin-burn-claim"]);
    setLanguage("en");
    backend.answers.sign = () => ({
      txHash: "0x" + "bb".repeat(32), block: 102, reported: true, reportMessage: "", kind: "bundle", owner: OWNER,
      items: [{ txHash: "0x" + "aa".repeat(32), block: 101, reported: true }, { txHash: "0x" + "bb".repeat(32), block: 102, reported: true }],
    });
    type("confirm-word", "AUTHORIZE");
    $<HTMLButtonElement>("sign").click();
    await tick(10);
    expect($("result").textContent).toContain("Done: 2 bots authorized.");
    expect([...document.querySelectorAll('[data-testid="result-item"]')].map((line) => line.textContent)).toEqual([
      `Bot 1: transaction 0x${"aa".repeat(32)} (block 101).`,
      `Bot 2: transaction 0x${"bb".repeat(32)} (block 102).`,
    ]);
  });

  it("shows a bundle that changes a running bot's settings: its new grant, then the old grant revoked in the same confirmation", async () => {
    backend.answers.prepare_request = () => bundleSession(serverNow, serverNow + 30 * DAY, ["dai-power"], ["dai-power"]);
    await open();
    const old = "0x" + "0d".repeat(31) + "00";
    expect($("request-heading").textContent).toBe("Change hosted bot settings");
    expect($("bundle-items").querySelectorAll('[data-testid="bundle-item"]').length).toBe(1);
    // One bot: no "one transaction per bot" note; the revocation's note says what signing does.
    expect($("bundle-note").hidden).toBe(true);
    expect($("bundle-revokes").hidden).toBe(false);
    expect($("bundle-revokes").textContent).toContain("Old grants that will be revoked");
    expect($("bundle-revoke-note").textContent).toBe(
      "The new settings take over first; right after, in this same confirmation, each old grant below is revoked (one more transaction each). The bot keeps running.",
    );
    const revoke = document.querySelector('[data-testid="bundle-revoke"]')!;
    expect([...revoke.querySelectorAll("dt")].map((label) => label.textContent)).toEqual(["Bot", "Grant"]);
    expect([...revoke.querySelectorAll("dd")].map((value) => value.textContent)).toEqual(["dai-power", old]);
    // The full summary lists it too.
    ($("technical") as HTMLDetailsElement).open = true;
    expect($("summary").textContent).toContain(`Revoke 1 of 1: dai-power, grant ${old} (policy grant)`);
    // Every language names it; the confirmation word stays AUTHORIZE (one confirmation for everything).
    setLanguage("zh-Hant");
    expect($("request-heading").textContent).toBe("修改託管 Bot 的設定");
    expect($("bundle-revokes").textContent).toContain("將撤銷的舊授權");
    expect($("bundle-revoke-note").textContent).toContain("新的設定會先生效");
    setLanguage("en");
    expect($("confirm-word").getAttribute("disabled")).toBeNull();
    backend.answers.sign = () => ({
      txHash: "0x" + "bb".repeat(32), block: 102, reported: true, reportMessage: "", kind: "bundle", owner: OWNER,
      items: [{ txHash: "0x" + "aa".repeat(32), block: 101, reported: true }, { txHash: "0x" + "bb".repeat(32), block: 102, reported: true, revoked: old }],
    });
    type("confirm-word", "AUTHORIZE");
    $<HTMLButtonElement>("sign").click();
    await tick(10);
    expect($("result").textContent).toContain("Done: the new grants are in effect and the old ones are revoked.");
    expect([...document.querySelectorAll('[data-testid="result-item"]')].map((line) => line.textContent)).toEqual([`Bot 1: transaction 0x${"aa".repeat(32)} (block 101).`]);
    expect([...document.querySelectorAll('[data-testid="result-revoke"]')].map((line) => line.textContent)).toEqual([
      `Old grant ${old} revoked: transaction 0x${"bb".repeat(32)} (block 102).`,
    ]);
  });

  it("shows no revocations for a bundle that only authorizes bots", async () => {
    backend.answers.prepare_request = () => bundleSession(serverNow, serverNow + 30 * DAY, ["dai-power", "origin-burn-claim"]);
    await open();
    expect($("bundle-revokes").hidden).toBe(true);
    expect($("request-heading").textContent).toBe("Authorize 2 hosted bots");
  });

  it("shows the one-transaction-per-bot note and the revocations for several bots with one changed", async () => {
    backend.answers.prepare_request = () => bundleSession(serverNow, serverNow + 30 * DAY, ["dai-power", "origin-burn-claim"], ["dai-power"]);
    await open();
    expect($("request-heading").textContent).toBe("Change hosted bot settings");
    expect($("bundle-note").hidden).toBe(false);
    expect($("bundle-revokes").hidden).toBe(false);
    expect(document.querySelectorAll('[data-testid="bundle-revoke"]')).toHaveLength(1);
  });

  it("keeps a call count set by hand when the days change, until the recommended value is chosen again", async () => {
    await open();
    ($("editor-section") as HTMLDetailsElement).open = true;
    type("edit-calls", "500");
    $<HTMLButtonElement>("edit-apply").click();
    await tick(10);
    expect(customized.at(-1)).toMatchObject({ remainingCalls: 500 });
    expect($("edit-calls-mode").textContent).toBe("You set this number yourself; it does not change with the days.");
    expect($("edit-calls-recommended").hidden).toBe(false);
    slide(40);
    await tick(410);
    expect(customized.at(-1)).toMatchObject({ validUntil: serverNow + 40 * DAY, remainingCalls: 500 });
    expect($("summary").textContent).toContain("at most 500 bot operations");
    // Back to automatic: the website sets the recommended count for these days.
    $<HTMLButtonElement>("edit-calls-recommended").click();
    await tick(10);
    expect(customized.at(-1)).toEqual({
      validUntil: serverNow + 40 * DAY,
      rules: [{ index: 0, maxPerCall: "10", maxPerDay: "10" }, { index: 1, maxPerCall: "1", maxPerDay: "24" }],
    });
    expect($("summary").textContent).toContain("at most 160 bot operations");
    expect($("edit-calls-mode").textContent).toBe("Follows the number of days automatically (recommended).");
    // An edit of the exact expiry without touching the calls leaves the count to the website too.
    type("edit-date", "2027-01-15");
    $<HTMLButtonElement>("edit-apply").click();
    await tick(10);
    expect(customized.at(-1)).not.toHaveProperty("remainingCalls");
  });

  it("sends the latest days once the running re-plan answers", async () => {
    await open();
    let answer: (() => void) | null = null;
    const slow = backend.answers.customize;
    backend.answers.customize = (args) => new Promise((done) => { answer = () => done(slow(args)); });
    const sent = () => backend.calls.filter(([command]) => command === "customize").length;
    slide(20);
    await tick(410);
    expect(store.request.phase).toBe("applying");
    slide(25);
    await tick(410);
    expect(sent()).toBe(1);
    expect($<HTMLButtonElement>("sign").disabled).toBe(true);
    backend.answers.customize = slow;
    answer!();
    await tick(10);
    expect(customized.map((body) => Math.round(((body.validUntil as number) - serverNow) / DAY))).toEqual([20, 25]);
    expect(store.duration.pending).toBe(false);
    expect($("duration-days").textContent).toBe("Authorize for 25 days");
  });

  it("shows a one-run bot's days as how long it may keep trying, in every language", async () => {
    backend.answers.prepare_request = () => {
      const view = sliderSession(serverNow, serverNow + 7 * DAY, 3);
      view.editor!.bounds = { ...view.editor!.bounds!, runsPerDay: 0, oneRun: true, validUntil: { ...view.editor!.bounds!.validUntil!, defaultDays: 7 } };
      return view;
    };
    await open();
    expect($("duration-days").textContent).toBe("Authorize for 7 days");
    expect($("duration-runs").textContent).toContain("This bot runs only once");
    setLanguage("zh-Hant");
    expect($("duration-days").textContent).toBe("授權 7 天");
    expect($("duration-runs").textContent).toBe("這個 Bot 只執行一次；天數是等它成功的期限（沒成功會再試）");
    expect($("duration-note").textContent).toBe("到期後 Bot 會停止。到期前 7、3、1 天網站會通知你（要先在網站開啟通知），到時重新授權就能繼續。");
    expect($("details").textContent).toContain("執行次數上限");
    expect($("details").textContent).toContain("每日上限");
    slide(1);
    expect($("duration-days").textContent).toBe("授權 1 天");
    setLanguage("en");
    expect($("duration-days").textContent).toBe("Authorize for 1 day");
  });

  it("moves the exact expiry with the slider at once, and the slider with a typed expiry", async () => {
    await open();
    const date = $<HTMLInputElement>("edit-date");
    const before = date.value;
    slide(45);
    // The line follows at once (the plan follows after the pause); nothing waits to be applied.
    expect(date.value).not.toBe(before);
    expect(new Date(`${date.value}T${$<HTMLInputElement>("edit-time").value}`).getTime() / 1000).toBeCloseTo(serverNow + 45 * DAY, -2);
    expect($("edit-apply").hidden).toBe(true);
    await tick(410);
    expect(customized).toHaveLength(1);
    // A typed expiry: the slider shows its days before it is applied.
    const typed = new Date((serverNow + 20 * DAY) * 1000);
    const pad = (value: number) => String(value).padStart(2, "0");
    type("edit-date", `${typed.getFullYear()}-${pad(typed.getMonth() + 1)}-${pad(typed.getDate())}`);
    expect($("duration-days").textContent).toBe("Authorize for 20 days");
    expect($<HTMLInputElement>("duration-slider").value).toBe("20");
    expect($("edit-apply").hidden).toBe(false);
    type("confirm-word", "AUTHORIZE");
    expect($<HTMLButtonElement>("sign").disabled).toBe(true);
    $<HTMLInputElement>("edit-date").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    await tick(10);
    expect(customized.at(-1)).not.toHaveProperty("remainingCalls");
    expect(Math.round(((customized.at(-1)!.validUntil as number) - serverNow) / DAY)).toBe(20);
    expect($("edit-apply").hidden).toBe(true);
  });

  it("marks what differs from the recommendation and puts everything back with one button", async () => {
    backend.answers.prepare_request = () => sliderSession(serverNow, serverNow + 45 * DAY, 500, ["validUntil", "remainingCalls", "rules[0].maxPerCall"]);
    await open();
    expect($("custom-validUntil").textContent).toBe("Customized");
    expect($("custom-remainingCalls").hidden).toBe(false);
    expect(document.querySelector('[data-testid="custom-rules[0].maxPerCall"]')).not.toBeNull();
    expect(document.querySelector('[data-testid="custom-rules[0].maxPerDay"]')).toBeNull();
    expect($("edit-defaults").textContent).toBe("Reset all to the recommended values");
    setLanguage("zh-Hant");
    expect($("custom-validUntil").textContent).toBe("已自訂");
    expect($("edit-defaults").textContent).toBe("全部恢復建議值");
    setLanguage("en");
    backend.answers.customize = ({ request }) => {
      customized.push(request as Record<string, unknown>);
      return sliderSession(serverNow, serverNow + 30 * DAY, 124);
    };
    $<HTMLButtonElement>("edit-defaults").click();
    await tick(10);
    expect(customized.at(-1)).toEqual({});
    expect(document.querySelector('[data-testid^="custom-"]')).toBeNull();
    expect($("duration-days").textContent).toBe("Authorize for 30 days");
  });

  it("keeps hand-set caps and calls on a slider move, lowering the calls to the new maximum and saying so", async () => {
    await open();
    // Like the website: at most 8 calls per day of the expiry.
    backend.answers.customize = ({ request }) => {
      const body = request as { validUntil: number; remainingCalls?: number; rules: { maxPerCall: string }[] };
      customized.push(body);
      const days = Math.round((body.validUntil - serverNow) / DAY);
      if (body.remainingCalls !== undefined && body.remainingCalls > days * 8) {
        const en = `The call count must be between 2 and ${days * 8}.`;
        throw { kind: "customize", message: en, msg: site("bounds.calls", "超出範圍", en, { min: 2, max: days * 8, perRuleDay: 4, days, cap: 65536 }) };
      }
      const view = sliderSession(serverNow, body.validUntil, body.remainingCalls ?? days * 4);
      view.editor!.rules[0].maxPerCall = body.rules[0].maxPerCall;
      return view;
    };
    type("edit-calls", "500");
    type("edit-call-0", "15");
    $<HTMLButtonElement>("edit-apply").click();
    await tick(10);
    expect(customized.at(-1)).toMatchObject({ remainingCalls: 500, rules: [{ index: 0, maxPerCall: "15" }, {}] });
    slide(10);
    await tick(410);
    // 500 is above 80 for 10 days: asked again with 80; the cap typed by hand stays.
    expect(customized.slice(-2).map((body) => body.remainingCalls)).toEqual([500, 80]);
    expect(customized.at(-1)).toMatchObject({ rules: [{ index: 0, maxPerCall: "15" }, {}] });
    expect($("edit-calls-clamped").hidden).toBe(false);
    expect($("edit-calls-clamped").textContent).toBe("The call count you set is above the maximum for these days, so it was lowered to 80.");
    expect($<HTMLInputElement>("edit-calls").value).toBe("80");
    expect($<HTMLInputElement>("edit-call-0").value).toBe("15");
    expect($("edit-calls-mode").textContent).toBe("You set this number yourself; it does not change with the days.");
    expect(store.request.phase).toBe("verified");
    expect($("edit-error").textContent).toBe("");
  });

  it("puts the slider on top and folds the rest, starting every new plan as the owner left it", async () => {
    localStorage.removeItem("anubisauto-signer.folds");
    backend.answers.prepare_request = () => sliderSession(serverNow, serverNow + 30 * DAY, 120, ["remainingCalls"]);
    await open();
    const step = $("duration").parentElement!;
    const order = ["plain-warnings", "duration", "fold-allowed", "fold-rules", "fold-details", "editor-section", "technical"].map((id) => [...step.children].indexOf($(id)));
    expect(order).toEqual([...order].sort((a, b) => a - b));
    expect(order.every((index) => index >= 0)).toBe(true);
    const folds = ["fold-allowed", "fold-rules", "fold-details"].map((id) => $<HTMLDetailsElement>(id));
    // Closed at first; their titles say what is inside, and the details how many values were changed.
    expect(folds.map((fold) => fold.open)).toEqual([false, false, false]);
    expect(folds.map((fold) => fold.querySelector("summary")!.textContent)).toEqual(["What you allow", "What the bot may do", "Details (you can change any value here)1 customized"]);
    expect($("plain-summary").textContent).toContain(OWNER);
    // The owner opens Details and What you allow: remembered for the next plans.
    folds[2].querySelector("summary")!.click();
    folds[0].querySelector("summary")!.click();
    expect(folds.map((fold) => fold.open)).toEqual([true, false, true]);
    folds[0].querySelector("summary")!.click();
    expect(JSON.parse(localStorage.getItem("anubisauto-signer.folds")!)).toEqual({ details: true, allowed: false });
    store.request = initialRequest;
    changed();
    folds.forEach((fold) => (fold.open = true));
    const opening = handleUrl(`anubisauto://sign?plan=${"B".repeat(32)}`);
    await tick(10);
    await opening;
    expect(folds.map((fold) => fold.open)).toEqual([false, false, true]);
    localStorage.removeItem("anubisauto-signer.folds");
  });

  it("keeps the former editor for a website without its clock", async () => {
    backend.answers.prepare_request = () => session(256);
    await open();
    expect($("duration").hidden).toBe(true);
    expect($("editor-section").querySelector("summary")!.textContent).toBe("Adjust this grant (optional)");
    expect($("edit-calls-mode").hidden).toBe(true);
  });
});
