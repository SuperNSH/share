import type { Result2 } from "./backend";
import { asShareError, shareError, type ShareError } from "./errors";
import type { SharedMedia } from "./options";

export interface OpenedSource {
  files(listener: (paths: string[]) => void): () => void;
  text(listener: (text: string, subject: string) => void): () => void;
}

export type Expected = "none" | "text" | "files";

type Done = (result: Result2<SharedMedia, ShareError>) => void;

const QUIET = 300;
const LONGEST = 10_000;
const STEP = 50;
const MAX_PENDING = 64;

const isText = (item: SharedMedia) => item.kind === "text" || item.kind === "url";

export function describeText(text: string, subject: string): SharedMedia {
  const trimmed = text.trim();
  const link = /^https?:\/\/\S+$/.test(trimmed);
  const media: SharedMedia = { path: link ? trimmed : text, kind: link ? "url" : "text", mimeType: "text/plain" };
  if (subject !== "") media.message = subject;
  return media;
}

export function combine(items: SharedMedia[]): SharedMedia[] {
  const files = items.filter((item) => !isText(item));
  if (files.length === 0) return items;
  const message = items.filter(isText).map((item) => item.path).join("\n");
  if (message === "") return files;
  return files.map((file) => ({ ...file, message: file.message ?? message }));
}

export class OpenedInbox {
  private queue: SharedMedia[] = [];
  private waiter: Done | null = null;
  private arrived = 0;
  private watching = false;
  private pulling = false;
  private stopped = false;

  constructor(
    private readonly source: OpenedSource,
    private readonly describe: (paths: string[]) => SharedMedia[],
  ) {}

  watch(): void {
    if (this.watching) return;
    this.watching = true;
    this.source.files((paths) => this.push(this.describe(paths)));
    this.source.text((text, subject) => this.push([describeText(text, subject)]));
  }

  push(items: SharedMedia[]): void {
    this.queue.push(...items);
    this.arrived += items.length;
    if (this.queue.length > MAX_PENDING) this.queue.splice(0, this.queue.length - MAX_PENDING);
    const waiter = this.waiter;
    if (waiter === null) return;
    const item = this.queue.shift();
    if (item === undefined) return;
    this.waiter = null;
    waiter({ ok: true, value: item });
  }

  wait(done: Done): void {
    this.watch();
    this.waiter = done;
    this.push([]);
  }

  waiting(): boolean {
    return this.waiter !== null;
  }

  fail(error: ShareError): void {
    const waiter = this.waiter;
    this.waiter = null;
    waiter?.({ ok: false, error });
  }

  listen(pull: () => Promise<SharedMedia>, done: Done): void {
    if (this.waiter !== null) {
      done({ ok: false, error: shareError("ERR_SHARE_IN_PROGRESS") });
      return;
    }
    this.wait(done);
    if (this.waiter !== null) this.pull(pull);
  }

  stop(): void {
    this.waiter = null;
    if (this.pulling) this.stopped = true;
  }

  clear(): void {
    this.queue = [];
  }

  private pull(pull: () => Promise<SharedMedia>): void {
    if (this.pulling) return;
    this.pulling = true;
    pull().then(
      (media) => {
        this.pulling = false;
        this.stopped = false;
        this.push([media]);
      },
      (error: unknown) => {
        this.pulling = false;
        if (this.stopped) {
          this.stopped = false;
          if (this.waiter !== null) this.pull(pull);
          return;
        }
        const failure = asShareError(error);
        if (failure.code !== "ERR_SHARE_NOT_AVAILABLE") this.fail(failure);
      },
    );
  }

  async initial(expected: Expected): Promise<SharedMedia[]> {
    this.watch();
    const here = () =>
      expected === "none" ||
      this.queue.some((item) => expected === "text" || !isText(item));
    let waited = 0;
    let quiet = 0;
    let seen = this.arrived;
    while (!((quiet >= QUIET && here()) || waited >= LONGEST)) {
      await new Promise<void>((resolve) => setTimeout(resolve, STEP));
      waited += STEP;
      quiet += STEP;
      if (this.arrived !== seen) {
        seen = this.arrived;
        quiet = 0;
      }
    }
    return combine(this.queue.splice(0));
  }
}
