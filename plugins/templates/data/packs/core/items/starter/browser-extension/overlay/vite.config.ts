import { defineConfig } from "vite";

// Builds the popup page and the background worker into dist/, with stable file names
// that public/manifest.json points to.
export default defineConfig({
  build: {
    outDir: "dist",
    emptyOutDir: true,
    rollupOptions: {
      input: { popup: "index.html", background: "src/background.ts" },
      output: {
        entryFileNames: "[name].js",
        chunkFileNames: "chunks/[name].js",
        assetFileNames: "assets/[name][extname]",
      },
    },
  },
});
