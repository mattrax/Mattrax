import { Alert, Button, CodeInput, CreditCard, KeyRound, LoadingState, Mail, TriangleAlert } from "@mattrax/ui";
import type { JSX } from "@solidjs/web";
import { createSignal, onSettled, Show } from "solid-js";
import { AuthShell, CommandBlock, DetailList, DetailRow, ErrorAlert, ServicesHead } from "~/components/services";
import { errorMessage, formatDate, redirectToLogin, ServicesError, servicesFetch } from "~/services/client";
import { ACCOUNT_PAGE_PATH, AUTH_SESSION_PATH, TENANT_LINKS_PATH } from "~/services/paths";

interface LinkSummary {
  readonly link_id: string;
  readonly tenant_name: string;
  readonly server_origin: string;
  readonly fingerprint: string;
  readonly expires_at: number;
  readonly approved: boolean;
}

const FREE_DAYS = 30;
const CODE_LENGTH = 8;

function Grant(props: { icon: JSX.Element; title: string; children: JSX.Element }) {
  return (
    <li class="flex gap-3">
      <span class="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-md border border-border bg-surface text-muted-foreground [&_svg]:size-3.5">
        {props.icon}
      </span>
      <div class="min-w-0">
        <p class="text-sm font-medium text-foreground">{props.title}</p>
        <p class="mt-0.5 text-sm leading-6 text-muted-foreground">{props.children}</p>
      </div>
    </li>
  );
}

/**
 * Where an admin approves linking a self-hosted tenant, from the URL that
 * `mttx services link` opens. Approving sends them to Stripe Checkout.
 * Rendered on demand, never prerendered.
 */
export default function ServicesAuthorizePage() {
  const [summary, setSummary] = createSignal<LinkSummary | null>(null);
  const [email, setEmail] = createSignal<string | null>(null);
  const [missing, setMissing] = createSignal(false);
  const [code, setCode] = createSignal("");
  const [busy, setBusy] = createSignal<"approve" | "deny" | null>(null);
  const [denied, setDenied] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const linkId = () => window.location.pathname.split("/").pop() ?? "";
  let codeInput: HTMLInputElement | undefined;

  onSettled(() => {
    void (async () => {
      const session = await fetch(AUTH_SESSION_PATH);
      if (session.status === 401) return redirectToLogin();
      const account = (await session.json().catch(() => null)) as { email?: string } | null;
      setEmail(account?.email ?? null);
      try {
        setSummary(await servicesFetch<LinkSummary>(`${TENANT_LINKS_PATH}/${encodeURIComponent(linkId())}/summary`));
      } catch (error_) {
        if (error_ instanceof ServicesError && error_.status === 404) setMissing(true);
        else setError(errorMessage(error_));
      }
    })();
  });

  const needsCode = () => !summary()?.approved;
  const codeReady = () => !needsCode() || code().length === CODE_LENGTH;
  const body = () => (needsCode() ? { user_code: code() } : {});

  const run = async (name: "approve" | "deny", action: () => Promise<void>) => {
    if (busy()) return;
    setBusy(name);
    setError(null);
    try {
      await action();
    } catch (error_) {
      if (error_ instanceof ServicesError && error_.code === "link_not_found") setMissing(true);
      else if (error_ instanceof ServicesError && error_.code === "code_invalid") {
        setError("That code does not match. Check it against the one mttx printed. Five wrong codes cancel the request.");
        setCode("");
        setTimeout(() => codeInput?.focus());
      } else setError(errorMessage(error_));
      setBusy(null);
    }
  };

  const approve = (event?: SubmitEvent) => {
    event?.preventDefault();
    if (!codeReady()) {
      setError("Enter the code shown by mttx.");
      return;
    }
    void run("approve", async () => {
      const result = await servicesFetch<{ checkout_url: string }>(
        `${TENANT_LINKS_PATH}/${encodeURIComponent(linkId())}/approve`,
        { method: "POST", body: body() },
      );
      window.location.assign(result.checkout_url);
    });
  };

  const deny = () => {
    if (!codeReady()) {
      setError("Enter the code shown by mttx to deny the request.");
      return;
    }
    void run("deny", async () => {
      await servicesFetch(`${TENANT_LINKS_PATH}/${encodeURIComponent(linkId())}/deny`, { method: "POST", body: body() });
      setDenied(true);
      setBusy(null);
    });
  };

  const freeUntil = () => formatDate(Math.floor(Date.now() / 1000) + FREE_DAYS * 24 * 60 * 60);

  return (
    <>
      <ServicesHead title="Link a server" />
      <Show
        when={!missing()}
        fallback={
          <AuthShell
            title="This request is no longer valid"
            description="It was denied, expired or has already been approved. Nothing was linked by this page."
          >
            <div class="space-y-4">
              <p class="text-center text-sm text-muted-foreground">To start over, run this on your Mattrax server:</p>
              <CommandBlock command="mttx services link" />
              <Button as="a" href={ACCOUNT_PAGE_PATH} variant="outline" size="lg" class="h-10 w-full">
                Go to your account
              </Button>
            </div>
          </AuthShell>
        }
      >
        <Show
          when={summary()}
          fallback={
            <AuthShell title="Link a self-hosted server">
              <Show when={error()} fallback={<LoadingState label="Loading the request" />}>
                <ErrorAlert title="Could not load the request" message={error()} />
              </Show>
            </AuthShell>
          }
        >
          {(link) => (
            <Show
              when={!denied()}
              fallback={
                <AuthShell
                  title="Request denied"
                  description={
                    <>
                      <span class="font-medium text-foreground">{link().tenant_name}</span> was not linked and cannot use
                      this request again. You can close this page.
                    </>
                  }
                >
                  <Button as="a" href={ACCOUNT_PAGE_PATH} variant="outline" size="lg" class="h-10 w-full">
                    Go to your account
                  </Button>
                </AuthShell>
              }
            >
              <AuthShell
                wide
                title="Link a self-hosted server"
                description="A Mattrax server asked to link to your Mattrax Services account. Approve only if you started this from your own server."
                footer={
                  <>
                    You can revoke a link at any time from your{" "}
                    <a href={ACCOUNT_PAGE_PATH} class="font-medium text-foreground underline underline-offset-2">
                      account
                    </a>
                    .
                  </>
                }
              >
                <div class="space-y-6">
                  <div class="rounded-xl border border-border bg-card p-4 shadow-card">
                    <p class="text-base font-semibold tracking-tight break-words">{link().tenant_name}</p>
                    <div class="mt-3">
                      <DetailList>
                        <DetailRow label="Server">{link().server_origin}</DetailRow>
                        <DetailRow label="Key fingerprint" mono>
                          {link().fingerprint}
                        </DetailRow>
                      </DetailList>
                    </div>
                  </div>

                  <div>
                    <h2 class="text-sm font-semibold">Linking lets this server</h2>
                    <ul class="mt-3 space-y-4">
                      <Grant icon={<KeyRound />} title="Get Apple push certificates">
                        Mattrax signs its push certificate requests, so it can manage iPhones, iPads and Macs.
                      </Grant>
                      <Grant icon={<Mail />} title="Send email from Mattrax">
                        Sign-in codes and alerts for its administrators, sent from services@mattrax.app under the tenant's
                        name.
                      </Grant>
                      <Grant icon={<CreditCard />} title={email() ? `Bill ${email()}` : "Bill this account"}>
                        $10 per month for this tenant, free until {freeUntil()}. Stripe asks for a payment method next.
                      </Grant>
                    </ul>
                  </div>

                  <Alert tone="warning" icon={<TriangleAlert />} title="Only approve a server you run">
                    Anyone holding this server's key can send email in Mattrax's name and get push certificates billed to
                    you. If someone sent you this page or the code, deny it.
                  </Alert>

                  <form class="space-y-4" onSubmit={approve} novalidate>
                    <Show when={needsCode()}>
                      <div class="flex flex-col items-center gap-2">
                        <label id="user-code-label" class="text-sm font-medium text-muted-foreground">
                          Enter the code mttx printed
                        </label>
                        <CodeInput
                          ref={(element) => (codeInput = element)}
                          autofocus
                          length={CODE_LENGTH}
                          groupSize={4}
                          mode="alphanumeric"
                          autocomplete="off"
                          value={code()}
                          disabled={busy() !== null}
                          invalid={error() !== null}
                          aria-labelledby="user-code-label"
                          aria-describedby={error() ? "authorize-error" : "user-code-hint"}
                          onValueChange={(value) => {
                            setCode(value);
                            setError(null);
                          }}
                        />
                        <p id="user-code-hint" class="text-xs text-subtle-foreground">
                          It proves you are at the server that asked to link.
                        </p>
                      </div>
                    </Show>
                    <Show when={error()}>
                      {(message) => (
                        <p id="authorize-error" role="alert" class="page-enter text-center text-sm text-destructive">
                          {message()}
                        </p>
                      )}
                    </Show>
                    <div class="grid gap-2 sm:grid-cols-[1fr_2fr]">
                      <Button
                        type="button"
                        variant="outline"
                        size="lg"
                        class="order-last h-10 sm:order-first"
                        pending={busy() === "deny"}
                        disabled={busy() !== null}
                        onClick={deny}
                      >
                        Deny
                      </Button>
                      <Button type="submit" size="lg" class="h-10" pending={busy() === "approve"} disabled={busy() !== null || !codeReady()}>
                        {link().approved ? "Continue to payment details" : "Approve and continue"}
                      </Button>
                    </div>
                  </form>
                </div>
              </AuthShell>
            </Show>
          )}
        </Show>
      </Show>
    </>
  );
}