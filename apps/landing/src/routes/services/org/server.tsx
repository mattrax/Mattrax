import { Alert, ArrowUpRight, Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, LoadingState, TriangleAlert } from "@mattrax/ui";
import { useParams } from "@solidjs/router";
import { createSignal, For, Show } from "solid-js";
import { CommandBlock, DetailList, DetailRow, ErrorAlert, LinkStatusBadge, Section, ServicesHead } from "~/components/services";
import { ServicesShell } from "~/components/services/shell";
import { createLoader } from "~/lib/loader";
import { createMemberships, membershipFor } from "~/lib/memberships";
import { hostOf, isServerOrigin } from "~/lib/server-origin";
import { canManage, errorMessage, formatAgo, formatDate, formatDateTime, getLink, revokeLink } from "~/services/client";
import { billingPagePath } from "~/services/paths";

/** One linked server: its details, billing, and revocation for self-hosted links. */
export default function ServerPage() {
  const params = useParams<{ org: string; link: string }>();
  const memberships = createMemberships();
  const detail = createLoader(
    () => params.link,
    (id) => getLink(id),
  );
  const [confirming, setConfirming] = createSignal(false);
  const [revoking, setRevoking] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);

  const role = () => membershipFor(memberships.data(), params.org)?.role;
  const canRevoke = () => {
    const link = detail.data();
    return link !== undefined && !link.hosted && link.status === "active" && canManage(role());
  };
  const host = () => {
    const current = detail.data();
    return current ? hostOf(current.server_origin) : undefined;
  };
  const openOrigin = () => {
    const link = detail.data();
    if (!link || !isServerOrigin(link.server_origin)) return null;
    return `${link.server_origin}/t/${encodeURIComponent(link.tenant_id)}`;
  };

  const revoke = async () => {
    setRevoking(true);
    setError(null);
    try {
      await revokeLink(params.link);
      setConfirming(false);
      detail.reload();
    } catch (error_) {
      setError(errorMessage(error_));
    } finally {
      setRevoking(false);
    }
  };

  return (
    <>
      <ServicesHead title="Server" />
      <ServicesShell
        page="Server"
        org={params.org}
        title={detail.data()?.tenant_name ?? "Server"}
        description={host()}
        actions={
          <Show when={openOrigin()}>
            {(href) => (
              <Button as="a" href={href()} target="_blank" rel="noreferrer" variant="outline" size="sm">
                Open server
                <ArrowUpRight class="size-3.5" />
              </Button>
            )}
          </Show>
        }
      >
        <ErrorAlert title="Something went wrong" message={error() ?? (detail.error() ? errorMessage(detail.error()) : null)} />
        <Show when={detail.data()} fallback={<Show when={!detail.error()}><LoadingState label="Loading the server" /></Show>}>
          {(link) => (
            <>
              <Show when={link().status === "revoked"}>
                <Section title="This link is revoked" description="Mattrax Services no longer signs for this server or bills for it. To link again, run this on the server.">
                  <CommandBlock command="mttx services link" />
                </Section>
              </Show>

              <Show when={link().warnings.length > 0}>
                <Alert tone="warning" icon={<TriangleAlert />} title="Warnings reported by the server">
                  <ul class="list-disc space-y-1 pl-4">
                    <For each={link().warnings}>{(warning) => <li>{warning}</li>}</For>
                  </ul>
                </Alert>
              </Show>

              <Section title="Server" description="Values the server reports about itself are labelled as such. Only the link ID and organisation are set by Mattrax.">
                <DetailList>
                  <DetailRow label="Address" copy={link().server_origin}>
                    {link().server_origin}
                    <Show when={!link().hosted}>
                      <span class="block text-xs text-subtle-foreground">Reported by the server, not verified</span>
                    </Show>
                  </DetailRow>
                  <DetailRow label="Hosting">{link().hosted ? "Mattrax Cloud" : "Self-hosted"}</DetailRow>
                  <DetailRow label="Tenant ID" mono copy={link().tenant_id}>
                    {link().tenant_id}
                  </DetailRow>
                  <DetailRow label="Link ID" mono copy={link().id}>
                    {link().id}
                  </DetailRow>
                  <DetailRow label="Status">
                    <LinkStatusBadge status={link().status} />
                  </DetailRow>
                  <DetailRow label="Server version">{link().server_version ?? "Not reported yet"}</DetailRow>
                  <DetailRow label="Last heartbeat">
                    <Show when={link().last_heartbeat_at} fallback="None yet">
                      {(at) => `${formatAgo(at())} (${formatDateTime(at())})`}
                    </Show>
                  </DetailRow>
                  <DetailRow label="Active devices">{link().active_devices}</DetailRow>
                  <DetailRow label="APNs certificate">
                    <Show when={link().apns_expires_at} fallback="Not reported yet">
                      {(at) => `Expires ${formatDate(at())}`}
                    </Show>
                  </DetailRow>
                  <DetailRow label="Approved by">
                    <Show when={link().approver} fallback="Unknown">
                      {(approver) => `${approver().name} (${approver().email})`}
                    </Show>
                    <span class="block text-xs text-subtle-foreground">on {formatDateTime(link().approved_at)}</span>
                  </DetailRow>
                </DetailList>
              </Section>

              <Section
                title="Billing"
                description={
                  link().hosted
                    ? "Devices above the free allowance are billed to the organisation."
                    : "$10 per month on the organisation's subscription while this link is active. Services pause if the subscription lapses."
                }
                footer={
                  <Button as="a" href={billingPagePath(params.org)} variant="outline" size="sm">
                    Open billing
                  </Button>
                }
              />

              <Show when={canRevoke()}>
                <Section
                  danger
                  title="Revoke link"
                  description="Signing and billing for this link stop straight away. Access that people on this server got through the organisation's roles does not stop: remove those roles on the Members page."
                  footerNote="The server can't sign requests again until it links again."
                  footer={
                    <Button type="button" variant="destructive" size="sm" onClick={() => setConfirming(true)}>
                      Revoke link
                    </Button>
                  }
                />
              </Show>
              <Show when={!link().hosted && !canManage(role()) && role() !== undefined}>
                <p class="text-xs text-subtle-foreground">Only owners and admins can revoke a server.</p>
              </Show>
            </>
          )}
        </Show>
      </ServicesShell>

      <Dialog open={confirming()} onOpenChange={(open: boolean) => !revoking() && setConfirming(open)}>
        <DialogContent class="max-w-md">
          <DialogHeader>
            <DialogTitle>Revoke {detail.data()?.tenant_name}?</DialogTitle>
            <DialogDescription>
              {host() ?? "This server"} stops getting Mattrax Services signing and email
              immediately. The organisation's billing for this link ends with it.
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button type="button" variant="outline" disabled={revoking()} onClick={() => setConfirming(false)}>
              Cancel
            </Button>
            <Button type="button" variant="destructive" pending={revoking()} onClick={() => void revoke()}>
              Revoke link
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}