import { copyFileSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const [site, ...types] = process.argv.slice(2);
if (!site) {
  console.error("Usage: node add-share-target.mjs <packaged site folder> [accepted type...]");
  process.exit(2);
}
const accept = types.length > 0 ? types : ["image/*", "video/*", "audio/*", "text/*", "application/pdf"];
const manifestPath = join(site, "manifest.webmanifest");
const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
manifest.share_target = {
  action: "./share-target",
  method: "POST",
  enctype: "multipart/form-data",
  params: { title: "title", text: "text", url: "url", files: [{ name: "files", accept }] },
};
writeFileSync(manifestPath, JSON.stringify(manifest, null, 2));

copyFileSync(join(dirname(fileURLToPath(import.meta.url)), "share-target-sw.js"), join(site, "share-target-sw.js"));
writeFileSync(join(site, "share-target-register.js"), 'navigator.serviceWorker?.register("./share-target-sw.js");\n');

const pagePath = join(site, "index.html");
const page = readFileSync(pagePath, "utf8");
if (!page.includes("share-target-register.js")) {
  if (!page.includes("</head>")) throw new Error("index.html has no </head>");
  writeFileSync(pagePath, page.replace("</head>", () => '<script src="./share-target-register.js" defer></script></head>'));
}
