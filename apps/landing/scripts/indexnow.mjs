// Tells search engines about changed pages through IndexNow
// (https://www.indexnow.org), so updates are recrawled without waiting.
//
//   node scripts/indexnow.mjs changed   before deploying: compares every
//                                       sitemap page in the build with the
//                                       live site and records the ones whose
//                                       content differs.
//   node scripts/indexnow.mjs submit    after deploying: submits the recorded
//                                       pages.
//
// Pages are compared by their text, title, description and canonical URL, so
// a new script or stylesheet hash alone does not count as a change. The key
// is public by design; search engines verify it at `/${KEY}.txt` in public/.
import { readdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";

const SITE_URL = "https://mattrax.app";
const KEY = "516c0af5d33db1fa3879411b66f4c895";

const appRoot = path.resolve(import.meta.dirname, "..");
const outputRoot = path.join(appRoot, ".cloudflare/output");
const pending = path.join(outputRoot, "indexnow.json");

async function assetsDir() {
  const version = (await readdir(outputRoot, { withFileTypes: true }))
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .sort()
    .at(-1);
  if (!version) throw new Error(`No Cloudflare build output found in ${outputRoot}`);
  return path.join(outputRoot, version, "workers/default/assets");
}

/** The parts of a page a search engine indexes, ignoring asset URLs and markup. */
function fingerprint(html) {
  const pick = (pattern) => html.match(pattern)?.[1]?.trim() ?? "";
  const text = html
    .replaceAll(/<(script|style|noscript)\b[\s\S]*?<\/\1>/gi, " ")
    .replaceAll(/<[^>]+>/g, " ")
    .replaceAll(/\s+/g, " ")
    .trim();
  return JSON.stringify([
    pick(/<title>([\s\S]*?)<\/title>/i),
    pick(/<meta name="description" content="([^"]*)"/i),
    pick(/<link rel="canonical" href="([^"]*)"/i),
    text,
  ]);
}

/** The built HTML file Cloudflare serves for a canonical URL. */
const builtFile = (assets, url) => {
  const { pathname } = new URL(url);
  return path.join(assets, pathname.endsWith("/") ? `${pathname}index.html` : `${pathname}.html`);
};

async function changed() {
  const assets = await assetsDir();
  const sitemap = await readFile(path.join(assets, "sitemap.xml"), "utf8");
  const urls = [...sitemap.matchAll(/<loc>([^<]+)<\/loc>/g)].map(([, loc]) => loc.replaceAll("&amp;", "&"));

  const results = await Promise.all(
    urls.map(async (url) => {
      const built = fingerprint(await readFile(builtFile(assets, url), "utf8"));
      const response = await fetch(url, { redirect: "manual" });
      if (!response.ok) return url;
      return fingerprint(await response.text()) === built ? undefined : url;
    }),
  );
  const urlList = results.filter(Boolean);
  await writeFile(pending, JSON.stringify(urlList, null, 2));
  console.log(`${urlList.length} of ${urls.length} pages changed`);
  for (const url of urlList) console.log(`  ${url}`);
}

async function submit() {
  const urlList = JSON.parse(await readFile(pending, "utf8"));
  if (urlList.length === 0) {
    console.log("No changed pages to submit");
    return;
  }
  const response = await fetch("https://api.indexnow.org/indexnow", {
    method: "POST",
    headers: { "content-type": "application/json; charset=utf-8" },
    body: JSON.stringify({
      host: new URL(SITE_URL).host,
      key: KEY,
      keyLocation: `${SITE_URL}/${KEY}.txt`,
      urlList,
    }),
  });
  if (!response.ok) {
    throw new Error(`IndexNow rejected the submission: ${response.status} ${await response.text()}`);
  }
  console.log(`Submitted ${urlList.length} pages to IndexNow (${response.status})`);
}

const command = process.argv[2];
if (command === "changed") await changed();
else if (command === "submit") await submit();
else throw new Error("Usage: node scripts/indexnow.mjs changed|submit");