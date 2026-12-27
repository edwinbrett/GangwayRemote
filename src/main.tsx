import { getCurrentWindow } from "@tauri-apps/api/window";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./styles.css";
import { Workspace } from "./Workspace";

// Every other window only holds tabs taken out of the main one.
const main = getCurrentWindow().label === "main";
createRoot(document.getElementById("root")!).render(
  main ? (
    <App />
  ) : (
    <main className="detached">
      <Workspace detached />
    </main>
  ),
);
