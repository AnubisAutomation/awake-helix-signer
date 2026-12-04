// The Auto top-up section: shown only while the account's auto top-up is on.
// What remains of the total, the weekly and daily limits with what each window
// already used, and "when the gas wallet has less than [n], top up [m]". The
// owner changes them here and signs the change above, like a plan; the
// website cannot change the total (owner, 2026-12-04).
import { editTopUp, store, weiToDai } from "../app";
import { h } from "../dom";
import { formatWhen, t } from "../i18n";
import { daiOf } from "../summary";
import { show } from "./common";

type Field = "remaining" | "weeklyCap" | "dailyCap" | "threshold" | "amount";

function input(field: Field): HTMLInputElement {
  return h("input", { type: "text", inputmode: "decimal", autocomplete: "off", class: "amount", "data-testid": `topup-${field}` });
}

/** A translated sentence with inputs where its {placeholders} are. */
function sentence(key: string, inputs: Record<string, HTMLElement>): Node[] {
  const marks: Record<string, string> = {};
  for (const name of Object.keys(inputs)) marks[name] = `\u0000${name}\u0000`;
  return t(key, marks)
    .split("\u0000")
    .map((part, index) => (index % 2 === 1 && inputs[part] ? inputs[part] : document.createTextNode(part)));
}

export class TopUpView {
  readonly root = h("section", { class: "card section", id: "section-topup", "data-testid": "page-topup" });
  private heading = h("h2", { class: "section-title", "data-testid": "topup-heading" });
  private help = h("p", { class: "hint" });
  private inputs: Record<Field, HTMLInputElement> = {
    remaining: input("remaining"),
    weeklyCap: input("weeklyCap"),
    dailyCap: input("dailyCap"),
    threshold: input("threshold"),
    amount: input("amount"),
  };
  private remainingLabel = h("span", { class: "field-label" });
  private weeklyLabel = h("span", { class: "field-label" });
  private dailyLabel = h("span", { class: "field-label" });
  private usedWeek = h("span", { class: "muted", "data-testid": "topup-used-week" });
  private usedDay = h("span", { class: "muted", "data-testid": "topup-used-day" });
  private rule = h("p", { class: "topup-rule", "data-testid": "topup-rule" });
  private ruleFor = "";
  private feeNote = h("p", { class: "hint", "data-testid": "topup-fee-note" });
  private ends = h("p", { class: "hint", "data-testid": "topup-ends" });
  private raise = h("p", { class: "hint warning", "data-testid": "topup-raise" });
  private needKey = h("p", { class: "hint warning", "data-testid": "topup-needs-key" });
  private apply = h("button", { type: "button", class: "primary wide", "data-testid": "topup-apply" });
  /** The chain values the inputs were filled from (refilled when they change). */
  private filledFrom = "";

  constructor() {
    for (const field of Object.values(this.inputs)) field.addEventListener("input", () => this.update());
    this.apply.addEventListener("click", () => void this.submit());
    this.root.append(
      h("div", { class: "section-head" }, h("span", { class: "section-number", "aria-hidden": "true" }), this.heading),
      this.help,
      h("label", { class: "field" }, this.remainingLabel, h("span", { class: "row" }, this.inputs.remaining, "DAI")),
      h("label", { class: "field" }, this.weeklyLabel, h("span", { class: "row" }, this.inputs.weeklyCap, "DAI", this.usedWeek)),
      h("label", { class: "field" }, this.dailyLabel, h("span", { class: "row" }, this.inputs.dailyCap, "DAI", this.usedDay)),
      this.rule,
      this.feeNote,
      this.ends,
      this.raise,
      this.needKey,
      this.apply,
    );
  }

  private values(): Record<Field, string> {
    return Object.fromEntries(Object.entries(this.inputs).map(([field, element]) => [field, element.value])) as Record<Field, string>;
  }

  private async submit(): Promise<void> {
    await editTopUp(this.values());
  }

  update(): void {
    const status = store.topUp;
    show(this.root, !!status?.on);
    if (!status?.on) return;
    const fee = BigInt(status.feeHoldCap);
    const below = BigInt(status.belowBalance);
    const current: Record<Field, string> = {
      remaining: weiToDai((BigInt(status.totalCap) - BigInt(status.sent)).toString()),
      weeklyCap: weiToDai(status.weeklyCap),
      dailyCap: weiToDai(status.dailyCap),
      threshold: weiToDai((below > fee ? below - fee : 0n).toString()),
      amount: weiToDai(status.amount),
    };
    // New chain values (after a change was signed) refill the inputs; typing is kept otherwise.
    const from = JSON.stringify(current);
    if (from !== this.filledFrom) {
      this.filledFrom = from;
      for (const [field, value] of Object.entries(current)) this.inputs[field as Field].value = value;
    }
    this.heading.textContent = t("topup.heading");
    this.help.textContent = t("topup.help");
    this.remainingLabel.textContent = t("topup.remaining");
    this.weeklyLabel.textContent = t("topup.weekly");
    this.dailyLabel.textContent = t("topup.daily");
    this.usedWeek.textContent = t("topup.usedWeek", { used: daiOf(status.usedWeek) });
    this.usedDay.textContent = t("topup.usedDay", { used: daiOf(status.usedDay) });
    const ruleKey = `${t("topup.rule", { threshold: "", amount: "" })}`;
    if (ruleKey !== this.ruleFor) {
      this.ruleFor = ruleKey;
      this.rule.replaceChildren(...sentence("topup.rule", { threshold: this.inputs.threshold, amount: this.inputs.amount }));
    }
    this.feeNote.textContent = t("topup.feeNote", { fee: daiOf(status.feeHoldCap), below: daiOf(status.belowBalance) });
    this.ends.textContent = t("topup.ends", { when: formatWhen(status.validUntil) });
    // Raising a limit raises the worst case a hacked website could take.
    const typed = this.values();
    const higher = (field: Field) => {
      const now = Number(typed[field]);
      return Number.isFinite(now) && now > Number(current[field]);
    };
    show(this.raise, higher("remaining") || higher("weeklyCap") || higher("dailyCap"));
    this.raise.textContent = t("topup.raiseWarning");
    show(this.needKey, !store.key);
    this.needKey.textContent = t("topup.needKey");
    const changedAny = (Object.keys(current) as Field[]).some((field) => typed[field].trim() !== current[field]);
    this.apply.textContent = store.topUpBusy ? t("status.working") : t("topup.apply");
    this.apply.disabled = !store.key || !changedAny || store.topUpBusy;
  }
}
