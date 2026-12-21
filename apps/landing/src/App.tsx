import { createRouter, defineRoutes } from "@solidjs/router";
import { onSettled } from "solid-js";
import { initAnalytics } from "~/lib/analytics";
import HomePage from "~/routes/index";
import LegalPageIndex from "~/routes/legal";
import PrivacyPage from "~/routes/legal/privacy";
import SecurityPage from "~/routes/legal/security";
import TermsPage from "~/routes/legal/terms";
import "@fontsource-variable/geist";
import "@fontsource-variable/jetbrains-mono";
import "~/styles/app.css";

const routes = defineRoutes([
  { path: "/", component: HomePage },
  { path: "/legal", component: LegalPageIndex },
  { path: "/legal/privacy", component: PrivacyPage },
  { path: "/legal/terms", component: TermsPage },
  { path: "/legal/security", component: SecurityPage },
]);

const Router = createRouter({ routes });

export default function App() {
  onSettled(() => initAnalytics());

  return <Router>{(props) => props.children}</Router>;
}
