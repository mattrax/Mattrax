import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repository = fileURLToPath(new URL("../../..", import.meta.url));

const testFile = /\.(test|spec)\.[cm]?[jt]sx?$/;
const fakeTime = /\.(?:useFakeTimers|setSystemTime)\s*\(/;
/**
 * Anything that replaces a process-wide binding. `installGlobals` is the
 * repo's helper for this, and the direct assignments are tests that swap
 * `fetch` themselves.
 */
const globalPatch =
  /\binstallGlobals?\s*(?:<[^>]*>)?\s*\(|\bglobalThis\s*\.\s*[A-Za-z_$][\w$]*\s*=(?!=)/;

function* walk(directory: string): Generator<string> {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    if (entry.name === "node_modules" || entry.name === "dist" || entry.name.startsWith("."))
      continue;

    const file = path.join(directory, entry.name);

    if (entry.isDirectory()) yield* walk(file);
    else if (testFile.test(entry.name)) yield file;
  }
}

/**
 * Repo-relative POSIX paths of tests that replace process globals.
 *
 * They keep their own module graph so a patched clock or `fetch` cannot leak
 * into the next file. That isolation also matters for modules that resolve a
 * global once and cache it: without a fresh graph the first file's replacement
 * would pin the value for every later file in the worker. The list is derived
 * from source, so a new test needs no registration.
 */
export const isolatedTestFiles: ReadonlyArray<string> = ["apps", "packages"]
  .flatMap((directory) => [...walk(path.join(repository, directory))])
  .flatMap((file) => {
    const source = readFileSync(file, "utf8");

    return fakeTime.test(source) || globalPatch.test(source)
      ? [path.relative(repository, file).split(path.sep).join("/")]
      : [];
  });
