/* Auto-update.
 *
 * HamHawk checks GitHub for a newer signed release shortly after launch and
 * every few hours. It never downloads on its own: when an update exists the
 * user sees a card and chooses "Install & restart". Updates are verified
 * against the public key in tauri.conf.json before they are installed.
 *
 * Background checks fail silently (offline, GitHub down); a manual check from
 * Settings reports the failure instead of claiming "up to date".
 */
import { create } from "zustand";
import { invoke } from "@tauri-apps/api/core";
import type { Update } from "@tauri-apps/plugin-updater";

export type UpdatePhase = "idle" | "checking" | "current" | "available" | "installing" | "error";

interface UpdaterState {
  phase: UpdatePhase;
  version?: string;
  notes?: string;
  error?: string;
  /** Bytes downloaded / total while installing (total 0 if unknown). */
  progress?: { received: number; total: number };
  /** The user closed the update card; Settings still offers the update. */
  dismissed: boolean;
  /** The update found by the last successful check. */
  pending: Update | null;
  check: (manual: boolean) => Promise<void>;
  install: () => Promise<void>;
  dismiss: () => void;
}

const errText = (e: unknown) => (e instanceof Error ? e.message : String(e));

export const useUpdater = create<UpdaterState>((set, get) => ({
  phase: "idle",
  dismissed: false,
  pending: null,

  check: async (manual) => {
    const { phase } = get();
    if (phase === "checking" || phase === "installing") return;
    set({ phase: "checking", error: undefined });
    try {
      const { check } = await import("@tauri-apps/plugin-updater");
      const update = await check();
      if (update) {
        // Keep a dismissal for the same version; a newer one shows the card again.
        const dismissed = get().dismissed && get().version === update.version;
        set({ phase: "available", version: update.version, notes: update.body, dismissed, pending: update });
      } else {
        set({ phase: "current", pending: null });
      }
    } catch (e) {
      console.warn("update check failed", e);
      // A background failure leaves no trace in the UI; a manual one is shown.
      set(manual ? { phase: "error", error: errText(e) } : { phase: get().pending ? "available" : "idle" });
    }
  },

  install: async () => {
    const { pending, phase } = get();
    if (!pending || phase === "installing") return;
    set({ phase: "installing", progress: { received: 0, total: 0 }, error: undefined });
    try {
      // Stop any recordings first so their WAV files are finalized before the
      // app restarts.
      const recording = await invoke<string[]>("recording_ids").catch(() => [] as string[]);
      for (const id of recording) await invoke("stop_recording", { id }).catch(() => {});

      let received = 0;
      let total = 0;
      await pending.downloadAndInstall((ev) => {
        if (ev.event === "Started") total = ev.data.contentLength ?? 0;
        else if (ev.event === "Progress") received += ev.data.chunkLength;
        set({ progress: { received, total } });
      });
      const { relaunch } = await import("@tauri-apps/plugin-process");
      await relaunch();
    } catch (e) {
      console.warn("update install failed", e);
      set({ phase: "error", error: errText(e) });
    }
  },

  dismiss: () => set({ dismissed: true }),
}));

const FIRST_CHECK_MS = 5_000;
const RECHECK_MS = 6 * 60 * 60 * 1000;

/** Start background update checks; returns a cleanup function. */
export function startUpdateChecks(): () => void {
  const first = setTimeout(() => useUpdater.getState().check(false), FIRST_CHECK_MS);
  const every = setInterval(() => useUpdater.getState().check(false), RECHECK_MS);
  return () => {
    clearTimeout(first);
    clearInterval(every);
  };
}
