import { onSettled } from "solid-js";
import { Meta, Title } from "@solidjs/meta";
import Bento from "~/components/bento/bento";
import Cta from "~/components/cta";
import Footer from "~/components/footer";
import Hero from "~/components/hero";
import Nav from "~/components/nav";
import PlatformStrip from "~/components/platform-strip";
import SurfaceEdges from "~/components/surface-edges";
import { revealOnScroll } from "~/lib/motion";

const SITE_URL = "https://mattrax.app";
const TITLE = "Mattrax — Your fleet, observable and in Git.";
const DESCRIPTION =
  "Open-source device management for Windows, Apple and Android. Configuration lives in Git, every change is reviewed, and every device tells you exactly what state it's in.";
const OG_IMAGE = `${SITE_URL}/og-image.jpg`;
const OG_IMAGE_ALT = "Mattrax wordmark on a light tile.";

export default function HomePage() {
  onSettled(() => revealOnScroll());

  return (
    <>
      <Title>{TITLE}</Title>
      <Meta name="description" content={DESCRIPTION} />
      <Meta property="og:type" content="website" />
      <Meta property="og:site_name" content="Mattrax" />
      <Meta property="og:url" content={`${SITE_URL}/`} />
      <Meta property="og:title" content={TITLE} />
      <Meta property="og:description" content={DESCRIPTION} />
      <Meta property="og:image" content={OG_IMAGE} />
      <Meta property="og:image:type" content="image/jpeg" />
      <Meta property="og:image:width" content="1200" />
      <Meta property="og:image:height" content="630" />
      <Meta property="og:image:alt" content={OG_IMAGE_ALT} />
      <Meta name="twitter:card" content="summary_large_image" />
      <Meta name="twitter:title" content={TITLE} />
      <Meta name="twitter:description" content={DESCRIPTION} />
      <Meta name="twitter:image" content={OG_IMAGE} />
      <Meta name="twitter:image:alt" content={OG_IMAGE_ALT} />

      <SurfaceEdges />
      <a href="#main" class="skip-link">
        Skip to content
      </a>
      <Nav />
      <main id="main" tabindex="-1">
        <Hero />
        <PlatformStrip />
        <Bento />
        <Cta />
      </main>
      <Footer />
    </>
  );
}
