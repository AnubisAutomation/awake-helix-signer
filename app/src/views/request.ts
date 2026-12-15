// The New grant section (always shown, second): the plan code field (filled
// by a plan code opened from the website, pasted, or scanned as a QR code on a
// phone). A plan is fetched and verified without the key: plain words first,
// "Adjust this grant" and the full decoded summary folded below; signing needs
// the loaded key (the plan's account) and the typed word, and, when the account
// is connected to another platform, the box that replaces that connection.
// The order (owner, 2026-12-03): warnings always on top; then, for a grant
// from a website that sends its clock, "How long to authorize" in large type
// (a slider in whole days that re-plans the grant; the call count follows the
// days unless set by hand); then "What you allow" (the facts), "What the bot
// may do" (the calls and caps) and "Details" (every value as an editable
// "name: value" line: exact expiry, call limit, each rule's caps, with
// "Customized" marks and the way back to the recommended values), each folded
// until opened; the owner's last choice is remembered for the next plans
// (folds.ts). Older websites keep the folded editor.
// On a phone with a fingerprint or Face ID set up, the system's biometric
// prompt can confirm the signature instead of the typed word.
// A bundle (the website's bot board, 0.8.0) is several bots' grants signed
// at once: one length for all of them on top, then one block per bot (its
// facts and calls, folded like a single grant's), one confirmation, and one
// transaction per bot in that order. A bundle that changes a running bot's
// settings (0.9.3) also lists the old grants revoked right after, in the
// same confirmation (one more transaction each).
// A restore plan code (another platform took the account) opens here too.
// Then: done.
import type { BundleRevokeSummary, GrantSummary, Summary } from "../api";
import {
  applyEdit,
  closeRequest,
  editorChanged,
  editorDefaults,
  editorDirty,
  durationWindow,
  keyMatchesPlan,
  markCallsManual,
  openPlanCode,
  recommendedCalls,
  scanPlanCode,
  setDuration,
  setPlanCode,
  setReplaceForeign,
  sign,
  cancelSigning,
  biometricSigning,
  biometricSignKey,
  store,
} from "../app";
import { field, h } from "../dom";
import { buildRequest, combineExpiry, EditError, expiryParts, fieldsOf, isLocalZone, LOCAL, outOfRange, ZONES, type EditorPlan, type Fields } from "../editor";
import { formatDate, formatNumber, formatWhen, getLanguage, t, tParts, unitName, type Parts } from "../i18n";
import { canSign, foreignOf, isComposingEnter, requestBusy, wordMatches } from "../machines";
import { remembered, restoreFolds } from "../folds";
import { autoCalls, daysOf, longStop, LONG_TERM_DAYS, runsIn, stopIndex, stopsOf, tooLong, untilOf } from "../duration";
import { short } from "../links";
import { plainSummary } from "../summary";
import { busyLabel, noteParts, partsNodes, renderSummary, show, syncLog } from "./common";

/** The website a request comes from, and whether it is the official one. */
export function originChip(api: string, official: boolean): HTMLElement {
  let host = api;
  try {
    host = new URL(api).host || api;
  } catch {
    // Shown as given.
  }
  return h(
    "span",
    { class: `origin ${official ? "official" : "unofficial"}`, "data-testid": "origin" },
    h("span", { class: "dot", "aria-hidden": "true" }),
    h("span", { class: "host", "data-raw": "" }, host),
    h("span", { class: "origin-label" }, official ? t("origin.official") : t("app.notOfficial")),
  );
}

/** The plain summary in its three places: the warnings (always shown), the
 * facts with the note ("What you allow"), the calls the bot may make ("What
 * the bot may do"). Returns whether there are calls to show. */
export function renderPlain(boxes: { warnings: HTMLElement; facts: HTMLElement; rules: HTMLElement }, summary: Summary): boolean {
  const plain = plainSummary(summary);
  boxes.warnings.replaceChildren(...plain.warnings.map((text) => h("p", { class: "alert" }, text)));
  const facts: HTMLElement[] = [
    h(
      "dl",
      { class: "facts" },
      plain.facts.map((fact) => h("div", { class: "fact" }, h("dt", {}, fact.label), h("dd", { class: fact.data ? "mono" : "", "data-raw": fact.data ? "" : undefined }, fact.value))),
    ),
  ];
  if (plain.note) facts.push(h("p", { class: "hint" }, plain.note));
  boxes.facts.replaceChildren(...facts);
  boxes.rules.replaceChildren(
    ...(plain.rules.length
      ? [
          h(
            "ol",
            { class: "plain-rules" },
            plain.rules.map((rule) => h("li", {}, h("strong", {}, rule.name), rule.details.map((detail) => h("span", { class: "rule-detail" }, detail)))),
          ),
        ]
      : []),
  );
  return plain.rules.length > 0;
}

/** A bundle's bots, one block each: its number and name, then what it allows
 * and what it may do, folded as the owner keeps a single grant's blocks. */
export function renderBundle(list: HTMLElement, summary: Summary): void {
  const items: GrantSummary[] = summary.bundle ?? [];
  list.replaceChildren(
    ...items.map((grant, index) => {
      const one: Summary = { ...summary, kind: "grant", grant, bundle: undefined };
      const facts = h("div", { class: "plain" });
      const rules = h("div", { class: "plain" });
      const hasRules = renderPlain({ warnings: h("div"), facts, rules }, one);
      const allowed = remembered(h("details", { class: "section fold", "data-testid": "bundle-fold-allowed" }, h("summary", {}, t("step.reviewGrant")), facts), "allowed");
      const may = remembered(h("details", { class: "section fold", "data-testid": "bundle-fold-rules" }, h("summary", {}, t("fold.rules")), rules), "rules");
      return h(
        "section",
        { class: "bundle-item", "data-testid": "bundle-item" },
        h("h4", { class: "bundle-item-title" }, h("span", {}, t("bundle.item", { index: index + 1, total: items.length })), h("span", { class: "bundle-bot", "data-raw": "" }, grant.botScript ?? "")),
        allowed,
        ...(hasRules ? [may] : []),
      );
    }),
  );
}

/** The old grants a bundle revokes right after its grants: that the new
 * settings take over first, then each grant (its bot and grant ID). */
export function renderBundleRevokes(box: HTMLElement, summary: Summary): void {
  const revokes: BundleRevokeSummary[] = summary.bundleRevokes ?? [];
  const fact = (label: string, value: string) => h("div", { class: "fact" }, h("dt", {}, label), h("dd", { class: "mono", "data-raw": "" }, value));
  box.replaceChildren(
    ...(revokes.length
      ? [
          h(
            "section",
            { class: "bundle-item" },
            h("h4", { class: "bundle-item-title" }, h("span", {}, t("bundle.revokeTitle"))),
            h("p", { class: "hint", "data-testid": "bundle-revoke-note" }, t("bundle.revokeNote")),
            h(
              "div",
              { class: "bundle-items" },
              ...revokes.map((revoke) =>
                h(
                  "dl",
                  { class: "facts", "data-testid": "bundle-revoke" },
                  ...(revoke.botScript ? [fact(t("plain.label.bot"), revoke.botScript)] : []),
                  fact(t("plain.label.grant"), revoke.grantId),
                ),
              ),
            ),
          ),
        ]
      : []),
  );
}

/** "Authorize for N days", or half a year / N years for the long stops. */
function durationText(days: number): string {
  const stop = longStop(days);
  if (stop) return stop.years === 0.5 ? t("duration.halfYear") : stop.years === 1 ? t("duration.oneYear") : t("duration.years", { years: stop.years });
  return days === 1 ? t("duration.oneDay") : t("duration.days", { days });
}

/** The short form under the slider and on the quick buttons ("30 d", "1 yr"). */
function durationUnit(days: number): string {
  const stop = longStop(days);
  if (stop) return stop.years === 0.5 ? t("duration.halfYearUnit") : stop.years === 1 ? t("duration.oneYearUnit") : t("duration.yearUnit", { years: stop.years });
  return t("duration.dayUnit", { days });
}

export class RequestView {
  readonly root = h("section", { class: "card section", id: "section-plan", "data-testid": "page-request" });
  private title = h("h2", { class: "section-title" });
  /** Where the shell puts the status line when it is about the plan. */
  readonly statusSlot = h("div", { class: "status-slot" });

  // The plan code.
  private codeLabel = h("span", { class: "field-label" });
  private codeInput = h("input", { type: "text", spellcheck: false, autocomplete: "off", autocapitalize: "off", "data-testid": "plan-code" });
  private scanButton = h("button", { type: "button", class: "secondary", onclick: () => void scanPlanCode(), "data-testid": "plan-scan" });
  private openButton = h("button", { type: "button", class: "primary", onclick: () => void openPlanCode(), "data-testid": "plan-open" });
  private emptyHelp = h("p", { class: "hint", "data-testid": "plan-empty" });

  // The plan.
  private request = h("div", { class: "request", "data-testid": "request" });
  private origin = h("div", { class: "origin-row" });
  private closeButton = h("button", { type: "button", class: "icon-button", onclick: () => void closeRequest(), "data-testid": "request-close" }, "×");
  private heading = h("h3", { class: "request-heading", "data-testid": "request-heading" });
  /** A restore: why the bots stopped and what signing does, in one sentence. */
  private lead = h("p", { class: "lead", "data-testid": "request-lead" });
  private reviewStep = h("div", { class: "step" });
  /** Warnings of the plan: never folded. */
  private warnings = h("div", { class: "plain-warnings", "data-testid": "plain-warnings" });
  // "What you allow" (the facts) and "What the bot may do" (the calls), folded until opened.
  private reviewTitle = h("summary", { "data-testid": "fold-allowed-title" });
  private plain = h("div", { class: "plain", "data-testid": "plain-summary" });
  private allowedFold = remembered(h("details", { class: "section fold", "data-testid": "fold-allowed" }, this.reviewTitle, this.plain), "allowed");
  private rulesTitle = h("summary", {});
  private rules = h("div", { class: "plain", "data-testid": "plain-rules" });
  private rulesFold = remembered(h("details", { class: "section fold", "data-testid": "fold-rules" }, this.rulesTitle, this.rules), "rules");
  private hasRules = false;
  /** A bundle: what signing does, and one block per bot. */
  private bundleNote = h("p", { class: "hint", "data-testid": "bundle-note" });
  private bundleItems = h("div", { class: "bundle-items", "data-testid": "bundle-items" });
  /** A bundle that changes a running bot's settings: the old grants revoked right after. */
  private bundleRevokes = h("div", { class: "bundle-items", "data-testid": "bundle-revokes" });
  // How long to authorize (websites that send their clock).
  private duration = h("div", { class: "duration", "data-testid": "duration" });
  private durationTitle = h("h4", { class: "duration-title" });
  private durationDays = h("p", { class: "duration-days", "data-testid": "duration-days" });
  private durationSlider = h("input", { type: "range", step: 1, class: "duration-slider", "data-testid": "duration-slider" });
  private durationMin = h("span", { class: "muted small" });
  private durationMax = h("span", { class: "muted small" });
  private durationUntil = h("p", { class: "duration-until", "data-testid": "duration-until" });
  private durationRuns = h("p", { class: "hint", "data-testid": "duration-runs" });
  private durationLong = h("p", { class: "alert", "data-testid": "duration-long" });
  /** Half a year to 10 years at one tap (when the website offers them). */
  private durationQuick = h("div", { class: "duration-quick", role: "group", "data-testid": "duration-quick" });
  private durationQuickKey = "";
  private durationLongTerm = h("p", { class: "duration-longterm", "data-testid": "duration-longterm" });
  /** The slider's stops in days (its value minus the first stop is the position in them). */
  private durationStops: number[] = [];
  private durationNote = h("p", { class: "hint", "data-testid": "duration-note" });
  private durationBusy = h("p", { class: "hint", role: "status", "data-testid": "duration-updating" });
  /** The detailed values (websites that send their clock), folded until opened. */
  private details = h("div", { class: "details", "data-testid": "details" });
  private detailsTitle = h("span", { class: "details-title" });
  private detailsCustomized = h("span", { class: "custom-mark", "data-testid": "details-customized" });
  private detailsFold = remembered(
    h("details", { class: "section fold", "data-testid": "fold-details" }, h("summary", {}, this.detailsTitle, this.detailsCustomized), this.details),
    "details",
  );
  /** Whether the last update showed a plan (a new one starts with the blocks as the owner left them). */
  private hadPlan = false;
  /** Shown only while a typed value waits to be applied (list layout). */
  private applyButton: HTMLButtonElement | null = null;
  private listLayout = false;
  // The call count in the advanced settings: automatic (follows the days) or set by hand.
  private callsMode = h("p", { class: "field-help", "data-testid": "edit-calls-mode" });
  private callsRecommended = h("button", { type: "button", class: "link-button", onclick: () => void recommendedCalls(), "data-testid": "edit-calls-recommended" });
  /** A hand-set call count above the new days' maximum was lowered to it. */
  private callsClamped = h("p", { class: "hint warning", "data-testid": "edit-calls-clamped" });
  private editorDetails = h("details", { class: "section", "data-testid": "editor-section" });
  private editorSummary = h("summary", {});
  private editorBox = h("div", { class: "editor", "data-testid": "editor" });
  private editorTitle = h("p", { class: "hint" });
  private editorBody = h("div", { class: "editor-body" });
  private editorFor: unknown = null;
  private technical = h("details", { class: "section", "data-testid": "technical" });
  private technicalSummary = h("summary", {});
  private summary = h("div", { class: "summary", "data-testid": "summary" });
  private summaryFor: unknown = null;
  private logTitle = h("h4", { class: "small-title" });
  private logBox = h("div", { class: "log", "data-testid": "request-log" });
  private confirmStep = h("div", { class: "step" });
  private confirmTitle = h("h4", { class: "step-title" });
  private needKey = h("p", { class: "hint warning", "data-testid": "sign-needs-key" });
  // Another platform's connection: replaced only with the box ticked.
  private foreign = h("div", { class: "foreign", "data-testid": "foreign" });
  private foreignTitle = h("p", { class: "foreign-title" });
  private foreignBody = h("p", { class: "foreign-body", "data-testid": "foreign-body" });
  private foreignCheck = h("input", { type: "checkbox", "data-testid": "foreign-confirm" });
  private foreignLabel = h("span", {});
  /** A restore of an account already connected: nothing to sign. */
  private nothing = h("p", { class: "notice ok", "data-testid": "nothing-to-sign" });
  private wrongKey = h("p", { class: "alert", "data-testid": "sign-wrong-key" });
  /** Phones with biometrics: the system prompt confirms instead of the typed word. */
  private bioButton = h("button", { type: "button", class: "primary wide", "data-testid": "sign-biometric" });
  private wordLabel = h("span", { class: "field-label" });
  private word = h("input", { type: "text", autocomplete: "off", autocapitalize: "characters", spellcheck: false, class: "word", "data-testid": "confirm-word" });
  private signButton = h("button", { type: "button", class: "primary wide", "data-testid": "sign" });
  /** While signing: stop it at its next step, so a stuck network never locks the app. */
  private cancelButton = h("button", { type: "button", class: "secondary wide", onclick: () => void cancelSigning(), "data-testid": "sign-cancel" });
  private cancelNote = h("p", { class: "hint", "data-testid": "sign-cancel-note" });
  private dirtyNote = h("p", { class: "hint warning" });

  // Done.
  private done = h("div", { class: "done", "data-testid": "done" });
  private doneTitle = h("h3", {});
  private result = h("p", { class: "result", "data-testid": "result" });
  private doneBack = h("p", { class: "lead" });
  private doneRestored = h("p", { class: "lead", "data-testid": "done-restored" });
  private doneClose = h("button", { type: "button", class: "primary", onclick: () => void closeRequest(), "data-testid": "done-close" });

  constructor() {
    this.codeInput.addEventListener("input", () => {
      setPlanCode(this.codeInput.value);
      this.updateOpen();
    });
    this.codeInput.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !isComposingEnter(event)) void openPlanCode();
    });
    this.signButton.addEventListener("click", () => void this.sign());
    this.bioButton.addEventListener("click", () => void this.signWithBiometrics());
    this.foreignCheck.addEventListener("change", () => setReplaceForeign(this.foreignCheck.checked));
    this.foreign.append(this.foreignTitle, this.foreignBody, h("label", { class: "check" }, this.foreignCheck, this.foreignLabel));
    this.word.addEventListener("input", () => this.updateSign());
    this.word.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !isComposingEnter(event)) void this.sign();
    });
    this.editorBox.append(this.editorTitle, this.editorBody);
    this.editorDetails.append(this.editorSummary, this.editorBox);
    this.technical.append(this.technicalSummary, this.summary, this.logTitle, this.logBox);
    this.durationSlider.addEventListener("input", () => {
      // Day by day the value is the days; the long stops follow the last day.
      const value = Number(this.durationSlider.value);
      setDuration(this.durationStops[value - (this.durationStops[0] ?? 0)] ?? value);
      this.showSliderExpiry();
    });
    this.duration.append(
      this.durationTitle,
      this.durationDays,
      this.durationSlider,
      h("div", { class: "duration-ends", "aria-hidden": "true" }, this.durationMin, h("span", { class: "spacer" }), this.durationMax),
      this.durationQuick,
      this.durationUntil,
      this.durationLongTerm,
      this.durationRuns,
      this.durationLong,
      this.durationNote,
      this.durationBusy,
    );
    this.reviewStep.append(
      this.warnings,
      this.duration,
      this.bundleNote,
      this.bundleItems,
      this.bundleRevokes,
      this.allowedFold,
      this.rulesFold,
      this.detailsFold,
      this.editorDetails,
      this.technical,
    );
    this.confirmStep.append(
      this.confirmTitle,
      this.needKey,
      this.wrongKey,
      this.foreign,
      this.bioButton,
      h("label", { class: "field" }, this.wordLabel, this.word),
      this.dirtyNote,
      this.signButton,
      this.cancelButton,
      this.cancelNote,
    );
    this.request.append(
      h("div", { class: "request-head" }, this.origin, h("span", { class: "spacer" }), this.closeButton),
      this.heading,
      this.lead,
      this.reviewStep,
      this.nothing,
      this.confirmStep,
    );
    this.done.append(h("div", { class: "done-mark", "aria-hidden": "true" }), this.doneTitle, this.result, this.doneRestored, this.doneBack, this.doneClose);
    this.root.append(
      h("div", { class: "section-head" }, h("span", { class: "section-number", "aria-hidden": "true" }), this.title),
      h("label", { class: "field" }, this.codeLabel, h("div", { class: "row code-row" }, this.codeInput, this.scanButton, this.openButton)),
      this.emptyHelp,
      this.statusSlot,
      this.request,
      this.done,
    );
    this.update();
  }

  private async sign(): Promise<void> {
    const typed = this.word.value;
    if (await sign(typed)) this.word.value = "";
  }

  private async signWithBiometrics(): Promise<void> {
    if (await sign("", true)) this.word.value = "";
  }

  private updateOpen(): void {
    this.openButton.disabled = requestBusy(store.request) || !store.planCode.trim();
  }

  private updateSign(): void {
    const state = store.request;
    const dirty = editorDirty();
    // Enabled once a key is loaded (the plan's account) and the typed word matches.
    const word = state.phase === "verified" ? state.session.confirmWord : "";
    // A re-plan of the chosen days still waiting or running: what is signed must be what is shown.
    const ready = canSign(state, dirty || store.duration.pending, store.replaceForeign) && !!word && !!store.key && keyMatchesPlan();
    this.signButton.disabled = !ready || !wordMatches(this.word.value, word);
    this.bioButton.disabled = !ready;
    show(this.dirtyNote, state.phase === "verified" && dirty);
    if (dirty) this.editorDetails.open = true;
    // The list layout offers Apply only when something typed waits for it.
    if (this.applyButton && this.listLayout) show(this.applyButton, dirty);
  }

  update(): void {
    const state = store.request;
    const link = "link" in state ? state.link : null;
    const busy = requestBusy(state);
    this.title.textContent = t("section.plan");
    show(this.request, state.phase !== "empty" && state.phase !== "done");
    show(this.done, state.phase === "done");

    // The plan code.
    this.codeLabel.textContent = t("plan.label");
    if (document.activeElement !== this.codeInput || this.codeInput.value !== store.planCode) this.codeInput.value = store.planCode;
    this.codeInput.placeholder = t("request.paste");
    this.codeInput.disabled = busy;
    this.scanButton.textContent = t("plan.scan");
    show(this.scanButton, !!store.info?.mobile);
    this.scanButton.disabled = busy || store.scanning;
    this.openButton.textContent = state.phase === "verifying" ? t("status.working") : t("plan.open");
    this.openButton.setAttribute("aria-busy", String(state.phase === "verifying"));
    this.updateOpen();
    this.emptyHelp.textContent = t("plan.empty");
    show(this.emptyHelp, state.phase === "empty");

    // The plan.
    // Rebuilt only when the website changes (or the language).
    const originKey = link ? `${link.api} ${link.official} ${getLanguage()}` : "";
    if (this.origin.dataset.key !== originKey) {
      this.origin.dataset.key = originKey;
      // The app's own plan (Auto top-up section) comes from no website.
      this.origin.replaceChildren(link && link.api ? originChip(link.api, link.official) : "");
    }
    this.closeButton.setAttribute("aria-label", t("request.close"));
    this.closeButton.title = t("request.close");
    show(this.closeButton, !busy);
    const restore = link?.action === "restore";
    const session = "session" in state ? state.session : null;
    const bundle = session?.kind === "bundle";
    const bots = bundle ? (session.summaryData.bundle?.length ?? 0) : 0;
    const revokes = bundle ? (session.summaryData.bundleRevokes?.length ?? 0) : 0;
    this.heading.textContent = restore
      ? t("request.headingRestore")
      : link?.action === "revoke"
        ? t("request.headingRevoke")
        : bundle
          ? revokes
            ? t("request.headingModify")
            : t("request.headingBundle", { n: bots })
          : session?.kind === "topup"
            ? t("request.headingTopUp")
            : t("request.headingSign");
    this.lead.textContent = t("request.restoreLead");
    const nothing = !!session?.nothingToSign;
    show(this.lead, restore && !nothing);

    show(this.reviewStep, !!session);
    // A new plan: the blocks start as the owner last left them.
    if (!!session && !this.hadPlan) restoreFolds(this.allowedFold, this.rulesFold, this.detailsFold);
    this.hadPlan = !!session;
    this.reviewTitle.textContent =
      session?.kind === "revoke"
        ? t("step.reviewRevoke")
        : session?.kind === "restore"
          ? t("step.reviewRestore")
          : session?.kind === "topup"
            ? t("step.reviewTopUp")
            : t("step.reviewGrant");
    // Rendered from the verified data, again after a language change.
    const summaryKey = session ? [session.summaryData, getLanguage()] : null;
    if (!session) {
      this.summaryFor = null;
      renderSummary(this.summary, null);
      this.warnings.replaceChildren();
      this.plain.replaceChildren();
      this.rules.replaceChildren();
      this.bundleItems.replaceChildren();
      this.bundleRevokes.replaceChildren();
      this.hasRules = false;
    } else if (!Array.isArray(this.summaryFor) || this.summaryFor[0] !== summaryKey![0] || this.summaryFor[1] !== summaryKey![1]) {
      this.summaryFor = summaryKey;
      renderSummary(this.summary, session.summaryData);
      if (bundle) {
        // The website and chain warnings once, on top; then each bot's blocks.
        const first = session.summaryData.bundle?.[0] ?? null;
        renderPlain({ warnings: this.warnings, facts: h("div"), rules: h("div") }, { ...session.summaryData, kind: "grant", grant: first, bundle: undefined });
        this.plain.replaceChildren();
        this.rules.replaceChildren();
        this.hasRules = false;
        renderBundle(this.bundleItems, session.summaryData);
        renderBundleRevokes(this.bundleRevokes, session.summaryData);
      } else {
        this.bundleItems.replaceChildren();
        this.bundleRevokes.replaceChildren();
        this.hasRules = renderPlain({ warnings: this.warnings, facts: this.plain, rules: this.rules }, session.summaryData);
      }
    }
    this.rulesTitle.textContent = t("fold.rules");
    show(this.rulesFold, this.hasRules);
    show(this.allowedFold, !bundle);
    this.bundleNote.textContent = bundle ? t("bundle.note", { n: bots }) : "";
    // One bot's settings changed: the revocation's note says it all (one confirmation, the new grant first).
    show(this.bundleNote, bundle && !(revokes > 0 && bots === 1));
    show(this.bundleItems, bundle);
    show(this.bundleRevokes, bundle && revokes > 0);
    this.technicalSummary.textContent = t("request.technical");

    show(this.confirmStep, !!session && !nothing);
    this.nothing.textContent = t("request.alreadyConnected");
    show(this.nothing, nothing);
    this.confirmTitle.textContent = t("step.confirm");
    // Another platform's connection: the plain warning and the box (unticked for each new plan).
    const foreign = foreignOf(state);
    show(this.foreign, !!foreign && !nothing);
    this.foreignTitle.textContent = t("foreign.title");
    this.foreignBody.replaceChildren(document.createTextNode(t("foreign.body", { target: short(foreign ?? "") })));
    this.foreignLabel.textContent = t("foreign.confirm");
    this.foreignCheck.checked = store.replaceForeign;
    this.foreignCheck.disabled = state.phase !== "verified";
    this.needKey.textContent = t("sign.needKey");
    // While signing, the key is in use (it is wiped afterwards): not "load the key".
    show(this.needKey, !!session && !store.key && state.phase !== "signing");
    const mismatch = !!session && !!store.key && !keyMatchesPlan();
    show(this.wrongKey, mismatch);
    this.wrongKey.textContent = mismatch ? t("core.flow.wrongKey", { key: store.key!.address, owner: session!.summaryData.owner }) : "";
    // Phones with biometrics: the prompt first, the typed word as the other way.
    const biometric = biometricSigning();
    show(this.bioButton, biometric);
    const signing = state.phase === "signing";
    busyLabel(this.bioButton, signing ? t("sign.signing") : t(biometricSignKey()), signing && biometric);
    this.signButton.className = biometric ? "secondary wide" : "primary wide";
    if (session) this.wordLabel.textContent = t(biometric ? "sign.orType" : "sign.type", { word: session.confirmWord });
    this.word.disabled = state.phase !== "verified";
    busyLabel(this.signButton, signing ? t("sign.signing") : t("sign.button"), signing && !biometric);
    // A signing that hangs (a slow chain or website) can always be cancelled.
    show(this.cancelButton, signing);
    this.cancelButton.textContent = store.signCancelling ? t("sign.cancelling") : t("sign.cancel");
    this.cancelButton.disabled = store.signCancelling;
    show(this.cancelNote, signing && store.signCancelling);
    this.cancelNote.textContent = t("sign.cancelNote");
    this.dirtyNote.textContent = t("editor.dirty");

    const plan = session?.editor ?? null;
    // A website that sends its clock: the slider and the detailed values in one visible block;
    // an older website: the folded editor as before.
    const list = !!plan && !!durationWindow();
    const home = list ? this.details : this.editorBox;
    if (this.editorBody.parentElement !== home) home.appendChild(this.editorBody);
    if (list !== this.listLayout) {
      this.listLayout = list;
      this.editorFor = null;
    }
    this.updateDuration();
    // A bundle changes only the length (the slider); each grant's calls follow it on the website.
    show(this.editorDetails, !!plan && !list && !bundle);
    show(this.detailsFold, !!plan && list && !bundle);
    this.editorSummary.textContent = t("editor.title");
    this.detailsTitle.textContent = t("detail.title");
    // Folded, the details still say how many values differ from the website's recommendation.
    const customizedCount = plan?.customized?.length ?? 0;
    this.detailsCustomized.textContent = customizedCount ? t("fold.customized", { n: customizedCount }) : "";
    show(this.detailsCustomized, customizedCount > 0);
    const automatic = !!plan && autoCalls(plan);
    this.callsMode.textContent = t(store.editor.callsManual ? "editor.callsManual" : "editor.callsAuto");
    show(this.callsMode, automatic);
    this.callsRecommended.textContent = t("editor.callsRecommended");
    show(this.callsRecommended, automatic && store.editor.callsManual);
    const clamped = store.editor.callsClamped;
    this.callsClamped.textContent = clamped !== null ? t("editor.callsClamped", { max: formatNumber(clamped) }) : "";
    show(this.callsClamped, clamped !== null);
    // What the owner must see is not left folded (not remembered: the owner did not choose it).
    if (list && (clamped !== null || store.editor.error)) this.detailsFold.open = true;
    this.editorTitle.textContent = t("editor.intro");
    if (plan && (this.editorFor !== plan || this.editorLanguage !== getLanguage())) {
      // A new plan, or another language: build the fields again (typed values stay).
      this.editorFor = plan;
      this.editorLanguage = getLanguage();
      this.buildEditor(plan);
    } else if (!plan) {
      this.editorFor = null;
      this.editorBody.replaceChildren();
    }
    this.editorBody.querySelectorAll<HTMLInputElement | HTMLButtonElement | HTMLSelectElement>("input, button, select").forEach((element) => {
      element.disabled = state.phase !== "verified";
    });
    this.updateEditorNotes();
    this.updateSign();

    // Done.
    this.doneTitle.textContent = t("done.title");
    this.doneRestored.textContent = t("done.restored");
    show(this.doneRestored, state.phase === "done" && (state.result.kind === "restore" || link?.action === "restore"));
    this.doneBack.textContent = t("done.back");
    this.doneClose.textContent = t("common.close");
    if (state.phase === "done") {
      const items = state.result.items ?? [];
      if (items.length) {
        // A bundle: how many bots, then each transaction (each old grant revoked last).
        const grants = items.filter((item) => !item.revoked);
        const revoked = items.filter((item) => !!item.revoked);
        this.result.replaceChildren(
          h("span", {}, revoked.length ? t("result.bundleModified") : t("result.bundleDone", { n: items.length })),
          ...grants.map((item, index) => h("span", { class: "result-line", "data-testid": "result-item" }, t("result.bundleItem", { index: index + 1, tx: item.txHash, block: item.block }))),
          ...revoked.map((item) =>
            h("span", { class: "result-line", "data-testid": "result-revoke" }, t("result.bundleRevokeItem", { grant: item.revoked ?? "", tx: item.txHash, block: item.block })),
          ),
          h("span", {}, t(items.every((item) => item.reported) ? "result.reported" : "result.onChain")),
        );
      } else {
        this.result.replaceChildren(
          h("span", {}, t("result.done", { tx: state.result.txHash, block: state.result.block })),
          " ",
          h("span", {}, t(state.result.reported ? "result.reported" : "result.onChain")),
        );
      }
    }
    this.logTitle.textContent = t("status.progress");
    syncLog(this.logBox, store.logs.request);
    show(this.logTitle, store.logs.request.length > 0);
    show(this.logBox, store.logs.request.length > 0);
  }

  /** While the slider moves, the exact expiry line shows the expiry it gives (the plan follows after the pause). */
  private showSliderExpiry(): void {
    const window = durationWindow();
    const days = store.duration.days;
    if (!this.listLayout || !window || days === null) return;
    if (document.activeElement === this.dateInput || document.activeElement === this.timeInput) return;
    try {
      const { date, time } = expiryParts(untilOf(days, window), store.editor.zone);
      this.dateInput.value = date;
      this.timeInput.value = time;
      this.updateEditorNotes();
    } catch {
      // An unknown zone typed: the line follows once the plan is updated.
    }
  }

  /** The exact expiry typed in the detailed values and not applied yet, when it reads. */
  private typedUntil(): number | null {
    const fields = store.editor.fields;
    if (!fields || !editorDirty()) return null;
    try {
      return combineExpiry(fields.date, fields.time, fields.zone);
    } catch {
      return null;
    }
  }

  /** The slider: the days chosen (or the plan's), the expiry they give, the
   * estimate, the warnings, and whether the plan is being updated. */
  private updateDuration(): void {
    const state = store.request;
    const window = durationWindow();
    const plan = "session" in state ? state.session.editor : null;
    show(this.duration, !!window && !!plan);
    if (!window || !plan) return;
    const shown = this.typedUntil() ?? plan.validUntil;
    const days = store.duration.days ?? daysOf(shown, window);
    // The plan's own expiry while the slider rests; the chosen days' while it moves.
    const until = store.duration.days === null ? shown : untilOf(days, window);
    this.durationTitle.textContent = t("duration.title");
    // Day by day up to 90 days, then half a year, 1, 3, 5 and 10 years (as far as the website allows).
    const stops = stopsOf(window);
    this.durationStops = stops;
    // The value is the days day by day, then one step per long stop.
    this.durationSlider.min = String(stops[0]);
    this.durationSlider.max = String(stops[0] + stops.length - 1);
    // Not while the finger is on it: the value it shows is the one being chosen.
    if (document.activeElement !== this.durationSlider || store.duration.days === null) this.durationSlider.value = String(stops[0] + stopIndex(days, stops));
    const movable = state.phase === "verified" || state.phase === "applying";
    this.durationSlider.disabled = !movable;
    this.durationSlider.setAttribute("aria-label", t("duration.title"));
    this.durationSlider.setAttribute("aria-valuetext", durationText(days));
    this.durationDays.textContent = durationText(days);
    this.durationMin.textContent = durationUnit(stops[0]);
    this.durationMax.textContent = durationUnit(stops[stops.length - 1]);
    this.updateQuick(stops, days, movable);
    this.durationLongTerm.textContent = days >= LONG_TERM_DAYS ? t("duration.longTerm") : "";
    show(this.durationLongTerm, days >= LONG_TERM_DAYS);
    this.durationUntil.textContent = t("duration.until", { when: formatWhen(until) });
    const runs = runsIn(days, window);
    this.durationRuns.textContent = window.oneRun ? t("duration.oneRun") : runs !== null ? t("duration.runs", { n: formatNumber(runs) }) : "";
    show(this.durationRuns, window.oneRun || runs !== null);
    const limit = tooLong(until, window);
    this.durationLong.textContent = limit !== null ? t("duration.tooLong", { days: limit }) : "";
    show(this.durationLong, limit !== null);
    this.durationNote.textContent = t("duration.expiryNote");
    const busy = store.duration.pending || state.phase === "applying";
    this.durationBusy.textContent = busy ? t("duration.updating") : "";
    show(this.durationBusy, busy);
  }

  /** The quick choices: one button per long stop the slider has, the chosen one pressed. */
  private updateQuick(stops: number[], days: number, movable: boolean): void {
    const long = stops.filter((stop) => longStop(stop) !== null);
    const key = `${getLanguage()}|${long.join(",")}`;
    if (key !== this.durationQuickKey) {
      this.durationQuickKey = key;
      this.durationQuick.replaceChildren(
        ...long.map((stop) => {
          const button = h("button", { type: "button", class: "duration-chip", "data-testid": `duration-chip-${stop}`, "data-days": String(stop) }, durationUnit(stop));
          button.addEventListener("click", () => {
            setDuration(stop);
            this.showSliderExpiry();
          });
          return button;
        }),
      );
    }
    this.durationQuick.setAttribute("aria-label", t("duration.quick"));
    for (const button of this.durationQuick.querySelectorAll<HTMLButtonElement>("button")) {
      button.disabled = !movable;
      button.setAttribute("aria-pressed", String(Number(button.dataset.days) === days));
    }
    show(this.durationQuick, long.length > 0);
  }

  // ---------------------------------------------------------------- editor

  private dateInput = h("input", { type: "date", "data-testid": "edit-date" });
  private timeInput = h("input", { type: "time", step: 1, "data-testid": "edit-time" });
  private zoneInput = h("input", { type: "text", list: "helix-zones", "data-testid": "edit-zone", class: "zone" });
  private callsInput = h("input", { type: "text", inputmode: "numeric", class: "short", "data-testid": "edit-calls" });
  private editorLanguage = "";
  private ruleInputs: { perCall: HTMLInputElement; perDay: HTMLInputElement }[] = [];
  private echo = h("div", { class: "muted small", "data-testid": "edit-echo" });
  private editError = h("div", { class: "error-text", "data-testid": "edit-error" });

  private fields(): Fields {
    return {
      date: this.dateInput.value,
      time: this.timeInput.value,
      zone: isLocalZone(this.zoneInput.value) ? LOCAL : this.zoneInput.value,
      calls: this.callsInput.value,
      rules: this.ruleInputs.map((row) => ({ maxPerCall: row.perCall.value, maxPerDay: row.perDay.value })),
    };
  }

  private onEdit = (event?: Event) => {
    // A call count typed by hand no longer follows the days.
    if (event?.target === this.callsInput) markCallsManual();
    editorChanged(this.fields());
    this.updateEditorNotes();
    // A typed exact expiry moves the slider to its days.
    this.updateDuration();
    this.updateSign();
  };

  private buildEditor(plan: EditorPlan): void {
    const fields = store.editor.fields ?? fieldsOf(plan, store.editor.zone);
    // "Customized" next to each value the website says differs from its recommendation.
    const customized = new Set(plan.customized ?? []);
    const mark = (name: string) =>
      customized.has(name) ? h("span", { class: "custom-mark", "data-testid": `custom-${name}` }, t("editor.customized")) : null;
    this.dateInput.value = fields?.date ?? "";
    this.timeInput.value = fields?.time ?? "";
    this.zoneInput.value = isLocalZone(store.editor.zone) ? t("editor.zoneLocal") : store.editor.zone;
    this.callsInput.value = fields?.calls ?? String(plan.remainingCalls);
    const zones = h("datalist", { id: "helix-zones" }, ZONES.map((zone) => h("option", { value: zone === LOCAL ? t("editor.zoneLocal") : zone })));
    for (const input of [this.dateInput, this.timeInput, this.zoneInput, this.callsInput]) {
      input.oninput = this.onEdit;
      input.onkeydown = (event) => {
        if ((event as KeyboardEvent).key === "Enter") void applyEdit();
      };
    }
    this.zoneInput.onchange = () => {
      // Changing only the zone re-shows the same moment in that zone.
      const previous = store.editor.zone;
      const zone = isLocalZone(this.zoneInput.value) ? LOCAL : this.zoneInput.value;
      try {
        const moment = combineExpiry(this.dateInput.value, this.timeInput.value, previous);
        store.editor.zone = zone;
        const { date, time } = expiryParts(moment, zone);
        this.dateInput.value = date;
        this.timeInput.value = time;
      } catch {
        store.editor.zone = zone;
      }
      this.onEdit();
    };
    const rows = plan.rules.map((rule, position) => {
      const value = fields?.rules[position];
      // A counted rule (Origin claims) is one call per call: only its daily cap is edited.
      const perCall = h("input", {
        type: "text", inputmode: "decimal", value: rule.counted ? rule.maxPerCall : value?.maxPerCall ?? rule.maxPerCall,
        readOnly: rule.counted === true, "data-testid": `edit-call-${position}`,
      });
      const perDay = h("input", { type: "text", inputmode: "decimal", value: value?.maxPerDay ?? rule.maxPerDay, "data-testid": `edit-day-${position}` });
      for (const input of [perCall, perDay]) {
        input.oninput = this.onEdit;
        input.onkeydown = (event) => {
          if ((event as KeyboardEvent).key === "Enter") void applyEdit();
        };
      }
      return { rule, perCall, perDay };
    });
    this.ruleInputs = rows.map(({ perCall, perDay }) => ({ perCall, perDay }));
    const range = (bound?: { min: number | string; max: number | string }) =>
      bound ? h("span", { class: "muted small" }, t("editor.range", { min: bound.min, max: bound.max })) : null;
    const ruleName = (rule: EditorPlan["rules"][number], position: number) =>
      // Method names repeat across kinds and contracts: the target tells them apart.
      rule.targetName
        ? t("editor.ruleNameOn", { index: position + 1, method: rule.method, target: rule.targetName, unit: unitName(rule.unit) })
        : t("editor.ruleName", { index: position + 1, method: rule.method, unit: unitName(rule.unit) });
    const defaults = h(
      "button",
      { type: "button", class: "secondary", onclick: () => void editorDefaults(), "data-testid": "edit-defaults" },
      // With the website's recommendations: one button puts every value back to them.
      t(autoCalls(plan) ? "editor.resetAll" : "editor.defaults"),
    );
    this.applyButton = h("button", { type: "button", class: "primary", onclick: () => void applyEdit(), "data-testid": "edit-apply" }, t("editor.apply"));
    if (this.listLayout) {
      // One "name: value" line per value, each editable in place; one per line on a phone.
      const line = (label: string, ...value: (Node | null)[]) =>
        h("label", { class: "field detail-line" }, h("span", { class: "field-label detail-label" }, label), h("span", { class: "detail-value" }, ...value));
      // A token symbol is data (DAI, LGNS); "calls" and "lock IDs" are translated.
      const unit = (rule: EditorPlan["rules"][number]) =>
        h("span", { class: "detail-unit", "data-raw": unitName(rule.unit) === rule.unit ? "" : undefined }, unitName(rule.unit));
      this.editorBody.replaceChildren(
        line(t("detail.expiry"), this.dateInput, this.timeInput, this.zoneInput, zones, mark("validUntil")),
        this.echo,
        line(t("detail.calls"), this.callsInput, mark("remainingCalls")),
        h("div", { class: "calls-mode" }, this.callsMode, this.callsRecommended),
        this.callsClamped,
        h("p", { class: "field-help", "data-testid": "edit-calls-help" }, t("editor.callsHelp")),
        ...rows.map(({ rule, perCall, perDay }, position) =>
          h(
            "div",
            { class: "detail-rule", "data-testid": `detail-rule-${position}` },
            h("p", { class: "detail-rule-name" }, ruleName(rule, position)),
            line(t("detail.perCall"), perCall, unit(rule), range(rule.bounds?.maxPerCall), mark(`rules[${rule.index}].maxPerCall`)),
            line(t("detail.perDay"), perDay, unit(rule), range(rule.bounds?.maxPerDay), mark(`rules[${rule.index}].maxPerDay`)),
          ),
        ),
        h("div", { class: "row wrap detail-actions" }, this.applyButton, defaults),
        this.editError,
      );
      store.editor.fields = this.fields();
      this.updateEditorNotes();
      this.updateSign();
      return;
    }
    const table = h(
      "div",
      { class: "rules" },
      h("div", { class: "rules-head muted small" }, h("span", {}, t("editor.rule")), h("span", {}, t("editor.perCall")), h("span", {}, t("editor.perDay"))),
      rows.map(({ rule, perCall, perDay }, position) =>
        h(
          "div",
          { class: "rules-row" },
          h("span", { class: "rule-name" }, ruleName(rule, position)),
          h("span", { class: "cap" }, perCall, range(rule.bounds?.maxPerCall), mark(`rules[${rule.index}].maxPerCall`)),
          h("span", { class: "cap" }, perDay, range(rule.bounds?.maxPerDay), mark(`rules[${rule.index}].maxPerDay`)),
        ),
      ),
    );
    this.editorBody.replaceChildren(
      h(
        "div",
        { class: "row wrap editor-top" },
        field(t("editor.expires"), this.dateInput, mark("validUntil")),
        field(t("editor.time"), this.timeInput),
        field(t("editor.zone"), this.zoneInput, zones),
        field(t("editor.calls"), this.callsInput, [
          mark("remainingCalls"),
          h("span", { class: "field-help", "data-testid": "edit-calls-help" }, t("editor.callsHelp")),
        ]),
        h("span", { class: "spacer" }),
        defaults,
        this.applyButton,
      ),
      h("div", { class: "calls-mode" }, this.callsMode, this.callsRecommended),
      this.callsClamped,
      this.echo,
      table,
      this.editError,
    );
    // Rebuilt for a new plan or language: the fields stay, so does a website refusal shown for them.
    store.editor.fields = this.fields();
    this.updateEditorNotes();
    this.updateSign();
  }

  private updateEditorNotes(): void {
    const state = store.request;
    const plan = "session" in state ? state.session.editor : null;
    if (!plan) return;
    const fields = this.fields();
    const lines: string[] = [];
    try {
      const moment = combineExpiry(fields.date, fields.time, fields.zone);
      lines.push(t("editor.echo", { utc: formatDate(moment, "UTC"), local: formatDate(moment, "local") }));
    } catch (error) {
      if (error instanceof EditError) lines.push(t(error.key, error.params));
    }
    const until = plan.bounds?.validUntil;
    if (until) {
      lines.push(t("editor.allowed", { min: formatDate(Number(until.min), "UTC") + " UTC", max: formatDate(Number(until.max), "UTC") + " UTC" }));
    }
    const calls = plan.bounds?.remainingCalls;
    if (calls) lines.push(t("editor.callsAllowed", { min: formatNumber(Number(calls.min)), max: formatNumber(Number(calls.max)) }));
    this.echo.replaceChildren(...lines.map((line) => h("div", {}, line)));
    let problems: Parts[] = store.editor.error ? [noteParts(store.editor.error)] : [];
    if (!problems.length) {
      try {
        const request = buildRequest(plan, fields);
        problems = outOfRange(plan, request).map((item) => tParts(item.key, item.params));
      } catch (error) {
        if (error instanceof EditError) problems = [tParts(error.key, error.params)];
      }
    }
    if (state.phase === "applying") problems = [{ text: t("editor.applying"), raw: [] }];
    this.editError.replaceChildren(...problems.map((parts) => h("div", {}, partsNodes(parts))));
  }
}
