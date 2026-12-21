import path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig } from "@rspress/core";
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
 * output stays in the repository-root `doc_build/` copied into the landing
 * Worker's static assets under `/docs/`.
 */
const docsRoot = fileURLToPath(new URL("..", import.meta.url));

const repoRoot = fileURLToPath(new URL("../..", import.meta.url));

export default defineConfig({
  root: docsRoot,
  outDir: path.join(repoRoot, "doc_build"),
  themeDir: fileURLToPath(new URL("./theme", import.meta.url)),
  base: "/docs/",
  siteOrigin: origin,
  title: "Mattrax",
  description:
    "Documentation for Mattrax device management — Apple, Android and platform implementation notes.",
  lang: "en",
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
  icon: "/favicon.ico",
  globalStyles: fileURLToPath(new URL("../styles/global.css", import.meta.url)),
  llms: false,
  plugins: [pluginLlms()],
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
        '<p>Mattrax — device management infrastructure. <a href="https://mattrax.app">mattrax.app</a> · <a href="/docs/llms.txt">llms.txt</a></p>',
    },
    nav: [],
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
          items: [{ text: "Documentation", link: "/" }],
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
      ],
    },
  },
});
