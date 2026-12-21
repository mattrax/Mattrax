import type { ParentProps } from "solid-js";
import Footer from "./footer";
import Nav from "./nav";

/**
 * The frame every route renders inside. The nav and footer live here rather
 * than in each page so they are the same elements, in the same place, on
 * every page, and stay mounted across client-side navigation.
 */
export default function SiteLayout(props: ParentProps) {
  return (
    <>
      <a href="#main" class="skip-link">
        Skip to content
      </a>
      <Nav />
      <main id="main" tabindex="-1" class="flex flex-col">
        {props.children}
      </main>
      <Footer />
    </>
  );
}
