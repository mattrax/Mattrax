import {
  Avatar,
  Badge,
  Button,
  Field,
  Input,
  KeyRound,
  Label,
  SegmentedControl,
  SegmentedControlItem,
  Skeleton,
} from "@mattrax/ui";
import type { JSX } from "@solidjs/web";
import { createSignal, For, Show } from "solid-js";
import { ErrorAlert, initials, Section, ServicesHead } from "~/components/services";
import { ServicesShell, signedIn } from "~/components/services/shell";
import { createLoader } from "~/lib/loader";
import { authClient, authError, errorText, refreshSession } from "~/services/auth/auth-client";

const THEME_KEY = "mattrax-theme";
type Theme = "light" | "dark" | "system";

const THEMES = ["system", "light", "dark"] as const;

const isTheme = (value: string | null): value is Theme => value === "system" || value === "light" || value === "dark";

function applyTheme(theme: Theme) {
  const dark = theme === "dark" || (theme === "system" && window.matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.classList.toggle("dark", dark);
  localStorage.setItem(THEME_KEY, theme);
}

const storedTheme = (): Theme => {
  const value = typeof localStorage === "undefined" ? null : localStorage.getItem(THEME_KEY);
  return value === "light" || value === "dark" ? value : "system";
};

type Passkey = { id: string; name?: string | null; createdAt: Date | string };
type ActiveSession = {
  token: string;
  userAgent?: string | null;
  ipAddress?: string | null;
  updatedAt: Date | string;
};

const when = (value: Date | string) =>
  new Date(value).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });

function RowSkeleton() {
  return (
    <div class="flex items-center gap-3 py-3">
      <Skeleton class="size-8 rounded-md" />
      <div class="min-w-0 flex-1 space-y-1.5">
        <Skeleton class="h-3.5 w-48" />
        <Skeleton class="h-3 w-32" />
      </div>
    </div>
  );
}

function IconTile(props: { children: JSX.Element }) {
  return (
    <span class="flex size-8 shrink-0 items-center justify-center rounded-md bg-surface text-muted-foreground ring-1 ring-inset ring-border">
      {props.children}
    </span>
  );
}

function MonitorIcon(props: { class?: string }) {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="1.75"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      class={props.class}
    >
      <rect width="20" height="14" x="2" y="3" rx="2" />
      <path d="M8 21h8M12 17v4" />
    </svg>
  );
}

/** The signed-in person's profile, passkeys, sessions and theme. Account deletion isn't offered: owners transfer ownership to leave. */
export default function ServicesAccountPage() {
  const current = signedIn;
  const [name, setName] = createSignal("");
  const [busy, setBusy] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [passkeyName, setPasskeyName] = createSignal("");
  const [theme, setTheme] = createSignal<Theme>(storedTheme());

  const passkeys = createLoader(
    () => current()?.user.id ?? null,
    async (id): Promise<Passkey[] | null> => {
      if (!id) return null;
      const { data, error: failure } = await authClient.passkey.listUserPasskeys();
      if (failure) throw authError(failure);
      return data ?? [];
    },
  );
  const sessions = createLoader(
    () => current()?.user.id ?? null,
    async (id): Promise<ActiveSession[] | null> => {
      if (!id) return null;
      const { data, error: failure } = await authClient.listSessions();
      if (failure) throw authError(failure);
      return data ?? [];
    },
  );

  const run = async (label: string, action: () => Promise<void>) => {
    if (busy()) return;
    setBusy(label);
    setError(null);
    try {
      await action();
    } catch (error_) {
      setError(errorText(error_));
    } finally {
      setBusy(null);
    }
  };

  const saveName = () =>
    run("name", async () => {
      const { error: failure } = await authClient.updateUser({ name: name().trim() });
      if (failure) throw authError(failure);
      await refreshSession();
    });

  const addPasskey = () =>
    run("passkey", async () => {
      const { error: failure } = await authClient.passkey.addPasskey({
        name: passkeyName().trim() || undefined,
      });
      if (failure) throw authError(failure);
      setPasskeyName("");
      passkeys.reload();
    });

  const removePasskey = (id: string) =>
    run(`passkey-${id}`, async () => {
      const { error: failure } = await authClient.passkey.deletePasskey({ id });
      if (failure) throw authError(failure);
      passkeys.reload();
    });

  const revokeSession = (token: string) =>
    run(`session-${token}`, async () => {
      const { error: failure } = await authClient.revokeSession({ token });
      if (failure) throw authError(failure);
      sessions.reload();
    });

  const signOutEverywhere = () =>
    run("sessions", async () => {
      const { error: failure } = await authClient.revokeOtherSessions();
      if (failure) throw authError(failure);
      sessions.reload();
    });

  const chooseTheme = (value: Theme) => {
    setTheme(value);
    applyTheme(value);
  };

  return (
    <>
      <ServicesHead title="Account" />
      <ServicesShell
        page="Account"
        title="Account"
        description={
          <Show when={current()} fallback={<Skeleton class="mt-1.5 h-4 w-40" />}>
            {(state) => state().user.email}
          </Show>
        }
      >
        <ErrorAlert title="Something went wrong" message={error()} />

        <Section
          title="Profile"
          description="Your name is shown to the Mattrax servers you sign in to."
          footer={
            <Button
              type="button"
              size="sm"
              pending={busy() === "name"}
              disabled={busy() !== null || !name().trim()}
              onClick={() => void saveName()}
            >
              Save
            </Button>
          }
        >
          <Show
            when={current()}
            fallback={
              <div aria-busy="true">
                <span class="sr-only">Loading profile</span>
                <div class="mb-4 flex items-center gap-3">
                  <Skeleton class="size-9 rounded-full" />
                  <span class="min-w-0 space-y-1.5">
                    <Skeleton class="block h-4 w-32" />
                    <Skeleton class="block h-3 w-44" />
                  </span>
                </div>
                <Field>
                  <Label for="account-name">Name</Label>
                  <Input id="account-name" disabled value="" />
                </Field>
              </div>
            }
          >
            {(state) => (
              <>
                <div class="mb-4 flex items-center gap-3">
                  <Avatar size="lg">{initials(state().user.name || state().user.email || "?")}</Avatar>
                  <span class="min-w-0">
                    <span class="block truncate text-sm font-medium text-foreground">{state().user.name}</span>
                    <span class="block truncate text-xs text-muted-foreground">{state().user.email}</span>
                  </span>
                </div>
                <Field>
                  <Label for="account-name">Name</Label>
                  <Input
                    id="account-name"
                    value={name() || state().user.name || ""}
                    onInput={(event) => setName(event.currentTarget.value)}
                  />
                </Field>
              </>
            )}
          </Show>
        </Section>

        <Section
          title="Passkeys"
          description="Sign in without a code. Passkeys stay on your devices."
          footer={
            <div class="flex w-full items-center gap-2">
              <Input
                aria-label="Passkey name"
                placeholder="Name (optional)"
                value={passkeyName()}
                onInput={(event) => setPasskeyName(event.currentTarget.value)}
                class="h-8 max-w-56 text-xs"
              />
              <Button
                type="button"
                size="sm"
                class="ml-auto"
                pending={busy() === "passkey"}
                disabled={busy() !== null}
                onClick={() => void addPasskey()}
              >
                Add passkey
              </Button>
            </div>
          }
        >
          <ErrorAlert title="Could not load passkeys" message={passkeys.error() ? errorText(passkeys.error()) : null} />
          <Show
            when={passkeys.data()}
            fallback={
              <Show when={!passkeys.error()}>
                <div aria-busy="true" class="divide-y divide-border">
                  <span class="sr-only">Loading passkeys</span>
                  <RowSkeleton />
                  <RowSkeleton />
                </div>
              </Show>
            }
          >
            {(list) => (
              <Show when={list().length > 0} fallback={<p class="text-sm text-muted-foreground">No passkeys yet.</p>}>
                <ul class="divide-y divide-border">
                  <For each={list()}>
                    {(passkey) => (
                      <li class="flex items-center gap-3 py-3">
                        <IconTile>
                          <KeyRound class="size-4" />
                        </IconTile>
                        <span class="min-w-0 flex-1">
                          <span class="block truncate text-sm text-foreground">{passkey.name || "Passkey"}</span>
                          <span class="block text-xs text-muted-foreground">Added {when(passkey.createdAt)}</span>
                        </span>
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          pending={busy() === `passkey-${passkey.id}`}
                          disabled={busy() !== null}
                          onClick={() => void removePasskey(passkey.id)}
                        >
                          Remove
                        </Button>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            )}
          </Show>
        </Section>

        <Section
          title="Sessions"
          description="Devices and browsers signed in to your account."
          footer={
            <Button
              type="button"
              variant="outline"
              size="sm"
              pending={busy() === "sessions"}
              disabled={busy() !== null}
              onClick={() => void signOutEverywhere()}
            >
              Sign out everywhere else
            </Button>
          }
        >
          <ErrorAlert title="Could not load sessions" message={sessions.error() ? errorText(sessions.error()) : null} />
          <Show
            when={sessions.data()}
            fallback={
              <Show when={!sessions.error()}>
                <div aria-busy="true" class="divide-y divide-border">
                  <span class="sr-only">Loading sessions</span>
                  <RowSkeleton />
                  <RowSkeleton />
                </div>
              </Show>
            }
          >
            {(list) => (
              <ul class="divide-y divide-border">
                <For each={list()}>
                  {(entry) => (
                    <li class="flex items-center gap-3 py-3">
                      <IconTile>
                        <MonitorIcon class="size-4" />
                      </IconTile>
                      <span class="min-w-0 flex-1">
                        <span class="block truncate text-sm text-foreground" title={entry.userAgent ?? undefined}>
                          {entry.userAgent || "Unknown device"}
                        </span>
                        <span class="block text-xs text-muted-foreground">
                          Last seen {when(entry.updatedAt)}
                          {entry.ipAddress ? ` · ${entry.ipAddress}` : ""}
                        </span>
                      </span>
                      <Show
                        when={entry.token !== current()?.sessionToken}
                        fallback={<Badge variant="success">This device</Badge>}
                      >
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          pending={busy() === `session-${entry.token}`}
                          disabled={busy() !== null}
                          onClick={() => void revokeSession(entry.token)}
                        >
                          Revoke
                        </Button>
                      </Show>
                    </li>
                  )}
                </For>
              </ul>
            )}
          </Show>
        </Section>

        <Section title="Theme" description="Applies to this browser.">
          <SegmentedControl
            aria-label="Theme"
            value={theme()}
            onValueChange={(value) => {
              if (isTheme(value)) chooseTheme(value);
            }}
          >
            <For each={THEMES}>
              {(value) => (
                <SegmentedControlItem value={value}>{value[0].toUpperCase() + value.slice(1)}</SegmentedControlItem>
              )}
            </For>
          </SegmentedControl>
        </Section>

        <p class="text-xs leading-5 text-subtle-foreground">Accounts can't be deleted from here.</p>
      </ServicesShell>
    </>
  );
}
