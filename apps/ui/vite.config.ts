import { defineConfig } from 'vitest/config';
import { svelte } from '@sveltejs/vite-plugin-svelte';

const isTest = Boolean(process.env.VITEST);

export default defineConfig({
  base: './',
  plugins: [svelte({ hot: !isTest })],
  resolve: {
    conditions: isTest ? ['browser'] : undefined,
  },
  server: {
    fs: {
      // Allow importing shared design tokens and Inter font from apps/ui/
      allow: ['..'],
    },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    assetsDir: 'assets',
    cssCodeSplit: false,
    sourcemap: false,
    rollupOptions: {
      output: {
        entryFileNames: 'assets/app.js',
        chunkFileNames: 'assets/[name].js',
        assetFileNames: 'assets/[name][extname]',
      },
    },
  },
  test: {
    environment: 'jsdom',
    include: ['src/**/*.test.ts'],
    testTimeout: 15000,
  },
});
