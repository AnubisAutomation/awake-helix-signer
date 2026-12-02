// The New grant section (always shown, second): the plan code field (filled
// by a plan code opened from the website, pasted, or scanned as a QR code on a
// phone). A plan is fetched and verified without the key: plain words first,
// "Adjust this grant" and the full decoded summary folded below; signing needs
// the loaded key (the plan's account) and the typed word, and, when the wallet
// is connected to another platform, the box that replaces that connection.
// A restore plan code (another platform took the wallet) opens here too.
// Then: done.
import type { Summary } from "../api";
import {
  applyEdit,
  closeRequest,
  editorChanged,
  editorDefaults,
  editorDirty,
  keyMatchesPlan,
  openPlanCode,
  scanPlanCode,
  setPlanCode,
  setReplaceForeign,
  sign,
  store,
} from "../app";
import { field, h } from "../dom";
import { buildRequest, combineExpiry, EditError, expiryParts, fieldsOf, isLocalZone, LOCAL, outOfRange, ZONES, type EditorPlan, type Fields } from "../editor";
import { formatDate, formatNumber, getLanguage, t, tParts, unitName, type Parts } from "../i18n";
import { canSign, foreignOf, isComposingEnter, requestBusy, wordMatches } from "../machines";
import { short } from "../links";
import { plainSummary } from "../summary";
import { noteParts, partsNodes, renderSummary, show, syncLog } from "./common";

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

/** The plain summary: warnings, the facts, the calls the bot may make, the note. */
export function renderPlain(box: HTMLElement, summary: Summary): void {
  const plain = plainSummary(summary);
  const parts: (HTMLElement | null)[] = [
    ...plain.warnings.map((text) => h("p", { class: "alert" }, text)),
    h(
      "dl",
      { class: "facts" },
      plain.facts.map((fact) => h("div", { class: "fact" }, h("dt", {}, fact.label), h("dd", { class: fact.data ? "mono" : "", "data-raw": fact.data ? "" : undefined }, fact.value))),
    ),
    plain.rules.length ? h("h3", { class: "rules-title" }, t("plain.allowed")) : null,
    plain.rules.length
      ? h(
          "ol",
          { class: "plain-rules" },
          plain.rules.map((rule) => h("li", {}, h("strong", {}, rule.name), rule.details.map((detail) => h("span", { class: "rule-detail" }, detail)))),
        )
      : null,
    plain.note ? h("p", { class: "hint" }, plain.note) : null,
  ];
  box.replaceChildren(...parts.filter((part): part is HTMLElement => part !== null));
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
  private reviewTitle = h("h4", { class: "step-title" });
  private plain = h("div", { class: "plain", "data-testid": "plain-summary" });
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
  /** A restore of a wallet already connected: nothing to sign. */
  private nothing = h("p", { class: "notice ok", "data-testid": "nothing-to-sign" });
  private wrongKey = h("p", { class: "alert", "data-testid": "sign-wrong-key" });
  private wordLabel = h("span", { class: "field-label" });
  private word = h("input", { type: "text", autocomplete: "off", autocapitalize: "characters", spellcheck: false, class: "word", "data-testid": "confirm-word" });
  private signButton = h("button", { type: "button", class: "primary wide", "data-testid": "sign" });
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
    this.foreignCheck.addEventListener("change", () => setReplaceForeign(this.foreignCheck.checked));
    this.foreign.append(this.foreignTitle, this.foreignBody, h("label", { class: "check" }, this.foreignCheck, this.foreignLabel));
    this.word.addEventListener("input", () => this.updateSign());
    this.word.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !isComposingEnter(event)) void this.sign();
    });
    this.editorBox.append(this.editorTitle, this.editorBody);
    this.editorDetails.append(this.editorSummary, this.editorBox);
    this.technical.append(this.technicalSummary, this.summary, this.logTitle, this.logBox);
    this.reviewStep.append(this.reviewTitle, this.plain, this.editorDetails, this.technical);
    this.confirmStep.append(
      this.confirmTitle,
      this.needKey,
      this.wrongKey,
      this.foreign,
      h("label", { class: "field" }, this.wordLabel, this.word),
      this.dirtyNote,
      this.signButton,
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

  private updateOpen(): void {
    this.openButton.disabled = requestBusy(store.request) || !store.planCode.trim();
  }

  private updateSign(): void {
    const state = store.request;
    const dirty = editorDirty();
    // Enabled once a key is loaded (the plan's account) and the typed word matches.
    const word = state.phase === "verified" ? state.session.confirmWord : "";
    this.signButton.disabled =
      !canSign(state, dirty, store.replaceForeign) || !word || !store.key || !keyMatchesPlan() || !wordMatches(this.word.value, word);
    show(this.dirtyNote, state.phase === "verified" && dirty);
    if (dirty) this.editorDetails.open = true;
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
      this.origin.replaceChildren(link ? originChip(link.api, link.official) : "");
    }
    this.closeButton.setAttribute("aria-label", t("request.close"));
    this.closeButton.title = t("request.close");
    show(this.closeButton, !busy);
    const restore = link?.action === "restore";
    this.heading.textContent = restore ? t("request.headingRestore") : link?.action === "revoke" ? t("request.headingRevoke") : t("request.headingSign");
    this.lead.textContent = t("request.restoreLead");
    const session = "session" in state ? state.session : null;
    const nothing = !!session?.nothingToSign;
    show(this.lead, restore && !nothing);

    show(this.reviewStep, !!session);
    this.reviewTitle.textContent =
      session?.kind === "revoke" ? t("step.reviewRevoke") : session?.kind === "restore" ? t("step.reviewRestore") : t("step.reviewGrant");
    // Rendered from the verified data, again after a language change.
    const summaryKey = session ? [session.summaryData, getLanguage()] : null;
    if (!session) {
      this.summaryFor = null;
      renderSummary(this.summary, null);
      this.plain.replaceChildren();
    } else if (!Array.isArray(this.summaryFor) || this.summaryFor[0] !== summaryKey![0] || this.summaryFor[1] !== summaryKey![1]) {
      this.summaryFor = summaryKey;
      renderSummary(this.summary, session.summaryData);
      renderPlain(this.plain, session.summaryData);
    }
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
    show(this.needKey, !!session && !store.key);
    const mismatch = !!session && !!store.key && !keyMatchesPlan();
    show(this.wrongKey, mismatch);
    this.wrongKey.textContent = mismatch ? t("core.flow.wrongKey", { key: store.key!.address, owner: session!.summaryData.owner }) : "";
    if (session) this.wordLabel.textContent = t("sign.type", { word: session.confirmWord });
    this.word.disabled = state.phase !== "verified";
    this.signButton.textContent = state.phase === "signing" ? t("sign.signing") : t("sign.button");
    this.signButton.setAttribute("aria-busy", String(state.phase === "signing"));
    this.dirtyNote.textContent = t("editor.dirty");

    const plan = session?.editor ?? null;
    show(this.editorDetails, !!plan);
    this.editorSummary.textContent = t("editor.title");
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
      this.result.replaceChildren(
        h("span", {}, t("result.done", { tx: state.result.txHash, block: state.result.block })),
        " ",
        h("span", {}, t(state.result.reported ? "result.reported" : "result.onChain")),
      );
    }
    this.logTitle.textContent = t("status.progress");
    syncLog(this.logBox, store.logs.request);
    show(this.logTitle, store.logs.request.length > 0);
    show(this.logBox, store.logs.request.length > 0);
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

  private onEdit = () => {
    editorChanged(this.fields());
    this.updateEditorNotes();
    this.updateSign();
  };

  private buildEditor(plan: EditorPlan): void {
    const fields = store.editor.fields ?? fieldsOf(plan, store.editor.zone);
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
    const table = h(
      "div",
      { class: "rules" },
      h("div", { class: "rules-head muted small" }, h("span", {}, t("editor.rule")), h("span", {}, t("editor.perCall")), h("span", {}, t("editor.perDay"))),
      rows.map(({ rule, perCall, perDay }, position) =>
        h(
          "div",
          { class: "rules-row" },
          h(
            "span",
            { class: "rule-name" },
            // Method names repeat across kinds and contracts: the target tells them apart.
            rule.targetName
              ? t("editor.ruleNameOn", { index: position + 1, method: rule.method, target: rule.targetName, unit: unitName(rule.unit) })
              : t("editor.ruleName", { index: position + 1, method: rule.method, unit: unitName(rule.unit) }),
          ),
          h("span", { class: "cap" }, perCall, range(rule.bounds?.maxPerCall)),
          h("span", { class: "cap" }, perDay, range(rule.bounds?.maxPerDay)),
        ),
      ),
    );
    this.editorBody.replaceChildren(
      h(
        "div",
        { class: "row wrap editor-top" },
        field(t("editor.expires"), this.dateInput),
        field(t("editor.time"), this.timeInput),
        field(t("editor.zone"), this.zoneInput, zones),
        field(t("editor.calls"), this.callsInput, h("span", { class: "field-help", "data-testid": "edit-calls-help" }, t("editor.callsHelp"))),
        h("span", { class: "spacer" }),
        h("button", { type: "button", class: "secondary", onclick: () => void editorDefaults(), "data-testid": "edit-defaults" }, t("editor.defaults")),
        h("button", { type: "button", onclick: () => void applyEdit(), "data-testid": "edit-apply" }, t("editor.apply")),
      ),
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
