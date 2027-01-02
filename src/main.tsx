import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import { applyThemePreference, readBootPreferences } from "./lib/preferences";
import "./styles.css";

// Apply the mirrored theme before first paint to avoid a flash on reload.
applyThemePreference(readBootPreferences().theme);

createRoot(document.getElementById("root") as HTMLElement).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
