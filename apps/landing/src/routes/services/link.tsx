import {
  Alert,
  Button,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
  CheckboxField,
  CircleCheck,
  Field,
  Input,
  Label,
  TriangleAlert,
} from "@mattrax/ui";
import { Meta, Title } from "@solidjs/meta";
import { useParams } from "@solidjs/router";
import { createSignal, onCleanup, onSettled, Show } from "solid-js";
import SurfaceEdges from "~/components/surface-edges";
import { API_PREFIX } from "~/services/paths";

/** Mirrors `LinkSummaryResponse` in `~/services/api`, without loading Effect in the browser. */
interface LinkSummary {
  id: string;
  state: "pending" | "signed" | "expired" | "denied";
  tenant_name: string;
  server_origin: string;
  csr_fingerprint: string;
  verified_email: string | null;
  expires_at: number;
  turnstile_site_key: string;
}

interface TurnstileApi {
  render(element: HTMLElement, options: Record<string, unknown>): string;
  getResponse(widgetId: string): string | undefined;
  reset(widgetId: string): void;
  remove(widgetId: string): void;
}

declare global {
  interface Window {
    turnstile?: TurnstileApi;
  }
}

type Step = "email" | "code" | "approve" | "signed";

const TURNSTILE_SCRIPT = "https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit";

function loadTurnstile(): Promise<TurnstileApi> {
  if (window.turnstile) return Promise.resolve(window.turnstile);
  return new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = TURNSTILE_SCRIPT;
    script.async = true;
    script.onload = () => (window.turnstile ? resolve(window.turnstile) : reject(new Error("Turnstile did not load")));
    script.onerror = () => reject(new Error("Turnstile did not load"));
    document.head.appendChild(script);
  });
}

class RequestError extends Error {}

async function call<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(`${API_PREFIX}/v1/apns/links/${path}`, {
    ...init,
    headers: { "content-type": "application/json" },
  });
  const data = (await response.json().catch(() => null)) as { message?: string } | null;
  if (!response.ok) throw new RequestError(data?.message ?? "Request failed. Try again.");
  return data as T;
}

/**
 * Where a person verifies their email and approves an Apple Push certificate
 * request that a Mattrax server created. Rendered on demand, never prerendered.
 */
export default function ServicesLinkPage() {
  const params = useParams<{ id: string }>();
  const [link, setLink] = createSignal<LinkSummary | null>(null);
  const [loadError, setLoadError] = createSignal<string | null>(null);
  const [step, setStep] = createSignal<Step>("email");
  const [email, setEmail] = createSignal("");
  const [code, setCode] = createSignal("");
  const [consent, setConsent] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [status, setStatus] = createSignal<{ message: string; kind: "info" | "error" | "success" } | null>(null);
  let sessionToken: string | null = null;
  let turnstile: TurnstileApi | undefined;
  let widgetId: string | undefined;
  let widgetElement: HTMLDivElement | undefined;

  // Each token is single-use: read it when submitting and reset afterwards.
  const turnstileToken = () => (turnstile && widgetId ? (turnstile.getResponse(widgetId) ?? "") : "");
  const resetTurnstile = () => {
    if (turnstile && widgetId) turnstile.reset(widgetId);
  };

  onSettled(() => {
    const id = encodeURIComponent(params.id);
    call<LinkSummary>(`${id}/summary`)
      .then(async (summary) => {
        setLink(summary);
        if (summary.state !== "pending" || !summary.turnstile_site_key) return;
        turnstile = await loadTurnstile();
        if (!widgetElement) return;
        widgetId = turnstile.render(widgetElement, {
          sitekey: summary.turnstile_site_key,
          action: "apns-link",
        });
      })
      .catch((error: unknown) =>
        setLoadError(error instanceof RequestError ? error.message : "Could not load this request."),
      );
  });

  onCleanup(() => {
    if (turnstile && widgetId) turnstile.remove(widgetId);
  });

  const run = async (pending: string, action: () => Promise<void>) => {
    setBusy(true);
    setStatus({ message: pending, kind: "info" });
    try {
      await action();
    } catch (error) {
      setStatus({ message: error instanceof Error ? error.message : "Request failed.", kind: "error" });
    } finally {
      setBusy(false);
      resetTurnstile();
    }
  };

  const id = () => encodeURIComponent(params.id);

  const sendCode = () =>
    run("Sending code…", async () => {
      await call(`${id()}/email`, {
        method: "POST",
        body: JSON.stringify({ email: email(), turnstile_token: turnstileToken() }),
      });
      setStep("code");
      setStatus({ message: "Code sent. Check your email.", kind: "success" });
    });

  const verifyCode = () =>
    run("Verifying…", async () => {
      const result = await call<{ session_token: string }>(`${id()}/verify`, {
        method: "POST",
        body: JSON.stringify({ email: email(), code: code().trim(), turnstile_token: turnstileToken() }),
      });
      sessionToken = result.session_token;
      setStep("approve");
      setStatus({ message: "Email verified. Review the request and approve below.", kind: "info" });
    });

  const approve = () =>
    run("Signing request…", async () => {
      if (!sessionToken) throw new Error("Verify your email first.");
      await call(`${id()}/approve`, {
        method: "POST",
        body: JSON.stringify({ session_token: sessionToken }),
      });
      sessionToken = null;
      setStep("signed");
      // The signed alert says the rest.
      setStatus(null);
    });

  return (
    <>
      <Title>Approve Apple Push certificate request — Mattrax</Title>
      <Meta name="robots" content="noindex, nofollow" />
      <Meta name="referrer" content="no-referrer" />

      <SurfaceEdges />
      <div class="shell page-enter flex justify-center py-14 sm:py-20">
        <div class="w-full max-w-md space-y-4 text-foreground">
          <div class="mb-8 text-center">
            <h1 class="text-2xl font-semibold">Apple Push certificate request</h1>
            <p class="mt-1 text-sm text-subtle-foreground">
              Review this request before approving it. Signing produces the certificate request you upload to Apple's
              Push Certificates Portal.
            </p>
          </div>

          <Show when={loadError()}>
            {(message) => (
              <Alert tone="destructive" icon={<TriangleAlert />} title="Request unavailable">
                {message()}
              </Alert>
            )}
          </Show>
          <Show when={!link() && !loadError()}>
            <p class="text-center text-sm text-muted-foreground">Loading request…</p>
          </Show>

          <Show when={link()}>
            {(current) => (
              <>
                <Card>
                  <CardHeader>
                    <CardTitle>Request details</CardTitle>
                    <CardDescription>Check these match the Mattrax server you are setting up.</CardDescription>
                  </CardHeader>
                  <CardContent>
                    <dl class="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-2 text-xs leading-5">
                      <dt class="text-muted-foreground">Tenant</dt>
                      <dd class="font-medium break-words">{current().tenant_name}</dd>
                      <dt class="text-muted-foreground">Server</dt>
                      <dd class="font-mono break-all">{current().server_origin}</dd>
                      <dt class="text-muted-foreground">CSR fingerprint</dt>
                      <dd class="font-mono break-all" data-numeric>
                        {current().csr_fingerprint}
                      </dd>
                    </dl>
                  </CardContent>
                </Card>

                <Show when={current().state === "signed" || step() === "signed"}>
                  <Alert tone="success" icon={<CircleCheck />} title="This request has been signed">
                    {current().verified_email ? `Verified by ${current().verified_email}. ` : ""}You can close this
                    page and return to your Mattrax command.
                  </Alert>
                </Show>
                <Show when={current().state === "expired"}>
                  <Alert tone="destructive" icon={<TriangleAlert />} title="This request has expired">
                    Run the setup command again to create a new request.
                  </Alert>
                </Show>
                <Show when={current().state === "denied"}>
                  <Alert tone="destructive" icon={<TriangleAlert />} title="This request was denied" />
                </Show>

                <Show when={current().state === "pending" && step() !== "signed"}>
                  <Card>
                    <Show when={step() === "email" || step() === "code"}>
                      <CardHeader>
                        <CardTitle>Verify your email</CardTitle>
                        <CardDescription>
                          We will email you a 6-digit code. The code expires after 10 minutes.
                        </CardDescription>
                      </CardHeader>
                      <CardContent class="space-y-4">
                        <Field>
                          <Label for="email">Email address</Label>
                          <Input
                            id="email"
                            type="email"
                            autocomplete="email"
                            maxlength={254}
                            required
                            class="h-9"
                            value={email()}
                            onInput={(event) => setEmail(event.currentTarget.value)}
                          />
                        </Field>
                        <Button
                          type="button"
                          variant={step() === "code" ? "outline" : "default"}
                          class="w-full"
                          pending={busy() && step() === "email"}
                          disabled={busy()}
                          onClick={sendCode}
                        >
                          {step() === "code" ? "Send a new code" : "Send code"}
                        </Button>
                        <Show when={step() === "code"}>
                          <Field>
                            <Label for="code">6-digit code</Label>
                            <Input
                              id="code"
                              type="text"
                              inputmode="numeric"
                              autocomplete="one-time-code"
                              maxlength={6}
                              pattern="[0-9]{6}"
                              placeholder="000000"
                              required
                              class="h-10 text-center"
                              value={code()}
                              onInput={(event) => setCode(event.currentTarget.value.replaceAll(/\D/g, "").slice(0, 6))}
                            />
                          </Field>
                          <Button type="button" class="w-full" pending={busy()} onClick={verifyCode}>
                            Verify code
                          </Button>
                        </Show>
                      </CardContent>
                    </Show>

                    <Show when={step() === "approve"}>
                      <CardHeader>
                        <CardTitle>Approve signing</CardTitle>
                        <CardDescription>
                          Mattrax will sign the certificate request above. It can only be signed once.
                        </CardDescription>
                      </CardHeader>
                      <CardContent class="space-y-4">
                        <CheckboxField
                          checked={consent()}
                          onCheckedChange={setConsent}
                          label="I am authorised to request an Apple Push certificate for this organisation."
                        />
                        <Button
                          type="button"
                          class="w-full"
                          pending={busy()}
                          disabled={!consent()}
                          onClick={approve}
                        >
                          Approve and sign
                        </Button>
                      </CardContent>
                    </Show>

                    {/* Approving needs no challenge; hide the widget but keep it mounted. */}
                    <CardContent class={step() === "approve" ? "hidden" : "pt-0"}>
                      <div class="min-h-[65px]" ref={widgetElement} />
                      <Show when={!current().turnstile_site_key}>
                        <Alert tone="destructive" icon={<TriangleAlert />}>
                          Human verification is not configured for this service.
                        </Alert>
                      </Show>
                    </CardContent>
                  </Card>
                </Show>

                <Show when={status()}>
                  {(current) => (
                    <p
                      role={current().kind === "error" ? "alert" : "status"}
                      aria-live="polite"
                      class={`page-enter text-center text-sm ${
                        current().kind === "error"
                          ? "text-destructive"
                          : current().kind === "success"
                            ? "text-success"
                            : "text-muted-foreground"
                      }`}
                    >
                      {current().message}
                    </p>
                  )}
                </Show>
              </>
            )}
          </Show>
        </div>
      </div>
    </>
  );
}
