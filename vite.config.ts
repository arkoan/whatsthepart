import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { VitePWA } from "vite-plugin-pwa";

export default defineConfig(({ mode }) => {
  const isWeb = mode === "web";

  return {
    plugins: [
      react(),
      ...(isWeb
        ? [
            VitePWA({
              registerType: "autoUpdate",
              includeAssets: ["icon.svg"],
              manifest: {
                name: "ChoralReader",
                short_name: "ChoralReader",
                description:
                  "Lecteur de partitions chorales hors ligne (système ouvert, mixage par pupitre et suivi de tempo)",
                theme_color: "#0f172a",
                background_color: "#0f172a",
                display: "standalone",
                lang: "fr",
                icons: [
                  {
                    src: "icon.svg",
                    sizes: "any",
                    type: "image/svg+xml",
                    purpose: "any maskable",
                  },
                ],
              },
              workbox: {
                // Autorise la mise en cache du module Verovio WASM (~5-12 Mo)
                maximumFileSizeToCacheInBytes: 15 * 1024 * 1024,
                globPatterns: ["**/*.{js,css,html,ico,png,svg,wasm}"],
              },
            }),
          ]
        : []),
    ],
    clearScreen: false,
    server: {
      port: 1420,
      strictPort: true,
    },
    envPrefix: ["VITE_", "TAURI_ENV_"],
    build: {
      outDir: isWeb ? "dist-web" : "dist",
      target: "es2022",
      sourcemap: false,
    },
  };
});
