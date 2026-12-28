const CACHE = "nsh-share-target";
const FOLDER = "share-target-files/";
const MOST = 64;

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (event) => event.waitUntil(self.clients.claim()));
self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  const scope = new URL(self.registration.scope);
  if (url.origin !== scope.origin) return;
  if (event.request.method === "POST" && url.pathname === scope.pathname + "share-target") {
    event.respondWith(receive(event.request, scope));
  } else if (event.request.method === "GET" && url.pathname.startsWith(scope.pathname + FOLDER)) {
    event.respondWith(stored(event.request));
  }
});

async function stored(request) {
  const cache = await caches.open(CACHE);
  return (await cache.match(request)) ?? new Response("", { status: 404 });
}

function safeName(name) {
  const last = name.split(/[\\/]/).pop() ?? "";
  const clean = last.replace(/[\u0000-\u001f\u007f<>:"|?*%#\u200e\u200f\u202a-\u202e\u2066-\u2069]/g, "_").replace(/^[\s.]+|[\s.]+$/g, "");
  const dot = clean.lastIndexOf(".");
  const extension = dot > 0 && clean.length - dot <= 16 ? clean.slice(dot) : "";
  return Array.from(clean.slice(0, clean.length - extension.length)).slice(0, 80).join("") + extension || "file";
}

async function receive(request, scope) {
  const form = await request.formData();
  const cache = await caches.open(CACHE);
  for (const key of await cache.keys()) await cache.delete(key);
  const files = [];
  for (const file of form.getAll("files").slice(0, MOST)) {
    if (typeof file === "string") continue;
    const path = `${FOLDER}${files.length}/${encodeURIComponent(safeName(file.name))}`;
    // why: the file is another app's, and this origin would run an HTML or SVG one opened as a page.
    const headers = {
      "content-type": file.type || "application/octet-stream",
      "content-disposition": "attachment",
      "content-security-policy": "sandbox",
      "x-content-type-options": "nosniff",
    };
    await cache.put(new URL(path, scope).href, new Response(file, { headers }));
    files.push({ path, type: file.type });
  }
  const field = (name) => String(form.get(name) ?? "");
  const pending = { title: field("title"), text: field("text"), url: field("url"), files };
  await cache.put(new URL(FOLDER + "pending.json", scope).href, new Response(JSON.stringify(pending)));
  return Response.redirect(new URL("./", scope).href, 303);
}
