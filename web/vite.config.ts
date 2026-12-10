import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';
import { fileURLToPath } from 'node:url';

// The Rust harness embeds exactly three files from web/dist (index.html,
// assets/app.js, assets/app.css) with include_str!, so the build must stay
// single-chunk with stable names: no hashing, no code splitting, no CDN.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    cssCodeSplit: false,
    modulePreload: false,
    assetsInlineLimit: 0,
    // One bundle on purpose (the Rust core embeds a single file); the size is expected.
    chunkSizeWarningLimit: 800,
    rollupOptions: {
      output: {
        entryFileNames: 'assets/app.js',
        chunkFileNames: 'assets/[name].js',
        // The stylesheet is the only asset, so its name is pinned too.
        assetFileNames: asset => (asset.names?.some(name => name.endsWith('.css')) ? 'assets/app.css' : 'assets/[name][extname]'),
      },
    },
  },
  server: {
    port: 5173,
    strictPort: true,
    // `npm run dev` talks to a harness started with `cutbot-harness serve --port 8787`.
    proxy: {
      '/api': { target: 'http://127.0.0.1:8787', changeOrigin: false },
      '/cutbot.png': { target: 'http://127.0.0.1:8787', changeOrigin: false },
      '/cutbot.svg': { target: 'http://127.0.0.1:8787', changeOrigin: false },
    },
  },
});
