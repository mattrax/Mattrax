import { useEffect } from "react";
import { Layout as DefaultLayout } from "@rspress/core/theme-original";
import type { LayoutProps } from "@rspress/core/theme-original";
import { initAnalytics } from "../../../../../apps/landing/src/analytics/analytics";
import { DocsBreadcrumbJsonLd } from "../DocsBreadcrumbJsonLd";

/**
 * The docs shell.
 *
 * Wraps the default layout so every documentation page ships its
 * `BreadcrumbList` JSON-LD in the statically rendered HTML, whether or not
 * client JavaScript ever runs.
 *
 * The docs share the landing site's origin, so they reuse its PostHog setup
 * and reverse proxy. Later page navigations are captured by PostHog's history
 * integration.
 */
export function Layout(props: LayoutProps) {
  useEffect(initAnalytics, []);

  return (
    <>
      <DocsBreadcrumbJsonLd />
      <DefaultLayout {...props} />
    </>
  );
}
