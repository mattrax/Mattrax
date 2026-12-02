export * from "./federated.js";

export * from "./windows.js";

export * from "./windowsCommands.js";

export * from "./windowsInventory.js";

export * from "./windowsMaintenance.js";

export * from "./windowsRotation.js";

// windows.ts used to republish the token helpers; keep them on the package
// entry point now that modules export only what they define.
export * from "./tokens.js";

/** The SyncML request shape the Windows management backend consumes. */
export type { WindowsManagementRequest } from "@mattrax/management-backend";
