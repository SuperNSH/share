export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface ShareFile {
  path: string;
  mimeType?: string | null;
}

export interface ShareParams {
  title?: string | null;
  text?: string | null;
  subject?: string | null;
  uri?: string | null;
  files?: ShareFile[];
  fileNameOverrides?: string[];
  sharePositionOrigin?: Rect | null;
  previewThumbnail?: string | null;
  mailToFallbackEnabled?: boolean;
  downloadFallbackEnabled?: boolean;
}

export type ShareResultStatus = "success" | "dismissed" | "unavailable";

export interface ShareResult {
  raw: string;
  status: ShareResultStatus;
}

export type SharedMediaType = "image" | "video" | "text" | "file" | "url";

export interface SharedMedia {
  path: string;
  thumbnail?: string | null;
  duration?: number | null;
  kind: SharedMediaType;
  mimeType?: string | null;
  message?: string | null;
}
