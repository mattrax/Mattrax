import { For, Show } from "solid-js";
import { Match } from "effect";
import type { DeviceHealthResponse } from "@mattrax/enterprise-domain/client";
import { Button } from "@mattrax/ui";
import TimeHoverCard from "~/components/time-hover-card";
import { useDevicePageDeps } from "../../device-page-deps";
import { Chip, DeviceHealthTag, DetailCard, MetaRow } from "../device-detail-ui";
import {
  certificateDaysLabel,
  certificateTone,
  declarationIssues,
  declarationReasons,
  hasActiveCertificate,
  pushBadge,
} from "../health";

/**
 * Compliance, declaration, certificate and APNs health for one device. The
 * panel owns no queries or mutations: the page controller passes the settled
 * payload and the one write it can trigger (revoke identity), so a test can
 * render it with plain data.
 */
export default function HealthPanel(props: {
  data: DeviceHealthResponse | undefined;
  isPending: boolean;
  isError: boolean;
  error: unknown;
  onRetry: () => void;
  proto: string | undefined;
  writable: boolean;
  revokePending: boolean;
  onRevokeIdentity: () => void;
}) {
  const { SkeletonRows, QueryError } = useDevicePageDeps().common;
  const health = () => props.data;
  const issues = () => declarationIssues(health()?.declarations);
  const certificates = () => health()?.certificates ?? [];
  const badge = () => pushBadge(health());

  return (
    <DetailCard
      title="Health"
      description="Compliance rollup from enrollment, check-in freshness and declaration state."
      action={<DeviceHealthTag level={health()?.health.level ?? "unknown"} />}
    >
      <Show
        when={health()}
        fallback={
          <Show when={props.isError} fallback={<SkeletonRows rows={5} />}>
            <QueryError error={props.error} onRetry={props.onRetry} />
          </Show>
        }
      >
        {(data) => (
          <div class="space-y-4">
            <div class="space-y-4">
              <div class="space-y-2">
                <p class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                  Last seen{" "}
                  <TimeHoverCard
                    label="Last seen"
                    value={data().health.lastSeenAt}
                    display="utc"
                    fallback="Never"
                    class="inline w-auto"
                  />
                  <Show when={data().health.level === "missing"}>
                    <Chip tone="brand">MIA</Chip>
                  </Show>
                  <Show when={data().health.stale && data().health.level !== "missing"}>
                    <Chip tone="warning">Stale</Chip>
                  </Show>
                </p>
                <Show
                  when={data().health.reasons.length > 0}
                  fallback={
                    <p class="text-xs text-success">No compliance or inventory issues detected.</p>
                  }
                >
                  <ul class="space-y-1.5">
                    <For each={data().health.reasons}>
                      {(reason) => (
                        <li class="flex items-start gap-2 text-xs">
                          <span
                            class={Match.value(reason.severity).pipe(
                              Match.when(
                                "critical",
                                () => "mt-1.5 size-2 shrink-0 rounded-full bg-destructive",
                              ),
                              Match.when(
                                "warning",
                                () => "mt-1.5 size-2 shrink-0 rounded-full bg-warning",
                              ),
                              Match.orElse(
                                () => "mt-1.5 size-2 shrink-0 rounded-full bg-muted-foreground/50",
                              ),
                            )}
                            aria-hidden="true"
                          />
                          <span
                            class={
                              reason.severity === "critical"
                                ? "text-destructive"
                                : "text-foreground"
                            }
                          >
                            {reason.label}
                          </span>
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
              </div>
              <div class="space-y-2 border-t border-border pt-3">
                <p class="label-caps flex flex-wrap items-center gap-2">
                  Failing declarations
                  <Show when={data().declarations.length > 0}>
                    <span class="ml-2 normal-case tracking-normal text-muted-foreground">
                      {issues().length} of {data().declarations.length}
                    </span>
                  </Show>
                </p>
                <Show
                  when={issues().length > 0}
                  fallback={<p class="text-xs text-muted-foreground">No failing declarations.</p>}
                >
                  <For each={issues()}>
                    {(declaration) => (
                      <div class="rounded-md bg-surface p-2 text-xs">
                        <div class="flex items-center justify-between gap-2">
                          <strong class="min-w-0 truncate font-medium">
                            {declaration.identifier}
                          </strong>
                          <span class="shrink-0 text-muted-foreground">
                            {declaration.valid} · {declaration.active ? "active" : "inactive"}
                          </span>
                        </div>
                        <Show when={declarationReasons(declaration.reasons).length > 0}>
                          <ul class="mt-1 space-y-0.5 text-destructive">
                            <For each={declarationReasons(declaration.reasons)}>
                              {(reason) => <li>{reason}</li>}
                            </For>
                          </ul>
                        </Show>
                      </div>
                    )}
                  </For>
                </Show>
              </div>
            </div>

            <div class="space-y-2 border-t border-border pt-3">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <p class="label-caps flex flex-wrap items-center gap-2">
                  SCEP identity certificates
                </p>
                <Show when={certificates().length > 0 && props.writable}>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={!hasActiveCertificate(certificates()) || props.revokePending}
                    onClick={props.onRevokeIdentity}
                  >
                    Revoke identity
                  </Button>
                </Show>
              </div>
              <Show
                when={certificates().length > 0}
                fallback={
                  <p class="text-xs text-muted-foreground">
                    No device-scoped SCEP identity is recorded. Apple SCEP identities are
                    tenant-scoped and cannot be revoked per device.
                  </p>
                }
              >
                <ul class="divide-y divide-border">
                  <For each={certificates()}>
                    {(certificate) => (
                      <li class="flex flex-wrap items-center justify-between gap-2 p-2 text-xs">
                        <span class="min-w-0 break-all font-mono">{certificate.serial}</span>
                        <span class="flex flex-wrap items-center gap-2">
                          <span class="text-muted-foreground">
                            expires{" "}
                            <TimeHoverCard
                              label="Certificate expires"
                              value={certificate.notAfter}
                              display="local"
                              class="inline w-auto"
                            />
                          </span>
                          <Chip
                            tone={certificateTone(
                              certificate.notAfter,
                              Boolean(certificate.revokedAt),
                            )}
                          >
                            {certificate.revokedAt
                              ? "revoked"
                              : certificateDaysLabel(certificate.notAfter)}
                          </Chip>
                        </span>
                        <Chip tone={certificate.revokedAt ? "danger" : "success"}>
                          <Show when={certificate.revokedAt} fallback="active">
                            {(revokedAt) => (
                              <>
                                revoked{" "}
                                <TimeHoverCard
                                  label="Certificate revoked"
                                  value={revokedAt()}
                                  display="local"
                                  class="inline w-auto"
                                />
                              </>
                            )}
                          </Show>
                        </Chip>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </div>

            <Show
              when={data().managedCertificates.some((certificate) => certificate.source !== "scep")}
            >
              <div class="space-y-2 border-t border-border pt-3">
                <p class="label-caps">Managed certificates</p>
                <p class="text-xs leading-relaxed text-muted-foreground">
                  Apple reports managed certificates and their expiry. Windows has no certificate
                  inventory, so an entry marked Policy material is what the policy delivers rather
                  than device evidence.
                </p>
                <ul class="divide-y divide-border">
                  <For
                    each={data().managedCertificates.filter(
                      (certificate) => certificate.source !== "scep",
                    )}
                  >
                    {(certificate) => (
                      <li class="flex flex-wrap items-center justify-between gap-2 p-2 text-xs">
                        <span class="min-w-0 flex-1">
                          <span class="block truncate font-medium text-foreground">
                            {certificate.subject}
                          </span>
                          <span class="block truncate font-mono text-xs text-muted-foreground">
                            {certificate.identifier}
                          </span>
                        </span>
                        <span class="flex flex-wrap items-center gap-2">
                          <Chip
                            tone={certificate.source === "apple-inventory" ? "success" : "muted"}
                          >
                            {certificate.source === "apple-inventory"
                              ? "Device"
                              : "Policy material"}
                          </Chip>
                          <Chip tone="muted">
                            {certificate.isIdentity ? "identity" : "certificate"}
                          </Chip>
                          <Show when={certificate.notAfter}>
                            {(notAfter) => (
                              <>
                                <span class="text-muted-foreground">
                                  expires{" "}
                                  <TimeHoverCard
                                    label="Certificate expires"
                                    value={notAfter()}
                                    display="local"
                                    class="inline w-auto"
                                  />
                                </span>
                                <Chip tone={certificateTone(notAfter(), false)}>
                                  {certificateDaysLabel(notAfter())}
                                </Chip>
                              </>
                            )}
                          </Show>
                        </span>
                      </li>
                    )}
                  </For>
                </ul>
              </div>
            </Show>

            <Show when={props.proto === "apple" && data().push}>
              <div class="space-y-2 border-t border-border pt-3">
                <div class="flex flex-wrap items-center justify-between gap-2">
                  <p class="label-caps flex flex-wrap items-center gap-2">APNs push delivery</p>
                  <Chip tone={badge().tone}>{badge().label}</Chip>
                </div>
                <dl class="grid">
                  <MetaRow label="Last attempt">
                    <TimeHoverCard
                      label="Push last attempt"
                      value={data().push.lastAttemptAt}
                      fallback="Never"
                      class="w-auto"
                    />
                  </MetaRow>
                  <MetaRow label="Last success">
                    <TimeHoverCard
                      label="Push last success"
                      value={data().push.lastSuccessAt}
                      fallback="Never"
                      class="w-auto"
                    />
                  </MetaRow>
                  <MetaRow label="Consecutive failures">{data().push.consecutiveFailures}</MetaRow>
                  <MetaRow label="Push credentials">
                    {data().push.configured ? "Present" : "Missing"}
                  </MetaRow>
                </dl>
                <Show when={data().push.lastError}>
                  <p class="rounded-lg bg-destructive/[0.07] p-2 text-xs text-destructive">
                    {data().push.lastError}
                  </p>
                </Show>
                <Show when={data().push.invalidToken}>
                  <p class="text-xs text-destructive">
                    Apple rejected this device token. The device must re-enroll before it can
                    receive pushes again.
                  </p>
                </Show>
              </div>
            </Show>
          </div>
        )}
      </Show>
    </DetailCard>
  );
}
