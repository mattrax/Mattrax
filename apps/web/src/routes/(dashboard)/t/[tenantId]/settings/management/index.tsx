import { useParams } from "@solidjs/router";
import { onSettled } from "solid-js";
import { useNavigate } from "~/lib/navigation";

export default function ManagementSettingsIndex() {
  const params = useParams();

  const navigate = useNavigate();
  onSettled(() => navigate(`/t/${params.tenantId}/settings/management/apple`, { replace: true }));

  return null;
}
