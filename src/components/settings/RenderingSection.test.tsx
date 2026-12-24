import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, cleanup, fireEvent, waitFor } from "@testing-library/react";
const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a) }));
import RenderingSection from "./RenderingSection";
beforeEach(() => { invoke.mockReset(); invoke.mockImplementation(async (cmd) => cmd === "get_render_status" ? { mode: "auto", path: "cpu", envOverride: false, nvidia: true, reason: "nvidia", gpuVendor: null } : undefined); });
afterEach(cleanup);
describe("RenderingSection", () => {
  it("shows the current path and reason", async () => {
    render(<RenderingSection />);
    await waitFor(() => screen.getByText("Currently: CPU (NVIDIA detected)"));
  });
  it("asks before restarting into a new mode", async () => {
    render(<RenderingSection />);
    await waitFor(() => screen.getByText("Currently: CPU (NVIDIA detected)"));
    fireEvent.click(screen.getByText("GPU"));
    expect(invoke).not.toHaveBeenCalledWith("set_render_mode", expect.anything());
    fireEvent.click(screen.getByText("Restart"));
    expect(invoke).toHaveBeenCalledWith("set_render_mode", { mode: "gpu" });
  });
  it("names the other GPU it renders on", async () => {
    invoke.mockImplementation(async (cmd) => cmd === "get_render_status" ? { mode: "auto", path: "gpu", envOverride: false, nvidia: true, reason: "default", gpuVendor: "AMD" } : undefined);
    render(<RenderingSection />);
    await waitFor(() => screen.getByText("Currently: GPU (AMD GPU)"));
  });
  it.each([
    ["default", "gpu", null, "Currently: GPU"],
    ["settings", "cpu", null, "Currently: CPU (chosen in Settings)"],
    ["settings", "gpu", "AMD", "Currently: GPU (chosen in Settings, AMD GPU)"],
    ["environment", "cpu", null, "Currently: CPU (set by environment)"],
  ])("explains the %s reason on the %s with %s", async (reason, path, gpuVendor, text) => {
    invoke.mockImplementation(async (cmd) => cmd === "get_render_status" ? { mode: "auto", path, envOverride: false, nvidia: true, reason, gpuVendor } : undefined);
    render(<RenderingSection />);
    expect(await screen.findByText(text)).toBeTruthy();
  });
  it("re-selecting the current mode does nothing", async () => {
    render(<RenderingSection />);
    await waitFor(() => screen.getByText("Currently: CPU (NVIDIA detected)"));
    fireEvent.click(screen.getByText("Auto"));
    expect(screen.queryByText("Restart")).toBeNull();
  });
});
