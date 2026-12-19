import { createRouter, defineRoutes } from "@solidjs/router";
import HomePage from "~/routes/index";
import "@fontsource-variable/geist";
import "@fontsource-variable/jetbrains-mono";
import "~/styles/app.css";

const routes = defineRoutes([{ path: "/", component: HomePage }]);

const Router = createRouter({ routes });

export default function App() {
  return <Router>{(props) => props.children}</Router>;
}
