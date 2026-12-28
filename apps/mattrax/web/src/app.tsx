import { createRouter, defineRoutes } from "@solidjs/router";
import { Errored } from "solid-js";
import AppErrorFallback from "~/components/app-error-fallback";
import AccountPage from "~/routes/account";
import HandoffPage from "~/routes/handoff";
import EnrollPage from "~/routes/enroll";
import ErrorPage, { NotFoundPage } from "~/routes/error";
import HomePage from "~/routes/home";
import LoginPage from "~/routes/login";
import NewTenantPage from "~/routes/new-tenant";
import TenantAuditPage from "~/routes/tenant-audit";
import TenantLoginPage from "~/routes/tenant-login";
import TenantOverviewPage from "~/routes/tenant-overview";

const routes = defineRoutes([
  { path: "/", component: HomePage },
  { path: "/login", component: LoginPage },
  { path: "/login/:tenant", component: TenantLoginPage },
  { path: "/new", component: NewTenantPage },
  { path: "/t/:tenant", component: TenantOverviewPage },
  { path: "/t/:tenant/audit", component: TenantAuditPage },
  { path: "/account", component: AccountPage },
  { path: "/handoff/:id", component: HandoffPage },
  { path: "/enroll/:tenant", component: EnrollPage },
  { path: "/error", component: ErrorPage },
  { path: "*", component: NotFoundPage },
]);

const Router = createRouter({ routes });

export default function App() {
  return (
    <Router>
      {(props) => (
        <Errored fallback={(error, reset) => <AppErrorFallback error={error()} reset={reset} />}>
          {props.children}
        </Errored>
      )}
    </Router>
  );
}
