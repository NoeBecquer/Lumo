import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { VitePWA } from "vite-plugin-pwa";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [
    react(),
    tailwindcss(),
    VitePWA({
      injectRegister: "script",
      registerType: "autoUpdate",
      includeManifestIcons: false,
      manifest: {
        id: "/",
        name: "Lumo",
        short_name: "Lumo",
        description: "Local WiZ lighting control",
        start_url: "/",
        scope: "/",
        display: "standalone",
        theme_color: "#111214",
        background_color: "#111214",
        icons: [
          { src: "/icons/lumo-192.png", sizes: "192x192", type: "image/png" },
          { src: "/icons/lumo-512.png", sizes: "512x512", type: "image/png" },
          {
            src: "/icons/lumo-maskable.png",
            sizes: "512x512",
            type: "image/png",
            purpose: "maskable",
          },
        ],
      },
      workbox: {
        globPatterns: ["**/*.{html,js,css,png,woff2}"],
        navigateFallbackDenylist: [/^\/api(?:[/?]|$)/],
        runtimeCaching: [],
        cleanupOutdatedCaches: true,
        clientsClaim: true,
        skipWaiting: true,
      },
    }),
  ],
  server: {
    host: "127.0.0.1",
    port: 5173,
    strictPort: true,
    proxy: {
      "/api": {
        target: process.env.LUMO_DEV_API ?? "http://127.0.0.1:8080",
        ws: true,
        changeOrigin: true,
      },
    },
  },
  test: {
    environment: "happy-dom",
  },
});
