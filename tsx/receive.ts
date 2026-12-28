import type { Result2, ShareBackend } from "./backend";
import { asShareError, shareError, type ShareError } from "./errors";
import { rustBackend } from "./rust";
import type { SharedMedia } from "./options";

export class ReceiveSharingIntent {
  private readonly backend: ShareBackend;
  private stored: SharedMedia[] | null = null;
  private pending: ((result: Result2<SharedMedia, ShareError>) => void) | null = null;

  constructor(options: { backend?: ShareBackend } = {}) {
    this.backend = options.backend ?? rustBackend();
  }

  async getInitialMedia(): Promise<SharedMedia[]> {
    if (this.stored === null) this.stored = [...(await this.backend.getInitialMedia())];
    return [...this.stored];
  }

  receive(): Promise<SharedMedia> {
    if (this.pending !== null) return Promise.reject(shareError("ERR_SHARE_IN_PROGRESS"));
    return new Promise<SharedMedia>((resolve, reject) => {
      let settled = false;
      const done = (result: Result2<SharedMedia, ShareError>) => {
        if (settled) return;
        settled = true;
        this.pending = null;
        if (result.ok) resolve(result.value);
        else reject(asShareError(result.error));
      };
      this.pending = done;
      try {
        this.backend.startListen(done);
      } catch (error: unknown) {
        done({ ok: false, error: asShareError(error) });
      }
    });
  }

  canReceive(): Promise<boolean> {
    return this.backend.canReceive();
  }

  stop(): boolean {
    const done = this.pending;
    if (done === null) return false;
    done({ ok: false, error: shareError("ERR_SHARE_BACKEND") });
    this.backend.stopListen();
    return true;
  }

  reset(): void {
    this.backend.reset?.();
    this.stored = [];
  }
}
