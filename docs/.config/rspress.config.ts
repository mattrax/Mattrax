import path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig } from '@rspress/core';
import type { RspressPlugin, RouteMeta } from '@rspress/core';
import { pluginLlms } from "@rspress/plugin-llms";

/**
 * The docs are served from the landing Worker at mattrax.app, so canonical
 * URLs and the generated `sitemap.xml` use that deployment's origin.
 * `SITE_ORIGIN` lets a staging or preview build claim its own host instead.
 */
const origin = process.env.SITE_ORIGIN ?? "https://mattrax.app";

/**
 * Paths are anchored to this file rather than the working directory so the
 * config can live beside the content: `root` stays `docs/` (the markdown is
 * not nested), the custom theme stays `docs/.config/theme`, and the build
 * output goes to `apps/landing/doc_build/`, which the landing build copies
 * into the Worker's static assets under `/docs/`.
 */
const docsRoot = fileURLToPath(new URL("..", import.meta.url));

const repoRoot = fileURLToPath(new URL("../..", import.meta.url));

const base = "/docs/";

/**
 * AGENTS.md stays at the repository root because coding agents read it there.
 * Publishing it through a plugin's `addPages` hook gives the docs site the same
 * file instead of a copy under `docs/` that would drift from it.
 */
const agentsPage: RspressPlugin = {
  name: "mattrax-agents-page",
  addPages: () => [
    {
      routePath: "/developer/guide",
      filepath: path.join(repoRoot, "AGENTS.md"),
    },
  ],
};

/** The public URL of a docs route, matching the URLs in `sitemap.xml`. */
const pageUrl = (route: RouteMeta) => `${origin}${base.replace(/\/$/, "")}${route.routePath}`;

/**
 * Every docs page links its own OpenGraph image under `/og/docs/`, using the
 * same scheme as the landing pages. `apps/landing/scripts/build-seo.mjs`
 * renders each one from the page's title and description after the build.
 */
const ogImageUrl = (route: RouteMeta) => {
  const slug = route.routePath.replaceAll(/^\/+|\/+$/g, "");
  return `${origin}/og/docs${slug ? `/${slug}` : ""}.png`;
};

/** Per-route head tags. The 404 page is not a real URL, so it gets none. */
const perRoute =
  (tag: (route: RouteMeta) => [string, Record<string, string>]) => (route: RouteMeta) =>
    route.pageName === "404" ? undefined : tag(route);

export default defineConfig({
  root: docsRoot,
  outDir: path.join(repoRoot, "apps/landing/doc_build"),
  themeDir: fileURLToPath(new URL("./theme", import.meta.url)),
  base,
  siteOrigin: origin,
  title: "Mattrax",
  description:
    "Documentation for Mattrax, the open-source MDM for Windows, Apple and Android: platform guides, configuration as code and self-hosting.",
  lang: "en",
  // The docs have no public directory of their own. The wordmarks are the
  // landing Worker's root assets, which `theme/components/NavTitle` links
  // without the docs base, and the favicon is emitted from the same file.
  logo: {
    light: "/mattrax.png",
    dark: "/mattrax-white.png",
    width: 104,
    height: 16,
  },
  // Rspress prefixes root-relative hrefs with the docs base, so the wordmark
  // link is rendered by the custom `theme/components/NavTitle` component. It
  // points at the product home in the same tab; the docs no longer need a
  // separate external "Mattrax" nav item.
  logoHref: "/",
  icon: new URL("../../apps/landing/public/favicon.ico", import.meta.url).href,
  // Rspress already emits the title, description and og:title/description.
  // These add what link previews and search engines need on top.
  head: [
    ["meta", { property: "og:site_name", content: "Mattrax" }],
    ["meta", { property: "og:locale", content: "en_US" }],
    ["meta", { name: "twitter:card", content: "summary_large_image" }],
    ["meta", { name: "twitter:site", content: "@mattraxapp" }],
    perRoute((route) => ["link", { rel: "canonical", href: pageUrl(route) }]),
    perRoute((route) => ["meta", { property: "og:url", content: pageUrl(route) }]),
    perRoute((route) => ["meta", { property: "og:image", content: ogImageUrl(route) }]),
    perRoute(() => ["meta", { property: "og:image:type", content: "image/png" }]),
    perRoute(() => ["meta", { property: "og:image:width", content: "1200" }]),
    perRoute(() => ["meta", { property: "og:image:height", content: "630" }]),
  ],
  globalStyles: fileURLToPath(new URL("./global.css", import.meta.url)),
  llms: false,
  plugins: [pluginLlms(), agentsPage],
  // In development the docs are proxied through the landing dev server, which
  // runs its own HMR socket on the same origin. The Rsbuild client connects
  // straight to the docs server's port instead of the page's.
  builderConfig: {
    dev: { client: { port: "<port>" } },
  },
  route: {
    cleanUrls: true,
    cleanUrlsRedirect: true,
  },
  search: {
    codeBlocks: true,
  },
  /**
   * Shiki highlights fenced code blocks at build time. Rspress only ships the
   * TypeScript/JavaScript grammars by default; these docs also use shell,
   * JSON, YAML and Kotlin. List them explicitly; an unlisted language fails
   * the lazy grammar load rather than falling back to plain text.
   */
  markdown: {
    shiki: {
      langs: ["ts", "tsx", "js", "jsx", "bash", "json", "yaml", "http", "diff", "nginx", "kotlin"],
    },
  },
  themeConfig: {
    search: true,
    lastUpdated: true,
    enableContentAnimation: true,
    enableScrollToTop: true,
    editLink: {
      docRepoBaseUrl: "https://github.com/mattrax/Mattrax/tree/main/docs",
    },
    footer: {
      message:
        '<p>Mattrax — open-source MDM for Windows, Apple and Android. <a href="https://mattrax.app">mattrax.app</a> · <a href="/docs/llms.txt">llms.txt</a></p>',
    },
    nav: [{ text: "API reference", link: "https://manage.mattrax.app/api/docs" }],
    socialLinks: [
      {
        icon: "github",
        mode: "link",
        content: "https://github.com/mattrax/Mattrax",
      },
    ],
    sidebar: {
      "/": [
        {
          text: "Overview",
          collapsible: true,
          collapsed: false,
          items: [
            { text: "Documentation", link: "/" },
            { text: "Pricing", link: "/pricing" },
          ],
        },
        {
          text: "Management",
          collapsible: true,
          collapsed: false,
          items: [
            { text: "Apple", link: "/management/apple" },
            { text: "Android", link: "/management/android" },
            { text: "Windows", link: "/management/windows" },
          ],
        },
        {
          text: "Platforms",
          collapsible: true,
          collapsed: false,
          items: [
            { text: "Apple MDM", link: "/apple-mdm" },
            { text: "Android device management", link: "/android-dm" },
            { text: "Android DM bridge contract", link: "/android-dm-bridge" },
          ],
        },
        {
          text: "Operations",
          collapsible: true,
          collapsed: false,
          items: [{ text: "Self-hosting", link: "/self-hosting" }],
        },
        {
          text: "Policies",
          collapsible: true,
          collapsed: false,
          items: [{ text: "Policies", link: "/policies/" }],
        },
        {
          text: "Developer",
          collapsible: true,
          collapsed: true,
          items: [
            { text: "Overview", link: "/developer/" },
            { text: "Project guide", link: "/developer/guide" },
            { text: "API reference", link: "https://manage.mattrax.app/api/docs" },
          ],
        },
      ],
    },
  },
});
