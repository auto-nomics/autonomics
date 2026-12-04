import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { WaveInterference } from "./examples/wave-interference";
import "./preview.css";

createRoot(document.getElementById("app")!).render(
  <StrictMode>
    <main className="wave-page"><WaveInterference /></main>
  </StrictMode>,
);
