import type { Result2, ShareBackend } from "./backend";
import { shareError, type ShareError, type ShareErrorCode } from "./errors";
import type { ShareFile, ShareParams, ShareResult, SharedMedia } from "./options";

export interface MemoryShareConfig {
  available?: boolean;
  canReceive?: boolean;
  initialMedia?: SharedMedia[];
}

export interface MemoryShare extends ShareBackend {
  failNextShare(code: ShareErrorCode): void;
  pendingShare(): boolean;
  deliverShare(answer: ShareResult | ShareErrorCode): boolean;
  deliverMedia(answer: SharedMedia | ShareErrorCode): boolean;
  setInitialMedia(media: SharedMedia[]): void;
  sharesStarted(): number;
  cancels(): number;
  listensStarted(): number;
  lastParams(): ShareParams | undefined;
  prepared(): ShareFile[];
  setAvailable(value: boolean): void;
  setCanReceive(value: boolean): void;
}

export function memoryBackend(config: MemoryShareConfig = {}): MemoryShare {
  let available = config.available ?? true;
  let canReceive = config.canReceive ?? false;
  let initial = config.initialMedia ? [...config.initialMedia] : [];
  let nextStartError: ShareErrorCode | null = null;
  let waitingShare: ((result: Result2<ShareResult, ShareError>) => void) | null = null;
  let waitingMedia: ((result: Result2<SharedMedia, ShareError>) => void) | null = null;
  let shares = 0;
  let cancels = 0;
  let listens = 0;
  let last: ShareParams | undefined;
  let prepared: ShareFile[] = [];

  return {
    isAvailable: async () => available,
    canReceive: async () => canReceive,
    startShare: (params, done) => {
      last = params;
      if (nextStartError !== null) {
        const code = nextStartError;
        nextStartError = null;
        throw shareError(code);
      }
      shares += 1;
      waitingShare = done;
    },
    cancelShare: () => {
      cancels += 1;
    },
    getInitialMedia: async () => [...initial],
    startListen: (done) => {
      listens += 1;
      waitingMedia = done;
    },
    stopListen: () => {
      waitingMedia = null;
    },
    prepare: async (files) => {
      prepared = [...prepared, ...files];
    },
    reset: () => {
      initial = [];
    },
    prepared: () => [...prepared],
    failNextShare: (code) => {
      nextStartError = code;
    },
    pendingShare: () => waitingShare !== null,
    deliverShare: (answer) => {
      const done = waitingShare;
      waitingShare = null;
      done?.(typeof answer === "string" ? { ok: false, error: shareError(answer) } : { ok: true, value: answer });
      return done !== null;
    },
    deliverMedia: (answer) => {
      const done = waitingMedia;
      waitingMedia = null;
      done?.(typeof answer === "string" ? { ok: false, error: shareError(answer) } : { ok: true, value: answer });
      return done !== null;
    },
    setInitialMedia: (media) => {
      initial = [...media];
    },
    sharesStarted: () => shares,
    cancels: () => cancels,
    listensStarted: () => listens,
    lastParams: () => last,
    setAvailable: (value) => {
      available = value;
    },
    setCanReceive: (value) => {
      canReceive = value;
    },
  };
}
