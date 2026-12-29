import { render } from "@solidjs/web";
import "@fontsource-variable/geist";
import "./app.css";
import App from "./app";
import { initAnalytics } from "./lib/ui/analytics";
import { installTheme } from "./lib/ui/theme";

const root = document.getElementById("root");
if (!root) throw new Error("The app root element is missing");

installTheme();
render(() => <App />, root);
initAnalytics();
