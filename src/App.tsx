import { useEffect, useRef } from "react";
import { useStore } from "./state/store";
import { Rig } from "./components/Rig";
import { CommandPalette } from "./components/CommandPalette";
import { SettingsModal } from "./components/SettingsModal";
import { AddReceiverModal } from "./components/AddReceiverModal";
import { BestPicker } from "./components/BestPicker";
import { EditMemoryModal } from "./components/EditMemoryModal";
import { startUpdateChecks, useUpdater } from "./lib/updater";

export default function App() {
  const setPaletteOpen = useStore((s) => s.setPaletteOpen);
  const loadAll = useStore((s) => s.loadAll);
  const initListeners = useStore((s) => s.initListeners);
  const error = useStore((s) => s.error);

  useEffect(() => {
    loadAll();
    let cancelled = false;
    const un = initListeners();
    // If unmount happens before the unlisten promise settles, still detach
    // every listener once it resolves so they don't leak across lifecycles.
    un.then((f) => {
      if (cancelled) f();
    });
    return () => {
      cancelled = true;
      un.then((f) => f());
    };
  }, [loadAll, initListeners]);

  useEffect(() => startUpdateChecks(), []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen(true);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [setPaletteOpen]);

  return (
    <>
      <Rig />
      {error && <div className="err-banner">{error}</div>}
      <CommandPalette />
      <SettingsModal />
      <AddReceiverModal />
      <BestPicker />
      <EditMemoryModal />
      <Toasts />
    </>
  );
}

function Toasts() {
  const toasts = useStore((s) => s.toasts);
  const dismiss = useStore((s) => s.dismissToast);
  const timers = useRef<Map<number, ReturnType<typeof setTimeout>>>(new Map());
  useEffect(() => {
    const live = timers.current;
    const keys = new Set(toasts.map((t) => t.key));
    // Start a 6s timer only for newly-added toasts; existing toasts keep
    // their original countdown so a new toast can't extend old ones.
    for (const t of toasts) {
      if (!live.has(t.key)) {
        live.set(
          t.key,
          setTimeout(() => dismiss(t.key), 6000),
        );
      }
    }
    // Drop timers for toasts that are already gone.
    for (const [key, id] of live) {
      if (!keys.has(key)) {
        clearTimeout(id);
        live.delete(key);
      }
    }
  }, [toasts, dismiss]);
  useEffect(() => {
    const live = timers.current;
    return () => {
      for (const id of live.values()) clearTimeout(id);
      live.clear();
    };
  }, []);
  const updatePhase = useUpdater((s) => s.phase);
  const updateDismissed = useUpdater((s) => s.dismissed);
  const showUpdate =
    updatePhase === "installing" || (updatePhase === "available" && !updateDismissed);
  if (toasts.length === 0 && !showUpdate) return null;
  return (
    <div className="toast-wrap">
      {showUpdate && <UpdateCard />}
      {toasts.map((t) => (
        <div className="toast" key={t.key} onClick={() => dismiss(t.key)}>
          <div className="rn">⚠ {t.ruleName}</div>
          <div>{t.text}</div>
        </div>
      ))}
    </div>
  );
}

function UpdateCard() {
  const phase = useUpdater((s) => s.phase);
  const version = useUpdater((s) => s.version);
  const progress = useUpdater((s) => s.progress);
  const install = useUpdater((s) => s.install);
  const dismiss = useUpdater((s) => s.dismiss);
  const installing = phase === "installing";
  const pct =
    progress && progress.total > 0 ? Math.round((progress.received / progress.total) * 100) : null;
  return (
    <div className="toast update-card" role="status">
      <div className="rn">Update available</div>
      <div>
        HamHawk {version} is ready to install.
        {installing && (
          <span className="faint"> {pct !== null ? `Downloading… ${pct}%` : "Downloading…"}</span>
        )}
      </div>
      <div className="row" style={{ marginTop: 8 }}>
        <span className="spacer" />
        {!installing && (
          <button className="btn sm" onClick={dismiss}>
            Later
          </button>
        )}
        <button className="btn sm primary" disabled={installing} onClick={install}>
          {installing ? "Installing…" : "Install & restart"}
        </button>
      </div>
    </div>
  );
}
