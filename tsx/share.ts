import type { Result2, ShareBackend } from "./backend";
import { asShareError, shareError, type ShareError, type ShareErrorCode } from "./errors";
import { rustBackend } from "./rust";
import type { Rect, ShareFile, ShareParams, ShareResult } from "./options";

export interface ShareArgs {
  backend?: ShareBackend;
}

const LONGEST_SHARE = 600_000;

export class Share {
  private readonly backend: ShareBackend;
  private owner: number | null = null;
  private nextGeneration = 0;
  private pending: ((result: Result2<ShareResult, ShareError>) => void) | null = null;

  constructor(options: ShareArgs = {}) {
    this.backend = options.backend ?? rustBackend();
  }

  async isAvailable(): Promise<boolean> {
    return this.backend.isAvailable();
  }

  share(params: ShareParams): Promise<ShareResult> {
    const problem = invalidShare(params);
    if (problem !== undefined) return Promise.reject(shareError(problem));
    if (this.owner !== null) return Promise.reject(shareError("ERR_SHARE_IN_PROGRESS"));
    const generation = this.nextGeneration;
    this.nextGeneration += 1;
    this.owner = generation;
    return new Promise<ShareResult>((resolve, reject) => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      const done = (result: Result2<ShareResult, ShareError>) => {
        if (this.owner !== generation) return;
        this.owner = null;
        this.pending = null;
        clearTimeout(timer);
        if (result.ok) resolve(result.value);
        else reject(asShareError(result.error));
      };
      this.pending = done;
      timer = setTimeout(() => done({ ok: true, value: { raw: "", status: "unavailable" } }), LONGEST_SHARE);
      try {
        this.backend.startShare(params, done);
      } catch (error: unknown) {
        done({ ok: false, error: asShareError(error) });
      }
    });
  }

  cancel(): boolean {
    const done = this.pending;
    if (done === null) return false;
    done({ ok: true, value: { raw: "", status: "dismissed" } });
    this.backend.cancelShare();
    return true;
  }

  async prepare(files: ShareFile[]): Promise<void> {
    if (files.some(isUri)) throw shareError("ERR_SHARE_INVALID_ARGUMENT");
    await this.backend.prepare?.(files);
  }

  shareUri(uri: string, title?: string): Promise<ShareResult> {
    return this.share({ uri, title });
  }

  shareFiles(files: ShareFile[], text?: string, origin?: Rect): Promise<ShareResult> {
    return this.share({ files, text, sharePositionOrigin: origin });
  }
}

function invalidShare(params: ShareParams): ShareErrorCode | undefined {
  const hasText = (params.text ?? "") !== "";
  const hasUri = (params.uri ?? "") !== "";
  const files = params.files ?? [];
  if (!hasText && !hasUri && files.length === 0) {
    return "ERR_SHARE_INVALID_ARGUMENT";
  }
  return files.some(isUri) ? "ERR_SHARE_INVALID_ARGUMENT" : undefined;
}

function isUri(file: ShareFile): boolean {
  return file.path.includes("://") || file.path.startsWith("file:");
}
