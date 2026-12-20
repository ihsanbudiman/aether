import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./style.css";

const root = createRoot(document.getElementById("root")!);
root.render(<App />);

// Do not restore secrets or a prior admin's view from the back/forward cache.
window.addEventListener("pagehide", () => root.unmount());
window.addEventListener("pageshow", event => {
  if (event.persisted) window.location.reload();
});
