import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { APP_NAME } from "./brand";
import { applyTheme } from "./app/theme";
import "./design/tokens.css";
import "./design/base.css";

document.title = APP_NAME;

// Follow the OS until the appearance setting exists (Task 13).
const darkQuery = window.matchMedia("(prefers-color-scheme: dark)");
applyTheme("system", darkQuery.matches);
darkQuery.addEventListener("change", (e) => applyTheme("system", e.matches));

const root = document.getElementById("root");
if (!root) throw new Error("Missing #root element");

ReactDOM.createRoot(root).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
