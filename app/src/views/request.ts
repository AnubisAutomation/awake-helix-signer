// The request screen. Without a request: the idle screen (start from the
// website; a pasted link or plan code as a fallback). With one: a single card
// that goes 1. your key -> 2. review (plain words first; adjust the grant;
// the full decoded summary under "technical details") -> 3. type the word and
// sign -> done.
import type { Summary } from "../api";
import { applyEdit, closeRequest, editorChanged, editorDefaults, editorDirty, handleUrl, sign, store, verify } from "../app";
import { field, h } from "../dom";
import { buildRequest, combineExpiry, EditError, expiryParts, fieldsOf, isLocalZone, LOCAL, outOfRange, ZONES, type EditorPlan, type Fields } from "../editor";
import { formatDate, formatNumber, getLanguage, t, tParts, unitName, type Parts } from "../i18n";
import { canSign, isComposingEnter, requestBusy, wordMatches } from "../machines";
import { plainSummary } from "../summary";
import { noteParts, partsNodes, renderSummary, show, syncLog } from "./common";
import type { KeyPanel } from "./key";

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
  readonly root = h("section", { class: "page", "data-testid": "page-request" });

  // Idle: no request.
  private idle = h("div", { class: "idle", "data-testid": "idle" });
  private idleTitle = h("h1", {});
  private idleBody = h("p", { class: "lead" });
  private idleSite = h("p", { class: "muted small", "data-testid": "site-line" });
  private idleMessage = h("p", { class: "message error-text", "data-testid": "idle-message" });
  private pasteBox = h("details", { class: "paste-box" });
  private pasteSummary = h("summary", {});
  private pasteInput = h("input", { type: "text", spellcheck: false, autocomplete: "off", "data-testid": "paste-input" });
  private pasteButton = h("button", { type: "button", class: "secondary", "data-testid": "paste-open" });

  // A request.
  private request = h("div", { class: "request", "data-testid": "request" });
  private origin = h("div", { class: "origin-row" });
  private closeButton = h("button", { type: "button", class: "icon-button", onclick: () => void closeRequest(), "data-testid": "request-close" }, "×");
  private heading = h("h1", { "data-testid": "request-heading" });
  private keyStep = h("div", { class: "step" });
  private keyTitle = h("h2", { class: "step-title" });
  private keySlot = h("div", {});
  private loadButton = h("button", { type: "button", class: "primary wide", onclick: () => void verify(), "data-testid": "request-load" });
  private reviewStep = h("div", { class: "step" });
  private reviewTitle = h("h2", { class: "step-title" });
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
  private logTitle = h("h3", { class: "small-title" });
  private logBox = h("div", { class: "log", "data-testid": "request-log" });
  private confirmStep = h("div", { class: "step" });
  private confirmTitle = h("h2", { class: "step-title" });
  private wordLabel = h("span", { class: "field-label" });
  private word = h("input", { type: "text", autocomplete: "off", autocapitalize: "characters", spellcheck: false, class: "word", "data-testid": "confirm-word" });
  private signButton = h("button", { type: "button", class: "primary wide", "data-testid": "sign" });
  private dirtyNote = h("p", { class: "hint warning" });
  private notice = h("p", { class: "notice", "data-testid": "notice" });

  // Done.
  private done = h("div", { class: "done", "data-testid": "done" });
  private doneTitle = h("h1", {});
  private result = h("p", { class: "result", "data-testid": "result" });
  private doneBack = h("p", { class: "lead" });
  private doneClose = h("button", { type: "button", class: "primary", onclick: () => void closeRequest(), "data-testid": "done-close" });

  constructor(private keys: KeyPanel) {
    this.pasteButton.addEventListener("click", () => this.paste());
    this.pasteInput.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !isComposingEnter(event)) this.paste();
    });
    this.signButton.addEventListener("click", () => void this.sign());
    this.word.addEventListener("input", () => this.updateSign());
    this.word.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !isComposingEnter(event)) void this.sign();
    });
    this.pasteBox.append(this.pasteSummary, h("div", { class: "row paste" }, this.pasteInput, this.pasteButton));
    this.idle.append(
      h("div", { class: "idle-mark", "aria-hidden": "true" }),
      this.idleTitle,
      this.idleBody,
      this.idleMessage,
      this.idleSite,
      this.pasteBox,
    );
    this.keyStep.append(this.keyTitle, this.keySlot, this.loadButton);
    this.editorBox.append(this.editorTitle, this.editorBody);
    this.editorDetails.append(this.editorSummary, this.editorBox);
    this.technical.append(this.technicalSummary, this.summary, this.logTitle, this.logBox);
    this.reviewStep.append(this.reviewTitle, this.plain, this.editorDetails, this.technical);
    this.confirmStep.append(this.confirmTitle, h("label", { class: "field" }, this.wordLabel, this.word), this.dirtyNote, this.signButton);
    this.request.append(
      h("div", { class: "request-head" }, this.origin, h("span", { class: "spacer" }), this.closeButton),
      this.heading,
      this.keyStep,
      this.reviewStep,
      this.notice,
      this.confirmStep,
    );
    this.done.append(h("div", { class: "done-mark", "aria-hidden": "true" }), this.doneTitle, this.result, this.doneBack, this.doneClose);
    this.root.append(this.idle, this.request, this.done);
    this.update();
  }

  private paste(): void {
    const value = this.pasteInput.value;
    this.pasteInput.value = "";
    void handleUrl(value);
  }

  private async sign(): Promise<void> {
    const typed = this.word.value;
    if (await sign(typed)) this.word.value = "";
  }

  private updateSign(): void {
    const state = store.request;
    const dirty = editorDirty();
    // Enabled once the typed word matches (full-width, case and spaces aside).
    const word = state.phase === "verified" ? state.session.confirmWord : "";
    this.signButton.disabled = !canSign(state, dirty) || !word || !wordMatches(this.word.value, word);
    show(this.dirtyNote, state.phase === "verified" && dirty);
    if (dirty) this.editorDetails.open = true;
  }

  update(): void {
    const state = store.request;
    const link = "link" in state ? state.link : null;
    const busy = requestBusy(state);
    const active = store.screen === "request";
    show(this.idle, state.phase === "empty");
    show(this.request, state.phase !== "empty" && state.phase !== "done");
    show(this.done, state.phase === "done");

    // Idle.
    this.idleTitle.textContent = t("idle.title");
    this.idleBody.textContent = t("idle.body");
    const api = store.link?.api ?? store.info?.defaultApi ?? "";
    this.idleSite.textContent = api ? t("app.website", { api }) : "";
    const message = state.phase === "empty" ? state.message : undefined;
    show(this.idleMessage, !!message);
    this.idleMessage.replaceChildren(...partsNodes(noteParts(message)));
    this.pasteSummary.textContent = t("idle.paste");
    this.pasteInput.placeholder = t("request.paste");
    this.pasteButton.textContent = t("request.open");

    // The request.
    this.origin.replaceChildren(link ? originChip(link.api, link.official) : "");
    this.closeButton.setAttribute("aria-label", t("request.close"));
    this.closeButton.title = t("request.close");
    show(this.closeButton, !busy);
    this.heading.textContent = link?.action === "revoke" ? t("request.headingRevoke") : t("request.headingSign");
    const session = "session" in state ? state.session : null;

    this.keyTitle.textContent = t("step.key");
    if (active && state.phase !== "empty" && state.phase !== "done" && this.keys.root.parentElement !== this.keySlot) this.keySlot.appendChild(this.keys.root);
    show(this.loadButton, state.phase === "ready" || state.phase === "verifying");
    this.loadButton.disabled = state.phase === "verifying" || store.keyBusy;
    this.loadButton.textContent = state.phase === "verifying" || store.keyBusy ? t("status.working") : store.key ? t("request.verify") : t("request.load");
    this.loadButton.setAttribute("aria-busy", String(state.phase === "verifying"));

    show(this.reviewStep, !!session);
    this.reviewTitle.textContent = session?.kind === "revoke" ? t("step.reviewRevoke") : t("step.reviewGrant");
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

    show(this.confirmStep, !!session);
    this.confirmTitle.textContent = t("step.confirm");
    if (session) this.wordLabel.textContent = t("sign.type", { word: session.confirmWord });
    this.word.disabled = state.phase !== "verified";
    this.signButton.textContent = state.phase === "signing" ? t("sign.signing") : t("sign.button");
    this.signButton.setAttribute("aria-busy", String(state.phase === "signing"));
    this.dirtyNote.textContent = t("editor.dirty");
    show(this.notice, !!store.notice);
    this.notice.className = `notice ${store.notice?.tone ?? "info"}`;
    this.notice.replaceChildren(...partsNodes(noteParts(store.notice)));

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
