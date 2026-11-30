/** Payload accepted by the device command mutation. */
export type DeviceCommandPayload = {
  action:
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
    | "fresh-start"
    | "collect-diagnostics"
    | "rotate-bitlocker-key"
    | "schedule-os-update"
    | "set-device-name";
  deviceName?: string;
  lostModeMessage?: string;
  lostModePhone?: string;
  lostModeFootnote?: string;
  manifestUrl?: string;
  osUpdateInstallAction?:
    | "Default"
    | "InstallASAP"
    | "InstallLater"
    | "NotifyOnly"
    | "InstallForceRestart";
  osUpdateProductKey?: string;
  osUpdateDeadline?: string;
  freshStartRetainUserData?: boolean;
};
