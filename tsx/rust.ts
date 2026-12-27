import { platform } from "nsh";
import { Application } from "nsh/desktop";
import {
  NativeShare,
  type NativeRect,
  type NativeShareFile,
  type NativeShareParams,
  type NativeShareResult,
} from "nsh-share/native";
import type { Result2, ShareBackend } from "./backend";
import { asShareError, type ShareError } from "./errors";
import { OpenedInbox, type Expected, type OpenedSource } from "./opened";
import type { ShareFile, ShareParams, ShareResult, ShareResultStatus, SharedMedia } from "./options";

export function rustBackend(): ShareBackend {
  return new RustBackend();
}

function nativeParams(params: ShareParams): NativeShareParams {
  const result: NativeShareParams = {};
  if (params.title != null) result.title = params.title;
  if (params.text != null) result.text = params.text;
  if (params.subject != null) result.subject = params.subject;
  if (params.uri != null) result.uri = params.uri;
  if (params.files !== undefined) result.files = nativeFiles(params.files);
  if (params.fileNameOverrides !== undefined) result.fileNameOverrides = params.fileNameOverrides;
  if (params.sharePositionOrigin != null) result.sharePositionOrigin = nativeRect(params.sharePositionOrigin);
  if (params.previewThumbnail != null) result.previewThumbnail = params.previewThumbnail;
  if (params.mailToFallbackEnabled !== undefined) result.mailToFallbackEnabled = params.mailToFallbackEnabled;
  if (params.downloadFallbackEnabled !== undefined) result.downloadFallbackEnabled = params.downloadFallbackEnabled;
  return result;
}

function nativeFiles(files: ShareFile[]): NativeShareFile[] {
  return files.map((file) => ({ path: file.path, mimeType: file.mimeType ?? null }));
}

function nativeRect(rect: NonNullable<ShareParams["sharePositionOrigin"]>): NativeRect {
  return { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
}

function asShareResult(result: NativeShareResult): ShareResult {
  return { raw: result.raw, status: result.status as ShareResultStatus };
}

const applicationEvents: OpenedSource = {
  files: (listener) => Application.on("openFiles", ({ paths }) => listener([...paths])),
  text: (listener) => Application.on("openText", ({ text, subject }) => listener(text, subject)),
};

let inbox: OpenedInbox | null = null;
let pulling = false;

function openedInbox(native: NativeShare): OpenedInbox | null {
  if (platform.os === "web") return null;
  inbox ??= new OpenedInbox(applicationEvents, (paths) => native.describe(paths) as SharedMedia[]);
  return inbox;
}

class RustBackend implements ShareBackend {
  private readonly native = new NativeShare();

  isAvailable(): Promise<boolean> {
    return this.settle(() => this.native.isAvailable());
  }

  canReceive(): Promise<boolean> {
    return this.settle(() => this.native.canReceive());
  }

  startShare(params: ShareParams, done: (result: Result2<ShareResult, ShareError>) => void): void {
    this.native.share(nativeParams(params)).then(
      (result) => done({ ok: true, value: asShareResult(result) }),
      (error: unknown) => done({ ok: false, error: asShareError(error) }),
    );
  }

  cancelShare(): void {
    this.native.cancel();
  }

  prepare(files: ShareFile[]): Promise<void> {
    return this.settle(() => this.native.prepare(nativeFiles(files)));
  }

  getInitialMedia(): Promise<SharedMedia[]> {
    return this.settle(async () => {
      const handoff = (await this.native.getInitialMedia()) as SharedMedia[];
      const opened = openedInbox(this.native);
      if (opened === null) return handoff;
      opened.watch();
      const expected = (await this.native.expectsShare()) as Expected;
      return [...handoff, ...(await opened.initial(expected))];
    });
  }

  startListen(done: (result: Result2<SharedMedia, ShareError>) => void): void {
    const opened = openedInbox(this.native);
    if (opened === null) {
      this.native.receive().then(
        (media) => done({ ok: true, value: media as SharedMedia }),
        (error: unknown) => done({ ok: false, error: asShareError(error) }),
      );
      return;
    }
    opened.wait(done);
    if (opened.waiting()) this.pullHandoff(opened);
  }

  stopListen(): void {
    inbox?.stop();
    this.native.stop();
  }

  reset(): void {
    inbox?.clear();
    this.native.reset();
  }

  /** What a share extension left comes through the native module, into the same queue. */
  private pullHandoff(opened: OpenedInbox): void {
    if (pulling) return;
    pulling = true;
    this.native.receive().then(
      (media) => {
        pulling = false;
        opened.push([media as SharedMedia]);
      },
      (error: unknown) => {
        pulling = false;
        const failure = asShareError(error);
        if (failure.code !== "ERR_SHARE_NOT_AVAILABLE") opened.fail(failure);
      },
    );
  }

  private async settle<T>(operation: () => Promise<T>): Promise<T> {
    try {
      return await operation();
    } catch (error) {
      throw asShareError(error);
    }
  }
}
