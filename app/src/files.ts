// File access through tauri-plugin-dialog and tauri-plugin-fs: a keystore is
// read from a file the user picked. The page writes nothing (a remembered key
// is saved by the backend, encrypted, in the app's own data folder).
import { t } from "./i18n";

export interface PickedKeystore {
  /** Desktop: the path the backend reads. */
  path?: string;
  /** Mobile (content:// or sandboxed URIs): the file's text. */
  json?: string;
  name: string;
}

function baseName(path: string): string {
  const clean = decodeURIComponent(path.split("?")[0]);
  return clean.split(/[\\/]/).pop() || clean;
}

/** Let the user pick a keystore file; null when cancelled. */
export async function pickKeystore(mobile: boolean): Promise<PickedKeystore | null> {
  const { open } = await import("@tauri-apps/plugin-dialog");
  const chosen = await open({
    multiple: false,
    directory: false,
    title: t("files.openTitle"),
    // Keystore files are often named UTC--…--address without an extension.
    filters: mobile ? undefined : [{ name: t("files.filter"), extensions: ["json", "*"] }],
  });
  if (!chosen || Array.isArray(chosen)) return null;
  const path = String(chosen);
  if (!mobile) return { path, name: baseName(path) };
  const { readTextFile } = await import("@tauri-apps/plugin-fs");
  return { json: await readTextFile(path), name: baseName(path) };
}
