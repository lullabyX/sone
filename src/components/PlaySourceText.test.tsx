import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import i18n from "../i18n";
import PlaySourceText from "./PlaySourceText";

beforeEach(() => {
  i18n.addResourceBundle("de", "player", {
    playingFrom: "<name>{{name}}</name> läuft",
  });
  vi.spyOn(console, "error");
});
afterEach(async () => {
  cleanup();
  await act(() => i18n.changeLanguage("en"));
  i18n.removeResourceBundle("de", "player");
  expect(console.error).not.toHaveBeenCalled();
  vi.restoreAllMocks();
});

const playlist = (name: string) => ({ type: "playlist", id: "p", name });

it("makes the name a link", () => {
  const onOpen = vi.fn();
  const { container, getByRole } = render(
    <PlaySourceText
      sentence="nextUpFrom"
      source={playlist("Mine")}
      onOpen={onOpen}
    />,
  );
  expect(container.textContent).toBe("Next up from Mine");
  fireEvent.click(getByRole("button", { name: "Mine" }));
  expect(onOpen).toHaveBeenCalledOnce();
});

it("follows a language change, word order included", async () => {
  const { container } = render(
    <PlaySourceText sentence="playingFrom" source={playlist("Mine")} />,
  );
  expect(container.textContent).toBe("Playing from Mine");
  await act(() => i18n.changeLanguage("de"));
  expect(container.textContent).toBe("Mine läuft");
});

it.each(["I <3 U", "A & B", "</name><b>x</b>", "{{name}} $t(play)", "&lt;"])(
  "shows the name %s as it is",
  (name) => {
    const { container } = render(
      <PlaySourceText
        sentence="playingFrom"
        source={playlist(name)}
        nameClass="truncate"
      />,
    );
    expect(container.textContent).toBe(`Playing from ${name}`);
    expect(container.querySelector(".truncate")?.textContent).toBe(name);
  },
);
