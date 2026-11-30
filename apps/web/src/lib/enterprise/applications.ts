import type {
  ApplicationInstallerInput,
  CreateApplicationRequest,
  PatchApplicationAssignmentsRequest,
  PatchApplicationRequest,
  PatchApplicationStorefrontsRequest,
  RefreshApplicationStorefrontsRequest,
  UnlinkApplicationRequest,
} from "@mattrax/enterprise-domain/client";
import { InstallerId } from "@mattrax/crypto";
import type { RouteParam } from "./transport";
import { required, endpoint } from "./transport";

/** Applications, their installers, assignments and storefronts. */
export type ApplicationInstallerPayload = ApplicationInstallerInput;

export const createApplicationsClient = () => ({
  listApplications: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.listApplications({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getApplication: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.getApplication({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
      }),
    ),
  createApplication: (tenantId: RouteParam, payload: CreateApplicationRequest) =>
    endpoint((api) =>
      api.createApplication({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  patchApplication: (tenantId: RouteParam, id: RouteParam, payload: PatchApplicationRequest) =>
    endpoint((api) =>
      api.patchApplication({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
        payload,
      }),
    ),
  deleteApplications: (tenantId: RouteParam, ids: string[]) =>
    endpoint((api) =>
      api.deleteApplications({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: ids,
      }),
    ),
  patchApplicationAssignments: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: PatchApplicationAssignmentsRequest,
  ) =>
    endpoint((api) =>
      api.patchApplicationAssignments({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
        payload,
      }),
    ),
  /** Replace the per-storefront App Store mapping for an application. */
  patchApplicationStorefronts: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: PatchApplicationStorefrontsRequest,
  ) =>
    endpoint((api) =>
      api.patchApplicationStorefronts({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
        payload,
      }),
    ),
  /** Ask the App Store whether the app still exists in its storefronts. */
  refreshApplicationStorefronts: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: RefreshApplicationStorefrontsRequest = {},
  ) =>
    endpoint((api) =>
      api.refreshApplicationStorefronts({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
        payload,
      }),
    ),
  /** Remove every assignment but keep the catalogue row and install history. */
  unlinkApplicationAssignments: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: UnlinkApplicationRequest = {},
  ) =>
    endpoint((api) =>
      api.unlinkApplicationAssignments({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
        payload,
      }),
    ),
  installApplication: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.installApplication({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
      }),
    ),
  /** Queue removal on devices Mattrax installed the app on. */
  uninstallApplication: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.uninstallApplication({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
      }),
    ),
  uploadApplication: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: { fileName: string; contentType?: string; content: string },
  ) =>
    endpoint((api) =>
      api.uploadApplication({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
        payload,
      }),
    ),
  uploadApplicationInstaller: (
    tenantId: RouteParam,
    id: RouteParam,
    installerId: string,
    payload: { fileName: string; contentType?: string; content: string },
  ) =>
    endpoint((api) =>
      api.uploadApplicationInstaller({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: required(id, "id"),
          installerId: InstallerId.fromParam(installerId),
        },
        payload,
      }),
    ),
  downloadApplicationInstaller: (
    tenantId: RouteParam,
    id: RouteParam,
    installerId: string,
    sha256: string,
  ) =>
    endpoint((api) =>
      api.downloadApplicationInstaller({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: required(id, "id"),
          installerId: InstallerId.fromParam(installerId),
          sha256: required(sha256, "sha256"),
        },
      }),
    ),
  downloadApplication: (tenantId: RouteParam, id: RouteParam, sha256: string) =>
    endpoint((api) =>
      api.downloadApplication({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: required(id, "id"),
          sha256: required(sha256, "sha256"),
        },
      }),
    ),
});
