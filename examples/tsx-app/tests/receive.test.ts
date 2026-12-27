import { expect, test } from "nsh/test";
import { OpenedInbox, ReceiveSharingIntent, memoryBackend, shareError, type SharedMedia } from "nsh-share";

async function delivered(): Promise<void> {
  for (let turn = 0; turn < 4; turn += 1) await Promise.resolve();
}

function image(path: string): SharedMedia {
  return { path, kind: "image", mimeType: "image/png" };
}

test("cold_start_send_vs_main", async () => {
  const backend = memoryBackend({ initialMedia: [image("/cache/inbox/photo.png")] });
  const intent = new ReceiveSharingIntent({ backend });
  const sent = await intent.getInitialMedia();
  expect(sent).toEqual([image("/cache/inbox/photo.png")]);

  const plain = new ReceiveSharingIntent({ backend: memoryBackend() });
  expect(await plain.getInitialMedia()).toEqual([]);
});

test("in_flight_receive_rejected", async () => {
  const backend = memoryBackend();
  const intent = new ReceiveSharingIntent({ backend });
  const first = intent.receive();
  await expect(intent.receive()).rejects.toMatchObject({
    code: "ERR_SHARE_IN_PROGRESS",
  });
  expect(backend.listensStarted()).toBe(1);

  expect(backend.deliverMedia(image("/cache/inbox/next.png"))).toBe(true);
  expect(await first).toEqual(image("/cache/inbox/next.png"));
});

test("reset_clears_initial_media", async () => {
  const backend = memoryBackend({ initialMedia: [image("/cache/inbox/note.png")] });
  const intent = new ReceiveSharingIntent({ backend });
  expect((await intent.getInitialMedia()).length).toBe(1);

  intent.reset();
  expect(await intent.getInitialMedia()).toEqual([]);

  const waiting = intent.receive();
  let settled = false;
  void waiting.then(
    () => {
      settled = true;
    },
    () => {
      settled = true;
    },
  );
  intent.reset();
  await delivered();
  expect(settled).toBe(false);

  expect(backend.deliverMedia(image("/cache/inbox/late.png"))).toBe(true);
  expect(await waiting).toEqual(image("/cache/inbox/late.png"));
});

test("reset reaches the backend, so a second listener sees nothing old", async () => {
  const backend = memoryBackend({ initialMedia: [image("/cache/inbox/old.png")] });
  const first = new ReceiveSharingIntent({ backend });
  expect((await first.getInitialMedia()).length).toBe(1);

  first.reset();
  const second = new ReceiveSharingIntent({ backend });
  expect(await second.getInitialMedia()).toEqual([]);
});

test("a media error reaches the caller with its code", async () => {
  const backend = memoryBackend();
  const intent = new ReceiveSharingIntent({ backend });
  const call = intent.receive();
  expect(backend.deliverMedia("ERR_SHARE_BACKEND")).toBe(true);
  await expect(call).rejects.toMatchObject({ code: "ERR_SHARE_BACKEND" });

  const next = intent.receive();
  expect(backend.listensStarted()).toBe(2);
  backend.deliverMedia(image("/cache/inbox/after.png"));
  expect(await next).toEqual(image("/cache/inbox/after.png"));
});

test("stop ends the waiting receive and frees the listener", async () => {
  const backend = memoryBackend();
  const intent = new ReceiveSharingIntent({ backend });
  expect(intent.stop()).toBe(false);
  const first = intent.receive();
  expect(intent.stop()).toBe(true);
  await expect(first).rejects.toMatchObject({ code: "ERR_SHARE_BACKEND" });
  expect(backend.deliverMedia(image("/cache/inbox/late.png"))).toBe(false);

  const second = intent.receive();
  backend.deliverMedia(image("/cache/inbox/next.png"));
  expect(await second).toEqual(image("/cache/inbox/next.png"));
});

test("canReceive is the backend's answer", async () => {
  const backend = memoryBackend();
  const intent = new ReceiveSharingIntent({ backend });
  expect(await intent.canReceive()).toBe(false);
  backend.setCanReceive(true);
  expect(await intent.canReceive()).toBe(true);
});

function openedInbox() {
  let files: (paths: string[]) => void = () => {};
  let text: (text: string, subject: string) => void = () => {};
  const inbox = new OpenedInbox(
    {
      files: (listener) => {
        files = listener;
        return () => {};
      },
      text: (listener) => {
        text = listener;
        return () => {};
      },
    },
    (paths) => paths.map(image),
  );
  inbox.watch();
  return { inbox, files: (paths: string[]) => files(paths), text: (value: string) => text(value, "") };
}

function nativeReceives() {
  const calls: { resolve: (media: SharedMedia) => void; reject: (error: unknown) => void }[] = [];
  const pull = () => new Promise<SharedMedia>((resolve, reject) => calls.push({ resolve, reject }));
  return { calls, pull };
}

test("a receive after stop is not ended by the stopped native call", async () => {
  const { inbox } = openedInbox();
  const native = nativeReceives();
  const answers: unknown[] = [];
  inbox.listen(native.pull, () => {});
  inbox.stop();
  inbox.listen(native.pull, (result) => answers.push(result));

  native.calls[0]!.reject(shareError("ERR_SHARE_BACKEND"));
  await delivered();
  expect(answers).toEqual([]);
  expect(native.calls.length).toBe(2);

  native.calls[1]!.resolve(image("/c/next.png"));
  await delivered();
  expect(answers).toEqual([{ ok: true, value: image("/c/next.png") }]);
});

test("a second listener is refused and the first keeps waiting", async () => {
  const opened = openedInbox();
  const native = nativeReceives();
  const first: unknown[] = [];
  const second: unknown[] = [];
  opened.inbox.listen(native.pull, (result) => first.push(result));
  opened.inbox.listen(native.pull, (result) => second.push(result.ok ? result.value : result.error.code));
  expect(second).toEqual(["ERR_SHARE_IN_PROGRESS"]);
  expect(first).toEqual([]);

  native.calls[0]!.resolve(image("/c/first.png"));
  await delivered();
  expect(first).toEqual([{ ok: true, value: image("/c/first.png") }]);
});

test("the first read waits for the files a launch announced, with the text as their message", async () => {
  const opened = openedInbox();
  opened.text("caption");
  const initial = opened.inbox.initial("files");
  setTimeout(() => opened.files(["/c/a.png", "/c/b.png"]), 500);
  expect(await initial).toEqual([
    { ...image("/c/a.png"), message: "caption" },
    { ...image("/c/b.png"), message: "caption" },
  ]);
});

test("a shared link arrives as a url, and items that came first are delivered first", async () => {
  const opened = openedInbox();
  opened.text(" https://nsh.dev\n");
  opened.text("plain words");
  const next = () =>
    new Promise<SharedMedia | null>((resolve) => opened.inbox.wait((result) => resolve(result.ok ? result.value : null)));
  expect(await next()).toEqual({ path: "https://nsh.dev", kind: "url", mimeType: "text/plain" });
  expect((await next())?.path).toBe("plain words");
  const later = next();
  opened.files(["/c/late.png"]);
  expect(await later).toEqual(image("/c/late.png"));
});
