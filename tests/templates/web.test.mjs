import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const template = (name) => fileURLToPath(new URL(`../../templates/web/${name}`, import.meta.url));
const scope = "https://app.example/site/";

function worker() {
  const listeners = {};
  const entries = new Map();
  const cache = {
    keys: async () => [...entries.keys()],
    delete: async (key) => entries.delete(key),
    put: async (key, response) => void entries.set(key, response),
    match: async (request) => entries.get(request.url)?.clone(),
  };
  const self = {
    registration: { scope },
    addEventListener: (name, listener) => {
      listeners[name] = listener;
    },
  };
  new Function("self", "caches", readFileSync(template("share-target-sw.js"), "utf8"))(self, {
    open: async () => cache,
  });
  const send = async (request) => {
    let answer;
    listeners.fetch({ request, respondWith: (response) => (answer = response) });
    return answer;
  };
  return { send, entries };
}

test("a shared post is stored under safe names and read back as an attachment", async () => {
  const { send, entries } = worker();
  const form = new FormData();
  form.set("title", "Title");
  form.set("text", "Look");
  for (const name of ["../../evil.html", "/etc/passwd", "..", "", "a".repeat(500) + ".png"]) {
    form.append("files", new File(["x"], name, { type: "text/html" }));
  }
  const answer = await send(new Request(scope + "share-target", { method: "POST", body: form }));
  assert.equal(answer.status, 303);
  assert.equal(answer.headers.get("location"), scope);

  const pending = await entries.get(scope + "share-target-files/pending.json").clone().json();
  assert.equal(pending.title, "Title");
  assert.equal(pending.text, "Look");
  const names = pending.files.map((file) => file.path.replace(/^share-target-files\/\d+\//, ""));
  assert.deepEqual(names.slice(0, 3), ["evil.html", "passwd", "file"]);
  assert.ok(names.every((name) => name.length > 0 && name.length <= 100 && !name.includes("/") && name !== ".."));
  assert.ok(names.at(-1).endsWith(".png"));

  const file = await send(new Request(scope + pending.files[0].path));
  assert.equal(file.headers.get("content-disposition"), "attachment");
  assert.equal(file.headers.get("content-security-policy"), "sandbox");
  assert.equal(await send(new Request("https://app.example/other")), undefined);
});

test("the script adds the share target to a packaged site once", () => {
  const site = mkdtempSync(join(tmpdir(), "site-"));
  writeFileSync(join(site, "manifest.webmanifest"), JSON.stringify({ name: "app" }));
  writeFileSync(join(site, "index.html"), "<html><head></head><body></body></html>");
  execFileSync(process.execPath, [template("add-share-target.mjs"), site]);
  execFileSync(process.execPath, [template("add-share-target.mjs"), site]);
  const manifest = JSON.parse(readFileSync(join(site, "manifest.webmanifest"), "utf8"));
  assert.equal(manifest.share_target.method, "POST");
  assert.equal(manifest.name, "app");
  const page = readFileSync(join(site, "index.html"), "utf8");
  assert.equal(page.split("share-target-register.js").length, 2);
  readFileSync(join(site, "share-target-sw.js"));
});
