import type { Result2, ShareBackend } from "./backend";
import { asShareError, shareError, type ShareError } from "./errors";
import { rustBackend } from "./rust";
import type { SharedMedia } from "./options";

export class ReceiveSharingIntent {
  private readonly backend: ShareBackend;
  private stored: SharedMedia[] | null = null;
  private listening = false;

  constructor(options: { backend?: ShareBackend } = {}) {
    this.backend = options.backend ?? rustBackend();
  }

  async getInitialMedia(): Promise<SharedMedia[]> {
    if (this.stored === null) this.stored = [...(await this.backend.getInitialMedia())];
    return [...this.stored];
  }

  receive(): Promise<SharedMedia> {
    if (this.listening) return Promise.reject(shareError("ERR_SHARE_IN_PROGRESS"));
    this.listening = true;
    return new Promise<SharedMedia>((resolve, reject) => {
      let settled = false;
      const done = (result: Result2<SharedMedia, ShareError>) => {
        if (settled) return;
        settled = true;
        this.listening = false;
        if (result.ok) resolve(result.value);
        else reject(asShareError(result.error));
      };
      try {
        this.backend.startListen(done);
      } catch (error: unknown) {
        done({ ok: false, error: asShareError(error) });
      }
    });
  }

  reset(): void {
    this.stored = [];
  }
}
