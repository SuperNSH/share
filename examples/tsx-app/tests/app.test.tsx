import { open, test } from "nsh/test";

test("the memory backend shares text and reports the result", async () => {
  const app = await open("../App.tsx", { clock: {} });
  await app.waitFor("text:nsh-share");
  await app.press("id:share");
  await app.waitFor("text:share dismissed");
});
