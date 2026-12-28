import React from "react";
import ReactDOM from "react-dom/client";

import "@fontsource-variable/archivo/wdth.css";
import "@fontsource/fragment-mono/400.css";
// Faces of the other looks and the font overrides; a face downloads only once something uses it.
import "@fontsource-variable/jetbrains-mono";
import "@fontsource-variable/albert-sans";
import "@fontsource-variable/atkinson-hyperlegible-next";
import "@fontsource-variable/atkinson-hyperlegible-mono";

import "./styles/global.css";
import "./styles/looks/systemowy.css";
import "./styles/looks/plakat.css";
import "./styles/looks/konsola.css";
import "./styles/looks/kalkulator.css";
// After the looks: an override must outrank the look it sits on.
import "./styles/custom.css";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import { QuickVault } from "./views/modules/vault/Quick";

/** The vault's quick window loads this same page; its label says which to show. */
function isQuickWindow(): boolean {
  try {
    return getCurrentWindow().label === "quick";
  } catch {
    return false;
  }
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>{isQuickWindow() ? <QuickVault /> : <App />}</React.StrictMode>,
);
