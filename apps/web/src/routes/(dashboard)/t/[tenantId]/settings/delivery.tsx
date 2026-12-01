import { useParams } from "@solidjs/router";
import { onSettled } from "solid-js";
import { useNavigate } from "~/lib/navigation";

/** Delivery diagnostics now live with the platform they describe. */
export default function DeliverySettingsRedirect() {
  const params = useParams();

  const navigate = useNavigate();
  onSettled(() => navigate(`/t/${params.tenantId}/settings/management/apple`, { replace: true }));

  return null;
}
