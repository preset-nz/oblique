import path from 'node:path';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig, searchForWorkspaceRoot } from 'vite';

const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [tailwindcss(), react()],

  resolve: {
    alias: {
      '@': path.resolve(import.meta.dirname, './src'),
    },
    // The @preset.nz packages ship unbuilt TypeScript. Pin the shared runtime
    // to this app's copy; facets and the kit are in the list because two
    // copies would mean two registries (a temporary `pnpm link` makes that
    // easy to hit). See guidance/design/tauri-scaffold.md, "Consuming a
    // path-linked package".
    dedupe: [
      'react',
      'react-dom',
      '@tauri-apps/api',
      '@preset.nz/ux-kit',
      '@preset.nz/facets',
      '@preset.nz/app-kit',
    ],
  },

  // ux-kit and app-kit are linked from packages/main (package.json), whose dependencies live in
  // that monorepo's own node_modules with their own React. Vite processes them (`inline`) so
  // `dedupe` applies, except for the CommonJS `use-sync-external-store` shim that base-ui
  // imports, aliased to this app's copy. Goes when the app is back on registry versions.
  test: {
    alias: {
      'use-sync-external-store': path.resolve(
        import.meta.dirname,
        'node_modules/use-sync-external-store',
      ),
    },
    server: { deps: { inline: [/\/packages\/main\/node_modules\//] } },
  },

  // The launch splash is its own page beside the app's.
  build: {
    rollupOptions: {
      input: { main: 'index.html', splash: 'splash.html' },
    },
  },

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1440,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: 'ws',
          host,
          port: 1441,
        }
      : undefined,
    // The path-linked packages sit outside this project's root. Goes with the link.
    fs: {
      allow: [
        searchForWorkspaceRoot(process.cwd()),
        path.resolve(import.meta.dirname, '../../packages/main'),
      ],
    },
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`, the crates and the workspace's build output
      ignored: ['**/src-tauri/**', '**/crates/**', '**/target/**'],
    },
  },
}));
