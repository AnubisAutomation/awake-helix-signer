// The folded blocks of a plan ("What you allow", "What the bot may do",
// "Details"): closed unless the owner opened them. The owner's last choice
// is remembered on this device and every new plan starts that way.
export type Fold = "allowed" | "rules" | "details";

const STORAGE = "anubisauto-signer.folds";

function read(): Partial<Record<Fold, boolean>> {
  try {
    const value = JSON.parse(localStorage.getItem(STORAGE) ?? "{}");
    return value && typeof value === "object" ? value : {};
  } catch {
    return {};
  }
}

/** Whether a block starts open (false until the owner opened it once). */
export function foldOpen(name: Fold): boolean {
  return read()[name] === true;
}

/** Remember the owner's choice for the next plans. */
export function rememberFold(name: Fold, open: boolean): void {
  try {
    localStorage.setItem(STORAGE, JSON.stringify({ ...read(), [name]: open }));
  } catch {
    // Storage unavailable: the choice holds for this plan only.
  }
}

/** Make a <details> remember what the owner does with it (not what the app does). */
export function remembered(details: HTMLDetailsElement, name: Fold): HTMLDetailsElement {
  details.dataset.fold = name;
  details.open = foldOpen(name);
  // The click comes before the toggle: the block becomes the opposite of what it is.
  details.querySelector("summary")?.addEventListener("click", () => rememberFold(name, !details.open));
  return details;
}

/** Every block as the owner left it (a new plan). */
export function restoreFolds(...blocks: HTMLDetailsElement[]): void {
  for (const block of blocks) block.open = foldOpen(block.dataset.fold as Fold);
}
