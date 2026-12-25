import { Alert, Button, Check, Field, Input, Label } from "@mattrax/ui";
import { useSearchParams } from "@solidjs/router";
import { createSignal, Show } from "solid-js";
import { ErrorAlert, ServicesHead } from "~/components/services";
import { ServicesShell } from "~/components/services/shell";
import { createAction } from "~/lib/actions";
import { hostOf } from "~/lib/server-origin";
import { session } from "~/services/auth-client";
import { claimServer } from "~/services/client";

const text = (value: unknown) => (typeof value === "string" ? value : Array.isArray(value) && typeof value[0] === "string" ? value[0] : "");

export default function ClaimPage() {
  const [search] = useSearchParams();
  const [code, setCode] = createSignal(text(search.code));
  const [claimed, setClaimed] = createSignal<{ server_key: string; origin: string | null } | null>(null);
  const { busy, error, run } = createAction();
  const unverified = () => {
    const state = session();
    return state.status === "signedIn" && !state.user.emailVerified;
  };

  const submit = (event: SubmitEvent) => {
    event.preventDefault();
    void run("claim", async () => {
      setClaimed(await claimServer(code().trim()));
    });
  };

  return (
    <>
      <ServicesHead title="Claim a server" />
      <ServicesShell
        page="Claim a server"
        title="Claim a server"
        description="A self-hosted server logs a claim link while it is unclaimed. Claiming it lets your account create tenants on it."
      >
        <Show
          when={claimed()}
          fallback={
            <form onSubmit={submit} novalidate class="space-y-4 rounded-xl border border-border bg-card p-5 shadow-card">
              <Field>
                <Label for="claim-code">Claim code</Label>
                <Input
                  id="claim-code"
                  autocomplete="off"
                  placeholder="ABCD-EFGH-JKLM"
                  value={code()}
                  onInput={(event) => setCode(event.currentTarget.value)}
                />
              </Field>
              <Show when={unverified()}>
                <Alert tone="warning" title="Verify your email first">
                  Sign in with an email code to verify your address, then claim the server.
                </Alert>
              </Show>
              <ErrorAlert title="Could not claim the server" message={error()} />
              <Button type="submit" pending={busy() === "claim"} disabled={busy() !== null || code().trim().length === 0}>
                Claim server
              </Button>
            </form>
          }
        >
          {(server) => (
            <Alert tone="success" icon={<Check />} title="Server claimed">
              {server().origin ? hostOf(server().origin ?? "") : "The server"} is yours. You can now create tenants on it from the server or with mttx.
              <span class="mt-2 block font-mono text-xs break-all">{server().server_key}</span>
            </Alert>
          )}
        </Show>
      </ServicesShell>
    </>
  );
}
