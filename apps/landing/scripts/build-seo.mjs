// Post-build SEO pass over the Worker's static assets (landing and docs):
//
// - renders the OpenGraph image each page's `og:image` points at, from the
//   page's own title, description and canonical URL, so tags and images
//   cannot drift apart. The layout matches the "OG — Docs (template)" frame
//   in the landing design file.
// - adds `?v=<content hash>` to every page's og:image and twitter:image URL.
//   Link-preview services cache images by URL, so a changed image needs a new
//   URL to show up. The query string keeps the file path stable, so previews
//   already cached with an older URL still load.
// - writes `/sitemap.xml` from the canonical URL of every indexable page.
//
// Images that already exist, like the hand-designed `public/og/home.png`,
// are left alone.
import { createHash } from "node:crypto";
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Resvg } from "@resvg/resvg-js";
import satori from "satori";

const SITE_URL = "https://mattrax.app";
const OG_PREFIX = `${SITE_URL}/og/`;

const appRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outputRoot = path.join(appRoot, ".cloudflare/output");
const version = (await readdir(outputRoot, { withFileTypes: true }))
  .filter((entry) => entry.isDirectory())
  .map((entry) => entry.name)
  .sort()
  .at(-1);
if (!version) throw new Error(`No Cloudflare build output found in ${outputRoot}`);
const assets = path.join(outputRoot, version, "workers/default/assets");

const require = createRequire(import.meta.url);
const font = (pkg, file) => readFile(require.resolve(`${pkg}/files/${file}`));
const fonts = [
  { name: "Geist", weight: 400, data: await font("@fontsource/geist", "geist-latin-400-normal.woff") },
  { name: "Geist", weight: 700, data: await font("@fontsource/geist", "geist-latin-700-normal.woff") },
  { name: "JetBrains Mono", weight: 400, data: await font("@fontsource/jetbrains-mono", "jetbrains-mono-latin-400-normal.woff") },
  { name: "JetBrains Mono", weight: 700, data: await font("@fontsource/jetbrains-mono", "jetbrains-mono-latin-700-normal.woff") },
];
const wordmark = `data:image/png;base64,${(await readFile(path.join(appRoot, "public/mattrax.png"))).toString("base64")}`;

async function* htmlFiles(dir) {
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) yield* htmlFiles(full);
    else if (entry.name.endsWith(".html") && entry.name !== "404.html") yield full;
  }
}

const decode = (value) =>
  value
    .replaceAll("&quot;", '"')
    .replaceAll("&#x27;", "'")
    .replaceAll("&#39;", "'")
    .replaceAll("&lt;", "<")
    .replaceAll("&gt;", ">")
    .replaceAll("&amp;", "&");

/** A page's `<meta>` tags keyed by name or property, and `<link>` tags keyed by rel. */
function readHead(html) {
  const meta = new Map();
  const links = new Map();
  for (const [, tag, body] of html.matchAll(/<(meta|link)\s([^>]*)>/g)) {
    const attrs = Object.fromEntries(
      [...body.matchAll(/([\w:-]+)="([^"]*)"/g)].map(([, key, value]) => [key, decode(value)]),
    );
    if (tag === "meta") meta.set(attrs.property ?? attrs.name, attrs.content);
    else if (attrs.rel) links.set(attrs.rel, attrs.href);
  }
  return { meta, links };
}

const el = (type, style, ...children) => ({
  type,
  props: { style: { display: "flex", ...style }, children: children.length === 1 ? children[0] : children },
});

/** Longer titles step down in size so they fit in at most three lines. */
const titleSize = (title) => (title.length <= 24 ? 72 : title.length <= 44 ? 56 : 48);

function pageCard({ section, url, title, description }) {
  const size = titleSize(title);
  return el(
    "div",
    { position: "relative", width: 1200, height: 630, background: "#ffffff", fontFamily: "Geist" },
    el(
      "div",
      { position: "absolute", left: 72, top: 62, right: 72, alignItems: "center", justifyContent: "space-between" },
      el(
        "div",
        { alignItems: "center", gap: 20 },
        { type: "img", props: { src: wordmark, width: 130, height: 20 } },
        el("div", { fontFamily: "JetBrains Mono", fontSize: 18, letterSpacing: 1.5, color: "#a3a3a3" }, `/  ${section}`),
      ),
      el("div", { fontFamily: "JetBrains Mono", fontSize: 18, color: "#6b6b6b" }, url.replace(/^https:\/\//, "").replace(/\/$/, "")),
    ),
    el(
      "div",
      { position: "absolute", left: 72, top: 120, width: 960, height: 330, flexDirection: "column", justifyContent: "flex-end" },
      el(
        "div",
        {
          display: "block",
          fontFamily: "JetBrains Mono",
          fontWeight: 700,
          fontSize: size,
          lineHeight: 1.05,
          letterSpacing: -size * 0.042,
          color: "#0a0a0a",
          lineClamp: 3,
        },
        title,
      ),
      description
        ? el("div", { display: "block", marginTop: 20, width: 820, fontSize: 28, lineHeight: 1.4, color: "#6b6b6b", lineClamp: 2 }, description)
        : null,
    ),
    el(
      "div",
      { position: "absolute", left: 0, bottom: 0, width: 1200, height: 140, background: "#0a0a0a", overflow: "hidden" },
      el(
        "div",
        { position: "absolute", left: 520, top: -6, fontWeight: 700, fontSize: 200, lineHeight: 1, letterSpacing: -8, color: "#1f1f1f" },
        "MATTRAX",
      ),
      el(
        "div",
        { position: "absolute", left: 72, top: 40, flexDirection: "column", gap: 8 },
        el("div", { fontFamily: "JetBrains Mono", fontWeight: 700, fontSize: 26, letterSpacing: -1, color: "#ffffff" }, "MDM without surprises."),
        el("div", { fontSize: 19, color: "#a3a3a3" }, "Open-source device management for Windows, Apple and Android."),
      ),
    ),
  );
}

const exists = (file) => readFile(file).then(() => true, () => false);

const sitemap = [];
let rendered = 0;

async function renderImage(target, { canonical, title, description }) {
  const svg = await satori(
    pageCard({
      section: new URL(canonical).pathname.split("/").filter(Boolean)[0]?.toUpperCase() ?? "MATTRAX",
      url: canonical,
      title: title.replace(/\s+[—|-]\s+Mattrax( Docs)?$/, ""),
      description,
    }),
    { width: 1200, height: 630, fonts },
  );
  await mkdir(path.dirname(target), { recursive: true });
  await writeFile(target, new Resvg(svg, { fitTo: { mode: "original" } }).render().asPng());
  rendered++;
}

const versions = new Map();
const versionOf = async (target) => {
  if (!versions.has(target)) {
    versions.set(target, createHash("sha256").update(await readFile(target)).digest("hex").slice(0, 10));
  }
  return versions.get(target);
};

for await (const file of htmlFiles(assets)) {
  const html = await readFile(file, "utf8");
  const { meta, links } = readHead(html);
  const canonical = links.get("canonical");
  if (canonical && !/noindex/.test(meta.get("robots") ?? "")) sitemap.push(canonical);

  // Drop any version from an earlier run so the script can run twice.
  const image = meta.get("og:image")?.replace(/\?v=\w+$/, "");
  if (!image?.startsWith(OG_PREFIX)) continue;
  const target = path.join(assets, "og", image.slice(OG_PREFIX.length));
  if (!(await exists(target))) {
    const title = meta.get("og:title");
    if (!canonical || !title) {
      throw new Error(`${path.relative(assets, file)} has og:image but no canonical link or og:title`);
    }
    await renderImage(target, { canonical, title, description: meta.get("og:description") ?? meta.get("description") });
  }

  // og:image and twitter:image share the URL; rewrite every attribute holding it.
  const versioned = `${image}?v=${await versionOf(target)}`;
  const pattern = new RegExp(`"${image.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(\\?v=\\w+)?"`, "g");
  await writeFile(file, html.replaceAll(pattern, `"${versioned}"`));
}

sitemap.sort();
await writeFile(
  path.join(assets, "sitemap.xml"),
  `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${sitemap
    .map((loc) => `  <url><loc>${loc.replaceAll("&", "&amp;")}</loc></url>`)
    .join("\n")}\n</urlset>\n`,
);

console.log(`Rendered ${rendered} OpenGraph images; sitemap.xml lists ${sitemap.length} pages`);