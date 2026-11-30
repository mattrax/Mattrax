import { Schema } from "effect";

// ---------------------------------------------------------------------------
// SyncML wire shapes
//
// These schemas describe the device-to-server and server-to-device bodies of a
// Windows OMA-DM check-in. They live with the protocol rather than the
// management backend so the SOAP/SyncML codec can be decoded and encoded
// without a backend, and so changing a persistence DTO cannot silently change
// the wire format.
//
// `@mattrax/management-backend` re-exports these schemas for its webhook
// contract, so both sides still share one definition.
// ---------------------------------------------------------------------------

export const WindowsSyncMLCommand = Schema.Struct({
  kind: Schema.String,
  cmdID: Schema.String,
  locURI: Schema.optional(Schema.String),
  data: Schema.optional(Schema.String),
  format: Schema.optional(Schema.String),
});

export type WindowsSyncMLCommand = typeof WindowsSyncMLCommand.Type;

/**
 * The target of an inbound SyncML `Item`, `Status`, `Alert` or `Results`.
 *
 * The `soapElementName` annotations are inert at the persistence boundary.
 * They are kept on the canonical Schema so `@mattrax/dm-windows` parses and
 * serialises the XML with exactly the shape validated here.
 */
export const WindowsSyncMLTarget = Schema.Struct({
  locURI: Schema.String.pipe(Schema.annotateKey({ soapElementName: "LocURI" })),
}).pipe(Schema.annotate({ identifier: "Target" }));

export type WindowsSyncMLTarget = typeof WindowsSyncMLTarget.Type;

export const WindowsSyncMLSource = Schema.Struct({
  locURI: Schema.String.pipe(Schema.annotateKey({ soapElementName: "LocURI" })),
}).pipe(Schema.annotate({ identifier: "Source" }));

export type WindowsSyncMLSource = typeof WindowsSyncMLSource.Type;

export const WindowsSyncMLMeta = Schema.Struct({
  format: Schema.optional(Schema.String.pipe(Schema.annotateKey({ soapElementName: "Format" }))),
  type: Schema.optional(Schema.String.pipe(Schema.annotateKey({ soapElementName: "Type" }))),
}).pipe(Schema.annotate({ identifier: "Meta" }));

export type WindowsSyncMLMeta = typeof WindowsSyncMLMeta.Type;

/** One `Item` inside an inbound SyncML command. */
export const WindowsSyncMLItem = Schema.Struct({
  target: Schema.optional(
    WindowsSyncMLTarget.pipe(Schema.annotateKey({ soapElementName: "Target" })),
  ),
  source: Schema.optional(
    WindowsSyncMLSource.pipe(Schema.annotateKey({ soapElementName: "Source" })),
  ),
  meta: Schema.optional(WindowsSyncMLMeta.pipe(Schema.annotateKey({ soapElementName: "Meta" }))),
  data: Schema.optional(Schema.String.pipe(Schema.annotateKey({ soapElementName: "Data" }))),
}).pipe(Schema.annotate({ identifier: "Item" }));

export type WindowsSyncMLItem = typeof WindowsSyncMLItem.Type;

/**
 * One inbound SyncML command entry: a `Status`, `Alert` or `Results` block.
 *
 * This is the single canonical shape for device-to-backend command bodies. The
 * protocol package annotates it per command (its `identifier`) for XML
 * decoding and encoding, so every consumer reads the same fields.
 */
export const WindowsSyncMLEntry = Schema.Struct({
  cmdID: Schema.String.pipe(Schema.annotateKey({ soapElementName: "CmdID" })),
  msgRef: Schema.optional(Schema.String.pipe(Schema.annotateKey({ soapElementName: "MsgRef" }))),
  cmdRef: Schema.optional(Schema.String.pipe(Schema.annotateKey({ soapElementName: "CmdRef" }))),
  cmd: Schema.optional(Schema.String.pipe(Schema.annotateKey({ soapElementName: "Cmd" }))),
  targetRef: Schema.optional(
    Schema.String.pipe(Schema.annotateKey({ soapElementName: "TargetRef" })),
  ),
  sourceRef: Schema.optional(
    Schema.String.pipe(Schema.annotateKey({ soapElementName: "SourceRef" })),
  ),
  data: Schema.optional(Schema.String.pipe(Schema.annotateKey({ soapElementName: "Data" }))),
  items: Schema.optional(
    Schema.Array(WindowsSyncMLItem).pipe(Schema.annotateKey({ soapElementName: "Item" })),
  ),
});

export type WindowsSyncMLEntry = typeof WindowsSyncMLEntry.Type;

/**
 * One Windows management check-in, as decoded from the SyncML body.
 *
 * This is also the published management webhook payload
 * (`management-backend-http`), so a backend that bypasses the protocol layer
 * must send `WindowsSyncMLEntry` values.
 */
export const WindowsManagementRequest = Schema.Struct({
  sessionID: Schema.String,
  msgID: Schema.String,
  source: Schema.String,
  target: Schema.String,
  /** `<Status>` blocks the device reports for server commands. */
  statuses: Schema.Array(WindowsSyncMLEntry),
  /** `<Alert>` blocks the device sends (for example the unenrol alert). */
  alerts: Schema.Array(WindowsSyncMLEntry),
  /**
   * OMA-DM `<Results>` blocks returned by the device for server `Get`
   * commands. Each block carries `CmdRef` and `Item`/`Source`/`Data`
   * entries; the inventory parser reads them.
   */
  results: Schema.optional(Schema.Array(WindowsSyncMLEntry)),
});

export type WindowsManagementRequest = typeof WindowsManagementRequest.Type;

export const WindowsManagementResponse = Schema.Struct({
  commands: Schema.Array(WindowsSyncMLCommand),
});

export type WindowsManagementResponse = typeof WindowsManagementResponse.Type;
