// The revoke-grants request (anubisauto://grants from the website's "Revoke
// all"): sign in by signing the login challenge locally, list the account's
// grants, tick the ones to revoke (or all active ones), type REVOKE. Only
// reachable from that link; new grants are always started on the website.
import type { GrantRow } from "../api";
import { cancelRevoke, closeGrants, confirmRevoke, loadGrants, prepareRevoke, store, toggleGrant } from "../app";
import { h } from "../dom";
import { formatDate, formatNumber, getLanguage, t } from "../i18n";
import { short } from "../links";
import { grantsBusy, grantsButtons, isComposingEnter, wordMatches } from "../machines";
import type { KeyPanel } from "./key";
import { originChip } from "./request";
import { show, syncLog } from "./common";

// Statuses the website sends; a newer one renders with a neutral label.
export const STATUS_KEYS = new Set(["active", "not_yet_valid", "inactive", "expired", "revoked", "exhausted", "unavailable", "missing"]);

export function statusText(status: string): string {
  if (STATUS_KEYS.has(status)) return t(`grants.status.${status}`);
  const shown = status.replace(/[^\w -]/g, "").replace(/_/g, " ").trim().slice(0, 40);
  return t("grants.status.unknown", { status: shown || "?" });
}

/** CSS class of a row's status: known statuses only, anything else is neutral. */
export function statusClass(status: string): string {
  return STATUS_KEYS.has(status) ? `status-${status}` : "status-other";
}

/** The linked bot in words: its script name and ID are data, the rest is translated. */
export function botText(row: GrantRow): string {
  const name = row.botScript || t("grants.bot.unnamed");
  switch (row.botState) {
    case "none":
      return t("grants.bot.none");
    case "unknown":
      return t("grants.bot.unknown");
    case "deleted":
      return t("grants.bot.deleted", { name });
    case "running":
      return t("grants.bot.running", { name, id: row.botId || "?" });
    case "stopped":
      return t("grants.bot.stopped", { name, id: row.botId || "?" });
    default:
      // An older backend sends only the English text.
      return row.bot;
  }
}

/** Explanations for the statuses shown (dormant, foreign delegation, read failure, never installed). */
export function statusNotes(rows: readonly GrantRow[]): string[] {
  const notes: string[] = [];
  if (rows.some((row) => row.status === "inactive" && row.notRevocableReason !== "otherDelegation")) notes.push(t("grants.note.inactive"));
  if (rows.some((row) => row.notRevocableReason === "otherDelegation")) notes.push(t("grants.note.otherDelegation"));
  if (rows.some((row) => row.status === "unavailable")) notes.push(t("grants.note.unavailable"));
  if (rows.some((row) => row.status === "missing")) notes.push(t("grants.note.missing"));
  return notes;
}

export class GrantsView {
  readonly root = h("section", { class: "page", "data-testid": "page-grants" });
  private origin = h("div", { class: "origin-row" });
  private closeButton = h("button", { type: "button", class: "icon-button", onclick: () => void closeGrants(), "data-testid": "grants-close" }, "×");
  private heading = h("h1", { "data-testid": "grants-heading" });
  private help = h("p", { class: "lead" });
  private keyStep = h("div", { class: "step" });
  private keyTitle = h("h2", { class: "step-title" });
  private keySlot = h("div", {});
  private loadButton = h("button", { type: "button", class: "primary wide", onclick: () => void loadGrants(), "data-testid": "grants-load" });
  private listStep = h("div", { class: "step" });
  private listTitle = h("h2", { class: "step-title" });
  private refreshButton = h("button", { type: "button", class: "link-button", onclick: () => void loadGrants(), "data-testid": "grants-refresh" });
  private scan = h("p", { class: "hint", "data-testid": "grants-scan" });
  private table = h("div", { class: "grant-list", role: "list", "data-testid": "grants-table" });
  private listed: unknown = null;
  private empty = h("p", { class: "muted", "data-testid": "grants-empty" });
  private notes = h("div", { class: "grants-notes", "data-testid": "grants-notes" });
  private callsHelp = h("p", { class: "hint", "data-testid": "grants-calls-help" });
  private revokeButton = h("button", { type: "button", class: "secondary", onclick: () => void prepareRevoke(false), "data-testid": "grants-revoke-selected" });
  private revokeAllButton = h("button", { type: "button", class: "secondary", onclick: () => void prepareRevoke(true), "data-testid": "grants-revoke-all" });
  private confirmStep = h("div", { class: "step", "data-testid": "grants-confirm-step" });
  private confirmTitle = h("h2", { class: "step-title" });
  private confirmText = h("p", { class: "lead" });
  private wordLabel = h("span", { class: "field-label" });
  private word = h("input", { type: "text", autocomplete: "off", autocapitalize: "characters", spellcheck: false, class: "word", "data-testid": "grants-word" });
  private confirmButton = h("button", { type: "button", class: "primary", "data-testid": "grants-confirm" });
  private cancelButton = h("button", { type: "button", class: "secondary", onclick: () => void cancelRevoke(), "data-testid": "grants-cancel" });
  private progress = h("progress", { max: 1, value: 0, "data-testid": "grants-progress" });
  private technical = h("details", { class: "section", "data-testid": "grants-technical" });
  private technicalSummary = h("summary", {});
  private logBox = h("div", { class: "log", "data-testid": "grants-log" });

  constructor(private keys: KeyPanel) {
    this.confirmButton.addEventListener("click", () => void this.confirm());
    this.word.addEventListener("input", () => this.update());
    this.word.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !isComposingEnter(event)) void this.confirm();
    });
    this.keyStep.append(this.keyTitle, this.keySlot, this.loadButton);
    this.listStep.append(
      h("div", { class: "row" }, this.listTitle, h("span", { class: "spacer" }), this.refreshButton),
      this.scan,
      this.table,
      this.empty,
      this.notes,
      this.callsHelp,
      h("div", { class: "row wrap actions" }, this.revokeButton, this.revokeAllButton),
    );
    this.confirmStep.append(
      this.confirmTitle,
      this.confirmText,
      h("label", { class: "field" }, this.wordLabel, this.word),
      h("div", { class: "row wrap actions" }, this.confirmButton, this.cancelButton),
      this.progress,
    );
    this.technical.append(this.technicalSummary, this.logBox);
    this.root.append(
      h("div", { class: "request-head" }, this.origin, h("span", { class: "spacer" }), this.closeButton),
      this.heading,
      this.help,
      this.keyStep,
      this.listStep,
      this.confirmStep,
      this.technical,
    );
    this.update();
  }

  private async confirm(): Promise<void> {
    // Keep what was typed when it is refused, so it can be corrected.
    if (await confirmRevoke(this.word.value)) this.word.value = "";
  }

  private row(row: GrantRow): HTMLElement {
    const until = row.validUntil ? formatDate(row.validUntil, "local") : "-";
    const select = h("input", {
      type: "checkbox",
      value: row.grantId,
      checked: store.grants.selected.includes(row.grantId),
      disabled: !row.revocable,
      "aria-label": t("grants.select", { grant: short(row.grantId) }),
      onchange: () => toggleGrant(row.grantId),
      "data-testid": `grant-select-${row.grantId}`,
    });
    // Key, dates, counts and IDs are data; status and bot are words.
    const fact = (column: string, value: string, data: boolean) =>
      h("span", { class: "grant-fact" }, h("span", { class: "fact-label" }, t(`grants.col.${column}`)), h("span", { class: data ? "mono" : "", "data-raw": data ? "" : undefined }, value));
    return h(
      "label",
      { class: `grant-card ${statusClass(row.status)}`, role: "listitem", "data-testid": "grant-row", "data-grant": row.grantId, "data-revocable": String(row.revocable) },
      h("span", { class: "pick" }, select),
      h(
        "span",
        { class: "grant-main" },
        h("span", { class: "grant-top" }, h("span", { class: "pill" }, statusText(row.status)), h("span", { class: "bot" }, botText(row))),
        h(
          "span",
          { class: "grant-facts" },
          fact("local", until, true),
          fact("calls", row.remainingCalls === null ? "-" : formatNumber(row.remainingCalls), true),
          fact("key", short(row.key), true),
          fact("grant", short(row.grantId), true),
        ),
      ),
    );
  }

  update(): void {
    const state = store.grants;
    const buttons = grantsButtons(state);
    const active = store.screen === "grants";
    const listing = state.listing;
    this.origin.replaceChildren(store.link ? originChip(store.link.api, store.link.official) : "");
    this.closeButton.setAttribute("aria-label", t("common.close"));
    this.closeButton.title = t("common.close");
    show(this.closeButton, !grantsBusy(state));
    this.heading.textContent = t("grants.title");
    this.help.textContent = t("grants.help");

    // 1. The key (until the list is read).
    this.keyTitle.textContent = t("step.key");
    show(this.keyStep, !listing);
    if (active && !listing && this.keys.root.parentElement !== this.keySlot) this.keySlot.appendChild(this.keys.root);
    this.loadButton.textContent = state.phase === "loading" || store.keyBusy ? t("status.working") : t("grants.load");
    this.loadButton.disabled = !buttons.load || store.keyBusy;

    // 2. The list.
    show(this.listStep, !!listing);
    this.listTitle.textContent = t("grants.listTitle");
    this.refreshButton.textContent = t("grants.refresh");
    this.refreshButton.disabled = !buttons.load;
    const notes: string[] = [];
    if (listing && !listing.scanComplete) notes.push(t("grants.scanning", { percent: listing.scanPercent }));
    if (listing?.truncated) notes.push(t("grants.truncated"));
    if (listing?.refreshing) notes.push(t("grants.refreshing"));
    this.scan.replaceChildren(...notes.map((note) => h("span", { class: "scan-note" }, note)));
    show(this.scan, notes.length > 0);
    if (this.listed !== listing || this.table.dataset.language !== getLanguage()) {
      this.listed = listing;
      this.table.dataset.language = getLanguage();
      this.table.replaceChildren(...(listing?.rows ?? []).map((row) => this.row(row)));
      this.notes.replaceChildren(...statusNotes(listing?.rows ?? []).map((text) => h("p", { class: "hint grants-note" }, text)));
    }
    show(this.notes, this.notes.childElementCount > 0);
    this.table.querySelectorAll<HTMLInputElement>("input[type=checkbox]").forEach((input) => {
      const row = listing?.rows.find((item) => item.grantId === input.value);
      input.checked = state.selected.includes(input.value);
      input.disabled = state.phase !== "listed" || !row?.revocable;
    });
    show(this.table, !!listing && listing.rows.length > 0);
    // What "Calls allowed" means, under the list.
    this.callsHelp.replaceChildren(h("strong", {}, t("grants.col.calls")), " ", h("span", {}, t("editor.callsHelp")));
    show(this.callsHelp, !!listing && listing.rows.length > 0);
    show(this.empty, !!listing && listing.rows.length === 0);
    this.empty.textContent = t("grants.empty");
    this.revokeButton.textContent = t("grants.revokeSelected", { count: state.selected.length });
    this.revokeButton.disabled = !buttons.revokeSelected;
    this.revokeAllButton.textContent = t("grants.revokeAll");
    this.revokeAllButton.disabled = !buttons.revokeAll;

    // 3. Confirm.
    const confirming = state.phase === "pending" || state.phase === "revoking";
    show(this.confirmStep, confirming);
    this.confirmTitle.textContent = t("step.confirm");
    this.confirmText.textContent = state.pending ? t("grants.confirmPrompt", { count: state.pending.count }) : "";
    show(this.confirmText, !!state.pending && state.phase === "pending");
    this.wordLabel.textContent = t("grants.type");
    this.word.disabled = !buttons.confirm;
    this.confirmButton.textContent = state.phase === "revoking" ? t("status.working") : t("sign.button");
    // Enabled once the typed word is REVOKE (full-width, case and spaces aside).
    this.confirmButton.disabled = !buttons.confirm || !wordMatches(this.word.value, "REVOKE");
    this.cancelButton.textContent = t("grants.cancel");
    this.cancelButton.disabled = !buttons.cancel;
    show(this.progress, !!state.progress);
    if (state.progress) {
      this.progress.max = Math.max(1, state.progress.total);
      this.progress.value = state.progress.done;
    }

    this.technicalSummary.textContent = t("request.technical");
    show(this.technical, store.logs.grants.length > 0);
    // The verified revocations are read before REVOKE is typed.
    if (state.phase === "pending") this.technical.open = true;
    syncLog(this.logBox, store.logs.grants);
  }
}
