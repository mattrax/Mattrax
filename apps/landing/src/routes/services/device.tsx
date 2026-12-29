import { Alert, Button, Check, CodeInput, TriangleAlert } from "@mattrax/ui";
import { useSearchParams } from "@solidjs/router";
import { createSignal, Match, Show, Switch } from "solid-js";
import { AuthShell, ErrorAlert, ServicesHead } from "~/components/services";
import { RequireSession } from "~/components/services/shell";
import { createAction } from "~/lib/actions";
import { authClient, session } from "~/services/auth/auth-client";
import { MTTX_CLIENT_ID } from "~/services/trust/tokens";

const text = (value: unknown) => (typeof value === "string" ? value : Array.isArray(value) && typeof value[0] === "string" ? value[0] : "");

const normaliseUserCode = (value: string) => value.toUpperCase().replaceAll(/[^A-Z0-9]/g, "");

const deviceError = (failure: object, fallback: string) =>
  new Error("error_description" in failure && typeof failure.error_description === "string" ? failure.error_description : fallback);

type Step = { readonly kind: "enter" } | { readonly kind: "review"; readonly userCode: string } | { readonly kind: "done"; readonly approved: boolean };

export default function DevicePage() {
  const [search] = useSearchParams();
  const [code, setCode] = createSignal(normaliseUserCode(text(search.user_code)).slice(0, 8));
  const [step, setStep] = createSignal<Step>({ kind: "enter" });
  const { busy, error, run, setError } = createAction();
  const done = () => {
    const current = step();
    return current.kind === "done" ? current : null;
  };
  const email = () => {
    const current = session();
    return current.status === "signedIn" ? current.user.email : "";
  };

  const submit = (value: string = code()) => {
    if (busy()) return;
    void run("look-up", async () => {
      const userCode = normaliseUserCode(value);
      if (!userCode) throw new Error("Enter the code shown in your terminal.");
      const { data, error: failure } = await authClient.device({ query: { user_code: userCode } });
      if (failure) throw deviceError(failure, "That code is not valid or has expired.");
      if (data.status !== "pending") throw new Error("That code has already been used. Run mttx auth login again.");
      if (data.client_id !== MTTX_CLIENT_ID) throw new Error("That code is not for the Mattrax CLI.");
      setStep({ kind: "review", userCode });
    });
  };

  const lookUp = (event: SubmitEvent) => {
    event.preventDefault();
    submit();
  };

  const decide = (approve: boolean) =>
    run(approve ? "approve" : "deny", async () => {
      const current = step();
      if (current.kind !== "review") return;
      const { error: failure } = approve
        ? await authClient.device.approve({ userCode: current.userCode })
        : await authClient.device.deny({ userCode: current.userCode });
      if (failure) throw deviceError(failure, "That code is not valid or has expired.");
      setStep({ kind: "done", approved: approve });
    });

  return (
    <>
      <ServicesHead title="Sign in to the Mattrax CLI" />
      <RequireSession>
        <Switch>
          <Match when={step().kind === "enter"}>
            <AuthShell title="Sign in to the Mattrax CLI" description="Enter the code shown by mttx auth login in your terminal.">
              <form class="space-y-4" onSubmit={lookUp} novalidate aria-labelledby="auth-heading">
                <div class="flex flex-col items-center gap-2">
                  <span id="user-code-label" class="sr-only">Code from your terminal</span>
                  <CodeInput
                    id="user-code"
                    name="user-code"
                    autofocus
                    length={8}
                    groupSize={4}
                    mode="alphanumeric"
                    autocomplete="off"
                    enterKeyHint="go"
                    value={code()}
                    invalid={error() !== null}
                    disabled={busy() === "look-up"}
                    aria-labelledby="user-code-label"
                    aria-describedby={error() ? "user-code-error" : undefined}
                    onValueChange={(value) => {
                      setCode(value);
                      setError(null);
                    }}
                    onComplete={(value) => submit(value)}
                  />
                </div>
                <Show when={error()}>
                  <div id="user-code-error">
                    <ErrorAlert title="Could not continue" message={error()} />
                  </div>
                </Show>
                <Button type="submit" size="lg" class="h-10 w-full" pending={busy() === "look-up"} disabled={code().length !== 8}>
                  Continue
                </Button>
              </form>
            </AuthShell>
          </Match>
          <Match when={step().kind === "review"}>
            <AuthShell
              wide
              title="Allow the Mattrax CLI?"
              description={
                <>
                  The CLI gets full access to your Mattrax account, <span class="font-medium text-foreground">{email()}</span>: it can do anything you
                  can on mattrax.app, including getting sign-in tokens for Mattrax servers and creating tenants.
                </>
              }
            >
              <div class="space-y-5">
                <Alert tone="warning" icon={<TriangleAlert />} title="Only continue if you started this">
                  Allow only if you just ran mttx auth login yourself and the code matches your terminal.
                </Alert>
                <ErrorAlert title="Something went wrong" message={error()} />
                <div class="grid gap-2 sm:grid-cols-2">
                  <Button type="button" variant="outline" size="lg" class="h-10" pending={busy() === "deny"} disabled={busy() !== null} onClick={() => void decide(false)}>
                    Deny
                  </Button>
                  <Button type="button" size="lg" class="h-10" pending={busy() === "approve"} disabled={busy() !== null} onClick={() => void decide(true)}>
                    Allow
                  </Button>
                </div>
              </div>
            </AuthShell>
          </Match>
          <Match when={done()}>
            {(result) => (
              <AuthShell
                title={result().approved ? "The CLI is signed in" : "Request denied"}
                description="You can close this page and return to your terminal."
              >
                <Show when={result().approved}>
                  <div class="flex justify-center text-muted-foreground [&_svg]:size-6">
                    <Check />
                  </div>
                </Show>
              </AuthShell>
            )}
          </Match>
        </Switch>
      </RequireSession>
    </>
  );
}