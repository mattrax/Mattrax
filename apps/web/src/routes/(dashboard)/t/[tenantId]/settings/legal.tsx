import { useParams } from "@solidjs/router";
import { onSettled } from "solid-js";
import { useNavigate } from "~/lib/navigation";

/** Rewrite `…/settings/legal` to `…/settings/about`, keeping the query. */
const aboutUrl = (href: string) => {
  const url = new URL(href);

  url.pathname = url.pathname.replace(/\/legal\/?$/, "/about");

  return url.href;
};

/**
 * The former Legal tab.
 *
 * A document request is answered by `GET` with a real redirect before the
 * settings layout renders, so a bookmark never shows the General masthead for a
 * frame. Client-side navigation issues no HTTP request, so the component
 * forwards the same way once it has mounted.
 */
export const GET = ({ request }: { request: Request }) =>
  Response.redirect(aboutUrl(request.url), 302);

export default function LegalSettingsRedirect() {
  const params = useParams();
  const navigate = useNavigate();

  onSettled(() => {
    navigate(`/t/${params.tenantId}/settings/about`, { replace: true });
  });

  return null;
}
