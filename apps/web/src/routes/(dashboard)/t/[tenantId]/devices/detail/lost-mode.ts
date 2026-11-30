/** Shape of Apple's Lost Mode state on the device row. */
export type LostModeState = {
  enabled?: boolean;
  acknowledgedAt?: string | null;
  location?: {
    latitude: number;
    longitude: number;
    horizontalAccuracy?: string | null;
    reportedAt?: string | null;
  } | null;
  message?: string | null;
  phone?: string | null;
  footnote?: string | null;
} | null;
