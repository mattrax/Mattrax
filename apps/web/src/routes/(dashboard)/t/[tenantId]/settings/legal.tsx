import { useParams } from "@solidjs/router";
import { onSettled } from "solid-js";
import { useNavigate } from "~/lib/navigation";

/**
 * The former Legal tab, kept so existing links and bookmarks land on About.
 * The licence inventory moved there and stays collapsed until expanded.
 */
export default function LegalSettingsRedirect() {
  const params = useParams();
  const navigate = useNavigate();

  onSettled(() => {
    navigate(`/t/${params.tenantId}/settings/about`, { replace: true });
  });

  return null;
}
