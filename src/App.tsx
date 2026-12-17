import { notify } from '@preset.nz/ux-kit';
import { useEffect } from 'react';
import { loadAiAvailability } from './ai/availability';
import { loadAiSettings } from './ai/settings';
import { Layout } from './app/Layout';
import { useMenuCommands } from './app/menu';
import { type Panels, usePanels } from './app/panelState';
import { installShortcuts } from './app/shortcuts';
import { releaseSplashWhenSettled } from './app/splashGate';
import { useFontCatalogueStore } from './fonts/catalogue';
import { loadFontPreferences } from './fonts/preferences';
import { projectDocumentEvents } from './project/io';
import { installRhizome } from './rhizome/rhizome';
import { onDocumentNote } from './rhizome/transport';
import { startScriptStatus } from './scripts/scriptStatus';
// Side-effecting import: subscribes to Rust's cook loop (Epic 29 story 5b) the first time this
// module loads, and files what it cooks in the cache the compositor reads. Module scope, so
// React StrictMode's double-invoked effects can't subscribe twice.
import './app/cookFeed';

/**
 * The native menu bar is app-kit's (Epic 22 slice b): this binds each command id to what it
 * does, keeps Undo and Redo titled from the document host's history, and routes Cmd+Z in a text
 * field. A component of its own, rendering nothing, because those hooks re-render on every
 * history, selection and text-focus change (every drag frame, for the history): they must not
 * take the whole layout with them.
 */
function NativeMenu({ panels }: { panels: Panels }) {
  useMenuCommands(panels);
  // A held file that failed to open: the document host's sentence, shown as a passing message,
  // never a dialog.
  useEffect(() => {
    const un = onDocumentNote((message) => notify({ message }));
    return () => {
      un.then((f) => f());
    };
  }, []);
  return null;
}

function App() {
  useEffect(() => {
    // Set dark theme on html element
    document.documentElement.classList.add('dark');
  }, []);

  useEffect(() => installShortcuts(), []);
  // The launch splash gives way once the image engine has answered (or failed) and the view is up.
  useEffect(() => releaseSplashWhenSettled(), []);
  // The document lives in rhizome inside the Tauri app (Epic 21 story 1); idempotent. Opening and
  // saving are app-kit's, in Rust; `projectDocumentEvents` is the project's side of both,
  // including a file held until the host is up (relaunch restore, a cold Finder open).
  useEffect(() => installRhizome({ events: projectDocumentEvents() }), []);
  // Whether this machine has the AI features at all (macOS only for now, platform-support.md):
  // asked once, and the AI tools and Settings sections wait on it.
  useEffect(() => void loadAiAvailability(), []);
  // AI backend settings (Epic 17 story 1) — loaded once at startup so the
  // Settings dialog shows the persisted endpoint the first time it opens,
  // per acceptance ("enter an endpoint, restart the app: same value").
  useEffect(() => void loadAiSettings(), []);
  // What Rust says of each script layer (sketchbook story 1): its declarations, last run and
  // errors, from the `script-status` event and from what Rust already holds.
  useEffect(() => {
    const started = startScriptStatus();
    return () => void started.then((stop) => stop()).catch(() => {});
  }, []);
  // Installed-font catalogue (Epic 20 story 1) — idempotent, so StrictMode re-runs are safe.
  useEffect(() => void useFontCatalogueStore.getState().load(), []);
  // Picker favourites and recents (font-picker-curation.md) — app-data JSON, loaded beside the catalogue.
  useEffect(() => void loadFontPreferences(), []);
  // The side panels' widths and collapsed state: one hook for the layout and the menu ticks.
  const panels = usePanels();

  return (
    <>
      <Layout panels={panels} />
      <NativeMenu panels={panels} />
    </>
  );
}

export default App;
