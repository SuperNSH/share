import type { Result2, ShareBackend } from "./backend";
import { asShareError, shareError, type ShareError, type ShareErrorCode } from "./errors";
import { rustBackend } from "./rust";
import type { Rect, ShareFile, ShareParams, ShareResult } from "./options";

export interface ShareArgs {
  backend?: ShareBackend;
}

export class Share {
  private readonly backend: ShareBackend;
  private owner: number | null = null;
  private nextGeneration = 0;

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
      const done = (result: Result2<ShareResult, ShareError>) => {
        if (this.owner !== generation) return;
        this.owner = null;
        if (result.ok) resolve(result.value);
        else reject(asShareError(result.error));
      };
      try {
        this.backend.startShare(params, done);
      } catch (error: unknown) {
        if (this.owner === generation) this.owner = null;
        reject(asShareError(error));
      }
    });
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
  for (const file of files) {
    if (file.path.includes("://") || file.path.startsWith("file:")) {
      return "ERR_SHARE_INVALID_ARGUMENT";
    }
  }
  return undefined;
}
