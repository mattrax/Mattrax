// Post-build pass over the prerendered HTML pages.
//
// - Inlines the site stylesheet. It is the only render-blocking request on
//   the page, and at ~12 KiB compressed it costs less to send with the HTML
//   than to wait for a second round trip before first paint.
// - Preloads the Latin Geist font, which renders the hero text. Without the
//   hint the browser only finds it once the CSS is parsed and laid out.
//
// Pages rendered on demand by the Worker (/services/*) and the Rspress docs
// are not prerendered here and keep the plain stylesheet link.
import { readdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const appRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outputRoot = path.join(appRoot, ".cloudflare/output");
const version = (await readdir(outputRoot, { withFileTypes: true }))
  .filter((entry) => entry.isDirectory())
  .map((entry) => entry.name)
  .sort()
  .at(-1);
if (!version) throw new Error(`No Cloudflare build output found in ${outputRoot}`);
const assets = path.join(outputRoot, version, "workers/default/assets");

const font = (await readdir(path.join(assets, "assets"))).find((name) =>
  /^geist-latin-wght-normal-[\w-]+\.woff2$/.test(name),
);
if (!font) throw new Error("Geist Latin font not found in the build output");
const fontPreload = `<link rel="preload" href="/assets/${font}" as="font" type="font/woff2" crossorigin>`;

async function* htmlFiles(dir) {
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (full !== path.join(assets, "docs")) yield* htmlFiles(full);
    } else if (entry.name.endsWith(".html")) yield full;
  }
}

const stylesheets = new Map();
let pages = 0;
for await (const file of htmlFiles(assets)) {
  let html = await readFile(file, "utf8");
  const links = [...html.matchAll(/<link rel="stylesheet" href="(\/assets\/[^"]+\.css)">/g)];
  if (links.length === 0) continue;

  for (const [tag, href] of links) {
    if (!stylesheets.has(href)) stylesheets.set(href, await readFile(path.join(assets, href), "utf8"));
    // A function replacement, so `$` sequences in the CSS are kept as written.
    html = html.replace(tag, () => `<style data-href="${href}">${stylesheets.get(href)}</style>`);
  }
  html = html.replace("<title", () => `${fontPreload}<title`);

  await writeFile(file, html);
  pages++;
}

console.log(`Inlined ${stylesheets.size} stylesheet(s) into ${pages} page(s)`);