import { useLocation } from "@solidjs/router";
import { raisedFailure } from "~/lib/errors";
import { Errored, Show } from "solid-js";
import type { ParentProps } from "solid-js";
import { Button } from "@mattrax/ui";
import BrandLogo from "~/components/brand-logo";
import { PageErrorFallback } from "~/components/error-boundary";
import UserDropdown from "~/components/user-dropdown";
import { authClient } from "~/lib/auth";
import { reportGlobalError } from "~/lib/global-errors";
import { publicPrimaryCta } from "~/lib/public-auth-cta";

export default function Layout(props: ParentProps) {
  const location = useLocation();
  const designer = () => location.pathname === "/designer";

  return (
    <div
      class={`public-safe-area flex min-h-screen flex-col font-sans ${
        designer() ? "h-svh min-h-0 overflow-hidden bg-background text-foreground" : "lp-theme"
      }`}
    >
      {/* Keyboard users land here first; the landing header repeats its links
          before the content starts. Other (landing) routes need their own
          `#main-content` target before this can apply to them. */}
      <Show when={location.pathname === "/"}>
        <SkipLink />
      </Show>
      <TopNavigation />
      <Errored
        fallback={(error, reset) => (
          <PageErrorFallback boundary="landing" error={error()} reset={reset} />
        )}
      >
        {props.children}
      </Errored>
      {/* The designer is a full-height tenant; a footer would create a
          second page-level scrollbar around it. */}
      <Show when={!designer()}>
        <Footer />
      </Show>
    </div>
  );
}

function SkipLink() {
  // Fragment navigation scrolls but does not move keyboard focus through the
  // client router, so focus the target explicitly.
  const focusMain = (event: MouseEvent) => {
    const target = document.getElementById("main-content");

    if (!target) return;

    event.preventDefault();
    target.focus({ preventScroll: true });
    target.scrollIntoView();
    history.replaceState(null, "", "#main-content");
  };

  return (
    <a
      href="#main-content"
      onClick={focusMain}
      class="sr-only z-50 rounded-md bg-primary px-3 py-2 text-xs font-medium text-primary-foreground focus:not-sr-only focus:fixed focus:top-3 focus:left-3"
    >
      Skip to content
    </a>
  );
}

const navigation = [
  { href: "/#product", label: "Product" },
  { href: "/#platforms", label: "Platforms" },
  { href: "/#pricing", label: "Pricing" },
  { href: "/docs/", label: "Docs", target: "_self" },
];

function TopNavigation() {
  const session = authClient.useSession();
  const cta = () => publicPrimaryCta(session().isPending, Boolean(session().data?.user));

  const handleLogout = async () => {
    try {
      const result = await authClient.signOut();

      if (result.error) {
        reportGlobalError(result.error);

        return;
      }
    } catch (error) {
      reportGlobalError(raisedFailure(error));

      return;
    }

    window.location.href = "/";
  };

  return (
    <header class="lp-header">
      <div class="lp-pill">
        <a href="/" class="lp-pill-brand touch-target min-h-11" aria-label="Mattrax home">
          <BrandLogo class="h-3.5" />
        </a>

        <nav aria-label="Primary" class="lp-pill-nav">
          {navigation.map((item) => (
            <a href={item.href} target={item.target}>
              {item.label}
            </a>
          ))}
        </nav>

        <div class="lp-pill-actions">
          <UserDropdown
            user={session().data?.user}
            pending={session().isPending}
            signInHref="/login"
            showDashboardLink
            onSignOut={handleLogout}
          />
          <Show when={cta()}>
            {(action) => (
              <a href={action().href} class="lp-pill-cta">
                {action().label}
              </a>
            )}
          </Show>
          <a href="/register" data-no-js-only class="lp-pill-cta">
            Start free
          </a>

          {/* Native popover: light-dismiss (outside click) and Escape come from
              the platform, with no JS listener to keep in sync. */}
          <Button
            type="button"
            variant="outline"
            size="icon-sm"
            popovertarget="landing-site-menu"
            aria-label="Open navigation menu"
            class="touch-target cursor-pointer rounded-full md:hidden"
          >
            <svg
              xmlns="http://www.w3.org/2000/svg"
              width="15"
              height="15"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="1.8"
              stroke-linecap="round"
              aria-hidden="true"
            >
              <path d="M4 6h16M4 12h16M4 18h16" />
            </svg>
          </Button>
        </div>
      </div>

      <div
        id="landing-site-menu"
        popover="auto"
        class="fixed inset-auto top-20 right-4 m-0 w-56 max-w-full overflow-hidden rounded-2xl border border-border bg-popover p-1 text-popover-foreground shadow-popover page-enter md:hidden"
      >
        <nav aria-label="Site">
          {navigation.map((item) => (
            <a
              href={item.href}
              target={item.target}
              class="flex min-h-11 items-center rounded-xl px-3 text-sm text-muted-foreground transition-colors duration-(--duration-hover) ease-swift hover:bg-hover hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset"
            >
              {item.label}
            </a>
          ))}
        </nav>
        <div class="mt-1 border-t border-border p-1">
          <Show
            when={cta()}
            fallback={
              <span
                data-js-pending
                class="block h-11 w-full animate-pulse rounded-full bg-hover"
                aria-hidden="true"
              />
            }
          >
            {(action) => (
              <a
                href={action().href}
                class="flex min-h-11 items-center justify-center rounded-full bg-primary px-3 text-sm font-medium text-primary-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-offset-2 focus-visible:ring-offset-popover"
              >
                {action().label}
              </a>
            )}
          </Show>
        </div>
      </div>
    </header>
  );
}

const footerLinks = [
  { href: "/docs/", label: "Docs", target: "_self" },
  { href: "/docs/api/", label: "REST API", target: "_self" },
  { href: "/designer", label: "Policy designer" },
  { href: "/privacy", label: "Privacy" },
  { href: "/terms", label: "Terms" },
  { href: "mailto:hello@mattrax.app", label: "Support" },
  { href: "https://github.com/oscartbeaumont/mattraxe", label: "GitHub", target: "_blank" },
];

function Footer() {
  return (
    <footer class="lp-footer mt-auto">
      <div class="lp-wrap lp-footer-inner">
        <a
          href="/"
          class="touch-target inline-flex min-h-11 items-center"
          aria-label="Mattrax home"
        >
          <BrandLogo class="h-3" />
        </a>
        <nav aria-label="Footer">
          {footerLinks.map((link) => (
            <a
              href={link.href}
              target={link.target}
              class="touch-target max-sm:inline-flex max-sm:min-h-11 max-sm:items-center"
            >
              {link.label}
            </a>
          ))}
        </nav>
        <p class="lp-footer-legal">
          © {new Date().getFullYear()} Mattrax Technologies Inc. · AGPL-3.0 source · free during
          alpha
        </p>
      </div>
    </footer>
  );
}
