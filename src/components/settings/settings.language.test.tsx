import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { proxySettingsAtom } from "../../atoms/proxy";
import i18n from "../../i18n";
import NetworkTab from "./NetworkTab";
import RenderingSection from "./RenderingSection";

beforeEach(() => {
  i18n.addResourceBundle("de", "settings", {
    proxy: { test: "Verbindung testen", connected: "Verbindung erfolgreich" },
    rendering: {
      status: { settingsOnGpu: "Aktuell: {{path}} (gewählt, {{vendor}}-GPU)" },
    },
  });
});
afterEach(async () => {
  cleanup();
  i18n.removeResourceBundle("de", "settings");
  await i18n.changeLanguage("en");
});

it("shows an earlier proxy test result in the new language", async () => {
  invoke.mockResolvedValue(null);
  const store = createStore();
  store.set(proxySettingsAtom, {
    enabled: true,
    proxy_type: "http",
    host: "127.0.0.1",
    port: 3128,
    username: null,
    password: null,
  });
  render(
    <Provider store={store}>
      <NetworkTab />
    </Provider>,
  );
  fireEvent.click(screen.getByText("Test connection"));
  await screen.findByText("Connection successful");
  await act(() => i18n.changeLanguage("de"));
  expect(screen.getByText("Verbindung erfolgreich")).toBeTruthy();
  expect(screen.getByText("Verbindung testen")).toBeTruthy();
});

it("translates the rendering reason around the GPU's name", async () => {
  invoke.mockResolvedValue({
    mode: "gpu",
    path: "gpu",
    envOverride: false,
    nvidia: true,
    reason: "settings",
    gpuVendor: "AMD",
  });
  await i18n.changeLanguage("de");
  render(<RenderingSection />);
  expect(
    await screen.findByText("Aktuell: GPU (gewählt, AMD-GPU)"),
  ).toBeTruthy();
});
