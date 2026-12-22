import { Alert, Button, CreditCard, Field, KeyRound, Label, Mail, NativeSelect, TriangleAlert } from "@mattrax/ui";
import type { JSX } from "@solidjs/web";
import { useSearchParams } from "@solidjs/router";
import { createMemo, createSignal, Show } from "solid-js";
import { AuthShell, DetailList, DetailRow, ErrorAlert, ServicesHead } from "~/components/services";
import { RequireSession } from "~/components/services/shell";
import { createAction } from "~/lib/actions";
import { liveSubscription, listSubscriptions } from "~/lib/billing";
import { createLoader } from "~/lib/loader";
import { createMemberships } from "~/lib/memberships";
import { hostOf, isServerOrigin, MATTRAX_CLOUD_ORIGIN } from "~/lib/server-origin";
import { canManage, createLinkApproval, formatDate, type Role } from "~/services/client";
import { ACCOUNT_PAGE_PATH } from "~/services/paths";

const text = (value: unknown) => (typeof value === "string" ? value : Array.isArray(value) && typeof value[0] === "string" ? value[0] : "");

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
 * Approves linking a server to an organisation, from the URL `mttx services link`
 * opens. Everything the server sent is a claim, labelled as one. Rendered on
 * demand, never prerendered.
 */
export default function LinkPage() {
  const [search] = useSearchParams();
  const request = () => ({
    origin: text(search.origin),
    tenant_id: text(search.tenant_id),
    name: text(search.name),
    key_sha256: text(search.key_sha256),
    requested_by: text(search.requested_by),
    state: text(search.state),
    return_to: text(search.return_to),
  });
  const valid = () => {
    const value = request();
    return isServerOrigin(value.origin) && value.tenant_id !== "" && value.name !== "" && value.key_sha256 !== "" && value.state !== "";
  };
  const hosted = () => request().origin === MATTRAX_CLOUD_ORIGIN;

  const memberships = createMemberships();
  const administered = () => (memberships.data() ?? []).filter((membership) => canManage(membership.role as Role));
  const [picked, setPicked] = createSignal<string | null>(null);
  const organisationId = createMemo(() => picked() ?? administered()[0]?.organization.id ?? null);
  const organisation = () => administered().find((membership) => membership.organization.id === organisationId())?.organization;

  const subscriptions = createLoader(
    () => organisationId(),
    (id) => (id ? listSubscriptions(id) : Promise.resolve([])),
  );
  const priceLine = () => {
    const name = organisation()?.name ?? "the organisation";
    const live = liveSubscription(subscriptions.data() ?? []);
    if (live?.status === "trialing" && live.trialEnd) {
      return `Adds $10 per month to ${name}'s subscription. Free until ${formatDate(new Date(live.trialEnd).getTime() / 1000)}, then billed.`;
    }
    if (live) return `Adds $10 per month to ${name}'s subscription.`;
    return `Adds $10 per month to ${name}'s subscription, after 30 days free on a new subscription. Stripe asks for a payment method next.`;
  };

  const { busy, error, run } = createAction();
  const [denied, setDenied] = createSignal(false);

  const approve = () =>
    run("approve", async () => {
      const value = request();
      const id = organisationId();
      if (!id) throw new Error("Choose an organisation you own or administer.");
      const result = await createLinkApproval({
        organization_id: id,
        origin: value.origin,
        tenant_id: value.tenant_id,
        name: value.name,
        key_sha256: value.key_sha256,
        requested_by: value.requested_by,
        state: value.state,
        ...(value.return_to ? { return_to: value.return_to } : {}),
      });
      window.location.assign("checkout_url" in result ? result.checkout_url : result.redirect);
    });

  return (
    <>
      <ServicesHead title="Link a server" />
      <RequireSession>
        <Show
          when={valid()}
          fallback={
            <AuthShell title="This link request is not valid" description="Start again from your Mattrax server with mttx services link.">
              <Button as="a" href={ACCOUNT_PAGE_PATH} variant="outline" size="lg" class="h-10 w-full">
                Go to your account
              </Button>
            </AuthShell>
          }
        >
          <Show
            when={!denied()}
            fallback={
              <AuthShell title="Request denied" description={`${request().name} was not linked. You can close this page.`}>
                <Button as="a" href={ACCOUNT_PAGE_PATH} variant="outline" size="lg" class="h-10 w-full">
                  Go to your account
                </Button>
              </AuthShell>
            }
          >
            <AuthShell
              wide
              title="Link a self-hosted server"
              description="A Mattrax server asks to link to one of your organisations. Approve only if you started this from your own server."
            >
              <div class="space-y-6">
                <ErrorAlert title="Something went wrong" message={error()} />
                <div class="rounded-xl border border-border bg-card p-4 shadow-card">
                  <p class="text-xs text-subtle-foreground">Claimed by the server. Not verified by Mattrax.</p>
                  <p class="mt-1 text-base font-semibold tracking-tight break-words">{request().name}</p>
                  <div class="mt-3">
                    <DetailList>
                      <DetailRow label="Server">{request().origin}</DetailRow>
                      <DetailRow label="Host">{hostOf(request().origin)}</DetailRow>
                      <DetailRow label="Requested by">{request().requested_by || "Not given"}</DetailRow>
                      <DetailRow label="Key fingerprint" mono>
                        {request().key_sha256}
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
                      Sign-in codes and alerts for its administrators, sent from Mattrax.
                    </Grant>
                    <Grant icon={<CreditCard />} title="Bill the organisation">
                      {hosted() ? "Hosted: devices above the free allowance are billed to the organisation." : priceLine()}
                    </Grant>
                  </ul>
                </div>

                <Alert tone="warning" icon={<TriangleAlert />} title="Only approve a server you run">
                  Anyone holding this server's key can send email in Mattrax's name and get push certificates billed to the organisation.
                  If someone sent you this page, deny it.
                </Alert>

                <Show
                  when={administered().length > 0}
                  fallback={<p class="text-center text-sm text-muted-foreground">You need to be an owner or admin of an organisation to approve this.</p>}
                >
                  <Field>
                    <Label for="link-organisation">Organisation</Label>
                    <NativeSelect id="link-organisation" value={organisationId() ?? ""} onChange={(event) => setPicked(event.currentTarget.value)}>
                      {administered().map((membership) => (
                        <option value={membership.organization.id}>
                          {membership.organization.name} ({membership.role})
                        </option>
                      ))}
                    </NativeSelect>
                  </Field>
                  <div class="mt-4 grid gap-2 sm:grid-cols-[1fr_2fr]">
                    <Button
                      type="button"
                      variant="outline"
                      size="lg"
                      class="order-last h-10 sm:order-first"
                      disabled={busy() !== null}
                      onClick={() => setDenied(true)}
                    >
                      Deny
                    </Button>
                    <Button type="button" size="lg" class="h-10" pending={busy() === "approve"} disabled={busy() !== null || !organisationId()} onClick={() => void approve()}>
                      Approve and continue
                    </Button>
                  </div>
                </Show>
              </div>
            </AuthShell>
          </Show>
        </Show>
      </RequireSession>
    </>
  );
}