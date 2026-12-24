import { createRouter, defineRoutes } from "@solidjs/router";
import { lazy, onSettled } from "solid-js";
import SiteLayout from "~/components/site-layout";
import { initAnalytics } from "~/lib/analytics";
import HomePage from "~/routes/index";
import BrandPage from "~/routes/brand";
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
const ServicesIndexPage = lazy(() => import("~/routes/services/index"));
const ServicesLoginPage = lazy(() => import("~/routes/services/login"));
const ServicesAccountPage = lazy(() => import("~/routes/services/account"));
const ServicesLinkPage = lazy(() => import("~/routes/services/link"));
const ServicesConsentPage = lazy(() => import("~/routes/services/consent"));
const ServicesLinkFinishPage = lazy(() => import("~/routes/services/link-finish"));
const ServicesInvitationPage = lazy(() => import("~/routes/services/invitations"));
const ServicesServersPage = lazy(() => import("~/routes/services/org/servers"));
const ServicesServerPage = lazy(() => import("~/routes/services/org/server"));
const ServicesMembersPage = lazy(() => import("~/routes/services/org/members"));
const ServicesBillingPage = lazy(() => import("~/routes/services/org/billing"));
const ServicesSettingsPage = lazy(() => import("~/routes/services/org/settings"));
const ServicesVendorPage = lazy(() => import("~/routes/services/vendor"));
const ServicesDevicePage = lazy(() => import("~/routes/services/device"));
const ServicesTenantGrantPage = lazy(() => import("~/routes/services/tenant-grant"));

const routes = defineRoutes([
  { path: "/", component: HomePage },
  { path: "/brand", component: BrandPage },
  { path: "/legal", component: LegalPageIndex },
  { path: "/legal/privacy", component: PrivacyPage },
  { path: "/legal/terms", component: TermsPage },
  { path: "/legal/security", component: SecurityPage },
  { path: "/services", component: ServicesIndexPage },
  { path: "/services/login", component: ServicesLoginPage },
  { path: "/services/account", component: ServicesAccountPage },
  { path: "/services/link", component: ServicesLinkPage },
  { path: "/services/link/finish", component: ServicesLinkFinishPage },
  { path: "/services/consent", component: ServicesConsentPage },
  { path: "/services/invitations/:id", component: ServicesInvitationPage },
  { path: "/services/o/:org", component: ServicesServersPage },
  { path: "/services/o/:org/servers/:link", component: ServicesServerPage },
  { path: "/services/o/:org/members", component: ServicesMembersPage },
  { path: "/services/o/:org/billing", component: ServicesBillingPage },
  { path: "/services/o/:org/settings", component: ServicesSettingsPage },
  { path: "/services/vendor", component: ServicesVendorPage },
  { path: "/services/device", component: ServicesDevicePage },
  { path: "/services/tenant-grant", component: ServicesTenantGrantPage },
  { path: "*404", component: NotFoundPage },
]);

const Router = createRouter({ routes });

export default function App() {
  onSettled(() => initAnalytics());

  return <Router>{(props) => <SiteLayout>{props.children}</SiteLayout>}</Router>;
}