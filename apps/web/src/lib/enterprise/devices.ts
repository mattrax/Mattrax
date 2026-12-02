import { DeviceId, GroupId, PolicyId, PreRegistrationId } from "@mattrax/crypto";
import type { RouteParam, EnterpriseRequestContext } from "./transport";
import { required, deviceExportPath, endpoint, attributeEndpoint, softwareUpdateEndpoint, osPolicyEndpoint, windowsEndpoint, download } from "./transport";
import type {
  UpdateTenantOsPolicyRequest,
  UpdateWindowsUpdatePolicyRequest,
} from "@mattrax/enterprise-domain/client";
import { Effect } from "effect";
import { DeviceRow } from "@mattrax/enterprise-domain/client";
import type { ApplicationInventoryQuery, CreateAttributeRequest, PatchAttributeRequest, PatchEnrollmentQuestionsRequest, SetDeviceAttributesRequest, DevicePreRegistrationImportRequest, DeviceHandoverRequest, DeviceSearchQuery, Entity, GroupNode, RowFor } from "@mattrax/enterprise-domain/client";

/** Fleet devices, their views, actions, health, attributes and configuration. */
export const createDevicesClient = () => ({
  exportDevices: (tenantId: RouteParam, query: DeviceSearchQuery = {}) =>
    endpoint((api) =>
      api.exportDevices({ params: { tenantId: required(tenantId, "tenantId") }, query }),
    ),
  /**
   * Header-preserving device CSV download. `deviceExportPath` resolves the
   * tenant slug to the API id and serialises any device filters.
   */
  exportDevicesDownload: (
    tenantId: RouteParam,
    query: DeviceSearchQuery = {},
    context: EnterpriseRequestContext = {},
  ) =>
    download(() => deviceExportPath(tenantId, query), {
      ...context,
      stepUp: false,
    }),
  get: <E extends Entity>(tenantId: RouteParam, entity: E, id: RouteParam) =>
    endpoint((api) => {
      const tenantIdValue = required(tenantId, "tenantId");
      const idValue = required(id, "id");

      if (entity === "device")
        // SAFETY: the `"device"` branch selects the device endpoint, so its row
        // is exactly `RowFor<E>` for the caller's entity type parameter.
        return api.getDevice({
          params: { tenantId: tenantIdValue, id: DeviceId.fromParam(idValue) },
        }) as Effect.Effect<
          RowFor<E> | GroupNode,
          Effect.Error<ReturnType<typeof api.getDevice>>,
          never
        >;

      if (entity === "group")
        // SAFETY: the `"group"` branch selects the group endpoint, so its row is
        // exactly `RowFor<E>` for the caller's entity type parameter.
        return api.getGroup({
          params: { tenantId: tenantIdValue, id: GroupId.fromParam(idValue) },
        }) as Effect.Effect<
          RowFor<E> | GroupNode,
          Effect.Error<ReturnType<typeof api.getGroup>>,
          never
        >;

      // SAFETY: the remaining branch selects the policy endpoint, so its row is
      // exactly `RowFor<E>` for the caller's entity type parameter.
      return api.getPolicy({
        params: { tenantId: tenantIdValue, id: PolicyId.fromParam(idValue) },
      }) as Effect.Effect<
        RowFor<E> | GroupNode,
        Effect.Error<ReturnType<typeof api.getPolicy>>,
        never
      >;
    }),
  getDeviceEffectivePolicy: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.getDeviceEffectivePolicy({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
      }),
    ),
  patchDevice: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: Partial<Pick<DeviceRow, "name" | "notes" | "assetTag">> & {
      /** Opt into "Apply name to device with each sync". */
      applyNameToDevice?: boolean;
      /** Clear the per-device lock screen override so the policy default applies. */
      lockScreenMessage?: string | null;
      lockScreenIncludeAssetTag?: boolean | null;
    },
  ) =>
    endpoint((api) =>
      api.patchDevice({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
        payload,
      }),
    ),
  deleteDevices: (tenantId: RouteParam, ids: string[]) =>
    endpoint((api) =>
      api.deleteDevices({ params: { tenantId: required(tenantId, "tenantId") }, payload: ids }),
    ),
  /**
   * Presence-only check used by the delete dialogs. It never returns a secret
   * value, only which kinds deleting these devices would destroy.
   */
  deviceHandoverImpact: (tenantId: RouteParam, ids: string[]) =>
    endpoint((api) =>
      api.deviceHandoverImpact({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: { ids: ids.map((id) => DeviceId.fromParam(id)) },
      }),
    ),
  /** Seal every escrowed secret for these devices into a one-time archive. */
  createDeviceHandover: (tenantId: RouteParam, payload: DeviceHandoverRequest) =>
    endpoint(
      (api) =>
        api.createDeviceHandover({
          params: { tenantId: required(tenantId, "tenantId") },
          payload,
        }),
      { stepUp: "device-handover" },
    ),
  listAttributes: (tenantId: RouteParam) =>
    attributeEndpoint((api) =>
      api.listAttributes({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  createAttribute: (tenantId: RouteParam, payload: CreateAttributeRequest) =>
    attributeEndpoint((api) =>
      api.createAttribute({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
    ),
  patchAttribute: (tenantId: RouteParam, attributeId: RouteParam, payload: PatchAttributeRequest) =>
    attributeEndpoint((api) =>
      api.patchAttribute({
        params: {
          tenantId: required(tenantId, "tenantId"),
          attributeId: required(attributeId, "attributeId"),
        },
        payload,
      }),
    ),
  deleteAttribute: (tenantId: RouteParam, attributeId: RouteParam) =>
    attributeEndpoint((api) =>
      api.deleteAttribute({
        params: {
          tenantId: required(tenantId, "tenantId"),
          attributeId: required(attributeId, "attributeId"),
        },
      }),
    ),
  setDeviceAttributes: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: SetDeviceAttributesRequest,
  ) =>
    attributeEndpoint((api) =>
      api.setDeviceAttributes({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
        payload,
      }),
    ),
  importDeviceAttributes: (tenantId: RouteParam, csv: string) =>
    attributeEndpoint((api) =>
      api.importDeviceAttributes({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: { csv },
      }),
    ),
  listDeviceAttributeCollection: (tenantId: RouteParam, id: RouteParam) =>
    attributeEndpoint((api) =>
      api.listDeviceAttributeCollection({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
      }),
    ),
  collectDeviceAttribute: (tenantId: RouteParam, id: RouteParam, attributeId: RouteParam) =>
    attributeEndpoint(
      (api) =>
        api.collectDeviceAttribute({
          params: {
            tenantId: required(tenantId, "tenantId"),
            id: DeviceId.fromParam(required(id, "id")),
            attributeId: required(attributeId, "attributeId"),
          },
        }),
      { stepUp: "script-run" },
    ),
  listEnrollmentQuestions: (tenantId: RouteParam) =>
    attributeEndpoint((api) =>
      api.listEnrollmentQuestions({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  patchEnrollmentQuestions: (tenantId: RouteParam, payload: PatchEnrollmentQuestionsRequest) =>
    attributeEndpoint((api) =>
      api.patchEnrollmentQuestions({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  getPolicyVariables: (tenantId: RouteParam) =>
    attributeEndpoint((api) =>
      api.getPolicyVariables({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getPolicyScope: (tenantId: RouteParam, id: RouteParam) =>
    attributeEndpoint((api) =>
      api.getPolicyScope({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: PolicyId.fromParam(required(id, "id")),
        },
      }),
    ),
  getGroupScope: (tenantId: RouteParam, id: RouteParam) =>
    attributeEndpoint((api) =>
      api.getGroupScope({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: GroupId.fromParam(required(id, "id")),
        },
      }),
    ),
  listDevicePreRegistrations: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.listDevicePreRegistrations({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  importDevicePreRegistrations: (
    tenantId: RouteParam,
    rows: DevicePreRegistrationImportRequest["rows"],
  ) =>
    endpoint((api) =>
      api.importDevicePreRegistrations({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: { rows },
      }),
    ),
  deleteDevicePreRegistration: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.deleteDevicePreRegistration({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: PreRegistrationId.fromParam(required(id, "id")),
        },
      }),
    ),
  deleteDevicePreRegistrations: (tenantId: RouteParam, ids: string[]) =>
    endpoint((api) =>
      api.deleteDevicePreRegistrations({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: ids,
      }),
    ),
  listDeviceCommands: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.listDeviceCommands({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
      }),
    ),
  listDeviceDeclarations: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.listDeviceDeclarations({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
      }),
    ),
  deviceAction: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: {
      action?:
        | "sync"
        | "lock"
        | "wipe"
        | "return-to-service"
        | "restart"
        | "shutdown"
        | "clear-passcode"
        | "install-app"
        | "collect-security-info"
        | "refresh-applications"
        | "start-lost-mode"
        | "stop-lost-mode"
        | "play-lost-mode-sound"
        | "refresh-local-accounts"
        | "rotate-local-admin-password"
        | "reset-password"
        | "clear-app-data"
        | "request-device-info"
        | "relinquish-ownership"
        | "schedule-os-update"
        | "set-device-name"
        | "set-lock-screen-message"
        | "fresh-start"
        | "collect-diagnostics"
        | "rotate-bitlocker-key"
        | "selective-wipe";
      deviceName?: string;
      lockScreenMessage?: string;
      lockScreenIncludeAssetTag?: boolean;
      lostModeMessage?: string;
      lostModePhone?: string;
      lostModeFootnote?: string;
      manifestUrl?: string;
      iTunesStoreId?: number;
      osUpdateInstallAction?:
        | "Default"
        | "InstallASAP"
        | "InstallLater"
        | "NotifyOnly"
        | "InstallForceRestart";
      osUpdateProductKey?: string;
      osUpdateDeadline?: string;
      osUpdateMechanism?: "ddm-software-update";
      freshStartRetainUserData?: boolean;
    } = { action: "sync" },
  ) =>
    endpoint((api) =>
      api.deviceAction({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
        payload,
      }),
    ),
  deviceUnenroll: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.deviceUnenroll({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
      }),
    ),
  listDeviceApplications: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.listDeviceApplications({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
      }),
    ),
  getDeviceRecoveryKey: (tenantId: RouteParam, id: RouteParam) =>
    endpoint(
      (api) =>
        api.getDeviceRecoveryKey({
          params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
        }),
      { stepUp: "recovery-key-reveal" },
    ),
  getDeviceLocalAdmin: (tenantId: RouteParam, id: RouteParam) =>
    endpoint(
      (api) =>
        api.getDeviceLocalAdmin({
          params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
        }),
      { stepUp: "recovery-key-reveal" },
    ),
  getDeviceWindowsSecurity: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.getDeviceWindowsSecurity({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
      }),
    ),
  getDeviceLapsPassword: (tenantId: RouteParam, id: RouteParam, reason: string) =>
    endpoint(
      (api) =>
        api.getDeviceLapsPassword({
          params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
          query: { reason },
        }),
      { stepUp: "recovery-key-reveal" },
    ),
  revealDeviceBitlockerKey: (tenantId: RouteParam, id: RouteParam, keyId: string, reason: string) =>
    endpoint(
      (api) =>
        api.revealDeviceBitlockerKey({
          params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")), keyId },
          query: { reason },
        }),
      { stepUp: "recovery-key-reveal" },
    ),
  listDeviceDiagnostics: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.listDeviceDiagnostics({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
      }),
    ),
  getDeviceActivationLockBypassCode: (tenantId: RouteParam, id: RouteParam) =>
    endpoint(
      (api) =>
        api.getDeviceActivationLockBypassCode({
          params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
        }),
      { stepUp: "recovery-key-reveal" },
    ),
  getAppleFdeEscrowKey: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getAppleFdeEscrowKey({
        params: { tenantId: required(tenantId, "tenantId") },
      }),
    ),
  generateAppleFdeEscrowKey: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.generateAppleFdeEscrowKey({
        params: { tenantId: required(tenantId, "tenantId") },
      }),
    ),
  uploadAppleFdeEscrowKey: (
    tenantId: RouteParam,
    payload: { certificatePem: string; privateKeyPem: string },
  ) =>
    endpoint((api) =>
      api.uploadAppleFdeEscrowKey({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  getApplicationInventory: (tenantId: RouteParam, query: ApplicationInventoryQuery = {}) =>
    endpoint((api) =>
      api.getApplicationInventory({
        params: { tenantId: required(tenantId, "tenantId") },
        query,
      }),
    ),
  getDeviceHealth: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.getDeviceHealth({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
      }),
    ),
  getDeviceHealthSummary: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getDeviceHealthSummary({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getSoftwareUpdateSummary: (tenantId: RouteParam) =>
    softwareUpdateEndpoint((api) =>
      api.getSoftwareUpdateSummary({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getTenantOsPolicy: (tenantId: RouteParam) =>
    osPolicyEndpoint((api) =>
      api.getTenantOsPolicy({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  patchTenantOsPolicy: (tenantId: RouteParam, payload: UpdateTenantOsPolicyRequest) =>
    osPolicyEndpoint(
      (api) =>
        api.patchTenantOsPolicy({
          params: { tenantId: required(tenantId, "tenantId") },
          payload,
        }),
      { stepUp: "device-command" },
    ),
  getOsFleet: (tenantId: RouteParam) =>
    osPolicyEndpoint((api) =>
      api.getOsFleet({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getWindowsUpdatePolicy: (tenantId: RouteParam) =>
    osPolicyEndpoint((api) =>
      api.getWindowsUpdatePolicy({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  patchWindowsUpdatePolicy: (tenantId: RouteParam, payload: UpdateWindowsUpdatePolicyRequest) =>
    osPolicyEndpoint(
      (api) =>
        api.patchWindowsUpdatePolicy({
          params: { tenantId: required(tenantId, "tenantId") },
          payload,
        }),
      { stepUp: "device-command" },
    ),
  getDevicePushHealth: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getDevicePushHealth({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  listWindowsFailures: (
    tenantId: RouteParam,
    options: { deviceId?: string; limit?: number } = {},
  ) =>
    windowsEndpoint((api) =>
      api.listWindowsFailures({
        params: { tenantId: required(tenantId, "tenantId") },
        query: {
          deviceId: options.deviceId ? DeviceId.fromParam(options.deviceId) : undefined,
          limit: options.limit,
        },
      }),
    ),
  getDeviceActivity: (
    tenantId: RouteParam,
    id: RouteParam,
    options: { limit?: number; cursor?: string } = {},
  ) =>
    endpoint((api) =>
      api.getDeviceActivity({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
        query: { limit: options.limit ?? 50, cursor: options.cursor },
      }),
    ),
  getCredentialHealth: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getCredentialHealth({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  revokeDeviceIdentity: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.revokeDeviceIdentity({
        params: { tenantId: required(tenantId, "tenantId"), id: DeviceId.fromParam(required(id, "id")) },
      }),
    ),
});
