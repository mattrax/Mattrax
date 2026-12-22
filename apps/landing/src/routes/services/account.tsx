import { Button, Input, Label, Field, Badge } from "@mattrax/ui";
import { createSignal, For, Show } from "solid-js";
import { ErrorAlert, Section, ServicesHead } from "~/components/services";
import { ServicesShell } from "~/components/services/shell";
import { createLoader } from "~/lib/loader";
import { authClient, authError, errorText, refreshSession, session } from "~/services/auth-client";

const THEME_KEY = "mattrax-theme";
type Theme = "light" | "dark" | "system";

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
type ActiveSession = { token: string; userAgent?: string | null; ipAddress?: string | null; updatedAt: Date | string };

const when = (value: Date | string) => new Date(value).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });

/** The signed-in person's profile, passkeys, sessions and theme. Account deletion isn't offered: owners transfer ownership to leave. */
export default function ServicesAccountPage() {
  const current = () => {
    const state = session();
    return state.status === "signedIn" ? state : null;
  };
  const [name, setName] = createSignal("");
  const [busy, setBusy] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [passkeyName, setPasskeyName] = createSignal("");
  const [theme, setTheme] = createSignal<Theme>(storedTheme());

  const passkeys = createLoader(
    () => current()?.user.id ?? null,
    async (id): Promise<Passkey[]> => {
      if (!id) return [];
      const { data, error: failure } = await authClient.passkey.listUserPasskeys();
      if (failure) throw authError(failure);
      return data ?? [];
    },
  );
  const sessions = createLoader(
    () => current()?.user.id ?? null,
    async (id): Promise<ActiveSession[]> => {
      if (!id) return [];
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
      const { error: failure } = await authClient.passkey.addPasskey({ name: passkeyName().trim() || undefined });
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
    <ServicesShell page="Account" title="Account" description={current()?.user.email}>
      <ErrorAlert title="Something went wrong" message={error()} />

      <Section
        title="Profile"
        description="Your name is shown to administrators of the organisations you belong to."
        footer={
          <Button type="button" size="sm" pending={busy() === "name"} disabled={busy() !== null || !name().trim()} onClick={() => void saveName()}>
            Save
          </Button>
        }
      >
        <Field>
          <Label for="account-name">Name</Label>
          <Input
            id="account-name"
            value={name() || current()?.user.name || ""}
            onInput={(event) => setName(event.currentTarget.value)}
          />
        </Field>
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
            <Button type="button" size="sm" class="ml-auto" pending={busy() === "passkey"} disabled={busy() !== null} onClick={() => void addPasskey()}>
              Add passkey
            </Button>
          </div>
        }
      >
        <Show when={passkeys.data()?.length} fallback={<p class="text-sm text-muted-foreground">No passkeys yet.</p>}>
          <ul class="divide-y divide-border">
            <For each={passkeys.data() ?? []}>
              {(passkey) => (
                <li class="flex items-center gap-3 py-3">
                  <span class="min-w-0 flex-1">
                    <span class="block truncate text-sm text-foreground">{passkey.name || "Passkey"}</span>
                    <span class="block text-xs text-muted-foreground">Added {when(passkey.createdAt)}</span>
                  </span>
                  <Button type="button" variant="ghost" size="sm" pending={busy() === `passkey-${passkey.id}`} disabled={busy() !== null} onClick={() => void removePasskey(passkey.id)}>
                    Remove
                  </Button>
                </li>
              )}
            </For>
          </ul>
        </Show>
      </Section>

      <Section
        title="Sessions"
        description="Devices and browsers signed in to your account."
        footer={
          <Button type="button" variant="outline" size="sm" pending={busy() === "sessions"} disabled={busy() !== null} onClick={() => void signOutEverywhere()}>
            Sign out everywhere else
          </Button>
        }
      >
        <ul class="divide-y divide-border">
          <For each={sessions.data() ?? []}>
            {(entry) => (
              <li class="flex items-center gap-3 py-3">
                <span class="min-w-0 flex-1">
                  <span class="block truncate text-sm text-foreground">{entry.userAgent || "Unknown device"}</span>
                  <span class="block text-xs text-muted-foreground">
                    Last seen {when(entry.updatedAt)}
                    {entry.ipAddress ? ` · ${entry.ipAddress}` : ""}
                  </span>
                </span>
                <Show
                  when={entry.token !== current()?.sessionToken}
                  fallback={<Badge variant="success">This device</Badge>}
                >
                  <Button type="button" variant="ghost" size="sm" pending={busy() === `session-${entry.token}`} disabled={busy() !== null} onClick={() => void revokeSession(entry.token)}>
                    Revoke
                  </Button>
                </Show>
              </li>
            )}
          </For>
        </ul>
      </Section>

      <Section title="Theme" description="Applies to this browser.">
        <div class="flex gap-2" role="group" aria-label="Theme">
          <For each={["system", "light", "dark"] as const}>
            {(value) => (
              <Button type="button" variant={theme() === value ? "secondary" : "outline"} size="sm" aria-pressed={theme() === value ? "true" : "false"} onClick={() => chooseTheme(value)}>
                {value[0].toUpperCase() + value.slice(1)}
              </Button>
            )}
          </For>
        </div>
      </Section>

      <p class="text-xs leading-5 text-subtle-foreground">
        To leave an organisation, transfer its ownership first. Accounts can't be deleted from here.
      </p>
    </ServicesShell>
    </>
  );
}