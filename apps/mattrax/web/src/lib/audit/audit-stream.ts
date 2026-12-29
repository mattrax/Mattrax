import type { AuditEvent } from "~/lib/api/api";
import { parseStreamEvent } from "~/lib/audit/audit";

export type StreamHandlers = {
  onOpen: () => void;
  onEvent: (event: AuditEvent) => void;
  onReconnecting: () => void;
  onFailure: (data: string) => void;
  onClosed: () => void;
};

export function openAuditStream(url: string, handlers: StreamHandlers): () => void {
  const source = new EventSource(url);
  source.onopen = () => handlers.onOpen();
  source.onmessage = (message) => {
    const event = parseStreamEvent(String(message.data));
    if (event) handlers.onEvent(event);
  };
  source.addEventListener("ruse/failure", (message) => {
    source.close();
    handlers.onFailure(String(message.data));
  });
  source.onerror = () => {
    if (source.readyState === EventSource.CLOSED) handlers.onClosed();
    else handlers.onReconnecting();
  };
  return () => source.close();
}
