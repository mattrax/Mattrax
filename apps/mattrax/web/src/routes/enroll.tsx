import { Button } from "@mattrax/ui";
import { createSignal, For, onSettled, Show } from "solid-js";
import { useParams, useSearchParams } from "@solidjs/router";
import AuthCard from "~/components/auth-card";
import { ErrorText } from "~/components/layout";
import QrCode from "~/components/qr-code";
import CopyValue from "~/components/ui/copy-value";
import { getEnrollment, getSession, isStatus, signInForm } from "~/lib/api";
import type { EnrollmentInfo, SessionInfo } from "~/lib/api";
import { firstSearchValue } from "~/lib/auth";

export default function EnrollPage() {
  const params = useParams<{ tenant: string }>();
  const [searchParams, setSearchParams] = useSearchParams();
  const [page, setPage] = createSignal<EnrollmentInfo | null | undefined>(undefined);
  const [loadError, setLoadError] = createSignal<unknown>(null);
  const [session, setSession] = createSignal<SessionInfo | null>(null);
  const platform = () => firstSearchValue(searchParams.platform);
  const enrollmentUrl = () => `${window.location.origin}/enroll/${params.tenant}`;
  const appLink = () => {
    const query = new URLSearchParams({ v: "2", url: enrollmentUrl() });
    const pin = page()?.android_key_pin;
    if (pin) query.set("key", pin);
    return `mattrax://enroll?${query}`;
  };

  onSettled(() => {
    document.title = "Enroll a device · Mattrax";
    getEnrollment({ path: { tenant: params.tenant } }).then(setPage, (error: unknown) => {
      if (isStatus(error, 404)) setPage(null);
      else setLoadError(error);
    });
    getSession().then(setSession, () => setSession(null));
  });

  return (
    <AuthCard
      title={page() ? `Enroll a device in ${page()?.tenant.name}` : "Enroll a device"}
      branding={page()?.tenant}
    >
      <ErrorText error={loadError()} />
      <Show
        when={page() !== null}
        fallback={
          <p class="text-center text-sm text-muted-foreground">
            This enrollment link isn't valid. Ask your administrator for a new one.
          </p>
        }
      >
        <Show
          when={page()}
          fallback={
            <Show when={!loadError()}>
              <p class="text-center text-sm text-muted-foreground">Loading…</p>
            </Show>
          }
        >
          {(current) => (
            <div class="space-y-5">
              <Show
                when={platform()}
                fallback={
                  <div class="space-y-3">
                    <p class="text-sm text-muted-foreground">
                      Choose the platform of the device you are enrolling.
                    </p>
                    <Show when={current().apple}>
                      <Button
                        size="lg"
                        class="w-full"
                        onClick={() => setSearchParams({ platform: "apple" })}
                      >
                        Apple (iPhone, iPad, Mac)
                      </Button>
                    </Show>
                    <Show when={current().android}>
                      <Button
                        size="lg"
                        class="w-full"
                        variant="outline"
                        onClick={() => setSearchParams({ platform: "android" })}
                      >
                        Android
                      </Button>
                    </Show>
                  </div>
                }
              >
                {(choice) => (
                  <Show
                    when={choice() === "apple" && current().apple}
                    fallback={
                      <Show
                        when={choice() === "android" && current().android}
                        fallback={
                          <p class="text-sm text-muted-foreground">
                            This platform isn't enabled for this tenant.
                          </p>
                        }
                      >
                        <div class="space-y-4">
                          <p class="text-sm text-muted-foreground">
                            Install the Mattrax app on the device, then scan this code with its
                            camera or open the link on the device. You approve the enrollment in the
                            browser when the app asks.
                          </p>
                          <div class="flex justify-center rounded-md bg-white p-3">
                            <QrCode value={appLink()} size={176} />
                          </div>
                          <Button as="a" size="lg" class="w-full" href={appLink()}>
                            Open in the Mattrax app
                          </Button>
                          <div class="flex justify-center">
                            <CopyValue value={enrollmentUrl()} label="enrollment URL" />
                          </div>
                          <Button
                            size="lg"
                            variant="outline"
                            class="w-full"
                            onClick={() => setSearchParams({ platform: undefined })}
                          >
                            Back
                          </Button>
                        </div>
                      </Show>
                    }
                  >
                    <Show
                      when={session()}
                      fallback={
                        <div class="space-y-3">
                          <p class="text-sm text-muted-foreground">
                            Sign in to download the profile for this device.
                          </p>
                          <For each={current().providers}>
                            {(provider) => (
                              <Button
                                size="lg"
                                class="w-full"
                                onClick={() =>
                                  signInForm({
                                    provider: provider.id,
                                    tenant: params.tenant,
                                    return_to: `/enroll/${params.tenant}?platform=apple`,
                                  })
                                }
                              >
                                Sign in with {provider.name}
                              </Button>
                            )}
                          </For>
                        </div>
                      }
                    >
                      {(identity) => (
                        <div class="space-y-4">
                          <p class="text-sm text-muted-foreground">
                            Signed in as{" "}
                            <strong class="text-foreground">
                              {identity().actor.email ?? identity().actor.subject}
                            </strong>
                            .
                          </p>
                          <Button
                            as="a"
                            size="lg"
                            class="w-full"
                            href={`/enroll/${params.tenant}/apple/profile`}
                          >
                            Download profile
                          </Button>
                          <p class="text-xs leading-5 text-muted-foreground">
                            Enrolling a device several people share? If you manage this tenant's
                            devices,{" "}
                            <a
                              class="underline underline-offset-2"
                              href={`/enroll/${params.tenant}/apple/profile?user=shared`}
                            >
                              download a shared-device profile
                            </a>{" "}
                            instead.
                          </p>
                        </div>
                      )}
                    </Show>
                  </Show>
                )}
              </Show>
            </div>
          )}
        </Show>
      </Show>
    </AuthCard>
  );
}
