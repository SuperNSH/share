import { expect, open, test } from "nsh/test";

const WAIT = { timeout: 60000 };

test("the platform bridge answers, shows its sheet and closes it on cancel", async () => {
  const app = await open("../App.tsx");
  await app.waitFor("text:ready", WAIT);
  expect(app.texts()).toContain("available true");
  // why: NSH's macOS development host declares no document types in its Info.plist.
  const receives = !app.texts().includes("os macos");
  expect(app.texts()).toContain(`can-receive ${receives}`);
  expect(app.texts()).toContain("initial []");
  await app.press("id:cancel");
  await app.waitFor("text:cancelled dismissed", WAIT);
});
