import type { ShareError } from "./errors";
import type { ShareFile, ShareParams, ShareResult, SharedMedia } from "./options";

export type Result2<T, E> = { ok: true; value: T } | { ok: false; error: E };

export interface ShareBackend {
  isAvailable(): Promise<boolean>;
  canReceive(): Promise<boolean>;
  startShare(params: ShareParams, done: (result: Result2<ShareResult, ShareError>) => void): void;
  cancelShare(): void;
  getInitialMedia(): Promise<SharedMedia[]>;
  startListen(done: (result: Result2<SharedMedia, ShareError>) => void): void;
  stopListen(): void;
  prepare?(files: ShareFile[]): Promise<void>;
  reset?(): void;
}
