import { useLocation, useParams } from "@solidjs/router";
import { Loading } from "solid-js";
import type { ParentProps } from "solid-js";
import { LoadingState } from "@mattrax/ui";
import SectionTabs from "~/components/settings/section-tabs";

/**
 * Management is split by operating system so each page only shows the
 * integrations for the fleet it describes. All three require `management.read`;
 * the contract defines no per-platform management permission.
 */
const tabs = [
  { id: "apple", label: "Apple" },
  { id: "windows", label: "Windows" },
  { id: "android", label: "Android" },
];

export default function ManagementSettingsLayout(props: ParentProps) {
  const params = useParams();
  const location = useLocation();
  const base = () => `/t/${params.tenantId}/settings/management`;

  const active = () => {
    const rest = location.pathname.slice(base().length).replace(/^\//, "");

    return rest.split("/")[0] ?? "";
  };

  return (
    <div class="flex flex-col">
      <SectionTabs
        label="Management platforms"
        active={active()}
        tabs={tabs.map((tab) => ({
          id: tab.id,
          label: tab.label,
          href: `${base()}/${tab.id}`,
        }))}
      />
      <div class="flex min-w-0 flex-col pt-5">
        <Loading
          fallback={
            <div class="flex min-h-40 items-center justify-center py-12">
              <LoadingState label="Loading management settings…" size={18} />
            </div>
          }
        >
          {props.children}
        </Loading>
      </div>
    </div>
  );
}
