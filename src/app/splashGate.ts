import { splashReady } from '@preset.nz/app-kit';
import { useSidecarStatusStore } from '@/sidecar/client';
import '@/sidecar/singleton';

/**
 * The launch splash gives way once the image engine has answered its handshake (the status dot
 * goes green) and the view has been committed. If the engine fails to start the splash still gives way
 * (its `down` status carries an error), so the app can show its own error instead of the splash
 * giving up on its own timer. Idempotent: `splashReady` sends once.
 */
export function releaseSplashWhenSettled(): () => void {
  let done = false;
  let cancelled = false;
  const settled = () => {
    const { status, lastError } = useSidecarStatusStore.getState();
    return status === 'up' || lastError !== undefined;
  };
  const release = () => {
    if (done || !settled()) return;
    done = true;
    unsubscribe();
    // After React has committed the settled view. Not `requestAnimationFrame`: the main window
    // is hidden until this very call, and a hidden webview never fires animation frames.
    setTimeout(() => {
      if (!cancelled) void splashReady();
    }, 0);
  };
  const unsubscribe = useSidecarStatusStore.subscribe(release);
  release();
  return () => {
    cancelled = true;
    unsubscribe();
  };
}
