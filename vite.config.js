import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { fileURLToPath, URL } from 'node:url';

// Tauri embeds committed dist assets so tier builds can run without Node.
export default defineConfig({
  clearScreen: false,
  // Keep plugin-react 4 paired with Vite 6.
  plugins: [react()],
  server: { port: 5173, strictPort: true },
  build: {
    outDir: 'dist',
    target: 'es2021',
    rollupOptions: {
      input: {
        main: fileURLToPath(new URL('./index.html', import.meta.url)),
        progress: fileURLToPath(new URL('./progress.html', import.meta.url)),
      },
      // Stable filenames avoid churn in committed dist assets served from the Tauri binary.
      output: {
        entryFileNames: 'assets/[name].js',
        chunkFileNames: 'assets/[name].js',
        assetFileNames: 'assets/[name].[ext]',
        manualChunks(id) {
          if (id.includes('node_modules')) return 'vendor';
          // CSS inherits its importing chunk's name. Pin shared assets independently of Rollup's module selection.
          if (id.includes('/Dev/typescript/core/') || id.endsWith('styles.css')) return 'shared';
          return null;
        },
      },
    },
  },
});
