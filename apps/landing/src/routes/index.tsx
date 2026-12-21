import { onSettled } from "solid-js";
import Bento from "~/components/bento/bento";
import Cta from "~/components/cta";
import Hero from "~/components/hero";
import PlatformStrip from "~/components/platform-strip";
import Seo from "~/components/seo";
import SurfaceEdges from "~/components/surface-edges";
import { DISCORD_URL, GITHUB_URL, SITE_URL, X_URL } from "~/lib/links";
import { revealOnScroll } from "~/lib/motion";

/** Leads with the category terms people search for; the tagline is for link previews. */
const TITLE = "Mattrax: Open-source MDM for Windows, Apple & Android";
const DESCRIPTION =
  "Open-source, self-hostable MDM for Windows, Apple and Android. Settings live in Git, so you see what a change will do before it ships and undo it in one step.";
const SOCIAL_TITLE = "Mattrax — MDM without surprises";
const SOCIAL_DESCRIPTION =
  "Open-source device management for IT teams. See what a change will do before it goes out, know which devices have it, and undo it in one step.";
const IMAGE_ALT =
  "Mattrax: MDM without surprises. A reviewed policy change rolling out to 133 of 240 devices, with one-step undo.";

const STRUCTURED_DATA = {
  "@context": "https://schema.org",
  "@graph": [
    {
      "@type": "Organization",
      "@id": `${SITE_URL}/#organization`,
      name: "Mattrax",
      url: `${SITE_URL}/`,
      logo: `${SITE_URL}/icon-512.png`,
      sameAs: [GITHUB_URL, DISCORD_URL, X_URL],
    },
    {
      "@type": "WebSite",
      "@id": `${SITE_URL}/#website`,
      name: "Mattrax",
      url: `${SITE_URL}/`,
      description: DESCRIPTION,
      inLanguage: "en",
      publisher: { "@id": `${SITE_URL}/#organization` },
    },
  ],
};

export default function HomePage() {
  onSettled(() => revealOnScroll());

  return (
    <>
      <Seo
        title={TITLE}
        description={DESCRIPTION}
        path="/"
        socialTitle={SOCIAL_TITLE}
        socialDescription={SOCIAL_DESCRIPTION}
        imageAlt={IMAGE_ALT}
      />
      <script
        type="application/ld+json"
        innerHTML={JSON.stringify(STRUCTURED_DATA).replaceAll("<", String.raw`\u003c`)}
      />
      <SurfaceEdges />
      <div>
        <Hero />
        <PlatformStrip />
        <Bento />
        <Cta />
      </div>
    </>
  );
}
