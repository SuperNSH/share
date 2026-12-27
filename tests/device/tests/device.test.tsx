import { expect, open, test } from "nsh/test";

const WAIT = { timeout: 60000 };

test("the platform bridge answers, shows its sheet and closes it on cancel", async () => {
  const app = await open("../App.tsx");
  await app.waitFor("text:ready", WAIT);
  expect(app.texts()).toContain("available true");
  expect(app.texts()).toContain("can-receive true");
  expect(app.texts()).toContain("initial []");
  await app.press("id:cancel");
  await app.waitFor("text:cancelled dismissed", WAIT);
});
