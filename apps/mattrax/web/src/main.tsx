import { render } from "@solidjs/web";
import "@fontsource-variable/geist";
import "./app.css";
import App from "./app";

const root = document.getElementById("root");
if (!root) throw new Error("The app root element is missing");

render(() => <App />, root);
