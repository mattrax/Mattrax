import {
  Avatar,
  ChevronDown,
  ChevronRight,
  cn,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuGroup,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
  Skeleton,
} from "@mattrax/ui";
import type { JSX } from "@solidjs/web";
import { useLocation } from "@solidjs/router";
import { onSettled, Show } from "solid-js";
import { AuthShellSkeleton, initials, SkipLink, Wordmark } from "~/components/services";
import { authClient, refreshSession, session } from "~/services/auth/auth-client";
import { redirectToLogin } from "~/services/edge/client";
import { ACCOUNT_PAGE_PATH, LOGIN_PAGE_PATH } from "~/services/base/paths";

export function signedIn() {
  const state = session();
  return state.status === "signedIn" ? state : null;
}

/** Gates an AuthShell page: checks the session on mount and sends signed-out visitors to sign-in. */
export function RequireSession(props: { children: JSX.Element }) {
  onSettled(() => {
    void refreshSession().then((state) => {
      if (state.status === "signedOut") redirectToLogin();
    });
  });

  return (
    <Show when={signedIn()} fallback={<AuthShellSkeleton />}>
      {props.children}
    </Show>
  );
}

function UserMenu() {
  const location = useLocation();
  const user = () => signedIn()?.user;
  const signOut = async () => {
    await authClient.signOut();
    window.location.replace(LOGIN_PAGE_PATH);
  };
  const onTenants = () => location.pathname === "/services" || location.pathname.startsWith("/services/t/");
  const onAccount = () => location.pathname === ACCOUNT_PAGE_PATH;

  return (
    <Show when={signedIn()} fallback={<Skeleton class="h-8 w-14 rounded-full" />}>
      <DropdownMenu>
        <DropdownMenuTrigger
          aria-label="Account menu"
          class="group flex h-8 items-center gap-1 rounded-full p-0.5 pr-2 text-subtle-foreground outline-none transition-colors hover:bg-hover hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring data-[expanded]:bg-hover data-[expanded]:text-foreground"
        >
          <Avatar class="size-7 bg-brand-muted text-[11px] font-medium tracking-wide text-brand ring-brand/15">
            {initials(user()?.name || user()?.email || "?")}
          </Avatar>
          <ChevronDown class="size-3.5 transition-transform group-data-[expanded]:rotate-180" />
        </DropdownMenuTrigger>
        <DropdownMenuContent class="w-60">
          <DropdownMenuGroup>
            <div class="px-2 py-1.5">
              <span class="block truncate text-sm font-medium text-foreground">{user()?.name}</span>
              <span class="block truncate text-xs text-muted-foreground">{user()?.email}</span>
            </div>
          </DropdownMenuGroup>
          <DropdownMenuSeparator />
          <DropdownMenuItem
            as="a"
            href="/services"
            aria-current={onTenants() ? "page" : undefined}
            class={cn(onTenants() && "font-medium text-foreground")}
          >
            Tenants
          </DropdownMenuItem>
          <DropdownMenuItem
            as="a"
            href={ACCOUNT_PAGE_PATH}
            aria-current={onAccount() ? "page" : undefined}
            class={cn(onAccount() && "font-medium text-foreground")}
          >
            Account
          </DropdownMenuItem>
          <DropdownMenuItem as="a" href="/docs" target="_blank" rel="noreferrer">
            Documentation
          </DropdownMenuItem>
          <DropdownMenuItem as="a" href="/">
            mattrax.app
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem onSelect={() => void signOut()}>Sign out</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </Show>
  );
}

export function ServicesShell(props: {
  page: string;
  parent?: { readonly label: string; readonly href: string };
  leading?: JSX.Element;
  title: JSX.Element;
  description?: JSX.Element;
  actions?: JSX.Element;
  children: JSX.Element;
}) {
  onSettled(() => {
    void refreshSession().then((state) => {
      if (state.status === "signedOut") redirectToLogin();
    });
  });

  return (
    <div data-services-root class="flex min-h-svh flex-col bg-page text-foreground">
      <SkipLink />
      <header class="sticky top-0 z-20 h-13 border-b border-border bg-shell/85 backdrop-blur supports-[backdrop-filter]:bg-shell/75">
        <div class="mx-auto flex h-full w-full max-w-4xl items-center gap-4 px-4 sm:gap-6 sm:px-6">
          <div class="flex min-w-0 items-center gap-3">
            <a
              href="/"
              aria-label="Mattrax home"
              class="flex shrink-0 items-center rounded-sm outline-none transition-opacity hover:opacity-70 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Wordmark class="h-3.5" />
            </a>
            <span aria-hidden="true" class="h-4 w-px bg-border-strong" />
            <a
              href="/services"
              class="text-[13px] font-medium whitespace-nowrap text-muted-foreground transition-colors hover:text-foreground"
            >
              Cloud Services
            </a>
          </div>
          <div class="ml-auto flex items-center gap-3">
            <a
              href="/docs"
              target="_blank"
              rel="noreferrer"
              class="hidden text-[13px] text-muted-foreground hover:text-foreground sm:inline"
            >
              Docs
            </a>
            <UserMenu />
          </div>
        </div>
      </header>
      <main id="main" tabindex="-1" class="flex-1 bg-transparent outline-none">
        <div class="page-enter mx-auto w-full max-w-4xl px-4 py-8 sm:px-6 sm:py-12">
          <Show when={props.parent}>
            {(parent) => (
              <nav aria-label="Breadcrumb" class="mb-4 flex min-w-0 items-center gap-1.5 text-xs">
                <a href={parent().href} class="text-muted-foreground hover:text-foreground">
                  {parent().label}
                </a>
                <ChevronRight class="size-3 text-subtle-foreground" />
                <span aria-current="page" class="truncate font-medium text-foreground">
                  {props.page}
                </span>
              </nav>
            )}
          </Show>
          <header class="mb-8 flex flex-wrap items-center justify-between gap-4">
            <div class="flex min-w-0 items-center gap-4">
              {props.leading}
              <div class="min-w-0">
                <h1 class="text-2xl font-semibold tracking-tight">{props.title}</h1>
                <Show when={props.description}>
                  <div class="mt-1 text-sm text-muted-foreground">{props.description}</div>
                </Show>
              </div>
            </div>
            <Show when={props.actions}>
              <div class="flex shrink-0 items-center gap-2">{props.actions}</div>
            </Show>
          </header>
          <div class="space-y-6">{props.children}</div>
        </div>
      </main>
    </div>
  );
}
