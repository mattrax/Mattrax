import { useQuery } from "@tanstack/solid-query";
import type { DeviceHealthSummaryResponse } from "@mattrax/enterprise-domain/client";
import { createContext, useContext } from "solid-js";
import type { JSX } from "@solidjs/web";
import { enterpriseQueries } from "~/lib/enterprise";

/**
 * The overview response already carries the health and software rollups.
 *
 * The migration, missing-devices and software banners used to run their own
 * health-summary query even though the overview had the same payload, so a
 * cold page loaded the fleet once for the banners and once for the widgets.
 * The provider hands them the overview's copy. Rendering a banner without the
 * provider (a test, or another page) keeps the standalone query and its
 * permission gate.
 *
 * A provider value of `null` means the caller may read dashboards but not
 * devices; the banners stay hidden, exactly like the disabled query did.
 */
type OverviewHealthSource = {
  /** Read through a getter so a refetched overview updates every banner. */
  readonly health: () => DeviceHealthSummaryResponse | null;
};

const OverviewHealthContext = createContext<OverviewHealthSource>();

export function OverviewHealthProvider(props: {
  health: DeviceHealthSummaryResponse | null;
  children?: JSX.Element;
}) {
  const source: OverviewHealthSource = { health: () => props.health };

  return (
    <OverviewHealthContext value={source}>{props.children}</OverviewHealthContext>
  );
}

type HealthSummaryLookup = {
  readonly data: DeviceHealthSummaryResponse | undefined;
  readonly isSuccess: boolean;
  readonly isPending: boolean;
  readonly error: unknown;
  readonly refetch: () => void;
};

/**
 * Read the overview's health summary, falling back to the standalone query
 * when there is no provider. The query is always created (disabled inside the
 * provider) so Solid sees a stable hook order.
 */
export function useOverviewHealthSummary(
  tenantId: string,
  canRead = true,
): HealthSummaryLookup {
  const provided = useContext(OverviewHealthContext);
  const query = useQuery(() => ({
    ...enterpriseQueries.deviceHealthSummary(tenantId),
    enabled: provided === undefined && canRead,
  }));

  return {
    get data() {
      return provided !== undefined ? (provided.health() ?? undefined) : query.data;
    },
    get isSuccess() {
      return provided !== undefined ? provided.health() !== null : query.isSuccess;
    },
    get isPending() {
      return provided !== undefined ? false : query.isPending;
    },
    get error() {
      return provided !== undefined ? undefined : query.error;
    },
    refetch: () => {
      if (provided === undefined) void query.refetch();
    },
  };
}
