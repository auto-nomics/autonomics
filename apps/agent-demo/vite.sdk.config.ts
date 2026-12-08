import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react()],
  build: {
    outDir: "dist/sdk",
    lib: { entry: "src/index.ts", formats: ["es"], fileName: "agent-demo", cssFileName: "styles" },
    rolldownOptions: { external: ["react", "react/jsx-runtime", "react/jsx-dev-runtime"] },
  },
});
