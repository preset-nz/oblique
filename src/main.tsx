import { nativeContextMenu } from '@preset.nz/app-kit/core';
import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './App';
import './index.css';

// Dev builds only: the render parity dump (`just render-parity-dump`), which does nothing unless
// the app was started with OBLIQUE_RENDER_DUMP.
if (import.meta.env.DEV) {
  import('./dev/renderDump').then((m) => m.maybeRenderDump());
}

// No WebKit context menu (Reload, Inspect Element): right-click in a text field pops up
// app-kit's native text menu, and elsewhere an app-drawn menu or nothing.
nativeContextMenu();

ReactDOM.createRoot(document.getElementById('root') as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
