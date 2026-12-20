import { describe, it, expect, vi, beforeEach } from "vitest";

const calls: string[] = [];
const checkMock = vi.fn();
const invokeMock = vi.fn(async (cmd: string, args?: { id?: string }) => {
  calls.push(args?.id ? `${cmd}:${args.id}` : cmd);
  return cmd === "recording_ids" ? ["rx1"] : undefined;
});
const relaunchMock = vi.fn(async () => {
  calls.push("relaunch");
});

vi.mock("@tauri-apps/plugin-updater", () => ({ check: () => checkMock() }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (cmd: string, args?: { id?: string }) => invokeMock(cmd, args),
}));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: () => relaunchMock() }));

const { useUpdater } = await import("./updater");

function fakeUpdate(version: string) {
  return {
    version,
    body: "notes",
    downloadAndInstall: vi.fn(async (cb: (e: unknown) => void) => {
      calls.push("download");
      cb({ event: "Started", data: { contentLength: 100 } });
      cb({ event: "Progress", data: { chunkLength: 100 } });
      cb({ event: "Finished" });
    }),
  };
}

beforeEach(() => {
  calls.length = 0;
  checkMock.mockReset();
  useUpdater.setState({ phase: "idle", version: undefined, error: undefined, dismissed: false, pending: null });
});

describe("updater", () => {
  it("reports up to date", async () => {
    checkMock.mockResolvedValue(null);
    await useUpdater.getState().check(true);
    expect(useUpdater.getState().phase).toBe("current");
  });

  it("offers an available update", async () => {
    checkMock.mockResolvedValue(fakeUpdate("0.2.0"));
    await useUpdater.getState().check(false);
    expect(useUpdater.getState()).toMatchObject({ phase: "available", version: "0.2.0" });
  });

  it("stays silent when a background check fails, but reports a manual one", async () => {
    checkMock.mockRejectedValue(new Error("offline"));
    await useUpdater.getState().check(false);
    expect(useUpdater.getState().phase).toBe("idle");
    await useUpdater.getState().check(true);
    expect(useUpdater.getState()).toMatchObject({ phase: "error", error: "offline" });
  });

  it("keeps a dismissal for the same version only", async () => {
    checkMock.mockResolvedValue(fakeUpdate("0.2.0"));
    await useUpdater.getState().check(false);
    useUpdater.getState().dismiss();
    await useUpdater.getState().check(false);
    expect(useUpdater.getState().dismissed).toBe(true);
    checkMock.mockResolvedValue(fakeUpdate("0.3.0"));
    await useUpdater.getState().check(false);
    expect(useUpdater.getState().dismissed).toBe(false);
  });

  it("stops recordings, installs, then relaunches", async () => {
    checkMock.mockResolvedValue(fakeUpdate("0.2.0"));
    await useUpdater.getState().check(false);
    await useUpdater.getState().install();
    expect(calls).toEqual(["recording_ids", "stop_recording:rx1", "download", "relaunch"]);
    expect(useUpdater.getState().progress).toEqual({ received: 100, total: 100 });
  });
});
