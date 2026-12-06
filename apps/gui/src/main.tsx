import ReactDOM from "react-dom/client";
import "./app.css";
import "@/i18n";
import { App } from "@/app/app-view";
import { ContextMenuPolicy } from "@/app/context-menu-policy";
import { Toaster } from "@/components/ui/sonner";
import { initTheme } from "@/lib/theme";

const container = document.querySelector<HTMLDivElement>("#app");
if (!container) throw new Error("#app missing");
initTheme();
ReactDOM.createRoot(container).render(
  <>
    <ContextMenuPolicy />
    <App />
    <Toaster position="bottom-center" />
  </>,
);
