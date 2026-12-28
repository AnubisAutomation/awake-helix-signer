// The verified summary in the selected language, rendered from the data the
// core decoded from the calldata (helix_signer_core::Summary): the same facts,
// line for line, as the command line's English text (Summary::text).
import type { RuleSummary, Summary } from "./api";
import { formatNumber, formatWhen, locale, t, tParts, unitName, type Parts } from "./i18n";

export interface SummaryLine {
  parts: Parts;
  /** 0: a heading line, 1: a rule, 2: a rule's detail. */
  indent: number;
  warning?: boolean;
}

/** An address with its pinned contract name: "PowerLedger (0x…)". */
export function named(address: string, name: string): string {
  return name ? `${name} (${address})` : address;
}

/** The website's list of customized fields, in words. */
function fieldName(field: string): string {
  if (field === "validUntil") return t("summary.field.validUntil");
  if (field === "remainingCalls") return t("summary.field.remainingCalls");
  const rule = /^rules\[(\d+)\]\.(maxPerCall|maxPerDay)$/.exec(field);
  if (rule) return t(`summary.field.${rule[2]}`, { rule: Number(rule[1]) + 1 });
  return field;
}

function ruleLines(rule: RuleSummary): SummaryLine[] {
  const lines: SummaryLine[] = [
    { indent: 1, parts: tParts("summary.rule", { index: rule.index, method: rule.method, target: named(rule.target, rule.targetName) }) },
  ];
  const detail = (key: string, params: Record<string, string | number>) => lines.push({ indent: 2, parts: tParts(key, params) });
  if (rule.spender) detail("summary.spender", { spender: named(rule.spender, rule.spenderName) });
  if (rule.swap) {
    detail("summary.swap", { from: named(rule.swap.tokenIn, rule.swap.tokenInName), to: named(rule.swap.tokenOut, rule.swap.tokenOutName) });
    detail("summary.priceFloor", {
      floor: rule.swap.priceFloor,
      out: rule.swap.tokenOutName || t("summary.output"),
      in: rule.swap.tokenInName || t("summary.input"),
    });
  }
  // New Turbo: participate (LGNS per DAI) and sell (DAI per LGNS) have a price
  // floor; activate (kind 11) a floor of DAI back per DAI paid.
  if (rule.floor) {
    if (rule.kind === 11) detail("summary.daiBackFloor", { floor: rule.floor.priceFloor });
    else {
      detail("summary.priceFloor", {
        floor: rule.floor.priceFloor,
        out: rule.floor.tokenOutName || t("summary.output"),
        in: rule.floor.tokenInName || t("summary.input"),
      });
    }
  }
  if (rule.counted) detail("summary.limitCalls", { perDay: rule.maxPerDay });
  else detail("summary.limit", { perCall: rule.maxPerCall, perDay: rule.maxPerDay, unit: unitName(rule.unit) });
  if (rule.activationDai !== null) detail("summary.activation", { amount: rule.activationDai });
  if (rule.deadlineSeconds !== null) detail("summary.deadline", { seconds: formatNumber(rule.deadlineSeconds) });
  if (rule.paysOwner) detail("summary.recipientOwn", {});
  return lines;
}

/** The summary's lines in the current language. */
export function summaryLines(summary: Summary): SummaryLine[] {
  const lines: SummaryLine[] = [];
  const line = (key: string, params: Record<string, string | number> = {}, warning = false) =>
    lines.push({ indent: 0, parts: tParts(key, params), warning });
  line("summary.version", { version: summary.signerVersion });
  if (summary.website) {
    line("summary.website", { api: summary.website });
    if (!summary.officialWebsite) line("summary.notOfficial", {}, true);
  }
  line("summary.chain", { chainId: summary.chainId, rpc: summary.rpcUrl });
  if (summary.development) line("summary.development", {}, true);
  line("summary.owner", { owner: summary.owner });
  const grant = summary.grant;
  const revoke = summary.revoke;
  const restore = summary.restore;
  if (grant) {
    const transaction = grant.replaces
      ? "summary.tx.replaceInstall"
      : grant.movesFrom
        ? "summary.tx.moveInstall"
        : grant.delegates
          ? "summary.tx.delegateInstall"
          : "summary.tx.selfCallInstall";
    line("summary.transaction", { transaction: t(transaction, { from: grant.movesFromVersion, version: grant.delegateVersion }) });
    line(grant.codeHashVerified ? "summary.delegateVerified" : "summary.delegate", { delegate: grant.delegate });
    if (grant.movesFrom) line("summary.movesFrom", { delegate: grant.movesFrom, version: grant.movesFromVersion });
    if (grant.replaces) line("summary.replaces", { target: grant.replaces }, true);
    line("summary.sessionKey", { key: grant.sessionKey });
    if (grant.botScript) line("summary.bot", { script: grant.botScript, id: grant.botId });
    else line("summary.botId", { id: grant.botId });
    line("summary.grantId", { grant: grant.grantId });
    line("summary.validFrom", { when: formatWhen(grant.validAfter) });
    line("summary.expires", { when: formatWhen(grant.validUntil) });
    line("summary.calls", { calls: formatNumber(grant.remainingCalls) });
    line(grant.originRules ? "summary.rulesOrigin" : "summary.rules");
    grant.rules.forEach((rule) => lines.push(...ruleLines(rule)));
    if (grant.customized.length) line("summary.customized", { fields: grant.customized.map(fieldName).join(t("common.listSeparator")) });
    line("summary.value");
    line("summary.gas", { balance: summary.balance });
    line("summary.grantNote");
    line("summary.revokeAnyTime");
  }
  if (revoke) {
    line("summary.transaction", {
      transaction: t(revoke.redelegates ? "summary.tx.redelegateRevoke" : "summary.tx.selfCallRevoke", { method: revoke.method }),
    });
    line("summary.revokeGrant", { grant: revoke.grantId, kind: t(`summary.kind.${revoke.grantKind}`) });
    if (revoke.redelegates) line("summary.redelegation", { delegate: named(revoke.delegate, revoke.delegateName) });
    else line("summary.delegation", { target: revoke.delegation });
    line("summary.value");
    line("summary.gas", { balance: summary.balance });
    line("summary.revokeNote");
  }
  if (restore) {
    const transaction = restore.alreadyConnected ? "summary.tx.restoreNone" : restore.replacesForeign ? "summary.tx.restoreReplace" : "summary.tx.restore";
    line("summary.transaction", { transaction: t(transaction, { version: restore.delegateVersion }) });
    line(restore.codeHashVerified ? "summary.delegateVerified" : "summary.delegate", { delegate: restore.delegate });
    if (restore.from === "plain") line("summary.restoreFrom.plain");
    else if (restore.fromVersion) {
      line(restore.alreadyConnected ? "summary.restoreFrom.v2" : "summary.restoreFrom.v1", { target: restore.previous, version: restore.fromVersion });
    }
    else line("summary.replaces", { target: restore.previous }, true);
    line("summary.restoreCall");
    line("summary.value");
    line("summary.gas", { balance: summary.balance });
    line("summary.restoreNote");
  }
  // A bundle that changes a running bot's settings: the old grants revoked right after its grants.
  const revokes = summary.bundleRevokes ?? [];
  if (revokes.length) {
    line("summary.bundleRevokes");
    revokes.forEach((revoke, index) => {
      const params = { index: index + 1, total: revokes.length, grant: revoke.grantId, kind: t(`summary.kind.${revoke.grantKind}`) };
      lines.push(
        revoke.botScript
          ? { indent: 1, parts: tParts("summary.bundleRevoke", { ...params, bot: revoke.botScript }) }
          : { indent: 1, parts: tParts("summary.bundleRevokeGrant", params) },
      );
    });
  }
  const topUp = summary.topUp;
  if (topUp) {
    const connect = topUp.connects && topUp.action !== "off" ? `summary.tx.topUp.${topUp.action}Connect` : `summary.tx.topUp.${topUp.action}`;
    const version = topUp.delegateVersion ?? 2;
    line("summary.transaction", { transaction: t(connect, { version }) });
    if (topUp.connects && topUp.delegate) {
      line("summary.topUp.delegate", { delegate: topUp.delegate, version });
      if (topUp.movesFrom) line("summary.movesFrom", { delegate: topUp.movesFrom, version: topUp.movesFromVersion ?? 1 });
      if (topUp.replaces) line("summary.replaces", { target: topUp.replaces }, true);
    }
    line(topUp.codeHashVerified ? "summary.topUp.facetVerified" : "summary.topUp.facet", { facet: topUp.facet });
    const config = topUp.config;
    if (config) {
      const used = topUp.current;
      line("summary.topUp.recipient", { wallet: config.gasWallet });
      line("summary.topUp.rule", { amount: daiOf(config.amount), below: daiOf(config.belowBalance) });
      line("summary.topUp.daily", { cap: daiOf(config.dailyCap), used: daiOf(used.usedDay) });
      line("summary.topUp.weekly", { cap: daiOf(config.weeklyCap), used: daiOf(used.usedWeek) });
      if (topUp.raisesDaily || topUp.raisesWeekly) line("summary.topUp.raised", {}, true);
      if (topUp.eightBound) line("summary.topUp.eight", { max: daiOf((BigInt(config.amount) * 8n).toString()) });
      line("summary.topUp.totalLeft", { room: daiOf(topUp.room), sent: daiOf(used.sent) });
      line("summary.topUp.ends", { when: formatWhen(config.validUntil) });
      line("summary.topUp.worst", { daily: daiOf(config.dailyCap), weekly: daiOf(config.weeklyCap), room: daiOf(topUp.room) }, true);
    } else {
      line("summary.topUp.off", { sent: daiOf(topUp.current.sent) });
    }
    line("summary.value");
    line("summary.gas", { balance: summary.balance });
  }
  return lines;
}

// ------------------------------------------------------------ plain words

/** One fact of the plain summary: a label and its value. */
export interface PlainFact {
  label: string;
  value: string;
  /** The value is data (an address, an ID, a script name): shown apart, never translated. */
  data: boolean;
}

/** One call the bot may make, with its limits in words. */
export interface PlainRule {
  name: string;
  details: string[];
}

/** The verified summary in plain words: what matters before signing. The
 * full decoded summary (`summaryLines`) stays one click away. */
export interface PlainSummary {
  warnings: string[];
  facts: PlainFact[];
  rules: PlainRule[];
  note: string;
}

/** A long hex value shortened for reading (the full value is in the technical details). */
/** DAI from wei (a decimal string), up to 4 decimals, in the current language. */
export function daiOf(wei: string): string {
  const value = /^\d+$/.test(wei) ? BigInt(wei) : 0n;
  const whole = value / 10n ** 18n;
  const ten = (value % 10n ** 18n) / 10n ** 14n;
  const text = new Intl.NumberFormat(locale(), { maximumFractionDigits: 4 }).format(Number(whole) + Number(ten) / 10_000);
  return text;
}

export function shortHex(value: string): string {
  return /^0x[0-9a-fA-F]{16,}$/.test(value) ? `${value.slice(0, 8)}…${value.slice(-6)}` : value;
}

export function plainSummary(summary: Summary): PlainSummary {
  const warnings: string[] = [];
  if (summary.website && !summary.officialWebsite) warnings.push(t("plain.notOfficial"));
  if (summary.development) warnings.push(t("summary.development"));
  const fact = (label: string, value: string, data = true): PlainFact => ({ label: t(label), value, data });
  const grant = summary.grant;
  const revoke = summary.revoke;
  if (grant) {
    const facts = [
      fact("plain.label.bot", grant.botScript ? `${grant.botScript} · ${shortHex(grant.botId)}` : shortHex(grant.botId)),
      fact("plain.label.account", summary.owner),
      fact("plain.label.until", formatWhen(grant.validUntil), false),
      fact("plain.label.calls", t("plain.calls", { calls: formatNumber(grant.remainingCalls) }), false),
      fact("plain.label.gas", summary.balance),
    ];
    const rules = grant.rules.map((rule) => {
      const details = [
        rule.counted
          ? t("summary.limitCalls", { perDay: rule.maxPerDay })
          : t("summary.limit", { perCall: rule.maxPerCall, perDay: rule.maxPerDay, unit: unitName(rule.unit) }),
      ];
      // New Turbo activate (kind 11): a floor of DAI back per DAI paid; the others a price floor.
      const floor = rule.swap ?? (rule.kind === 11 ? null : rule.floor);
      if (floor) {
        details.push(t("summary.priceFloor", { floor: floor.priceFloor, out: floor.tokenOutName || t("summary.output"), in: floor.tokenInName || t("summary.input") }));
      }
      if (rule.kind === 11 && rule.floor) details.push(t("summary.daiBackFloor", { floor: rule.floor.priceFloor }));
      if (rule.paysOwner) details.push(t("summary.recipientOwn"));
      return { name: t("plain.rule", { method: rule.method, target: rule.targetName || shortHex(rule.target) }), details };
    });
    return { warnings, facts, rules, note: t("plain.grantNote") };
  }
  if (revoke) {
    const facts = [fact("plain.label.account", summary.owner), fact("plain.label.grant", shortHex(revoke.grantId)), fact("plain.label.gas", summary.balance)];
    return { warnings, facts, rules: [], note: t("summary.revokeNote") };
  }
  const restore = summary.restore;
  if (restore) {
    const facts = [
      fact("plain.label.account", summary.owner),
      fact("plain.label.contract", `Anubis Automation · ${shortHex(restore.delegate)}`),
      fact("plain.label.gas", summary.balance),
    ];
    return { warnings, facts, rules: [], note: t(restore.alreadyConnected ? "request.alreadyConnected" : "plain.restoreNote") };
  }
  const topUp = summary.topUp;
  if (topUp) {
    const config = topUp.config;
    if (!config) return { warnings, facts: [fact("plain.label.account", summary.owner)], rules: [], note: t("summary.topUp.off", { sent: daiOf(topUp.current.sent) }) };
    if (topUp.raisesDaily || topUp.raisesWeekly) warnings.push(t("summary.topUp.raised"));
    const facts = [
      fact("plain.label.account", summary.owner),
      fact("plain.label.topUpRecipient", config.gasWallet),
      fact("plain.label.topUpAmount", t("plain.topUpAmount", { amount: daiOf(config.amount), below: daiOf(config.belowBalance) }), false),
      fact("plain.label.topUpDaily", t("plain.topUpUsed", { cap: daiOf(config.dailyCap), used: daiOf(topUp.current.usedDay) }), false),
      fact("plain.label.topUpWeekly", t("plain.topUpUsed", { cap: daiOf(config.weeklyCap), used: daiOf(topUp.current.usedWeek) }), false),
      fact("plain.label.topUpTotal", t("plain.topUpTotal", { room: daiOf(topUp.room), sent: daiOf(topUp.current.sent) }), false),
      fact("plain.label.until", formatWhen(config.validUntil), false),
    ];
    const worst = t("summary.topUp.worst", { daily: daiOf(config.dailyCap), weekly: daiOf(config.weeklyCap), room: daiOf(topUp.room) });
    if (!topUp.connects || !topUp.delegate) return { warnings, facts, rules: [], note: worst };
    // The same transaction connects the account first (like a restore).
    facts.splice(1, 0, fact("plain.label.contract", `Anubis Automation · ${shortHex(topUp.delegate)}`));
    return { warnings, facts, rules: [], note: `${t("plain.topUpConnects")} ${worst}` };
  }
  return { warnings, facts: [fact("plain.label.account", summary.owner)], rules: [], note: "" };
}
