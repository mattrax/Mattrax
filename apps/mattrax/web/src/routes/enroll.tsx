import { Button, Input } from "@mattrax/ui";
import { createSignal, For, onSettled, Show } from "solid-js";
import { useParams, useSearchParams } from "@solidjs/router";
import AuthCard from "~/components/auth-card";
import { ErrorText } from "~/components/layout";
import QrCode from "~/components/qr-code";
import CopyValue from "~/components/ui/copy-value";
import { api, isStatus, signInForm } from "~/lib/api";
import type { EnrollmentPage } from "~/lib/api";
import { firstSearchValue } from "~/lib/auth";

export default function EnrollPage() {
  const params = useParams<{ token: string }>();
  const [searchParams, setSearchParams] = useSearchParams();
  const [page, setPage] = createSignal<EnrollmentPage | null | undefined>(undefined);
  const [loadError, setLoadError] = createSignal<unknown>(null);
  const [deviceUser, setDeviceUser] = createSignal<"self" | "shared">("self");
  const platform = () => firstSearchValue(searchParams.platform);
  const enrollmentUrl = () => `${window.location.origin}/enroll/${params.token}`;

  onSettled(() => {
    document.title = "Enroll a device · Mattrax";
    api.enrollment(params.token).then(setPage, (error: unknown) => {
      if (isStatus(error, 404)) setPage(null);
      else setLoadError(error);
    });
  });

  return (
    <AuthCard title={page() ? `Enroll a device in ${page()?.tenant_name}` : "Enroll a device"}>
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
                    <Show when={current().platforms.apple}>
                      <Button
                        size="lg"
                        class="w-full"
                        onClick={() => setSearchParams({ platform: "apple" })}
                      >
                        Apple (iPhone, iPad, Mac)
                      </Button>
                    </Show>
                    <Show when={current().platforms.android}>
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
                    when={choice() === "apple" && current().platforms.apple}
                    fallback={
                      <Show
                        when={choice() === "android" && current().platforms.android}
                        fallback={
                          <p class="text-sm text-muted-foreground">
                            This platform isn't enabled for this tenant.
                          </p>
                        }
                      >
                        <div class="space-y-4">
                          <p class="text-sm text-muted-foreground">
                            Scan this code with the Mattrax app, or open the enrollment link in it.
                            You approve the enrollment in the app.
                          </p>
                          <div class="flex justify-center rounded-md bg-white p-3">
                            <QrCode value={enrollmentUrl()} size={176} />
                          </div>
                          <div class="flex justify-center">
                            <a
                              class="text-xs underline underline-offset-2"
                              href={`mattrax://enroll?url=${encodeURIComponent(enrollmentUrl())}`}
                            >
                              Open in the Mattrax app
                            </a>
                          </div>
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
                      when={current().identity}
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
                                    tenant: current().tenant_id,
                                    return_to: `/enroll/${params.token}?platform=apple`,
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
                              {identity().email ?? identity().subject}
                            </strong>
                            .
                          </p>
                          <Show when={current().can_share_device}>
                            <fieldset class="grid gap-2 text-sm">
                              <legend class="mb-1 text-xs font-medium text-foreground/90">
                                Who uses this device?
                              </legend>
                              <label class="flex items-center gap-2">
                                <Input
                                  type="radio"
                                  name="device-user"
                                  checked={deviceUser() === "self"}
                                  onChange={() => setDeviceUser("self")}
                                />
                                My device
                              </label>
                              <label class="flex items-center gap-2">
                                <Input
                                  type="radio"
                                  name="device-user"
                                  checked={deviceUser() === "shared"}
                                  onChange={() => setDeviceUser("shared")}
                                />
                                Shared device
                              </label>
                            </fieldset>
                          </Show>
                          <Button
                            as="a"
                            size="lg"
                            class="w-full"
                            href={`/enroll/${params.token}/apple/profile?device_user=${deviceUser()}`}
                          >
                            Download profile
                          </Button>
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
