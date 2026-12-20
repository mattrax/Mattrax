import { createRouter, defineRoutes } from "@solidjs/router";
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
  return <Router>{(props) => props.children}</Router>;
}
