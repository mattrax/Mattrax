import { Coda, Faq, Pricing } from "~/components/landing/convert";
import Hero from "~/components/landing/hero";
import How from "~/components/landing/how";
import { Api, Platforms, WaysIn } from "~/components/landing/sections";

export default function Page() {
  return (
    <main id="main-content" tabindex="-1">
      <Hero />
      <How />
      <Platforms />
      <WaysIn />
      <Api />
      <Pricing />
      <Faq />
      <Coda />
    </main>
  );
}
