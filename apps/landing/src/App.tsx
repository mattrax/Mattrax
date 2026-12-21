import { createRouter, defineRoutes } from "@solidjs/router";
import { onSettled } from "solid-js";
import { initAnalytics } from "~/lib/analytics";
import HomePage from "~/routes/index";
import PrivacyPage from "~/routes/privacy";
import SecurityPage from "~/routes/security";
import TermsPage from "~/routes/terms";
import "@fontsource-variable/geist";
import "@fontsource-variable/jetbrains-mono";
import "~/styles/app.css";

const routes = defineRoutes([
  { path: "/", component: HomePage },
  { path: "/privacy", component: PrivacyPage },
  { path: "/terms", component: TermsPage },
  { path: "/security", component: SecurityPage },
]);

const Router = createRouter({ routes });

export default function App() {
  onSettled(() => initAnalytics());

  return <Router>{(props) => props.children}</Router>;
}
