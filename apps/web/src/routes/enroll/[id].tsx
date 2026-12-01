import { Meta, Title } from "@solidjs/meta";
import { query } from "@solidjs/router";
import type { RouteProps } from "@solidjs/router";
import { defineFileRoute } from "@solidjs/router/fs";
import { DEFAULT_BRAND_COLOR } from "@mattrax/enterprise-domain/client";
import { createMemo, createSignal, Show } from "solid-js";
import { getRequestEvent, isServer } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import EnrollmentDetails from "~/components/enrollment/enrollment-details";
import {
  EnrollmentDeviceLimitNotice,
  EnrollmentLinkProblem,
  EnrollmentNotice,
  EnrollmentQrPanel,
  EnrollmentSupport,
} from "~/components/enrollment/enrollment-feedback";
import EnrollmentOptions from "~/components/enrollment/enrollment-platforms";
import EnrollmentPasswordInput from "~/components/enrollment/enrollment-password-input";
import { Button } from "@mattrax/ui";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@mattrax/ui";
import { Label } from "@mattrax/ui";
import { ChevronRight, KeyRound, ShieldCheck } from "~/components/ui/app-icons";
import type { EnrollmentResponse } from "@mattrax/enterprise-domain/client";
import { authClient } from "~/lib/auth";
import { lookupPublicEnrollment } from "~/lib/enrollment.server";
import {
  deviceLimitCardDescription,
  enrollmentLinkProblemCopy,
  enrollmentSupportEmail,
} from "~/lib/enrollment-presentation";

const isAuthenticatedEnrollment = (
  value: EnrollmentResponse | undefined,
): value is Extract<EnrollmentResponse, { authenticated: true }> => value?.authenticated === true;

const isLockedEnrollment = (
  value: EnrollmentResponse | undefined,
): value is Extract<EnrollmentResponse, { authenticated: false }> =>
  value?.authenticated === false && value.accessRequired !== undefined;

const codeFromQuery = (query: Record<string, string | string[] | undefined>) => {
  const value = query.code;

  return Array.isArray(value) ? (value[0] ?? "") : (value ?? "");
};

const getEnrollment = query(lookupPublicEnrollment, "public-enrollment");

/**
 * Warm the enrollment lookup before render. The component reads the same
 * query with deferStream, so the first HTML response already contains the
 * password form or the platform instructions; JavaScript only enhances it.
 */
export const route = defineFileRoute("/enroll/:id", {
  preload: ({ params, location }) => getEnrollment(params.id, codeFromQuery(location.query)),
});

function EnrollPage(props: { id: string; code: string; codeProvided: boolean }) {
  const enrollment = createMemo(() => getEnrollment(props.id, props.code), {
    deferStream: true,
  });
  const data = () => enrollment();

  const found = () => {
    const value = data();

    return value.status === "found" ? value.enrollment : undefined;
  };

  const enrollmentUrl = createMemo(() => {
    const path = "/enroll/" + encodeURIComponent(props.id);

    if (isServer) {
      const request = getRequestEvent()?.request;

      return request ? new URL(path, request.url).toString() : path;
    }

    return window.location.origin + path;
  });

  const reloadHref = () => {
    const base = "/enroll/" + encodeURIComponent(props.id);

    return props.code ? base + "?code=" + encodeURIComponent(props.code) : base;
  };

  const branding = () => found()?.branding;
  const authenticated = () => {
    const value = found();

    return isAuthenticatedEnrollment(value) ? value : undefined;
  };
  const locked = () => {
    const value = found();

    return isLockedEnrollment(value) ? value : undefined;
  };

  const lockCopy = () => {
    const value = locked();

    if (value?.accessDeniedReason === "insufficient_assurance")
      return "You are signed in, but this session does not meet the organization's verification requirements. Sign out and sign in again to continue.";

    if (value?.accessDeniedReason === "not_member")
      return "The account you are signed in with is not a member of this organization. Sign in with a different account.";

    if (value?.accessDeniedReason === "directory_link_required")
      return "Your account is not linked to this organization's directory. Sign in with an account linked to it, or contact your administrator.";

    return value?.accessRequired === "directory"
      ? "This organization requires a directory account. Sign in with the account your administrator configured."
      : "This organization requires a Mattrax account. Sign in with an account that belongs to it.";
  };

  const needsSignOut = () => {
    const reason = locked()?.accessDeniedReason;

    return (
      reason === "insufficient_assurance" ||
      reason === "not_member" ||
      reason === "directory_link_required"
    );
  };

  const signOutAndContinue = async () => {
    if (isServer) return;

    await authClient.signOut().catch(() => undefined);
    window.location.assign(locked()?.signInUrl ?? "/login");
  };
  const brandName = () => branding()?.displayName ?? "Mattrax";
  const brandColor = () => branding()?.brandColor ?? DEFAULT_BRAND_COLOR;
  const supportEmail = () => enrollmentSupportEmail(branding());

  const [detailsSaved, setDetailsSaved] = createSignal(false);
  const [passwordEdited, setPasswordEdited] = createSignal(false);
  // `code` is only echoed back once the server has seen it, so an explicitly
  // empty value (`?code=`) still means "an attempt was made and rejected".
  const passwordInvalid = () => (Boolean(props.code) || props.codeProvided) && !passwordEdited();
  const needsDetails = () => {
    const value = authenticated();

    return value ? (value.questions?.length ?? 0) > 0 || value.assetTag : false;
  };
  const deviceLimit = () => {
    const value = found();

    return value?.authenticated === true ? value.deviceLimit : undefined;
  };

  const cardDescription = () => {
    const status = data().status;

    if (status !== "found") return enrollmentLinkProblemCopy(status).description;
    if (locked())
      return locked()?.accessRequired === "directory"
        ? "Sign in with your organization account to enroll this device."
        : "Sign in with your Mattrax account to enroll this device.";
    if (!authenticated()) return "Enter the enrollment password from your administrator.";
    if (deviceLimit()?.reached) return deviceLimitCardDescription();
    if (needsDetails() && !detailsSaved()) return "First, tell us which device you are enrolling.";

    return "Follow the setup steps for this device.";
  };

  const pageWidth = () => {
    if (!authenticated()) return "max-w-xl";
    if (deviceLimit()?.reached) return "max-w-xl";

    return needsDetails() && !detailsSaved() ? "max-w-2xl" : "max-w-4xl";
  };

  return (
    <main
      class="enrollment-page flex min-h-svh flex-col justify-start bg-background text-foreground sm:justify-center"
      style={{ "--enrollment-brand": brandColor() } as JSX.CSSProperties}
    >
      <Meta name="color-scheme" content="light dark" />
      <Title>Enroll in {brandName()}</Title>
      <Meta name="robots" content="noindex" />

      <div class={"mx-auto flex w-full flex-col justify-center " + pageWidth()}>
        <div class="w-full rounded-xl shadow-panel">
          <Card data-enrollment-card class="w-full overflow-hidden">
            <div
              class="h-1 w-full bg-(--enrollment-stripe)"
              style={{ "--enrollment-stripe": brandColor() } as JSX.CSSProperties}
            />
            <CardHeader class="text-center">
              <Show when={branding()?.logo}>
                {(logo) => (
                  <img
                    src={logo()}
                    alt=""
                    width="922"
                    height="142"
                    class="mx-auto mb-4 h-11 w-auto max-w-48 object-contain sm:h-12"
                  />
                )}
              </Show>
              <p class="mb-2 inline-flex items-center justify-center gap-1.5 text-xs font-medium text-muted-foreground">
                <span class="text-brand">
                  <ShieldCheck class="size-4" aria-hidden="true" />
                </span>
                Secure device enrollment
              </p>
              <CardTitle class="break-words">
                <h1 class="break-words">Enroll in {brandName()}</h1>
              </CardTitle>
              <CardDescription class="mx-auto mt-2 max-w-xl">{cardDescription()}</CardDescription>
            </CardHeader>

            <CardContent>
              <Show when={data().status === "expired"}>
                <EnrollmentLinkProblem
                  status="expired"
                  reloadHref={reloadHref()}
                  supportEmail={supportEmail()}
                />
              </Show>
              <Show when={data().status === "invalid"}>
                <EnrollmentLinkProblem
                  status="invalid"
                  reloadHref={reloadHref()}
                  supportEmail={supportEmail()}
                />
              </Show>
              <Show when={data().status === "unavailable"}>
                <EnrollmentLinkProblem
                  status="unavailable"
                  reloadHref={reloadHref()}
                  supportEmail={supportEmail()}
                />
              </Show>

              <Show when={locked()}>
                <div class="mx-auto max-w-sm space-y-4">
                  <div class="flex items-start gap-3 rounded-xl border border-border bg-card p-3">
                    <span class="mt-0.5 text-brand">
                      <ShieldCheck class="size-4 shrink-0" aria-hidden="true" />
                    </span>
                    <p class="text-sm leading-6 text-muted-foreground">{lockCopy()}</p>
                  </div>
                  <Show
                    when={!needsSignOut()}
                    fallback={
                      <Button
                        variant="outline"
                        class="min-h-11 w-full"
                        onClick={() => void signOutAndContinue()}
                      >
                        Sign out and try again
                      </Button>
                    }
                  >
                    <Button as="a" href={locked()?.signInUrl ?? "/login"} class="min-h-11 w-full">
                      Sign in to continue
                      <ChevronRight class="size-4" aria-hidden="true" />
                    </Button>
                  </Show>
                </div>
              </Show>

              <Show when={found()?.authenticated === false && !locked()}>
                <form
                  class="mx-auto max-w-sm space-y-4"
                  method="get"
                  action={"/enroll/" + encodeURIComponent(props.id)}
                >
                  <div class="flex items-start gap-3 rounded-xl border border-border bg-card p-3">
                    <span class="mt-0.5 text-brand">
                      <KeyRound class="size-4 shrink-0" aria-hidden="true" />
                    </span>
                    <p class="text-sm leading-6 text-muted-foreground">
                      Your administrator has set an enrollment password.
                    </p>
                  </div>
                  <div class="space-y-1.5">
                    <Label for="enrollment-password">Enrollment password</Label>
                    <EnrollmentPasswordInput
                      id="enrollment-password"
                      name="code"
                      required
                      autocomplete="off"
                      autocapitalize="none"
                      spellcheck={false}
                      aria-invalid={passwordInvalid() ? "true" : undefined}
                      aria-describedby={
                        passwordInvalid()
                          ? "enrollment-password-hint enrollment-password-error"
                          : "enrollment-password-hint"
                      }
                      onInput={() => setPasswordEdited(true)}
                      autofocus
                    />
                    <p
                      id="enrollment-password-hint"
                      class="text-xs leading-5 text-muted-foreground"
                    >
                      Enter the password provided by your administrator.
                    </p>
                    <Show when={passwordInvalid()}>
                      <p
                        id="enrollment-password-error"
                        role="alert"
                        class="text-sm font-medium text-destructive"
                      >
                        The enrollment password is invalid. Check it and try again.
                      </p>
                    </Show>
                  </div>
                  <Button type="submit" class="min-h-11 w-full">
                    Continue
                    <ChevronRight class="size-4" aria-hidden="true" />
                  </Button>
                </form>
              </Show>

              <Show when={authenticated()}>
                {(authenticatedEnrollment) => (
                  <>
                    <Show when={deviceLimit()?.reached}>
                      <EnrollmentDeviceLimitNotice
                        limit={deviceLimit()?.limit}
                        supportEmail={supportEmail()}
                      />
                    </Show>

                    <Show when={!deviceLimit()?.reached}>
                      <Show
                        when={!needsDetails() || detailsSaved()}
                        fallback={
                          <EnrollmentDetails
                            enrollment={authenticatedEnrollment()}
                            id={props.id}
                            code={props.code}
                            onSaved={() => {
                              setDetailsSaved(true);
                              // The details form is replaced in place, so send
                              // focus to the step that appeared instead of
                              // dropping it on <body>.
                              if (!isServer)
                                queueMicrotask(() =>
                                  document.getElementById("enrollment-platform-heading")?.focus(),
                                );
                            }}
                          />
                        }
                      >
                        <Show when={detailsSaved()}>
                          <div class="mb-5">
                            <EnrollmentNotice
                              tone="info"
                              title="Device details saved"
                              message="Now follow the setup steps for this device."
                            />
                          </div>
                        </Show>
                        <div class="grid items-start gap-6 lg:grid-cols-2">
                          <EnrollmentOptions
                            enrollment={authenticatedEnrollment()}
                            id={props.id}
                            code={props.code}
                            brandColor={brandColor()}
                            supportEmail={supportEmail()}
                          />
                          <EnrollmentQrPanel
                            value={enrollmentUrl()}
                            hasPassword={Boolean(props.code)}
                          />
                        </div>
                      </Show>
                    </Show>
                  </>
                )}
              </Show>
            </CardContent>
          </Card>
        </div>

        <EnrollmentSupport email={supportEmail()} brandName={brandName()} />
      </div>
    </main>
  );
}

export default function EnrollRoute(props: RouteProps<typeof route>) {
  return (
    <EnrollPage
      id={props.params.id ?? ""}
      code={codeFromQuery(props.location.query)}
      codeProvided={props.location.query.code !== undefined}
    />
  );
}
