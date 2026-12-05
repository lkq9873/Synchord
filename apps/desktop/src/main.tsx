import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import { clearRetiredDesktopDataHere } from "./desktopMigration";
import "./styles.css";
import "./workbench.css";
import "./review.css";
import "./collaboration.css";
import "./find.css";
import "./scheduled.css";
import "./feedback.css";
import "./sidebar.css";
import "./claude-settings.css";
import "./document.css";
import "./context-card.css";
import "./relocation.css";
import "./pull-requests.css";

// Records nothing reads any more go before anything could export them.
clearRetiredDesktopDataHere();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
