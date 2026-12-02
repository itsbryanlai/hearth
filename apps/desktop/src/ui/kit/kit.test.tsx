import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, expect, test } from "vitest";
import { Dialog, Menu, MenuItem } from "./index";

afterEach(cleanup);

function Opener() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button onClick={() => setOpen(true)}>Open it</button>
      {open ? (
        <Dialog title="Sample" onClose={() => setOpen(false)} footer={<button>Save</button>}>
          <input aria-label="Name" />
        </Dialog>
      ) : null}
    </>
  );
}

test("fails if Escape does not close the dialog and return focus to the opener", () => {
  render(<Opener />);
  const opener = screen.getByRole("button", { name: "Open it" });
  opener.focus();
  fireEvent.click(opener);
  expect(screen.getByRole("dialog", { name: "Sample" })).toBeTruthy();
  expect(document.activeElement).toBe(screen.getByRole("textbox", { name: "Name" }));
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(document.activeElement).toBe(opener);
});

test("fails if Tab can leave an open dialog", () => {
  render(<Opener />);
  fireEvent.click(screen.getByRole("button", { name: "Open it" }));
  const first = screen.getByRole("button", { name: "Close" });
  const last = screen.getByRole("button", { name: "Save" });
  first.focus();
  expect(fireEvent.keyDown(first, { key: "Tab", shiftKey: true })).toBe(false);
  expect(document.activeElement).toBe(last);
  expect(fireEvent.keyDown(last, { key: "Tab" })).toBe(false);
  expect(document.activeElement).toBe(first);
});

test("fails if a right-edge menu is not end-aligned (it would be clipped by its container)", () => {
  render(
    <Menu trigger="Pick" align="end">
      <MenuItem onSelect={() => {}}>Do it</MenuItem>
    </Menu>,
  );
  fireEvent.click(screen.getByRole("button", { name: "Pick" }));
  expect(screen.getByRole("menu").getAttribute("data-align")).toBe("end");
});

test("fails if a menu stays open after an outside click or after choosing an item", () => {
  let chosen = 0;
  render(
    <div>
      <button>Elsewhere</button>
      <Menu trigger="Pick">
        <MenuItem onSelect={() => chosen++}>Do it</MenuItem>
      </Menu>
    </div>,
  );
  const trigger = screen.getByRole("button", { name: "Pick" });
  fireEvent.click(trigger);
  expect(screen.getByRole("menu")).toBeTruthy();
  fireEvent.mouseDown(screen.getByRole("button", { name: "Elsewhere" }));
  expect(screen.queryByRole("menu")).toBeNull();
  fireEvent.click(trigger);
  fireEvent.click(screen.getByRole("menuitem", { name: "Do it" }));
  expect(chosen).toBe(1);
  expect(screen.queryByRole("menu")).toBeNull();
});
