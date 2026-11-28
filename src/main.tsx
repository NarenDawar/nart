import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { APP_NAME } from "./brand";
import { readCachedAppearance, setAppearance } from "./app/appearance";
import "./design/tokens.css";
import "./design/base.css";

document.title = APP_NAME;

// Paint the last chosen appearance straight away; Settings corrects it once
// the saved settings have been read.
setAppearance(readCachedAppearance());

const root = document.getElementById("root");
if (!root) throw new Error("Missing #root element");

ReactDOM.createRoot(root).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
