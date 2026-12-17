import { createRouter, defineRoutes, useNavigate } from "@solidjs/router";
import { Errored, onSettled } from "solid-js";
import AppErrorFallback from "~/components/app-error-fallback";
import ErrorPage, { NotFoundPage } from "~/routes/error";
import LoginCodePage from "~/routes/login-code";
import LoginPage from "~/routes/login";

function HomeRedirect() {
  const navigate = useNavigate();

  onSettled(() => navigate("/login", { replace: true }));

  return null;
}

const routes = defineRoutes([
  { path: "/", component: HomeRedirect },
  { path: "/login", component: LoginPage },
  { path: "/login/code", component: LoginCodePage },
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
