import { createRouter, defineRoutes, useNavigate } from "@solidjs/router";
import { Errored, onSettled } from "solid-js";
import AppErrorFallback from "~/components/app-error-fallback";
import ConsentPage from "~/routes/consent";
import DevicePage from "~/routes/device";
import EnrollPage from "~/routes/enroll";
import ErrorPage, { NotFoundPage } from "~/routes/error";
import LoginCodePage from "~/routes/login-code";
import LoginPage from "~/routes/login";
import PasskeyPage from "~/routes/passkey";

function HomeRedirect() {
  const navigate = useNavigate();

  onSettled(() => navigate("/login", { replace: true }));

  return null;
}

const routes = defineRoutes([
  { path: "/", component: HomeRedirect },
  { path: "/login", component: LoginPage },
  { path: "/login/code", component: LoginCodePage },
  { path: "/passkey", component: PasskeyPage },
  { path: "/consent", component: ConsentPage },
  { path: "/device", component: DevicePage },
  { path: "/enroll/:session", component: EnrollPage },
  { path: "/error", component: ErrorPage },
  { path: "*", component: NotFoundPage },
]);

const Router = createRouter({ routes });

export default function App() {
  return (
    <Router>
      {(props) => (
        <Errored
          fallback={(error, reset) => <AppErrorFallback error={error()} reset={reset} />}
        >
          {props.children}
        </Errored>
      )}
    </Router>
  );
}
