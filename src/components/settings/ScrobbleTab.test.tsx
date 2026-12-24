import {
  describe,
  it,
  expect,
  vi,
  beforeAll,
  afterAll,
  beforeEach,
  afterEach,
} from "vitest";
import {
  render,
  screen,
  cleanup,
  fireEvent,
  waitFor,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";

// ScrobbleTab calls invoke("get_scrobble_status") + invoke("get_scrobble_queue_size")
// on mount, and openUrl on connect actions. Mock both. (vitest globals default to
// off — only jsdom is configured — so cleanup is registered manually below.)
let queueSize = 3;
let statuses: {
  name: string;
  connected: boolean;
  username: string | null;
  server?: string | null;
}[] = [];
let failures: Record<string, unknown> = {};

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string) => {
    if (cmd in failures) return Promise.reject(failures[cmd]);
    if (cmd === "get_scrobble_status") return Promise.resolve(statuses);
    if (cmd === "get_scrobble_queue_size") return Promise.resolve(queueSize);
    if (cmd === "connect_lastfm")
      return Promise.resolve({
        url: "https://www.last.fm/api/auth?token=t",
        token: "t",
      });
    return Promise.resolve(undefined);
  }),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { tvModeAtom } from "../../atoms/tv";
import ScrobbleTab from "./ScrobbleTab";

beforeEach(() => {
  queueSize = 3;
  failures = {};
  statuses = [
    { name: "lastfm", connected: true, username: "rabbi" },
    { name: "librefm", connected: false, username: null },
    { name: "listenbrainz", connected: false, username: null },
  ];
  vi.mocked(openUrl).mockClear();
});
afterEach(() => {
  cleanup();
  localStorage.clear();
  sessionStorage.clear();
});

describe("ScrobbleTab (behavior contract)", () => {
  it("renders all three providers", async () => {
    render(<ScrobbleTab />);
    expect(await screen.findByText("Last.fm")).toBeTruthy();
    expect(screen.getByText("Libre.fm")).toBeTruthy();
    expect(screen.getByText("ListenBrainz")).toBeTruthy();
  });

  it("shows the username of a connected provider", async () => {
    render(<ScrobbleTab />);
    expect(await screen.findByText(/rabbi/)).toBeTruthy();
  });

  it("shows a Disconnect control for a connected provider", async () => {
    render(<ScrobbleTab />);
    expect(await screen.findByText("Disconnect")).toBeTruthy();
  });

  it("offers Connect for the disconnected providers", async () => {
    render(<ScrobbleTab />);
    await screen.findByText("Libre.fm");
    const connect = screen.getAllByRole("button", { name: /^connect$/i });
    expect(connect.length).toBeGreaterThanOrEqual(2);
  });

  it("renders the ListenBrainz token input", async () => {
    render(<ScrobbleTab />);
    expect(await screen.findByPlaceholderText(/token/i)).toBeTruthy();
  });

  it("shows pending scrobbles when the queue is non-empty", async () => {
    render(<ScrobbleTab />);
    expect(await screen.findByText(/pending scrobbles/i)).toBeTruthy();
  });

  it("hides the pending indicator when the queue is empty", async () => {
    queueSize = 0;
    render(<ScrobbleTab />);
    await screen.findByText("Last.fm");
    expect(screen.queryByText(/pending/i)).toBeNull();
  });
});

describe("ScrobbleTab sign-in", () => {
  // jsdom has no scrollIntoView; TV mode focuses through focusElement.
  const scrollIntoView = Element.prototype.scrollIntoView;
  beforeAll(() => {
    Element.prototype.scrollIntoView = () => {};
  });
  afterAll(() => {
    Element.prototype.scrollIntoView = scrollIntoView;
  });

  beforeEach(() => {
    statuses = [
      { name: "lastfm", connected: false, username: null },
      { name: "librefm", connected: false, username: null },
      { name: "listenbrainz", connected: false, username: null },
    ];
  });

  it("shows a QR instead of opening a browser in TV mode", async () => {
    const store = createStore();
    store.set(tvModeAtom, true);
    render(
      <Provider store={store}>
        <ScrobbleTab />
      </Provider>,
    );
    await screen.findByText("Last.fm");
    fireEvent.click(screen.getAllByRole("button", { name: /^connect$/i })[0]);
    expect(
      await screen.findByRole("img", { name: /last\.fm sign-in/i }),
    ).toBeTruthy();
    expect(openUrl).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: /i've authorized/i }),
    ).toBeTruthy();
  });

  it("moves remote focus to I've authorized in TV mode", async () => {
    const store = createStore();
    store.set(tvModeAtom, true);
    render(
      <Provider store={store}>
        <ScrobbleTab />
      </Provider>,
    );
    await screen.findByText("Last.fm");
    fireEvent.click(screen.getAllByRole("button", { name: /^connect$/i })[0]);
    const authorized = await screen.findByRole("button", {
      name: /i've authorized/i,
    });
    await waitFor(() => expect(document.activeElement).toBe(authorized));
  });

  it("still opens the browser on the desktop", async () => {
    render(
      <Provider store={createStore()}>
        <ScrobbleTab />
      </Provider>,
    );
    await screen.findByText("Last.fm");
    fireEvent.click(screen.getAllByRole("button", { name: /^connect$/i })[0]);
    await waitFor(() =>
      expect(openUrl).toHaveBeenCalledWith(
        "https://www.last.fm/api/auth?token=t",
      ),
    );
    expect(screen.queryByRole("img", { name: /sign-in/i })).toBeNull();
  });
});

describe("ScrobbleTab connection failures", () => {
  beforeEach(() => {
    statuses = [];
  });

  it("says why a sign-in could not start", async () => {
    failures.connect_lastfm = {
      kind: "User",
      message: { code: "scrobble.notConfigured", detail: "Last.fm" },
    };
    render(<ScrobbleTab />);
    await screen.findByText("Last.fm");
    fireEvent.click(screen.getAllByRole("button", { name: "Connect" })[0]);
    expect(await screen.findByText("Last.fm not configured")).toBeTruthy();
  });

  it.each([
    [
      {
        kind: "User",
        message: { code: "scrobble.notAuthorized", detail: null },
      },
      "SONE isn't authorized yet. Approve it in your browser, then try again.",
    ],
    [
      {
        kind: "Scrobble",
        message: "auth.getSession error 11: Service Offline",
      },
      "auth.getSession error 11: Service Offline",
    ],
  ])("says why a sign-in was refused (%#)", async (error, text) => {
    failures.complete_audioscrobbler_auth = error;
    render(<ScrobbleTab />);
    await screen.findByText("Last.fm");
    fireEvent.click(screen.getAllByRole("button", { name: "Connect" })[0]);
    fireEvent.click(await screen.findByText("I've authorized"));
    expect(await screen.findByText(text)).toBeTruthy();
  });

  it.each([
    [
      {
        kind: "User",
        message: { code: "scrobble.invalidToken", detail: null },
      },
      "Invalid token",
    ],
    [
      {
        kind: "ProxyBlocked",
        message: { reason: "proxy port must not be 0" },
      },
      "proxy port must not be 0",
    ],
  ])("says why a ListenBrainz token was refused (%#)", async (error, text) => {
    failures.connect_listenbrainz = error;
    render(<ScrobbleTab />);
    fireEvent.change(await screen.findByPlaceholderText("User token"), {
      target: { value: "abc" },
    });
    fireEvent.click(screen.getAllByRole("button", { name: "Connect" })[2]);
    expect(await screen.findByText(text)).toBeTruthy();
  });
});

describe("ScrobbleTab ListenBrainz server", () => {
  const connect = async (server?: string) => {
    render(<ScrobbleTab />);
    fireEvent.change(await screen.findByPlaceholderText("User token"), {
      target: { value: " abc " },
    });
    if (server !== undefined)
      fireEvent.change(
        screen.getByPlaceholderText(
          "Custom ListenBrainz server URL (optional)",
        ),
        {
          target: { value: server },
        },
      );
    fireEvent.click(screen.getAllByRole("button", { name: "Connect" })[2]);
  };

  it.each([
    [" https://lb.example.com ", "https://lb.example.com"],
    ["  ", null],
    [undefined, null],
  ])("connects to the typed server (%#)", async (typed, server) => {
    statuses[0].connected = false;
    await connect(typed);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("connect_listenbrainz", {
        token: "abc",
        server,
      }),
    );
  });

  it("says when there is no ListenBrainz API at the address", async () => {
    statuses[0].connected = false;
    failures.connect_listenbrainz = {
      kind: "User",
      message: {
        code: "scrobble.noServer",
        detail: "https://wrong.example.com",
      },
    };
    await connect("wrong.example.com");
    expect(
      await screen.findByText(
        "No ListenBrainz API at https://wrong.example.com",
      ),
    ).toBeTruthy();
  });

  it("names the user's own server once connected", async () => {
    statuses[2] = {
      name: "listenbrainz",
      connected: true,
      username: "someone",
      server: "https://lb.example.com:8080/api",
    };
    render(<ScrobbleTab />);
    expect(await screen.findByText("lb.example.com:8080")).toBeTruthy();
    expect(screen.getByText("someone")).toBeTruthy();
  });
});

describe("ScrobbleTab ListenBrainz token page", () => {
  beforeEach(() => {
    statuses = [
      { name: "lastfm", connected: false, username: null },
      { name: "librefm", connected: false, username: null },
      { name: "listenbrainz", connected: false, username: null },
    ];
  });

  it("links listenbrainz.org/settings in the browser on the desktop", async () => {
    render(
      <Provider store={createStore()}>
        <ScrobbleTab />
      </Provider>,
    );
    fireEvent.click(
      await screen.findByRole("button", {
        name: /listenbrainz\.org\/settings/,
      }),
    );
    expect(openUrl).toHaveBeenCalledWith("https://listenbrainz.org/settings/");
    expect(
      screen.queryByRole("img", { name: "ListenBrainz settings" }),
    ).toBeNull();
  });

  it("shows the page as a QR code in TV mode, with no link to a browser", async () => {
    const store = createStore();
    store.set(tvModeAtom, true);
    render(
      <Provider store={store}>
        <ScrobbleTab />
      </Provider>,
    );
    expect(
      await screen.findByRole("img", { name: "ListenBrainz settings" }),
    ).toBeTruthy();
    expect(
      screen.queryByRole("button", { name: /listenbrainz\.org\/settings/ }),
    ).toBeNull();
    expect(screen.getByPlaceholderText("User token")).toBeTruthy();
  });

  it.each([false, true])(
    "does not point to listenbrainz.org for the token of the user's own server (TV mode: %s)",
    async (tvMode) => {
      const store = createStore();
      store.set(tvModeAtom, tvMode);
      render(
        <Provider store={store}>
          <ScrobbleTab />
        </Provider>,
      );
      const tokenPage = () =>
        screen.queryByRole("button", { name: /listenbrainz\.org\/settings/ }) ??
        screen.queryByRole("img", { name: "ListenBrainz settings" });
      const server = await screen.findByPlaceholderText(
        "Custom ListenBrainz server URL (optional)",
      );
      expect(tokenPage()).toBeTruthy();

      fireEvent.change(server, { target: { value: "nas:8080" } });
      expect(tokenPage()).toBeNull();

      fireEvent.change(server, { target: { value: "  " } });
      expect(tokenPage()).toBeTruthy();
    },
  );
});
