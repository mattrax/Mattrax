import { createRouter, defineRoutes } from "@solidjs/router";
import { lazy, onSettled } from "solid-js";
import SiteLayout from "~/components/site-layout";
import { initAnalytics } from "~/lib/analytics";
import HomePage from "~/routes/index";
import NotFoundPage from "~/routes/not-found";
import LegalPageIndex from "~/routes/legal";
import PrivacyPage from "~/routes/legal/privacy";
import SecurityPage from "~/routes/legal/security";
import TermsPage from "~/routes/legal/terms";
import "@fontsource-variable/geist";
import "@fontsource-variable/jetbrains-mono";
import "~/styles/app.css";

// Service pages use @mattrax/ui; load them only on /services so the marketing
// pages do not ship it.
const ServicesVendorPage = lazy(() => import("~/routes/services/vendor"));

const routes = defineRoutes([
  { path: "/", component: HomePage },
  { path: "/legal", component: LegalPageIndex },
  { path: "/legal/privacy", component: PrivacyPage },
  { path: "/legal/terms", component: TermsPage },
  { path: "/legal/security", component: SecurityPage },
  { path: "/services/vendor", component: ServicesVendorPage },
  { path: "*404", component: NotFoundPage },
]);

const Router = createRouter({ routes });

export default function App() {
  onSettled(() => initAnalytics());

  return <Router>{(props) => <SiteLayout>{props.children}</SiteLayout>}</Router>;
}
