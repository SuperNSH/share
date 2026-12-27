import { expect, test } from "nsh/test";
import {
  Share,
  memoryBackend,
  type ShareFile,
  type ShareParams,
  type ShareResult,
} from "nsh-share";

async function delivered(): Promise<void> {
  for (let turn = 0; turn < 4; turn += 1) await Promise.resolve();
}

function success(): ShareResult {
  return { raw: "done", status: "success" };
}

test("cancel_dismissed_not_error", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  const call = share.share({ text: "A photo" });
  expect(backend.deliverShare({ raw: "cancelled", status: "dismissed" })).toBe(true);
  const result = await call;
  expect(result.status).toBe("dismissed");
});

test("second_share_rejected_in_progress", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  const first = share.share({ text: "One" });
  await expect(share.share({ text: "Two" })).rejects.toMatchObject({
    code: "ERR_SHARE_IN_PROGRESS",
  });
  expect(backend.sharesStarted()).toBe(1);
  expect(backend.deliverShare(success())).toBe(true);
  expect((await first).status).toBe("success");
});

test("late_answer_ignored_resolve_once", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  const call = share.share({ text: "Once" });
  expect(backend.deliverShare(success())).toBe(true);
  expect((await call).status).toBe("success");

  expect(backend.deliverShare(success())).toBe(false);
  expect(backend.sharesStarted()).toBe(1);
  await delivered();

  const next = share.share({ text: "Twice" });
  backend.deliverShare(success());
  expect((await next).status).toBe("success");
});

test("cancel_share_best_effort", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  const call = share.share({ text: "Hold" });

  backend.cancelShare();
  expect(backend.cancels()).toBe(1);
  expect(backend.pendingShare()).toBe(true);
  await expect(share.share({ text: "Next" })).rejects.toMatchObject({
    code: "ERR_SHARE_IN_PROGRESS",
  });

  expect(backend.deliverShare(success())).toBe(true);
  expect((await call).status).toBe("success");
});

test("empty_share_invalid_argument", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  await expect(share.share({})).rejects.toMatchObject({
    code: "ERR_SHARE_INVALID_ARGUMENT",
  });
  expect(backend.sharesStarted()).toBe(0);
});

test("file_uri_rejected_invalid_argument", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  for (const path of ["file:///tmp/report.pdf", "content://media/external/1"]) {
    await expect(share.share({ files: [{ path }] })).rejects.toMatchObject({
      code: "ERR_SHARE_INVALID_ARGUMENT",
    });
  }
  expect(backend.sharesStarted()).toBe(0);
});

test("missing_file_file_not_found", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  backend.failNextShare("ERR_SHARE_FILE_NOT_FOUND");
  await expect(share.share({ text: "Staged" })).rejects.toMatchObject({
    code: "ERR_SHARE_FILE_NOT_FOUND",
  });
  expect(backend.sharesStarted()).toBe(0);
});

test("large_file_temp_copy", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  const files: ShareFile[] = [
    { path: "/cache/export/large.bin", mimeType: "application/octet-stream" },
  ];
  const call = share.shareFiles(files, "The export");

  const params = backend.lastParams();
  expect(params?.files).toEqual(files);
  expect(params?.text).toBe("The export");
  expect(params?.files?.[0]?.path.includes("://")).toBe(false);

  backend.deliverShare(success());
  expect((await call).status).toBe("success");
});

test("no_activity_error", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  backend.failNextShare("ERR_SHARE_NO_ACTIVITY");
  await expect(share.share({ text: "Read this" })).rejects.toMatchObject({
    code: "ERR_SHARE_NO_ACTIVITY",
  });
  expect(backend.sharesStarted()).toBe(0);

  const next = share.share({ text: "Again" });
  backend.deliverShare(success());
  expect((await next).status).toBe("success");
});

test("web_share_unavailable_not_available", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  backend.setAvailable(false);
  expect(await share.isAvailable()).toBe(false);

  backend.failNextShare("ERR_SHARE_NOT_AVAILABLE");
  await expect(share.share({ text: "A link" })).rejects.toMatchObject({
    code: "ERR_SHARE_NOT_AVAILABLE",
  });

  const aborting = share.share({ text: "Again" });
  expect(backend.deliverShare({ raw: "AbortError", status: "dismissed" })).toBe(true);
  expect((await aborting).status).toBe("dismissed");
});

test("the convenience calls carry what they are given", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  const params: ShareParams = { text: "Plain" };

  const uriCall = share.shareUri("https://nsh.dev", "NSH");
  expect(backend.lastParams()?.uri).toBe("https://nsh.dev");
  expect(backend.lastParams()?.title).toBe("NSH");
  backend.deliverShare(success());
  expect((await uriCall).status).toBe("success");

  const plain = share.share(params);
  expect(backend.lastParams()?.text).toBe("Plain");
  backend.deliverShare(success());
  expect((await plain).status).toBe("success");
});

test("cancel resolves the waiting share as dismissed and frees the sheet", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  expect(share.cancel()).toBe(false);
  const first = share.share({ text: "Hello" });
  expect(share.cancel()).toBe(true);
  expect((await first).status).toBe("dismissed");
  expect(backend.cancels()).toBe(1);

  const second = share.share({ text: "Again" });
  backend.deliverShare(success());
  expect((await second).status).toBe("success");
});

test("a share nobody answers ends as unavailable", async () => {
  const realSet = globalThis.setTimeout;
  const expiries: (() => void)[] = [];
  globalThis.setTimeout = ((run: () => void) => {
    expiries.push(run);
    return 0;
  }) as unknown as typeof setTimeout;
  try {
    const share = new Share({ backend: memoryBackend() });
    const call = share.share({ text: "Hello" });
    expiries.forEach((expire) => expire());
    expect((await call).status).toBe("unavailable");
  } finally {
    globalThis.setTimeout = realSet;
  }
});

test("prepare hands the files to the backend and refuses URIs", async () => {
  const backend = memoryBackend();
  const share = new Share({ backend });
  await share.prepare([{ path: "/tmp/a.png" }]);
  expect(backend.prepared()).toEqual([{ path: "/tmp/a.png" }]);
  await expect(share.prepare([{ path: "content://media/1" }])).rejects.toMatchObject({
    code: "ERR_SHARE_INVALID_ARGUMENT",
  });
});
